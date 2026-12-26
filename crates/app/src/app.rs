//! État et interface.

use crate::export;
use crate::job::{Found, Goal, Job, Search};
use crate::presets::{self, Presets};
use crate::project::{self, HOLE, pour_times, Outcome, Project, Quality, Settings};
use crate::editor::{Change, Editor, Tool};
use crate::scene::{Orbit, Scene, Subject};
use crate::wish::Painter;
use eframe::egui::{self, Color32, RichText};
use simlicone_core::{Builder, Container, Design, Edit, Method, PourShape, Silicone, Wish};
use simlicone_geometry::{Mesh, Mold, Up};
use simlicone_sim::{film::Film, pour::PourConfig, recipe::{Links, Score}, surface::SMOOTHING};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const ACCENT: Color32 = Color32::from_rgb(232, 110, 78);
pub const WARN: Color32 = Color32::from_rgb(240, 186, 84);
const MUTED: Color32 = Color32::from_rgb(150, 154, 162);

impl Quality {
    const ALL: [Quality; 3] = [Quality::Draft, Quality::Normal, Quality::Fine];

    fn label(self) -> &'static str {
        match self {
            Quality::Draft => "Brouillon",
            Quality::Normal => "Normale",
            Quality::Fine => "Fine",
        }
    }

    /// Maille (mm) donnant à peu près le même nombre de voxels quelle que soit la pièce.
    fn dx(self, volume: f64) -> f64 {
        let cells = match self {
            Quality::Draft => 8_000.0,
            Quality::Normal => 25_000.0,
            Quality::Fine => 60_000.0,
        };
        (volume / cells).cbrt().clamp(0.2, 6.0)
    }
}

struct Part {
    name: String,
    mesh: Mesh,
    volume: f64,
    open_edges: usize,
    size: [f64; 3],
}

/// Ce que montre le panneau central.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Part,
    Film,
    Wish,
}

pub struct App {
    scene: Scene,
    view: View,
    painter: Painter,
    /// Liens entre la surface et les particules du résultat, pour ce lissage.
    links: Option<(f64, Arc<Links>)>,
    /// Couleur de chaque particule du résultat.
    ids: Vec<u32>,
    /// Ressemblance du résultat au souhait.
    score: Option<Score>,
    search: Option<Search>,
    max_pours: usize,
    /// Chercher le contenu le plus fidèle au lieu d'une recette réalisable.
    exact: bool,
    settings: Settings,
    presets: Presets,
    editor: Editor,
    /// Contenu vu avec le contenant du dernier calcul, quand il a changé depuis.
    result_builder: Builder,
    part: Option<Part>,
    mold: Option<Result<Arc<Mold>, String>>,
    job: Option<(Job, Settings, f64)>,
    /// Coulée enregistrée par le dernier calcul ; absente d'un projet rouvert.
    film: Option<Film>,
    player: Player,
    outcome: Option<Outcome>,
    error: Option<String>,
    cameras: [Orbit; 2],
    /// Portée du lissage du motif (voxels).
    smoothing: f64,
    capture: Option<Capture>,
    /// Fichier du projet ouvert, et son état au dernier enregistrement.
    path: Option<PathBuf>,
    saved: Option<Saved>,
    /// Change à chaque nouvelle pièce ou nouveau résultat.
    piece: u32,
    /// Action suspendue tant que l'utilisateur n'a pas décidé du sort de ses modifications.
    pending: Option<Pending>,
    /// Proportions de la vue de la pièce, reprises pour l'image exportée.
    aspect: f32,
    notice: Option<(String, Instant)>,
    title: String,
}

/// Lecture du film de la coulée.
struct Player {
    playing: bool,
    /// Montre aussi le gobelet.
    cup: bool,
    time: f32,
}

#[derive(Clone, PartialEq)]
struct Saved {
    settings: Settings,
    design: Design,
    smoothing: f64,
    piece: u32,
}

#[derive(Clone)]
enum Pending {
    Close,
    Open(PathBuf),
}

/// Options de la ligne de commande.
pub struct Start {
    pub model: Option<PathBuf>,
    pub capture: Option<PathBuf>,
    pub export: Option<PathBuf>,
    pub pitch: Option<f32>,
    pub normal: bool,
    pub demo: Option<Tool>,
    /// Couleurs transparentes dans l'aperçu du contenant.
    pub clear: Vec<usize>,
    /// Montre la coulée à cet instant (s) plutôt que la pièce.
    pub film_at: Option<f32>,
    pub film_cup: bool,
    pub method: Option<Method>,
    /// Peint un résultat souhaité d'exemple, cherche sa recette, puis montre cette vue.
    pub wish: Option<View>,
    /// Cherche le contenu le plus fidèle plutôt qu'une recette.
    pub exact: bool,
}

