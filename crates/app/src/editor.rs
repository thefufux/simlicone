//! Éditeur des couleurs du contenant : palette, couches, retouches, historique.

use crate::app::{WARN, muted, section};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Stroke};
use simlicone_core::{Builder, Container, Contents, Deposit, Design, Edit, Layer, PourShape, Silicone, Volume, added, layer_volumes, squeeze};
use std::sync::Arc;
use simlicone_sim::recipe::Recipe;
use std::time::{Duration, Instant};

/// Couleurs proposées, dans l'ordre d'ajout.
const SWATCHES: [[u8; 3]; 8] = [
    [226, 74, 68], [245, 238, 224], [38, 84, 150], [242, 178, 52], [34, 140, 126], [30, 32, 40], [224, 128, 168], [122, 88, 168],
];
const MAX_HISTORY: usize = 200;
/// Au-delà, on attend le relâchement de la souris pour tout reconstruire.
const SLOW_BUILD: Duration = Duration::from_millis(60);
const PIXELS: usize = 240;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Layers,
    Pour,
    Brush,
    Stir,
}

/// Plan sur lequel on dessine.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Plane {
    /// Vue de dessus, à une hauteur donnée (mm).
    Top(f64),
    /// Coupe verticale : angle (rad) et décalage par rapport à l'axe (mm).
    Side(f64, f64),
}

impl Plane {
    fn point(self, u: f64, v: f64) -> [f64; 3] {
        match self {
            Plane::Top(z) => [u, v, z],
            Plane::Side(angle, offset) => {
                let (s, c) = angle.sin_cos();
                [u * c - offset * s, u * s + offset * c, v]
            }
        }
    }
}

/// Ce que l'interface doit répercuter à l'écran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub palette: bool,
    pub contents: bool,
}

struct Live {
    edit: Edit,
    contents: Contents,
}

pub struct Editor {
    pub design: Design,
    pub tool: Tool,
    /// Montrer le bord par lequel on verse (inutile si le silicone coule par le fond).
    pub show_lip: bool,
    color: u8,
    /// Couleurs transparentes dans l'aperçu. Simple réglage d'affichage : ni historique, ni projet.
    clear: Vec<bool>,
    pour_ml: f64,
    shape: PourShape,
    brush_diameter: f64,
    side_view: bool,
    angle: f64,
    offset: f64,
    /// Hauteur de la coupe horizontale du pinceau, en part du niveau.
    slice: f64,
    stick_diameter: f64,
    depth: f64,

    container: Container,
    total: f64,
    builder: Builder,
    contents: Contents,
    volumes: Vec<f64>,
    /// Dernière version de `design` répercutée dans `contents`.
    built: Design,
    build_time: Duration,
    live: Option<Live>,
    history: Vec<Design>,
    cursor: usize,
    texture: Option<egui::TextureHandle>,
    texture_plane: Option<Plane>,
    /// Zone de dessin à la dernière image, avec son échelle (mm par point).
    pub canvas: Option<(Rect, f64)>,
}

impl Editor {
    pub fn new(container: Container, total: f64) -> Self {
        let design = Design {
            colors: SWATCHES[..4].to_vec(),
            layers: (0..4).map(|color| Layer { color, parts: 1.0 }).collect(),
            edits: vec![],
            wish: vec![],
        };
        let mut builder = Builder::default();
        let contents = builder.build(&container, total, &design).clone();
        let volumes = contents.volumes(design.colors.len(), total);
        Self {
            tool: Tool::Layers,
            show_lip: true,
            color: 0,
            clear: vec![],
            pour_ml: 10.0,
            shape: PourShape::Column,
            brush_diameter: 8.0,
            side_view: true,
            angle: 0.0,
            offset: 0.0,
            slice: 1.0,
            stick_diameter: 6.0,
            depth: 0.9,
            container,
            total,
            builder,
            contents,
            volumes,
            built: design.clone(),
            build_time: Duration::ZERO,
            live: None,
            history: vec![design.clone()],
            cursor: 0,
            texture: None,
            texture_plane: None,
            canvas: None,
            design,
        }
    }

    /// Contenu à afficher, geste en cours compris.
    pub fn contents(&self) -> &Contents {
        self.live.as_ref().map_or(&self.contents, |l| &l.contents)
    }

    pub fn total(&self) -> f64 {
        self.total
    }

    pub fn set_cup(&mut self, container: Container, total: f64) {
        if (self.container, self.total) != (container, total) {
            (self.container, self.total) = (container, total);
            self.live = None;
            self.rebuild();
        }
    }

    /// Cette couleur est-elle transparente dans l'aperçu du contenant ?
    pub fn is_clear(&self, color: usize) -> bool {
        self.clear.get(color).copied().unwrap_or(false)
    }

    pub fn set_clear(&mut self, colors: &[usize]) {
        self.clear = (0..self.design.colors.len()).map(|i| colors.contains(&i)).collect();
    }

    /// Remplace tout par un projet ouvert ; l'historique repart de zéro.
    pub fn load(&mut self, design: Design) {
        self.clear.clear();
        self.live = None;
        self.color = 0;
        self.history = vec![design.clone()];
        self.cursor = 0;
        self.design = design;
        self.rebuild();
    }

    /// Une autre pièce : l'ancien résultat souhaité n'a plus de sens, même en annulant.
    pub fn forget_wish(&mut self) {
        self.design.wish.clear();
        self.history.iter_mut().for_each(|d| d.wish.clear());
        // Les pas qui ne touchaient que le souhait n'ont plus d'effet.
        for i in (1..self.history.len()).rev() {
            if self.history[i] == self.history[i - 1] {
                self.history.remove(i);
                self.cursor -= (self.cursor >= i) as usize;
            }
        }
    }

    /// Remplace le contenu par une recette trouvée ; un seul pas d'historique.
    pub fn adopt(&mut self, recipe: Recipe) {
        (self.design.layers, self.design.edits) = (recipe.layers, recipe.edits);
        self.rebuild();
    }

    /// Remplace le contenu par un volume calculé. Les couches sont gardées, pour y revenir en
    /// retirant ce volume.
    pub fn adopt_exact(&mut self, volume: Volume) {
        self.design.edits = vec![Edit::Exact(Arc::new(volume))];
        self.rebuild();
    }

    fn is_exact(&self) -> bool {
        self.design.edits.iter().any(|e| matches!(e, Edit::Exact(_)))
    }

    /// Couleur choisie pour les outils.
    pub fn color(&self) -> (u8, Color32) {
        (self.color, self.rgb(self.color))
    }

    /// Choix de la couleur par pastilles ; `true` au clic.
    pub fn swatches(&mut self, ui: &mut egui::Ui, active: bool) -> bool {
        let mut picked = false;
        for c in 0..self.design.colors.len() as u8 {
            let ring = if active && c == self.color { Stroke::new(2.0, Color32::WHITE) } else { Stroke::new(1.0, Color32::from_gray(70)) };
            if ui.add(egui::Button::new("").fill(self.rgb(c)).stroke(ring).min_size(egui::Vec2::splat(20.0))).clicked() {
                self.color = c;
                picked = true;
            }
        }
        picked
    }

    fn rebuild(&mut self) {
        let clock = Instant::now();
        self.contents = self.builder.build(&self.container, self.total, &self.design).clone();
        self.volumes = self.contents.volumes(self.design.colors.len(), self.total);
        self.build_time = clock.elapsed();
        self.built.clone_from(&self.design);
        self.texture_plane = None;
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }
    pub fn can_redo(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }

    fn step(&mut self, forward: bool) {
        if self.live.is_some() || !(if forward { self.can_redo() } else { self.can_undo() }) {
            return;
        }
        self.cursor = if forward { self.cursor + 1 } else { self.cursor - 1 };
        // Une couleur rendue ou reprise décale les rangs : on ne sait plus laquelle était transparente.
        if self.history[self.cursor].colors.len() != self.design.colors.len() {
            self.clear.clear();
        }
        self.design.clone_from(&self.history[self.cursor]);
        self.color = self.color.min(self.design.colors.len() as u8 - 1);
    }

    /// Une action = un pas d'historique : on n'enregistre qu'une fois la souris relâchée.
    fn record(&mut self, busy: bool) {
        if busy || self.live.is_some() || self.design == self.history[self.cursor] {
            return;
        }
        self.history.truncate(self.cursor + 1);
        self.history.push(self.design.clone());
        if self.history.len() > MAX_HISTORY {
            self.history.remove(0);
        }
        self.cursor = self.history.len() - 1;
    }