/// Essai automatique : calcule en brouillon, enregistre une image de la fenêtre et quitte.
struct Capture {
    path: PathBuf,
    export: Option<PathBuf>,
    /// Vue à montrer une fois la recette trouvée.
    wish: Option<View>,
    searched: bool,
    frames: u32,
    shot: Arc<Mutex<Option<Arc<egui::ColorImage>>>>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, start: Start) -> Result<Self, String> {
        let Start { model, capture, export, pitch, normal, demo, clear, film_at, film_cup, method, wish, exact } = start;
        let rs = cc.wgpu_render_state.as_ref().ok_or("l'affichage 3D nécessite wgpu")?;
        style(&cc.egui_ctx);
        let mut app = Self {
            scene: Scene::new(rs),
            view: if film_at.is_some() { View::Film } else { View::Part },
            painter: Painter::default(),
            links: None,
            ids: vec![],
            score: None,
            search: None,
            max_pours: 4,
            exact,
            settings: Settings {
                up: Up::ZPlus,
                container: Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 },
                silicone: Silicone { viscosity_cps: 5000.0, density_g_cm3: 1.1 },
                method: Method::Tilt,
                hole: 15.0,
                margin: 15.0,
                pour_time: 20.0,
                fall_height: 100.0,
                target: None,
                quality: if capture.is_some() && !normal { Quality::Draft } else { Quality::Normal },
            },
            presets: Presets::new(presets::default_path()),
            editor: Editor::new(Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 }, 1000.0),
            result_builder: Builder::default(),
            part: None,
            mold: None,
            job: None,
            film: None,
            player: Player { playing: false, cup: film_cup, time: film_at.unwrap_or(0.0) },
            outcome: None,
            error: None,
            cameras: [Orbit::new(pitch.unwrap_or(0.55)), Orbit::new(0.35)],
            smoothing: SMOOTHING,
            capture: capture.map(|path| Capture { path, export, wish, searched: false, frames: 0, shot: Default::default() }),
            path: None,
            saved: None,
            piece: 0,
            pending: None,
            aspect: 1.0,
            notice: None,
            title: String::new(),
        };
        app.set_part("Pièce d'exemple".into(), Mesh::example());
        app.saved = Some(app.state());
        if let Some(path) = model {
            app.open(&path);
        }
        if let Some(method) = method {
            app.settings.set_method(method);
            app.refresh_cup();
        }
        app.editor.set_clear(&clear);
        if let Some(tool) = demo {
            app.editor.tool = tool;
            app.editor.design.edits = demo_edits();
        }
        if wish.is_some()
            && let Some(part) = &app.part
        {
            app.editor.design.wish = demo_wish(&part.mesh, app.settings.up);
        }
        // Un projet déjà calculé s'affiche tel quel.
        if app.capture.is_some() && app.outcome.is_none() {
            app.start(&cc.egui_ctx);
        }
        Ok(app)
    }

    fn state(&self) -> Saved {
        Saved { settings: self.settings.clone(), design: self.editor.design.clone(), smoothing: self.smoothing, piece: self.piece }
    }

    fn is_dirty(&self) -> bool {
        self.saved.as_ref() != Some(&self.state())
    }

    fn open(&mut self, path: &Path) {
        if is_project(path) {
            match project::load(path) {
                Ok(p) => self.restore(path, p),
                Err(e) => self.error = Some(format!("{} : {e}", path.display())),
            }
            return;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match Mesh::load(path) {
            Ok(mesh) => self.set_part(name, mesh),
            Err(e) => self.error = Some(format!("{name} : {e}")),
        }
    }

    fn restore(&mut self, path: &Path, p: project::Loaded) {
        self.settings = p.settings;
        self.smoothing = p.smoothing;
        self.editor.load(p.design);
        self.place(p.name, p.mesh);
        self.outcome = p.outcome;
        self.set_film(None);
        if let Some(o) = &self.outcome {
            self.scene.set_result(&o.map, &vec![0; o.map.origins.len()]);
        }
        self.show_design(Change { palette: true, contents: true });
        self.path = Some(path.to_path_buf());
        self.saved = Some(self.state());
    }

    /// Nouvelle pièce importée : le sens de coulée est choisi pour elle.
    fn set_part(&mut self, name: String, mesh: Mesh) {
        // Une autre pièce, un autre projet : Ctrl+S ne doit pas écraser le précédent.
        self.path = None;
        self.settings.up = best_up(&mesh);
        self.settings.target = None;
        self.editor.forget_wish();
        self.place(name, mesh);
    }

    fn place(&mut self, name: String, mesh: Mesh) {
        self.part = Some(Part { name, volume: mesh.volume(), open_edges: mesh.open_edges(), size: [0.0; 3], mesh });
        self.piece += 1;
        self.error = None;
        self.rebuild_mold();
    }

    /// À appeler quand la pièce, son orientation ou la finesse change.
    fn rebuild_mold(&mut self) {
        self.stop();
        self.outcome = None;
        (self.links, self.score, self.search) = (None, None, None);
        self.set_film(None);
        let Some(part) = &mut self.part else { return };
        let mesh = part.mesh.oriented(self.settings.up);
        let (lo, hi) = mesh.bounds();
        part.size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
        self.mold = Some(Mold::from_mesh(&mesh, self.settings.quality.dx(part.volume.max(1.0))).map(Arc::new));
        self.scene.set_part(Some(&mesh));
        self.painter.set_piece(&part.mesh, self.settings.up);
        if let Some(samples) = self.painter.samples() {
            self.scene.set_wish(&samples.map);
        }
        self.refresh_cup();
    }

    fn mold(&self) -> Option<&Arc<Mold>> {
        self.mold.as_ref()?.as_ref().ok()
    }

    /// Volume à préparer (mm³).
    fn needed(&self) -> Option<f64> {
        Some(self.mold()?.cavity * (1.0 + self.settings.margin / 100.0))
    }

    /// Volume affiché dans le contenant, limité à sa capacité.
    fn poured(&self) -> f64 {
        self.needed().unwrap_or(0.0).min(self.settings.container.volume())
    }

    fn refresh_cup(&mut self) {
        let c = self.settings.container;
        self.scene.set_cup(&c, c.fill_height(self.poured()).unwrap_or(c.height));
        self.editor.set_cup(c, self.poured());
        self.show_design(Change { palette: true, contents: true });
    }

    fn set_film(&mut self, film: Option<Film>) {
        let rim = self.mold().map_or(0.0, |m| m.height);
        self.scene.set_film(film.as_ref().map(|f| (f, rim)));
        self.film = film;
    }

    /// Répercute les couleurs sur le contenant et sur la pièce déjà coulée.
    fn show_design(&mut self, change: Change) {
        if change.palette || change.contents {
            self.scene.set_palette(self.editor.design.colors.iter().enumerate().map(|(i, c)| (*c, self.editor.is_clear(i))));
        }
        if !change.contents {
            return;
        }
        self.scene.set_contents(self.editor.contents());
        let Some(o) = &self.outcome else { return };
        // Le résultat garde le contenant avec lequel il a été calculé.
        let same = o.settings.container == self.settings.container && o.contents_total == self.editor.total();
        let contents = if same { self.editor.contents() } else { self.result_builder.build(&o.settings.container, o.contents_total, &self.editor.design) };
        self.ids = o.map.ids(contents);
        self.scene.set_ids(&self.ids);
        if let Some(film) = &self.film {
            let ids: Vec<u32> = film.origins.iter().map(|o| contents.id_at(o.map(|v| v as f64)) as u32).collect();
            let landed: Vec<u32> = film.from.iter().map(|&i| ids[i as usize]).collect();
            self.scene.set_film_ids([&ids, &landed]);
        }
        self.refresh_score();
    }

    fn links(&mut self) -> Option<Arc<Links>> {
        let (o, samples) = (self.outcome.as_ref()?, self.painter.samples()?);
        if self.links.as_ref().is_none_or(|l| l.0 != self.smoothing) {
            self.links = Some((self.smoothing, Arc::new(Links::new(&o.map, samples, self.smoothing))));
        }
        self.links.as_ref().map(|l| l.1.clone())
    }

    fn refresh_score(&mut self) {
        self.score = None;
        if self.painter.wished().iter().any(|w| w.is_some())
            && let Some(links) = self.links()
        {
            self.score = Some(links.score(self.painter.wished(), &self.ids));
        }
    }

    /// Répercute le résultat souhaité, y compris après une annulation.
    fn sync_wish(&mut self) {
        if self.painter.sync(&self.editor.design.wish) {
            self.scene.set_wished(self.painter.wished());
            self.refresh_score();
        }
    }

    /// Ce qui empêche de chercher une recette.
    fn search_blocker(&self) -> Option<&'static str> {
        match &self.outcome {
            _ if self.editor.design.wish.is_empty() => Some("Peins d'abord le résultat souhaité sur la pièce."),
            _ if self.job.is_some() => Some("Attends la fin du calcul de la coulée."),
            None => Some("Calcule d'abord la coulée : la recette dépend du trajet du silicone."),
            Some(o) if o.settings != self.settings => Some("Les réglages ont changé : recalcule d'abord la coulée."),
            _ => None,
        }
    }

    fn start_search(&mut self, ctx: &egui::Context) {
        self.sync_wish();
        let (Some(links), Some(o)) = (self.links(), &self.outcome) else { return };
        let ctx = ctx.clone();
        let goal = if self.exact { Goal::Exact } else { Goal::Recipe(self.max_pours) };
        self.error = None;
        self.search = Some(Search::start(o, links, self.painter.wished().to_vec(), &self.editor.design, goal, move || ctx.request_repaint()));
    }

    fn poll_search(&mut self) {
        let Some(result) = self.search.as_ref().and_then(|s| s.poll()) else { return };
        let search = self.search.take().unwrap();
        if search.wish != self.editor.design.wish || search.colors != self.editor.design.colors.len() {
            self.error = Some("Le résultat souhaité a changé pendant la recherche : relance-la.".into());
            return;
        }
        match result {
            Ok(found) => {
                let text = match found {
                    Found::Recipe(recipe) => {
                        self.editor.adopt(recipe);
                        "Recette placée dans le contenant (Ctrl+Z pour revenir)"
                    }
                    Found::Exact(volume) => {
                        self.editor.adopt_exact(volume);
                        "Contenu calculé placé dans le contenant (Ctrl+Z pour revenir)"
                    }
                };
                self.show_design(Change { palette: true, contents: true });
                self.view = View::Part;
                self.notice = Some((text.into(), Instant::now()));
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (Some(mold), Some(volume)) = (self.mold().cloned(), self.needed()) else { return };
        let s = &self.settings;
        let cfg = PourConfig {
            method: s.method,
            hole: s.hole,
            container: s.container,
            silicone: s.silicone,
            volume,
            pour_time: s.pour_time,
            drain_time: 8.0,
            final_tilt: 135.0,
            fall_height: s.fall_height,
            target: s.target.unwrap_or(mold.target),
            settle_time: 10.0,
            dx: mold.grid.dx,
            dt: [0.005, 0.0025, 0.005],
            pressure_iters: 20,
            density_rate: 20.0,
            min_stream_radius: 2.0,
            film_rate: 5.0,
        };
        let ctx = ctx.clone();
        self.error = None;
        self.job = Some((Job::start(cfg, mold, move || ctx.request_repaint()), self.settings.clone(), volume));
    }

    fn stop(&mut self) {
        if let Some((job, ..)) = self.job.take() {
            job.cancel();
        }
    }

    fn poll(&mut self) {
        let Some(result) = self.job.as_ref().and_then(|(job, ..)| job.poll()) else { return };
        let (_, settings, contents_total) = self.job.take().unwrap();
        match result {
            Ok(done) => {
                self.scene.set_result(&done.map, &vec![0; done.map.origins.len()]);
                self.set_film(done.film);
                self.piece += 1;
                self.links = None;
                self.outcome = Some(Outcome { map: done.map, balance: done.balance, settings, contents_total });
                self.show_design(Change { palette: true, contents: true });
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Problèmes prévisibles ; `true` si la coulée est impossible.
    fn issues(&self) -> Vec<(bool, String)> {
        let mut out = Vec::new();
        let Some(part) = &self.part else { return out };
        let mold = match &self.mold {
            Some(Ok(m)) => m,
            Some(Err(e)) => return vec![(true, e.clone())],
            None => return out,
        };
        let needed = self.needed().unwrap_or(0.0);
        let capacity = self.settings.container.volume();
        if needed > capacity {
            out.push((true, format!("Contenant trop petit : {:.0} ml pour {:.0} ml à verser.", capacity / 1e3, needed / 1e3)));
        }
        if part.open_edges > 0 || mold.broken_columns > 0 {
            out.push((false, "Le modèle n'est pas fermé : volume et moule peuvent être faux.".into()));
        }
        if mold.unreachable > 0.001 {
            out.push((false, format!("{:.0} % de la pièce n'est pas relié à l'ouverture et restera vide.", (mold.unreachable * 100.0).max(1.0))));
        }
        if mold.trapped > 0.002 {
            out.push((false, format!("Air piégé probable sur {:.0} % de la pièce : essaie un autre sens de coulée.", (mold.trapped * 100.0).max(1.0))));
        }
        let s = &self.settings;
        if s.method == Method::Hole {
            if s.hole > 0.9 * s.container.bottom_diameter {
                out.push((true, "Le trou est trop large pour le fond du contenant.".into()));
            } else if s.hole < 4.0 * mold.grid.dx {
                out.push((false, "Trou étroit pour cette finesse : débit approximatif.".into()));
            }
        }
        let clearance = self.settings.target.map_or(mold.opening_radius, |t| mold.clearance(t));
        if s.method == Method::Flip && clearance < 0.5 * s.container.top_diameter {
            out.push((false, "Contenant plus large que l'ouverture : du silicone tombera à côté.".into()));
        } else if clearance < 3.0 * mold.grid.dx {
            let text = if self.settings.target.is_some() && mold.opening_radius >= 3.0 * mold.grid.dx {
                "Le point de versement est trop près du bord : du silicone tombera à côté."
            } else {
                "Ouverture étroite : du silicone débordera. Essaie une autre face en haut."
            };
            out.push((false, text.into()));
        }
        let gap = mold.cavity / part.volume.max(1.0) - 1.0;
        if gap.abs() > 0.05 && part.open_edges == 0 {
            out.push((false, format!("Détails fins mal rendus à cette finesse (volume {:+.0} %).", gap * 100.0)));
        }
        out
    }

    fn settings_panel(&mut self, ui: &mut egui::Ui) {
        let before = self.settings.clone();
        section(ui, "Pièce");
        ui.horizontal(|ui| {
            if ui.button("Ouvrir un modèle…").clicked()
                && let Some(path) = rfd::FileDialog::new().add_filter("Modèle 3D", &["stl", "obj"]).pick_file()
            {
                self.open(&path);
            }
            if ui.button("Exemple").clicked() {
                self.set_part("Pièce d'exemple".into(), Mesh::example());
            }
        });
        if let Some(p) = &self.part {
            ui.label(RichText::new(&p.name).strong());
            let s = p.size;
            ui.label(muted(format!("{:.0} × {:.0} × {:.0} mm, {:.1} ml", s[0], s[1], s[2], p.volume / 1e3)));
        }
        let s = &mut self.settings;
        ui.horizontal(|ui| {
            ui.label("Face en haut");
            egui::ComboBox::from_id_salt("sens").selected_text(up_label(s.up)).show_ui(ui, |ui| {
                for up in Up::ALL {
                    ui.selectable_value(&mut s.up, up, up_label(up));
                }
            });
        })
        .response
        .on_hover_text("Sens de coulée : cette face devient l'ouverture du moule.");

        self.presets.container(ui, &mut s.container);
        grid(ui, "contenant", |ui| {
            field(ui, "Diamètre", &mut s.container.top_diameter, 10.0..=600.0, " mm");
            field(ui, "Diamètre du fond", &mut s.container.bottom_diameter, 10.0..=600.0, " mm");
            field(ui, "Hauteur", &mut s.container.height, 10.0..=600.0, " mm");
        });
        self.presets.silicone(ui, &mut s.silicone);
        grid(ui, "silicone", |ui| {
            field(ui, "Viscosité", &mut s.silicone.viscosity_cps, 500.0..=200_000.0, " cps");
            field(ui, "Densité", &mut s.silicone.density_g_cm3, 0.8..=2.0, " g/cm³");
            field(ui, "Marge de perte", &mut s.margin, 0.0..=100.0, " %");
        });
        self.presets.error_ui(ui);
        section(ui, "Versement");
        let mut method = s.method;
        ui.horizontal(|ui| {
            for m in [Method::Tilt, Method::Flip, Method::Hole] {
                let (label, hint) = method_label(m);
                ui.selectable_value(&mut method, m, label).on_hover_text(hint);
            }
        });
        if method != s.method {
            s.set_method(method);
        }
        grid(ui, "versement", |ui| {
            let (time, height) = match method {
                Method::Tilt => ("Durée", "Hauteur de chute"),
                Method::Flip => ("Durée du geste", "Hauteur de chute"),
                Method::Hole => ("Écoulement", "Hauteur de chute"),
            };
            field(ui, time, &mut s.pour_time, pour_times(method), " s");
            if method == Method::Hole {
                field(ui, "Diamètre du trou", &mut s.hole, HOLE.0..=HOLE.1, " mm");
            }
            field(ui, height, &mut s.fall_height, 5.0..=600.0, " mm");
        });
        let auto = self.mold.as_ref().and_then(|m| m.as_ref().ok()).map_or([0.0; 2], |m| m.target);
        let mut custom = s.target.is_some();
        ui.checkbox(&mut custom, "Choisir le point de versement")
            .on_hover_text("Sinon, on verse au plus large de l'ouverture.");
        s.target = custom.then(|| s.target.unwrap_or(auto));
        if let Some(t) = &mut s.target {
            let half = self.part.as_ref().map_or([50.0; 2], |p| [p.size[0] * 0.5, p.size[1] * 0.5]);
            grid(ui, "cible", |ui| {
                field(ui, "Position X", &mut t[0], -half[0]..=half[0], " mm");
                field(ui, "Position Y", &mut t[1], -half[1]..=half[1], " mm");
            });
        }
        section(ui, "Finesse du calcul");
        ui.horizontal(|ui| {
            for q in Quality::ALL {
                ui.selectable_value(&mut s.quality, q, q.label());
            }
        });
        if let Some(m) = self.mold() {
            ui.label(muted(format!("Maille de {:.1} mm", m.grid.dx)));
        }

        let s = &self.settings;
        if s.up != before.up || s.quality != before.quality {
            if s.up != before.up {
                self.settings.target = None;
            }
            self.rebuild_mold();
        } else if s.container != before.container || s.margin != before.margin {
            self.refresh_cup();
        }
    }

    fn action_panel(&mut self, ui: &mut egui::Ui) {
        let issues = self.issues();
        for (blocking, text) in &issues {
            ui.label(RichText::new(text).color(if *blocking { ACCENT } else { WARN }));
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(ACCENT));
        }
        if let Some((job, ..)) = &self.job {
            let p = job.progress();
            let spent = job.started.elapsed().as_secs_f32();
            let step = if p < 0.5 { "Vidage du contenant" } else { "Remplissage du moule" };
            let text = if p > 0.05 { format!("{step}, encore {:.0} s", spent * (1.0 - p) / p) } else { step.into() };
            ui.add(egui::ProgressBar::new(p).text(text));
            if ui.button("Annuler").clicked() {
                self.stop();
            }
            return;
        }
        if let Some(o) = self.outcome.as_ref().filter(|o| o.balance.fill < 0.98) {
            let advice = if o.balance.spilled > 0.05 * o.contents_total {
                "trop de silicone tombe à côté"
            } else if o.settings.method == Method::Hole {
                "augmente le temps d'écoulement, le trou ou la marge"
            } else {
                "augmente la marge de perte"
            };
            ui.label(RichText::new(format!("Moule incomplet : {advice}.")).color(WARN));
        }
        let ready = self.needed().is_some() && !issues.iter().any(|i| i.0);
        let stale = self.outcome.as_ref().is_some_and(|o| o.settings != self.settings);
        if stale {
            ui.label(RichText::new("Les réglages ont changé depuis ce résultat.").color(WARN));
        }
        let label = if self.outcome.is_some() { "Recalculer la coulée" } else { "Calculer la coulée" };
        let button = egui::Button::new(RichText::new(label).strong().color(Color32::from_rgb(24, 20, 18)))
            .fill(ACCENT)
            .min_size(egui::vec2(ui.available_width(), 34.0));
        let centered = egui::Layout::centered_and_justified(egui::Direction::LeftToRight);
        let size = egui::vec2(ui.available_width(), 34.0);
        let clicked = ui.allocate_ui_with_layout(size, centered, |ui| ui.add_enabled(ready, button).clicked()).inner;
        if clicked {
            self.start(ui.ctx());
        }
    }

    fn cup_panel(&mut self, ui: &mut egui::Ui) {
        let total = self.poured();
        ui.heading(RichText::new("Contenant").strong());
        ui.label(muted(format!("{:.0} ml à préparer, soit {:.0} g", total / 1e3, self.settings.silicone.mass_g(total))));
        let height = if self.editor.tool == Tool::Layers { 300.0 } else { 180.0 };
        self.viewport(ui, egui::vec2(ui.available_width(), height), Subject::Cup);
        let silicone = self.settings.silicone;
        self.editor.show_lip = self.settings.method != Method::Hole;
        let change = egui::ScrollArea::vertical().show(ui, |ui| self.editor.ui(ui, &silicone)).inner;
        self.show_design(change);
    }

    fn viewport(&mut self, ui: &mut egui::Ui, size: egui::Vec2, subject: Subject) -> egui::Rect {
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::drag());
        let camera = &mut self.cameras[(subject == Subject::Cup) as usize];
        camera.interact(&response, ui, subject == Subject::Wish);
        ui.painter().rect_filled(rect, 6.0, Color32::from_rgb(38, 40, 45));
        self.scene.paint(ui, rect, subject, camera);
        if subject == Subject::Wish {
            let strokes = self.painter.paint(ui, rect, &response, camera, self.scene.part_frame(), self.editor.color());
            if !strokes.is_empty() {
                self.editor.design.wish.extend(strokes);
                // L'éditeur enregistre l'annulation à l'image suivante.
                ui.ctx().request_repaint();
            }
            self.sync_wish();
        }
        rect
    }

    fn angle_buttons(&mut self, ui: &mut egui::Ui, labels: [&str; 3]) {
        for label in labels {
            if ui.button(label).clicked() {
                self.cameras[0].pitch = match label {
                    "Dessus" => 1.35,
                    "Côté" => 0.05,
                    _ => -1.35,
                };
            }
        }
    }

    fn result_panel(&mut self, ui: &mut egui::Ui) {
        // Trois onglets et trois boutons ne tiennent pas sur une ligne dans une petite fenêtre.
        let narrow = ui.available_width() < 600.0;
        let heading = |text: &str| if narrow { RichText::new(text).size(13.5) } else { RichText::new(text).heading() };
        ui.horizontal(|ui| {
            if self.film.is_none() && self.view == View::Film && self.job.is_none() {
                self.view = View::Part;
            }
            ui.selectable_value(&mut self.view, View::Wish, heading("Résultat souhaité"))
                .on_hover_text("Peins la pièce que tu veux : le logiciel cherche quoi verser.");
            ui.selectable_value(&mut self.view, View::Part, heading("Pièce démoulée"));
            // Toujours visible : sans cela, on croirait l'animation supprimée.
            let film = egui::Button::selectable(self.view == View::Film, heading("Coulée"));
            let hint = if self.outcome.is_some() {
                "L'animation n'est pas enregistrée dans le projet : recalcule la coulée pour la revoir."
            } else {
                "Calcule d'abord la coulée pour voir son animation."
            };
            if ui.add_enabled(self.film.is_some(), film).on_disabled_hover_text(hint).clicked() {
                self.view = View::Film;
            }
            if !narrow {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.angle_buttons(ui, ["Dessous", "Côté", "Dessus"]));
            }
        });
        if narrow {
            ui.horizontal(|ui| self.angle_buttons(ui, ["Dessus", "Côté", "Dessous"]));
        }
        if self.view == View::Wish {
            self.wish_view(ui);
            return;
        }
        let text = match &self.outcome {
            Some(o) => {
                let d = &o.balance;
                format!(
                    "Calculé en {:.0} s. Moule rempli à {:.0} %. Restent {:.0} ml dans le contenant, {:.0} ml au-dessus du bord et {:.0} ml à côté.",
                    d.elapsed, (d.fill * 100.0).floor(), d.left / 1e3, d.excess / 1e3, d.spilled / 1e3
                )
            }
            None if self.job.is_some() => "Calcul en cours : tu peux déjà modifier les couches.".into(),
            None => "Lance le calcul pour voir le motif. Les couleurs se modifieront ensuite en direct.".into(),
        };
        ui.label(muted(text));
        self.score_ui(ui);
        let size = ui.available_size() - egui::vec2(0.0, 30.0);
        self.scene.set_smoothing(self.smoothing);
        self.aspect = (size.x / size.y.max(1.0)).clamp(0.3, 3.5);
        if self.view == View::Film && self.film.is_some() {
            self.film_view(ui, size);
            return;
        }
        self.viewport(ui, size, Subject::Part);
        ui.horizontal(|ui| {
            ui.label("Lissage des veines");
            ui.add(egui::Slider::new(&mut self.smoothing, 0.3..=1.5).show_value(false))
                .on_hover_text("Efface le grain plus fin que la maille du calcul. Sans effet sur la coulée.");
        });
    }

    fn score_ui(&self, ui: &mut egui::Ui) {
        let Some(score) = &self.score else { return };
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{:.0} % de la zone peinte a la bonne couleur.", score.total() * 100.0));
            if score.colors.len() > 1 {
                for &(c, right, all) in &score.colors {
                    let [r, g, b] = self.editor.design.colors.get(c as usize).copied().unwrap_or_default();
                    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(12.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 3.0, Color32::from_rgb(r, g, b));
                    ui.label(muted(format!("{:.0} %", right as f64 / all.max(1) as f64 * 100.0)));
                }
            }
        });
    }

    fn wish_view(&mut self, ui: &mut egui::Ui) {
        ui.label(muted("Clic gauche : peindre. Clic droit : tourner. Une zone grise est libre.".into()));
        ui.horizontal_wrapped(|ui| {
            if self.editor.swatches(ui, !self.painter.erase) {
                self.painter.erase = false;
            }
            ui.selectable_value(&mut self.painter.erase, true, "Gomme").on_hover_text("Rend la zone libre");
            ui.separator();
            ui.add(egui::Slider::new(&mut self.painter.diameter, 2.0..=60.0).max_decimals(0).suffix(" mm")).on_hover_text("Diamètre du pinceau");
            ui.separator();
            if ui.button("Tout remplir").on_hover_text("De la couleur choisie").clicked() {
                self.editor.design.wish = vec![Wish::Fill { color: self.editor.color().0 }];
                self.painter.erase = false;
            }
            if ui.add_enabled(!self.editor.design.wish.is_empty(), egui::Button::new("Tout effacer")).clicked() {
                self.editor.design.wish.clear();
            }
        });
        self.score_ui(ui);
        let top = self.painter.top_share() > 0.5;
        let rows = if ui.available_width() < 600.0 { 2.0 } else { 1.0 };
        let size = ui.available_size() - egui::vec2(0.0, 28.0 + 38.0 * rows + if top { 26.0 * rows } else { 0.0 });
        self.viewport(ui, size, Subject::Wish);
        if top {
            ui.label(RichText::new("Tu peins surtout le dessus : c'est la face la moins fiable du calcul, le contenu trouvé y est indicatif.").color(WARN));
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.exact, false, "Recette réalisable").on_hover_text("Des couches, puis des colonnes et des taches : tu peux la verser à la main.");
            ui.selectable_value(&mut self.exact, true, "Au plus précis")
                .on_hover_text("Le contenu le plus fidèle au résultat souhaité. Ses couleurs sont trop emmêlées pour être versées à la main.");
        });
        ui.horizontal_wrapped(|ui| {
            let blocker = self.search_blocker();
            let button = egui::Button::new(RichText::new(if self.exact { "Trouver le contenu" } else { "Trouver la recette" }).strong().color(Color32::from_rgb(24, 20, 18))).fill(ACCENT);
            let response = ui.add_enabled(blocker.is_none() && self.search.is_none(), button);
            if response.on_hover_text("Remplace les couches et les retouches du contenant. Ctrl+Z les rend.").clicked() {
                self.start_search(ui.ctx());
            }
            if self.search.is_some() {
                ui.spinner();
                ui.label(muted("Recherche…".into()));
                return;
            }
            if self.exact {
                ui.label(muted("Impossible à verser à la main.".into()));
            } else {
                ui.add(egui::DragValue::new(&mut self.max_pours).range(0..=8).speed(0.05));
                ui.label("versements au plus").on_hover_text("Colonnes et taches, en plus des couches. Moins il y en a, plus la recette est facile à réaliser.");
            }
            if let Some(text) = blocker {
                ui.label(RichText::new(text).color(WARN));
            }
        });
    }

    fn film_view(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        let Some(film) = &self.film else { return };
        let p = &mut self.player;
        let (begin, end) = (if p.cup { 0.0 } else { film.first_drop() }, film.duration());
        if p.playing {
            // Plafonné : une image en retard ne doit pas faire sauter la lecture.
            p.time += ui.input(|i| i.stable_dt).min(0.1);
            p.playing = p.time < end;
            ui.ctx().request_repaint();
        }
        p.time = p.time.clamp(begin, end);
        self.scene.show_film(film, p.time, p.cup);
        self.viewport(ui, size, Subject::Film);
        ui.horizontal(|ui| {
            let p = &mut self.player;
            if ui.add_sized([70.0, 20.0], egui::Button::new(if p.playing { "Pause" } else { "Lecture" })).clicked() {
                p.playing = !p.playing;
                if p.time >= end {
                    p.time = begin;
                }
            }
            ui.checkbox(&mut p.cup, "Gobelet");
            ui.spacing_mut().slider_width = (ui.available_width() - 80.0).max(60.0);
            // Pas de `fixed_decimals` : il arrondirait l'instant à chaque image et figerait la lecture.
            let slider = egui::Slider::new(&mut p.time, begin..=end).custom_formatter(|v, _| format!("{v:.1} s"));
            if ui.add(slider).changed() {
                p.playing = false;
            }
        });
    }

    fn save(&mut self, ask: bool) -> bool {
        let Some(part) = &self.part else { return false };
        let chosen = match &self.path {
            Some(p) if !ask => Some(p.clone()),
            _ => save_dialog("Projet Simlicone", &[project::EXTENSION], &format!("{}.{}", stem(&part.name), project::EXTENSION)),
        };
        let Some(path) = chosen else { return false };
        let result = self.save_to(&path);
        let ok = result.is_ok();
        if ok {
            self.path = Some(path.clone());
            self.saved = Some(self.state());
        }
        self.report(result, &path);
        ok
    }

    fn save_to(&self, path: &Path) -> Result<(), String> {
        let part = self.part.as_ref().ok_or("aucune pièce")?;
        Project {
            name: &part.name,
            mesh: &part.mesh,
            settings: &self.settings,
            design: &self.editor.design,
            smoothing: self.smoothing,
            outcome: self.outcome.as_ref(),
        }
        .save(path)
    }

    fn export_image(&mut self, path: &Path) -> Result<(), String> {
        const LONG_SIDE: f32 = 3000.0;
        let (w, h) = if self.aspect > 1.0 { (LONG_SIDE, LONG_SIDE / self.aspect) } else { (LONG_SIDE * self.aspect, LONG_SIDE) };
        let size = [w as u32, h as u32];
        self.scene.set_smoothing(self.smoothing);
        let pixels = self.scene.render_part(&self.cameras[0], size)?;
        let picture = image::RgbaImage::from_raw(size[0], size[1], pixels).ok_or("image incomplète")?;
        project::write_atomic(path, |out| picture.write_to(out, image::ImageFormat::Png).map_err(|e| e.to_string()))
    }

    fn export_model(&mut self, path: &Path) -> Result<(), String> {
        let (Some(part), Some(o)) = (&self.part, &self.outcome) else { return Err("calcule d'abord la coulée".into()) };
        let contents = self.result_builder.build(&o.settings.container, o.contents_total, &self.editor.design);
        export::paint(&part.mesh, o, contents, &self.editor.design, self.smoothing).save(path)
    }

    fn report(&mut self, result: Result<(), String>, path: &Path) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match result {
            Ok(()) => {
                self.error = None;
                self.notice = Some((format!("{name} enregistré"), Instant::now()));
            }
            Err(e) => self.error = Some(format!("{name} : {e}")),
        }
    }

    /// Exécute l'action, ou demande d'abord quoi faire des modifications non enregistrées.
    fn request(&mut self, ctx: &egui::Context, action: Pending) {
        let loses_work = match &action {
            Pending::Close => true,
            Pending::Open(path) => is_project(path),
        };
        if loses_work && self.is_dirty() { self.pending = Some(action) } else { self.perform(ctx, action) }
    }

    fn perform(&mut self, ctx: &egui::Context, action: Pending) {
        match action {
            Pending::Open(path) => self.open(&path),
            Pending::Close => {
                self.saved = Some(self.state());
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let shortcut = |modifiers, key| ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)));
        // Le raccourci le plus long d'abord, Ctrl+S accepterait aussi Ctrl+Maj+S.
        let mut save_as = shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
        let mut save = shortcut(Modifiers::COMMAND, Key::S);
        let mut open = shortcut(Modifiers::COMMAND, Key::O);
        let (mut picture, mut model) = (false, false);
        ui.horizontal(|ui| {
            open |= ui.button("Ouvrir…").on_hover_text("Projet ou modèle 3D (Ctrl+O)").clicked();
            save |= ui.button("Enregistrer").on_hover_text("Ctrl+S").clicked();
            save_as |= ui.button("Enregistrer sous…").on_hover_text("Ctrl+Maj+S").clicked();
            ui.separator();
            let ready = self.outcome.is_some();
            let hint = "Calcule d'abord la coulée";
            picture = ui.add_enabled(ready, egui::Button::new("Exporter l'image…")).on_hover_text("PNG à fond transparent, vue actuelle").on_disabled_hover_text(hint).clicked();
            model = ui.add_enabled(ready, egui::Button::new("Exporter le modèle…")).on_hover_text("Modèle 3D coloré, PLY ou OBJ").on_disabled_hover_text(hint).clicked();
            if let Some((text, since)) = &self.notice
                && since.elapsed().as_secs() < 6
            {
                ui.label(muted(text.clone()));
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
        });
        let base = self.path.as_deref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        let base = stem(&base.or(self.part.as_ref().map(|p| p.name.clone())).unwrap_or_default());
        if open {
            let picked = rfd::FileDialog::new().add_filter("Projet ou modèle 3D", &[project::EXTENSION, "stl", "obj"]).pick_file();
            if let Some(path) = picked {
                self.request(&ui.ctx().clone(), Pending::Open(path));
            }
        } else if save_as || save {
            self.save(save_as);
        } else if picture {
            if let Some(path) = save_dialog("Image PNG", &["png"], &format!("{base}.png")) {
                let result = self.export_image(&path);
                self.report(result, &path);
            }
        } else if model && let Some(path) = save_dialog("Modèle coloré", &["ply", "obj"], &format!("{base}-couleurs.ply")) {
            let result = self.export_model(&path);
            self.report(result, &path);
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending.clone() else { return };
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("non-enregistre")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(RichText::new("Enregistrer les modifications ?").strong());
            ui.label("Sinon, les réglages et les couleurs modifiés seront perdus.");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                for (label, value) in [("Enregistrer", 0), ("Ne pas enregistrer", 1), ("Annuler", 2)] {
                    if ui.button(label).clicked() {
                        choice = Some(value);
                    }
                }
            });
        });
        match choice {
            Some(0) => {
                self.pending = None;
                if self.save(false) {
                    self.perform(ctx, action);
                }
            }
            Some(1) => {
                self.pending = None;
                self.perform(ctx, action);
            }
            Some(_) => self.pending = None,
            None => {}
        }
    }

    /// Déroulé de `--capture`.
    fn run_capture(&mut self, ctx: &egui::Context) {
        let Some(c) = &mut self.capture else { return };
        let shot = c.shot.lock().unwrap().take();
        if let Some(img) = shot {
            let [w, h] = img.resolution().map(|n| n as u32);
            let bytes: Vec<u8> = img.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
            match image::save_buffer(&c.path, &bytes, w, h, image::ColorType::Rgb8) {
                Ok(()) => println!("image enregistrée : {}", c.path.display()),
                Err(e) => eprintln!("image non enregistrée : {e}"),
            }
            self.saved = Some(self.state());
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.job.is_some() || self.search.is_some() {
            return;
        }
        if let Some(view) = c.wish {
            if !std::mem::replace(&mut c.searched, true) {
                self.start_search(ctx);
                return;
            }
            c.wish = None;
            self.view = view;
            if let Some(s) = &self.score {
                println!("contenu trouvé : {:.0} % de la zone peinte", s.total() * 100.0);
                if !self.exact {
                    println!("recette : {:?} {:?}", self.editor.design.layers, self.editor.design.edits);
                }
            }
            ctx.request_repaint();
            return;
        }
        let c = self.capture.as_mut().unwrap();
        if c.frames == 0 {
            if let Some(e) = &self.error {
                eprintln!("échec : {e}");
            }
            for (_, text) in self.issues() {
                println!("avertissement : {text}");
            }
            if let Some(base) = self.capture.as_ref().and_then(|c| c.export.clone()) {
                for extension in ["png", "ply", "obj", project::EXTENSION] {
                    let path = base.with_extension(extension);
                    let clock = Instant::now();
                    let result = match extension {
                        "png" => self.export_image(&path),
                        project::EXTENSION => self.save_to(&path),
                        _ => self.export_model(&path),
                    };
                    println!("{} : {result:?} en {:.1} s", path.display(), clock.elapsed().as_secs_f64());
                }
            }
            // Durée de mise à jour de l'affichage après une retouche.
            let clock = Instant::now();
            self.show_design(Change { palette: true, contents: true });
            println!("mise à jour de l'affichage : {:.1} ms", clock.elapsed().as_secs_f64() * 1e3);
        }
        let c = self.capture.as_mut().unwrap();
        c.frames += 1;
        if c.frames == 5 {
            let slot = c.shot.clone();
            let shot = egui::ScreenshotCallback::new(move |img| *slot.lock().unwrap() = Some(img));
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(shot));
        }
        ctx.request_repaint();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.poll();
        self.poll_search();
        let dropped = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        let ctx = ui.ctx().clone();
        if let Some(path) = dropped {
            self.request(&ctx, Pending::Open(path));
        }
        if ctx.input(|i| i.viewport().close_requested()) && self.capture.is_none() && self.is_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Close);
        }
        let name = self.path.as_deref().and_then(|p| p.file_name()).map_or("Sans titre".into(), |n| n.to_string_lossy());
        let title = format!("{name}{} - Simlicone", if self.is_dirty() { " *" } else { "" });
        if self.title != title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        self.confirm_dialog(&ctx);
        egui::Panel::top("fichier").show(ui, |ui| {
            ui.add_space(5.0);
            self.menu_bar(ui);
            ui.add_space(5.0);
        });
        egui::Panel::left("reglages").exact_size(290.0).show(ui, |ui| {
            egui::Panel::bottom("action").show_separator_line(false).show(ui, |ui| {
                ui.add_space(8.0);
                self.action_panel(ui);
                ui.add_space(8.0);
            });
            egui::ScrollArea::vertical().show(ui, |ui| self.settings_panel(ui));
        });
        egui::Panel::right("contenant").exact_size(350.0).show(ui, |ui| {
            ui.add_space(8.0);
            self.cup_panel(ui);
        });
        self.sync_wish();
        egui::CentralPanel::default().show(ui, |ui| self.result_panel(ui));
        self.run_capture(&ui.ctx().clone());
    }

    fn on_exit(&mut self) {
        self.stop();
    }
}

/// Retouches d'exemple pour `--outil`.
fn demo_edits() -> Vec<Edit> {
    let zigzag = (0..60).map(|i| [-26.0 + i as f64 * 0.88, 20.0 * (i as f64 * 0.42).sin()]).collect();
    vec![
        Edit::Add { color: 2, at: [14.0, 8.0], volume: 12_000.0, shape: PourShape::Column },
        Edit::Add { color: 0, at: [-14.0, -6.0], volume: 8_000.0, shape: PourShape::Puddle },
        Edit::Brush { color: 1, radius: 4.0, points: vec![[-20.0, 0.0, 15.0], [20.0, 0.0, 28.0]] },
        Edit::Stir { radius: 3.0, depth: 0.9, points: zigzag },
    ]
}

/// Résultat souhaité d'exemple pour `--souhait` : une grande tache sur la moitié du dessous et des flancs.
fn demo_wish(mesh: &Mesh, up: Up) -> Vec<Wish> {
    let place = mesh.placement(up);
    let (_, hi) = mesh.oriented(up).bounds();
    let touch = |p, n| [place.to_file(p), place.turn_to_file(n)];
    vec![
        Wish::Fill { color: 1 },
        Wish::Stroke { color: Some(2), radius: 0.45 * hi[1], points: vec![touch([0.0, 0.5 * hi[1], 0.0], [0.0, 0.0, -1.0])] },
        Wish::Stroke { color: Some(2), radius: 0.45 * hi[1], points: vec![touch([0.0, hi[1], 0.4 * hi[2]], [0.0, 1.0, 0.0])] },
    ]
}