    fn rgb(&self, color: u8) -> Color32 {
        let [r, g, b] = self.design.colors[color as usize];
        Color32::from_rgb(r, g, b)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, silicone: &Silicone) -> Change {
        let drawing = self.live.is_some();
        let clear = self.clear.clone();
        self.toolbar(ui);
        self.palette_ui(ui, silicone);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            for (tool, label) in [(Tool::Layers, "Couches"), (Tool::Pour, "Verser"), (Tool::Brush, "Pinceau"), (Tool::Stir, "Bâtonnet")] {
                ui.selectable_value(&mut self.tool, tool, label);
            }
        });
        let mut drew = false;
        match self.tool {
            Tool::Layers => self.layers_ui(ui),
            Tool::Pour => drew = self.pour_ui(ui),
            Tool::Brush => drew = self.brush_ui(ui),
            Tool::Stir => drew = self.stir_ui(ui),
        }

        let down = ui.input(|i| i.pointer.any_down());
        let palette = self.design.colors != self.built.colors;
        let same_shape = self.design.layers == self.built.layers
            && self.design.edits == self.built.edits
            && self.design.colors.len() == self.built.colors.len();
        let mut contents = drew || drawing != self.live.is_some();
        if !same_shape && self.live.is_none() && !(down && self.build_time > SLOW_BUILD) {
            self.rebuild();
            contents = true;
        } else if palette && same_shape {
            self.built.colors.clone_from(&self.design.colors);
            self.texture_plane = None;
        }
        self.record(down || ui.ctx().egui_wants_keyboard_input());
        Change { palette: palette || self.clear != clear, contents }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let (mut undo, mut redo) = (false, false);
        if !ui.ctx().egui_wants_keyboard_input() {
            ui.input_mut(|i| {
                // Le raccourci le plus long d'abord : Ctrl+Z accepterait aussi Ctrl+Maj+Z.
                redo = i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z))
                    || i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Y));
                undo = i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Z));
            });
        }
        ui.horizontal(|ui| {
            undo |= ui.add_enabled(self.can_undo(), egui::Button::new("Annuler")).on_hover_text("Ctrl+Z").clicked();
            redo |= ui.add_enabled(self.can_redo(), egui::Button::new("Rétablir")).on_hover_text("Ctrl+Y").clicked();
            let any = !self.design.edits.is_empty();
            if ui.add_enabled(any, egui::Button::new("Effacer les retouches")).on_hover_text("Revenir aux couches seules").clicked() {
                self.design.edits.clear();
            }
        });
        if undo {
            self.step(false);
        } else if redo {
            self.step(true);
        }
    }

    fn palette_ui(&mut self, ui: &mut egui::Ui, silicone: &Silicone) {
        section(ui, "Couleurs à préparer");
        let mut remove = None;
        self.clear.resize(self.design.colors.len(), false);
        egui::Grid::new("palette").num_columns(5).min_col_width(18.0).spacing([8.0, 4.0]).show(ui, |ui| {
            for i in 0..self.design.colors.len() {
                ui.radio_value(&mut self.color, i as u8, "").on_hover_text("Couleur des outils");
                ui.color_edit_button_srgb(&mut self.design.colors[i]);
                let v = self.volumes.get(i).copied().unwrap_or(0.0);
                ui.label(muted(format!("{:.1} ml, {:.1} g", v / 1e3, silicone.mass_g(v))));
                ui.toggle_value(&mut self.clear[i], "Transparent").on_hover_text("Voir à travers cette couleur dans l'aperçu du contenant. La pièce ne change pas.");
                let free = !self.design.uses(i as u8) && self.design.colors.len() > 1;
                if ui.add_enabled(free, egui::Button::new("×").small()).on_disabled_hover_text("Couleur utilisée").clicked() {
                    remove = Some(i as u8);
                }
                ui.end_row();
            }
        });
        if let Some(c) = remove {
            self.design.remove_color(c);
            self.clear.remove(c as usize);
            if self.color > c || self.color as usize >= self.design.colors.len() {
                self.color -= 1;
            }
        }
        let n = self.design.colors.len();
        if ui.add_enabled(n < Design::MAX_COLORS, egui::Button::new("Ajouter une couleur")).clicked() {
            self.design.colors.push(SWATCHES[n % SWATCHES.len()]);
            self.clear.push(false);
            self.color = n as u8;
        }
    }

    fn layers_ui(&mut self, ui: &mut egui::Ui) {
        if self.is_exact() {
            ui.label("Contenu « au plus précis », calculé point par point : il ne peut pas être versé à la main.");
            ui.label(muted("Pour voir l'intérieur, rends une couleur transparente, ou ouvre Pinceau et déplace la coupe. Retire le contenu calculé pour retrouver tes couches.".into()));
            self.edits_ui(ui);
            return;
        }
        ui.label(muted("De la dernière versée, en haut, à la première, au fond.".into()));
        let scale = squeeze(&self.design.edits, self.total);
        let volumes = layer_volumes(&self.design.layers, self.total - scale * added(&self.design.edits));
        let mut layers = self.design.layers.clone();
        let mut action = None;
        let last = layers.len() - 1;
        egui::Grid::new("couches").num_columns(4).spacing([8.0, 6.0]).show(ui, |ui| {
            for i in (0..layers.len()).rev() {
                let swatch = egui::Button::new("").fill(self.rgb(layers[i].color)).min_size(egui::vec2(36.0, 18.0));
                egui::containers::menu::MenuButton::from_button(swatch).ui(ui, |ui| {
                    for c in 0..self.design.colors.len() as u8 {
                        let choice = egui::Button::new("").fill(self.rgb(c)).min_size(egui::vec2(60.0, 20.0));
                        if ui.add(choice).clicked() {
                            layers[i].color = c;
                            ui.close();
                        }
                    }
                });
                ui.add(egui::DragValue::new(&mut layers[i].parts).range(0.1..=100.0).speed(0.02).max_decimals(1).suffix(" part"));
                ui.label(muted(format!("{:.0} ml", volumes[i] / 1e3)));
                ui.horizontal(|ui| {
                    if ui.add_enabled(i < last, egui::Button::new("⬆").small()).on_hover_text("Monter").clicked() {
                        action = Some((i, 1));
                    }
                    if ui.add_enabled(i > 0, egui::Button::new("⬇").small()).on_hover_text("Descendre").clicked() {
                        action = Some((i, -1));
                    }
                    if ui.add_enabled(last > 0, egui::Button::new("×").small()).on_hover_text("Retirer").clicked() {
                        action = Some((i, 0));
                    }
                });
                ui.end_row();
            }
        });
        if ui.button("Ajouter une couche").on_hover_text("De la couleur sélectionnée").clicked() {
            layers.push(Layer { color: self.color, parts: 1.0 });
        }
        match action {
            Some((i, 0)) => drop(layers.remove(i)),
            Some((i, d)) => layers.swap(i, i.wrapping_add_signed(d)),
            None => {}
        }
        self.design.layers = layers;
        self.edits_ui(ui);
    }

    /// Retouches dans l'ordre où les faire, pour pouvoir les reproduire au gobelet.
    fn edits_ui(&mut self, ui: &mut egui::Ui) {
        if self.design.edits.is_empty() {
            return;
        }
        let exact = self.is_exact();
        section(ui, if exact { "Dans l'ordre" } else { "Puis, dans l'ordre" });
        let scale = squeeze(&self.design.edits, self.total);
        let poured = scale * added(&self.design.edits);
        if poured > 0.0 {
            let base = if exact { "calculés" } else { "de couches" };
            ui.label(muted(format!("{:.0} ml {base}, puis {:.0} ml versés dessus.", (self.total - poured) / 1e3, poured / 1e3)));
        }
        if scale < 1.0 {
            ui.label(RichText::new("Trop de versements pour ce volume : ils sont réduits d'autant.").color(WARN));
        }
        let mut remove = None;
        egui::Grid::new("retouches").num_columns(4).spacing([8.0, 6.0]).show(ui, |ui| {
            for (i, edit) in self.design.edits.iter().enumerate() {
                let fill = edit.color().map_or(Color32::TRANSPARENT, |c| self.rgb(c));
                let (rect, _) = ui.allocate_exact_size(egui::vec2(36.0, 18.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 4.0, fill);
                match edit {
                    Edit::Add { at, volume, shape, .. } | Edit::Pour { at, volume, shape, .. } => {
                        let name = if *shape == PourShape::Column { "Colonne" } else { "Tache" };
                        if let Edit::Add { .. } = edit {
                            ui.label(format!("{name} {:.1} ml", scale * volume / 1e3));
                        } else {
                            ui.label(format!("{name} {:.1} ml *", volume / 1e3))
                                .on_hover_text("Versement d'un ancien projet : il remplace la couleur en place au lieu de s'ajouter. Retire-le et verse de nouveau pour un geste réaliste.");
                        }
                        ui.label(muted(format!("x {:.0}, y {:.0} mm", at[0], at[1])))
                            .on_hover_text("Depuis le centre, vu de dessus : x vers la droite, côté bord verseur ; y vers le haut. L'onglet Verser montre cette vue.");
                    }
                    Edit::Brush { radius, .. } => {
                        ui.label("Pinceau");
                        ui.label(muted(format!("{:.0} mm", radius * 2.0)));
                    }
                    Edit::Stir { radius, .. } => {
                        ui.label("Bâtonnet");
                        ui.label(muted(format!("{:.0} mm", radius * 2.0)));
                    }
                    Edit::Exact(_) => {
                        ui.label("Contenu calculé");
                        ui.label("");
                    }
                }
                if ui.add(egui::Button::new("×").small()).on_hover_text("Retirer").clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            self.design.edits.remove(i);
        }
    }

    fn pour_ui(&mut self, ui: &mut egui::Ui) -> bool {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.shape, PourShape::Column, "Colonne").on_hover_text("De la surface jusqu'au fond, en écartant le silicone en place");
            ui.selectable_value(&mut self.shape, PourShape::Puddle, "Tache").on_hover_text("Étalée sous la surface, elle fait monter le niveau autour d'elle");
        });
        // Les couches gardent au moins 5 % du volume.
        let free = (0.95 * self.total - added(&self.design.edits)) / 1e3;
        if free < 0.5 {
            ui.label(RichText::new("Plus de place : retire un versement avant d'en ajouter.").color(WARN));
        } else {
            self.pour_ml = self.pour_ml.min(free);
            slider(ui, "Volume", &mut self.pour_ml, 0.5..=free, " ml");
            ui.label(muted("Clique dans le contenant, vu de dessus. Les couches sont réduites d'autant.".into()));
        }
        let volume = self.pour_ml * 1e3;
        // Contour à la surface une fois versé : près de la paroi, il s'étend vers le centre.
        let wall = self.container.radius_at(self.contents.level());
        let deposit = Deposit::new(&self.container, [0.0; 2], volume / self.total, self.total, self.shape);
        let mark = move |p: [f64; 2]| {
            let (center, r) = deposit.moved(p.map(|v| v / wall)).outline();
            (center.map(|v| v * wall), r * wall)
        };
        let (response, at) = self.canvas(ui, Plane::Top(self.contents.level()), mark, self.rgb(self.color));
        if let Some(p) = at.filter(|p| free >= 0.5 && response.clicked() && self.contents.is_inside(*p)) {
            self.design.edits.push(Edit::Add { color: self.color, at: [p[0], p[1]], volume, shape: self.shape });
        }
        false
    }

    fn brush_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let level = self.contents.level();
        slider(ui, "Diamètre", &mut self.brush_diameter, 2.0..=40.0, " mm");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.side_view, true, "Coupe de côté");
            ui.selectable_value(&mut self.side_view, false, "Coupe à plat");
        });
        let plane = if self.side_view {
            slider(ui, "Angle", &mut self.angle, 0.0..=180.0, "°");
            let r = self.container.radius_at(level) * 0.95;
            self.offset = self.offset.clamp(-r, r);
            slider(ui, "Décalage", &mut self.offset, -r..=r, " mm");
            Plane::Side(self.angle.to_radians(), self.offset)
        } else {
            let mut z = self.slice * level;
            slider(ui, "Hauteur", &mut z, 0.0..=level, " mm");
            self.slice = z / level.max(1e-9);
            Plane::Top(z)
        };
        let radius = self.brush_diameter * 0.5;
        let (response, at) = self.canvas(ui, plane, |p| (p, radius), self.rgb(self.color));
        self.stroke(ui, &response, at, |e, from, to| Edit::Brush {
            color: e.color,
            radius,
            points: from.into_iter().chain([to]).collect(),
        })
    }

    fn stir_ui(&mut self, ui: &mut egui::Ui) -> bool {
        slider(ui, "Diamètre", &mut self.stick_diameter, 2.0..=20.0, " mm");
        let mut percent = self.depth * 100.0;
        slider(ui, "Profondeur", &mut percent, 5.0..=100.0, " %");
        self.depth = percent / 100.0;
        ui.label(muted("Trace le trajet du bâtonnet, vu de dessus.".into()));
        let radius = self.stick_diameter * 0.5;
        let level = self.contents.level();
        let (response, at) = self.canvas(ui, Plane::Top(level), |p| (p, radius), Color32::from_rgb(214, 180, 130));
        // Le bâtonnet ne traverse pas la paroi.
        let max = self.container.radius_at(level) - radius;
        let at = at.map(|p| {
            let r = p[0].hypot(p[1]);
            let s = if r > max { max / r } else { 1.0 };
            [p[0] * s, p[1] * s, p[2]]
        });
        self.stroke(ui, &response, at, |e, from, to| Edit::Stir {
            radius,
            depth: e.depth,
            points: from.into_iter().chain([to]).map(|p| [p[0], p[1]]).collect(),
        })
    }

    /// Trace un geste continu. Chaque segment s'applique aussitôt ; au relâchement, la
    /// retouche entière est recalculée d'un bloc. Renvoie `true` si l'affichage change.
    fn stroke(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        at: Option<[f64; 3]>,
        make: impl Fn(&Self, Option<[f64; 3]>, [f64; 3]) -> Edit,
    ) -> bool {
        let down = response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
        if !down {
            if let Some(live) = self.live.take() {
                // Un bâtonnet qui n'a pas bougé n'a rien fait.
                if !matches!(&live.edit, Edit::Stir { points, .. } if points.len() < 2) {
                    self.design.edits.push(live.edit);
                }
                self.texture_plane = None;
            }
            return false;
        }
        let Some(p) = at else { return false };
        let Some(mut live) = self.live.take() else {
            let edit = make(self, None, p);
            let mut contents = self.contents.clone();
            contents.apply(&edit);
            self.live = Some(Live { edit, contents });
            self.texture_plane = None;
            return true;
        };
        let last = match &live.edit {
            Edit::Brush { points, .. } => points.last().copied(),
            Edit::Stir { points, .. } => points.last().map(|q| [q[0], q[1], p[2]]),
            Edit::Add { .. } | Edit::Pour { .. } | Edit::Exact(_) => None,
        };
        let moved = last.is_some_and(|q| (0..3).map(|a| (p[a] - q[a]).powi(2)).sum::<f64>() > 0.25);
        if moved {
            live.contents.apply(&make(self, last, p));
            match &mut live.edit {
                Edit::Brush { points, .. } => points.push(p),
                Edit::Stir { points, .. } => points.push([p[0], p[1]]),
                Edit::Add { .. } | Edit::Pour { .. } | Edit::Exact(_) => {}
            }
            self.texture_plane = None;
        }
        self.live = Some(live);
        moved
    }

    /// Affiche la coupe et renvoie le point du contenant sous la souris (mm). `mark` : centre et
    /// rayon du cercle à montrer pour un point du plan (mm).
    fn canvas(&mut self, ui: &mut egui::Ui, plane: Plane, mark: impl Fn([f64; 2]) -> ([f64; 2], f64), color: Color32) -> (egui::Response, Option<[f64; 3]>) {
        let side = ui.available_width().min(300.0);
        let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click_and_drag());
        let level = self.contents.level();
        let wide = 2.0 * Contents::radius(&self.container);
        // La même échelle sert dans les deux directions, avec une petite marge.
        let (extent, mid) = match plane {
            Plane::Top(_) => (wide * 1.12, 0.0),
            Plane::Side(..) => (wide.max(level) * 1.04, level * 0.5),
        };
        let scale = extent / side as f64;
        self.canvas = Some((rect, scale));

        if self.texture_plane != Some(plane) {
            let contents = self.contents();
            let step = extent / PIXELS as f64;
            let mut pixels = Vec::with_capacity(PIXELS * PIXELS);
            for j in 0..PIXELS {
                for i in 0..PIXELS {
                    let u = (i as f64 + 0.5) * step - extent * 0.5;
                    let v = extent * 0.5 - (j as f64 + 0.5) * step + mid;
                    let p = plane.point(u, v);
                    pixels.push(if contents.is_inside(p) { self.rgb(contents.id_at(p)) } else { Color32::from_rgb(38, 40, 45) });
                }
            }
            let image = egui::ColorImage::new([PIXELS; 2], pixels);
            match &mut self.texture {
                Some(t) => t.set(image, egui::TextureOptions::LINEAR),
                None => self.texture = Some(ui.ctx().load_texture("coupe", image, egui::TextureOptions::LINEAR)),
            }
            self.texture_plane = Some(plane);
        }
        let painter = ui.painter_at(rect);
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        painter.image(self.texture.as_ref().unwrap().id(), rect, uv, Color32::WHITE);
        // Repère : le bord par lequel on verse est en +x.
        if self.show_lip && matches!(plane, Plane::Top(_)) {
            let x = rect.center().x + (self.container.radius_at(level) / scale) as f32 + 5.0;
            painter.line_segment([Pos2::new(x, rect.center().y - 16.0), Pos2::new(x, rect.center().y + 16.0)], Stroke::new(3.0, WARN));
            painter.text(rect.right_bottom() - egui::vec2(6.0, 5.0), egui::Align2::RIGHT_BOTTOM, "bord verseur", egui::FontId::proportional(11.0), WARN);
        }

        let at = response.interact_pointer_pos().or(response.hover_pos()).map(|p| {
            let d = p - rect.center();
            let here = [d.x as f64 * scale, -d.y as f64 * scale];
            let (center, radius) = mark(here);
            let center = p + egui::vec2(((center[0] - here[0]) / scale) as f32, ((here[1] - center[1]) / scale) as f32);
            painter.circle_stroke(center, (radius / scale) as f32, Stroke::new(3.0, Color32::from_black_alpha(120)));
            painter.circle_stroke(center, (radius / scale) as f32, Stroke::new(1.5, color));
            plane.point(d.x as f64 * scale, mid - d.y as f64 * scale)
        });
        (response, at)
    }
}