fn is_project(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(project::EXTENSION))
}

/// Nom sans extension, prêt à servir de nom de fichier.
fn stem(name: &str) -> String {
    let base = Path::new(name).file_stem().map_or_else(|| "coulee".into(), |s| s.to_string_lossy().into_owned());
    base.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-")
}

/// Demande où enregistrer, et ajoute l'extension si elle manque.
fn save_dialog(kind: &str, extensions: &[&str], name: &str) -> Option<PathBuf> {
    let path = rfd::FileDialog::new().add_filter(kind, extensions).set_file_name(name).save_file()?;
    let known = path.extension().is_some_and(|e| extensions.iter().any(|x| e.eq_ignore_ascii_case(x)));
    if known {
        return Some(path);
    }
    let mut full = path.into_os_string();
    full.push(".");
    full.push(extensions[0]);
    Some(full.into())
}

/// Garde l'axe Z du fichier si son ouverture convient, sinon la face la plus ouverte.
fn best_up(mesh: &Mesh) -> Up {
    let dx = Quality::Draft.dx(mesh.volume().max(1.0));
    let opening = |up: Up| match Mold::from_mesh(&mesh.oriented(up), dx) {
        Ok(m) if m.unreachable + m.trapped <= 0.01 => m.opening_radius,
        _ => 0.0,
    };
    if opening(Up::ZPlus) >= 3.0 * dx {
        return Up::ZPlus;
    }
    // À égalité, `max_by` garde le dernier : on inverse pour préférer Z+.
    Up::ALL.into_iter().rev().max_by(|&a, &b| opening(a).total_cmp(&opening(b))).unwrap()
}

/// Nom et explication de chaque mode.
fn method_label(m: Method) -> (&'static str, &'static str) {
    match m {
        Method::Tilt => ("Incliné", "On verse par le bord, en inclinant le gobelet peu à peu, puis il s'égoutte 8 s."),
        Method::Flip => ("Retourné", "On renverse le gobelet d'un coup au-dessus du moule, puis il s'égoutte 8 s."),
        Method::Hole => ("Trou au fond", "Le gobelet reste droit : le silicone coule par un trou au centre du fond, puis on retire le gobelet."),
    }
}

fn up_label(up: Up) -> &'static str {
    match up {
        Up::ZPlus => "Z+ (dessus)",
        Up::ZMinus => "Z− (dessous)",
        Up::YPlus => "Y+",
        Up::YMinus => "Y−",
        Up::XPlus => "X+",
        Up::XMinus => "X−",
    }
}

pub fn muted(text: String) -> RichText {
    RichText::new(text).color(MUTED)
}

pub fn title(text: &str) -> RichText {
    RichText::new(text).strong().size(15.0)
}

pub fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(12.0);
    ui.label(self::title(title));
    ui.add_space(2.0);
}

fn grid(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id).num_columns(2).min_col_width(125.0).spacing([8.0, 6.0]).show(ui, add);
}

fn field(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, suffix: &str) {
    let value_max = &range.end().clone();
    let speed = (range.end() - range.start()) * 0.001;
    ui.label(label);
    ui.add(egui::DragValue::new(value).range(range).speed(speed).max_decimals(if *value_max < 5.0 { 2 } else { 1 }).suffix(suffix));
    ui.end_row();
}

fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.visuals.panel_fill = Color32::from_rgb(28, 29, 33);
        s.visuals.selection.bg_fill = Color32::from_rgb(150, 70, 50);
        s.spacing.button_padding = egui::vec2(9.0, 5.0);
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
    });
}