fn slider(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, suffix: &str) {
    ui.horizontal(|ui| {
        let left = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(egui::vec2(78.0, 20.0), left, |ui| {
            ui.set_min_width(78.0);
            ui.label(label);
        });
        ui.spacing_mut().slider_width = 150.0;
        ui.add(egui::Slider::new(value, range).max_decimals(1).suffix(suffix));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, PointerButton, vec2};
    use simlicone_core::Wish;

    const SILICONE: Silicone = Silicone { viscosity_cps: 5000.0, density_g_cm3: 1.1 };

    /// Fenêtre simulée : rejoue de vrais événements de souris et de clavier.
    struct Bench {
        ctx: egui::Context,
        editor: Editor,
        time: f64,
    }

    impl Bench {
        fn new(tool: Tool) -> Self {
            let cup = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
            let mut editor = Editor::new(cup, 150_000.0);
            editor.tool = tool;
            let mut b = Self { ctx: Default::default(), editor, time: 0.0 };
            b.frame(vec![]);
            b.frame(vec![]);
            b
        }

        fn frame(&mut self, events: Vec<Event>) -> Change {
            self.time += 0.02;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 1000.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut change = Change::default();
            let mut out = self.ctx.run_ui(input, |ui| change = self.editor.ui(ui, &SILICONE));
            out.textures_delta.clear();
            change
        }

        /// Position à l'écran d'un point de la vue de dessus (mm).
        fn at(&self, x: f64, y: f64) -> Pos2 {
            let (rect, scale) = self.editor.canvas.unwrap();
            rect.center() + vec2((x / scale) as f32, (-y / scale) as f32)
        }

        fn drag(&mut self, points: &[[f64; 2]]) {
            let p: Vec<Pos2> = points.iter().map(|p| self.at(p[0], p[1])).collect();
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(p[0])]);
            self.frame(vec![button(p[0], true)]);
            for q in &p[1..] {
                self.frame(vec![Event::PointerMoved(*q)]);
            }
            self.frame(vec![button(*p.last().unwrap(), false)]);
            self.frame(vec![]);
        }

        fn key(&mut self, key: Key) {
            let modifiers = Modifiers { ctrl: true, command: true, ..Default::default() };
            self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
            self.frame(vec![]);
        }
    }

    #[test]
    fn click_pours_then_undo_and_redo() {
        let mut b = Bench::new(Tool::Pour);
        b.editor.color = 2;
        let before = b.editor.contents.clone();
        b.drag(&[[12.0, 5.0]]);
        let Some(Edit::Add { color: 2, at, volume, .. }) = b.editor.design.edits.first() else { panic!("rien de versé") };
        assert!((at[0] - 12.0).abs() < 0.3 && (at[1] - 5.0).abs() < 0.3 && *volume == 10_000.0, "{at:?}");
        assert_eq!(b.editor.contents.id_at([12.0, 5.0, 5.0]), 2);
        let after = b.editor.contents.clone();
        // 10 ml de plus dans le même total, pris sur les couches. Tolérance : une tranche de voxels
        // (1,5 ml), car les bords des couches y sont arrondis.
        assert!((after.level() - before.level()).abs() < 1e-6);
        for (i, v) in b.editor.volumes.iter().enumerate() {
            let expected = 35_000.0 + if i == 2 { 10_000.0 } else { 0.0 };
            assert!((v - expected).abs() < 1500.0, "{:?}", b.editor.volumes);
        }

        b.key(Key::Z);
        assert!(b.editor.design.edits.is_empty() && b.editor.contents == before);
        assert!(b.editor.can_redo() && !b.editor.can_undo());
        b.key(Key::Y);
        assert!(b.editor.contents == after);
        // Un clic hors du contenant ne verse rien.
        b.drag(&[[39.0, 39.0]]);
        assert_eq!(b.editor.design.edits.len(), 1);
    }

    #[test]
    fn brush_stroke_is_one_history_step() {
        let mut b = Bench::new(Tool::Brush);
        b.editor.side_view = false;
        b.editor.slice = 0.5;
        b.editor.color = 3;
        b.frame(vec![]);
        b.drag(&[[-10.0, 0.0], [-5.0, 0.0], [0.0, 0.0], [10.0, 0.0]]);
        assert_eq!((b.editor.design.edits.len(), b.editor.history.len()), (1, 2));
        let z = b.editor.contents.level() * 0.5;
        assert_eq!([-10.0, 5.0, 10.0].map(|x| b.editor.contents.id_at([x, 0.0, z])), [3; 3]);
        // Un simple clic pose une bille.
        b.drag(&[[0.0, 15.0]]);
        assert_eq!(b.editor.contents.id_at([0.0, 15.0, z]), 3);
        b.key(Key::Z);
        b.key(Key::Z);
        assert!(b.editor.design.edits.is_empty());
    }

    #[test]
    fn side_view_paints_where_shown() {
        let mut b = Bench::new(Tool::Brush);
        b.editor.color = 3;
        b.editor.angle = 90.0;
        b.editor.offset = 6.0;
        b.frame(vec![]);
        // En coupe, l'ordonnée se compte depuis la mi-hauteur du silicone.
        b.drag(&[[10.0, -5.0]]);
        let z = b.editor.contents.level() * 0.5 - 5.0;
        assert_eq!(b.editor.contents.id_at([-6.0, 10.0, z]), 3);
        assert_ne!(b.editor.contents.id_at([6.0, 10.0, z]), 3);
    }

    #[test]
    fn stick_shows_live_and_stays_inside() {
        let mut b = Bench::new(Tool::Pour);
        b.drag(&[[-15.0, 0.0]]);
        b.editor.tool = Tool::Stir;
        b.frame(vec![]);
        let before = b.editor.contents.clone();
        let (p, q) = (b.at(-15.0, 0.0), b.at(5.0, 0.0));
        let press = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        b.frame(vec![Event::PointerMoved(p)]);
        b.frame(vec![press(p, true)]);
        let change = b.frame(vec![Event::PointerMoved(q)]);
        assert!(change.contents && *b.editor.contents() != before, "aperçu pendant le geste");
        assert!(b.editor.design.edits.len() == 1, "pas encore enregistré");
        let out = b.at(39.5, 0.0);
        b.frame(vec![Event::PointerMoved(out)]);
        b.frame(vec![press(out, false)]);
        b.frame(vec![]);
        let Some(Edit::Stir { points, radius, .. }) = b.editor.design.edits.last() else { panic!("geste perdu") };
        let limit = b.editor.container.radius_at(b.editor.contents.level()) - radius;
        assert!(points.last().unwrap()[0] <= limit + 1e-9);
        // Un clic sans mouvement ne compte pas.
        b.drag(&[[0.0, 0.0]]);
        assert_eq!((b.editor.design.edits.len(), b.editor.history.len()), (2, 3));
    }

    #[test]
    fn a_recipe_is_one_step_and_a_new_part_forgets_the_wish() {
        let mut b = Bench::new(Tool::Layers);
        b.editor.design.wish.push(Wish::Fill { color: 1 });
        assert_eq!(b.frame(vec![]), Change::default(), "le souhait ne change pas le contenu");
        let before = b.editor.design.clone();
        let edits = vec![Edit::Add { color: 2, at: [0.0; 2], volume: 9000.0, shape: PourShape::Column }];
        b.editor.adopt(Recipe { layers: vec![Layer { color: 1, parts: 10.0 }], edits });
        assert_eq!(b.editor.contents().id_at([0.0, 0.0, 5.0]), 2);
        b.frame(vec![]);
        b.key(Key::Z);
        assert!(b.editor.design == before && b.editor.contents().id_at([0.0, 0.0, 5.0]) == 0);
        b.key(Key::Y);
        b.editor.forget_wish();
        b.key(Key::Z);
        assert!(b.editor.design.wish.is_empty() && b.editor.design.layers == before.layers);
        b.key(Key::Z);
        assert!(b.editor.design.wish.is_empty());
    }

    #[test]
    fn exact_contents_can_be_painted_undone_and_removed() {
        let mut b = Bench::new(Tool::Brush);
        let before = b.editor.design.clone();
        b.editor.adopt_exact(Volume::new([1, 1, 2], &[3, 1]));
        b.frame(vec![]);
        let ids = |b: &Bench| [1.0, b.editor.contents.level() - 1.0].map(|z| b.editor.contents.id_at([0.0, 0.0, z]));
        assert_eq!(ids(&b), [3, 1]);
        b.editor.side_view = false;
        b.editor.slice = 0.0;
        b.editor.color = 2;
        b.frame(vec![]);
        b.drag(&[[0.0, 0.0]]);
        assert_eq!((b.editor.design.edits.len(), ids(&b)), (2, [2, 1]));
        b.key(Key::Z);
        assert_eq!(ids(&b), [3, 1]);
        b.key(Key::Z);
        assert!(b.editor.design == before && ids(&b) == [0, 3]);
    }

    #[test]
    fn transparency_is_display_only_and_follows_its_color() {
        let mut b = Bench::new(Tool::Layers);
        b.editor.design.colors.insert(0, [9; 3]);
        b.editor.design.layers.iter_mut().for_each(|l| l.color += 1);
        b.frame(vec![]);
        let (design, steps) = (b.editor.design.clone(), b.editor.history.len());
        b.editor.set_clear(&[2]);
        b.frame(vec![]);
        assert!(b.editor.is_clear(2) && !b.editor.is_clear(1) && !b.editor.is_clear(99));
        assert!(b.editor.design == design && b.editor.history.len() == steps);
        // Annuler l'ajout décale les rangs : tout redevient opaque plutôt que de se tromper.
        b.key(Key::Z);
        assert!((0..5).all(|i| !b.editor.is_clear(i)));
    }

    #[test]
    fn editing_a_color_does_not_rebuild() {
        let mut b = Bench::new(Tool::Layers);
        b.editor.design.colors[1] = [1, 2, 3];
        assert_eq!(b.frame(vec![]), Change { palette: true, contents: false });
        assert_eq!(b.frame(vec![]), Change::default());
        assert!(b.editor.can_undo());
    }
}
