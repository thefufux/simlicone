//! Préréglages du contenant et du silicone : ceux fournis, et ceux de l'utilisateur, gardés dans
//! un fichier commun à tous les projets. Un projet n'enregistre que les valeurs, jamais un nom.

use crate::app::{WARN, muted, title};
use crate::project::{container_ok, silicone_ok, write_atomic};
use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};
use simlicone_core::{Container, Silicone};
use std::io::Write;
use std::path::PathBuf;

const VERSION: u32 = 1;
const MAX_NAME: usize = 40;

const fn cup(top_diameter: f64, bottom_diameter: f64, height: f64) -> Container {
    Container { top_diameter, bottom_diameter, height }
}

const fn silicone(viscosity_cps: f64, density_g_cm3: f64) -> Silicone {
    Silicone { viscosity_cps, density_g_cm3 }
}

/// Dimensions intérieures courantes, à titre indicatif.
const CONTAINERS: &[(&str, Container)] = &[
    ("Gobelet 20 cl", cup(70.0, 45.0, 80.0)),
    ("Gobelet 40 cl", cup(80.0, 60.0, 100.0)),
    ("Gobelet 70 cl", cup(95.0, 65.0, 140.0)),
    ("Bécher 250 ml", cup(66.0, 66.0, 92.0)),
    ("Bécher 600 ml", cup(86.0, 86.0, 121.0)),
    ("Pot 1 L", cup(120.0, 105.0, 115.0)),
    ("Seau 2,5 L", cup(165.0, 145.0, 150.0)),
];

/// Viscosité après mélange et densité des fiches techniques de Smooth-On.
const SILICONES: &[(&str, Silicone)] = &[
    ("Silicone fluide", silicone(5000.0, 1.1)),
    ("Ecoflex 00-30", silicone(3000.0, 1.07)),
    ("Ecoflex 00-50", silicone(8000.0, 1.07)),
    ("Dragon Skin 10", silicone(23_000.0, 1.07)),
    ("Dragon Skin 10 NV", silicone(6000.0, 1.07)),
    ("Dragon Skin 20 NV", silicone(4000.0, 1.09)),
    ("Dragon Skin 30", silicone(20_000.0, 1.08)),
    ("Mold Star 15", silicone(12_500.0, 1.18)),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Named<T> {
    name: String,
    #[serde(flatten)]
    value: T,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Own {
    version: u32,
    #[serde(default)]
    containers: Vec<Named<Container>>,
    #[serde(default)]
    silicones: Vec<Named<Silicone>>,
}

impl Default for Own {
    fn default() -> Self {
        Self { version: VERSION, containers: vec![], silicones: vec![] }
    }
}

/// Ce qui distingue les deux sortes de préréglages.
trait Kind: Copy + 'static {
    const TITLE: &'static str;
    const BUILTIN: &'static [(&'static str, Self)];
    fn numbers(&self) -> [f64; 3];
    fn summary(&self) -> String;
    fn hint(&self) -> String;
    fn own(own: &mut Own) -> &mut Vec<Named<Self>>;

    fn same(&self, other: &Self) -> bool {
        self.numbers().iter().zip(other.numbers()).all(|(a, b)| (a - b).abs() < 1e-6)
    }
}

impl Kind for Container {
    const TITLE: &'static str = "Contenant";
    const BUILTIN: &'static [(&'static str, Self)] = CONTAINERS;
    fn numbers(&self) -> [f64; 3] {
        [self.top_diameter, self.bottom_diameter, self.height]
    }
    fn summary(&self) -> String {
        format!("{:.0} ml", self.volume() / 1e3)
    }
    fn hint(&self) -> String {
        format!("Diamètre {} mm, fond {} mm, hauteur {} mm. Contenance à ras bord.", self.top_diameter, self.bottom_diameter, self.height)
    }
    fn own(own: &mut Own) -> &mut Vec<Named<Self>> {
        &mut own.containers
    }
}

impl Kind for Silicone {
    const TITLE: &'static str = "Silicone";
    const BUILTIN: &'static [(&'static str, Self)] = SILICONES;
    fn numbers(&self) -> [f64; 3] {
        [self.viscosity_cps, self.density_g_cm3, 0.0]
    }
    fn summary(&self) -> String {
        format!("{:.0} cps", self.viscosity_cps)
    }
    fn hint(&self) -> String {
        format!("Viscosité {:.0} cps, densité {:.2} g/cm³", self.viscosity_cps, self.density_g_cm3)
    }
    fn own(own: &mut Own) -> &mut Vec<Named<Self>> {
        &mut own.silicones
    }
}

/// Saisie du nom d'un nouveau préréglage.
struct Naming {
    title: &'static str,
    name: String,
    focused: bool,
}

pub struct Presets {
    path: Option<PathBuf>,
    own: Own,
    naming: Option<Naming>,
    /// Dernier préréglage personnel choisi : son nom est proposé pour le remplacer.
    last: String,
    error: Option<String>,
}

/// `%APPDATA%\Simlicone\prereglages.json`
pub fn default_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Simlicone").join("prereglages.json"))
}

impl Presets {
    pub fn new(path: Option<PathBuf>) -> Self {
        let mut p = Self { path, own: Own::default(), naming: None, last: String::new(), error: None };
        match p.read() {
            Ok(own) => p.own = own,
            Err(e) => p.error = Some(e),
        }
        p
    }

    fn read(&self) -> Result<Own, String> {
        let Some(path) = &self.path else { return Ok(Own::default()) };
        let bytes = match std::fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Own::default()),
            other => other.map_err(|e| format!("Préréglages illisibles : {e}"))?,
        };
        let own: Own = serde_json::from_slice(&bytes).map_err(|e| format!("Préréglages illisibles ({}) : {e}", path.display()))?;
        if own.version > VERSION {
            return Err("Préréglages enregistrés par une version plus récente de Simlicone.".into());
        }
        if !own.containers.iter().all(|c| container_ok(&c.value)) || !own.silicones.iter().all(|s| silicone_ok(&s.value)) {
            return Err(format!("Préréglages hors limites ({}).", path.display()));
        }
        Ok(own)
    }

    /// Relit le fichier avant de le modifier : une autre fenêtre a pu y écrire. Un fichier
    /// illisible n'est jamais remplacé.
    fn update(&mut self, change: impl FnOnce(&mut Own)) {
        let result = self.read().and_then(|mut own| {
            let path = self.path.as_ref().ok_or("Dossier des préréglages introuvable.")?;
            change(&mut own);
            let json = serde_json::to_vec_pretty(&own).map_err(|e| e.to_string())?;
            let write = || {
                std::fs::create_dir_all(path.parent().unwrap_or(path)).map_err(|e| e.to_string())?;
                write_atomic(path, |out| out.write_all(&json).map_err(|e| e.to_string()))
            };
            write().map_err(|e| format!("Préréglage non enregistré : {e}"))?;
            Ok(own)
        });
        match result {
            Ok(own) => (self.own, self.error) = (own, None),
            Err(e) => self.error = Some(e),
        }
    }

    pub fn container(&mut self, ui: &mut egui::Ui, value: &mut Container) {
        self.ui(ui, value);
    }

    pub fn silicone(&mut self, ui: &mut egui::Ui, value: &mut Silicone) {
        self.ui(ui, value);
    }

    /// Titre de la section, boutons et liste.
    fn ui<T: Kind>(&mut self, ui: &mut egui::Ui, value: &mut T) {
        let own: Vec<(String, T)> = T::own(&mut self.own).iter().map(|n| (n.name.clone(), n.value)).collect();
        // À valeurs égales, le dernier choisi ou enregistré l'emporte.
        let mine = own.iter().filter(|(_, v)| v.same(value)).max_by_key(|(n, _)| *n == self.last).map(|(n, _)| n.clone());
        let builtin = T::BUILTIN.iter().find(|(_, v)| v.same(value)).map(|(n, _)| n.to_string());
        let naming = self.naming.as_ref().is_some_and(|n| n.title == T::TITLE);
        let mut add = false;
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.set_min_height(22.0);
            ui.label(title(T::TITLE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Rien pendant la saisie : « Supprimer » glisserait sous le curseur, à la merci d'un double-clic.
                if naming {
                    return;
                }
                add = ui.small_button("Ajouter…").on_hover_text("Crée ton propre préréglage, disponible dans tous tes projets.").clicked();
                if let Some(name) = &mine {
                    let hint = format!("Retire « {name} » de tes préréglages. Les valeurs restent en place.");
                    if ui.small_button("Supprimer").on_hover_text(hint).clicked() {
                        self.last.clone_from(name);
                        self.update(|own| T::own(own).retain(|n| n.name != *name));
                    }
                }
            });
        });
        let shown = mine.clone().or(builtin).unwrap_or_else(|| "Personnalisé".into());
        egui::ComboBox::from_id_salt(T::TITLE).width(ui.available_width() - 16.0).truncate().height(420.0).selected_text(&shown).show_ui(ui, |ui| {
            let mut entry = |ui: &mut egui::Ui, name: &str, v: &T| {
                let button = egui::Button::selectable(name == shown, name).shortcut_text(muted(v.summary()));
                let clicked = ui.add(button).on_hover_text(v.hint()).clicked();
                if clicked {
                    *value = *v;
                }
                clicked
            };
            if !own.is_empty() {
                ui.label(muted("Mes préréglages".into()));
                for (name, v) in &own {
                    if entry(ui, name, v) {
                        self.last.clone_from(name);
                    }
                }
                ui.separator();
                ui.label(muted("Fournis".into()));
            }
            for (name, v) in T::BUILTIN {
                entry(ui, name, v);
            }
            ui.separator();
            add |= ui.button("Ajouter un préréglage…").clicked();
        });
        if add && !naming {
            // Le nom du préréglage qu'on vient de modifier est proposé, pour le remplacer.
            let edited = mine.is_none() && own.iter().any(|(n, _)| *n == self.last);
            self.naming = Some(Naming { title: T::TITLE, name: if edited { self.last.clone() } else { String::new() }, focused: false });
        }
        if naming {
            self.naming_ui(ui, value, &own);
        }
    }

    fn naming_ui<T: Kind>(&mut self, ui: &mut egui::Ui, value: &T, own: &[(String, T)]) {
        let Some(n) = &mut self.naming else { return };
        ui.label(muted("Nomme-le et règle ses valeurs ci-dessous.".into()));
        let edit = ui.add(egui::TextEdit::singleline(&mut n.name).hint_text("Nom du préréglage").char_limit(MAX_NAME).desired_width(f32::INFINITY));
        if !n.focused {
            edit.request_focus();
            n.focused = true;
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        // Échap dans un champ de valeur n'annule que ce champ.
        let mut cancel = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        let name = n.name.trim().to_string();
        let equal = |other: &str| other.to_lowercase() == name.to_lowercase();
        let taken = T::BUILTIN.iter().any(|(b, _)| equal(b));
        let replaces = own.iter().any(|(o, _)| equal(o));
        let ready = !name.is_empty() && !taken;
        let mut confirm = enter && ready;
        if enter && !ready {
            edit.request_focus();
        }
        ui.horizontal(|ui| {
            confirm |= ui.add_enabled(ready, egui::Button::new(if replaces { "Remplacer" } else { "Ajouter" })).clicked();
            cancel |= ui.button("Annuler").clicked();
        });
        if taken {
            ui.label(RichText::new("Ce nom est celui d'un préréglage fourni.").color(WARN));
        }
        if confirm {
            let entry = Named { name: name.clone(), value: *value };
            self.update(|own| {
                let list = T::own(own);
                match list.iter_mut().find(|o| o.name.to_lowercase() == name.to_lowercase()) {
                    Some(o) => *o = entry,
                    None => list.push(entry),
                }
                list.sort_by_key(|o| o.name.to_lowercase());
            });
            self.last = name;
        }
        // En cas d'échec, la saisie reste ouverte pour réessayer.
        if cancel || (confirm && self.error.is_none()) {
            self.naming = None;
        }
    }

    pub fn error_ui(&self, ui: &mut egui::Ui) {
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(WARN));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape, vec2};

    /// Fenêtre simulée : clique sur les textes affichés, comme un utilisateur.
    struct Bench {
        ctx: egui::Context,
        presets: Presets,
        container: Container,
        silicone: Silicone,
        time: f64,
        texts: Vec<(String, Pos2)>,
    }

    fn collect(shape: &Shape, out: &mut Vec<(String, Pos2)>) {
        match shape {
            Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect().center())),
            Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("simlicone-prereglages-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let mut b = Self {
                ctx: Default::default(),
                presets: Presets::new(Some(dir.join("prereglages.json"))),
                container: CONTAINERS[1].1,
                silicone: SILICONES[0].1,
                time: 0.0,
                texts: vec![],
            };
            b.settle();
            b
        }

        fn path(&self) -> PathBuf {
            self.presets.path.clone().unwrap()
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(290.0, 900.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let (p, c, s) = (&mut self.presets, &mut self.container, &mut self.silicone);
            let mut out = self.ctx.run_ui(input, |ui| {
                p.container(ui, c);
                p.silicone(ui, s);
                p.error_ui(ui);
            });
            out.textures_delta.clear();
            self.texts.clear();
            out.shapes.iter().for_each(|s| collect(&s.shape, &mut self.texts));
        }

        fn settle(&mut self) {
            (0..8).for_each(|_| self.frame(vec![]));
        }

        fn shows(&self, text: &str) -> bool {
            self.texts.iter().any(|(t, _)| t == text)
        }

        /// Le dernier texte affiché : une liste ouverte passe devant le reste.
        fn click(&mut self, text: &str) {
            let pos = self.texts.iter().rev().find(|(t, _)| t == text).unwrap_or_else(|| panic!("« {text} » absent de {:?}", self.texts)).1;
            self.click_at(pos);
        }

        /// Bouton « Ajouter… » du contenant, au-dessus de celui du silicone.
        fn add_container(&mut self) {
            let pos = self.texts.iter().find(|(t, _)| t == "Ajouter…").unwrap().1;
            self.click_at(pos);
        }

        fn click_at(&mut self, pos: Pos2) {
            let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.settle();
        }

        fn write(&mut self, text: &str) {
            self.frame(vec![Event::Text(text.into())]);
            self.settle();
        }

        fn key(&mut self, key: Key) {
            self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
            self.settle();
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.path().parent().unwrap());
        }
    }

    #[test]
    fn builtins_are_valid_and_distinct() {
        assert!(CONTAINERS.iter().all(|(_, c)| container_ok(c)) && SILICONES.iter().all(|(_, s)| silicone_ok(s)));
        fn distinct<T: Kind>() -> bool {
            T::BUILTIN.iter().enumerate().all(|(i, a)| T::BUILTIN[..i].iter().all(|b| a.0 != b.0 && !a.1.same(&b.1)))
        }
        assert!(distinct::<Container>() && distinct::<Silicone>());
    }

    #[test]
    fn choosing_a_builtin_sets_only_its_section() {
        let mut b = Bench::new("choix");
        let cup = b.container;
        assert!(b.shows("Gobelet 40 cl"));
        b.click("Silicone fluide");
        b.click("Dragon Skin 30");
        assert_eq!((b.silicone, b.container), (silicone(20_000.0, 1.08), cup));
        assert!(b.shows("Dragon Skin 30") && !b.path().exists());
    }

    #[test]
    fn save_reload_replace_and_delete() {
        let mut b = Bench::new("cycle");
        b.container.height = 123.5;
        b.settle();
        assert!(b.shows("Personnalisé"));
        b.add_container();
        b.write("Mon verre");
        b.key(Key::Enter);
        assert!(b.shows("Mon verre") && !b.shows("Annuler"));
        assert_eq!(Presets::new(Some(b.path())).own, b.presets.own);

        // Une autre fenêtre ajoute un silicone : il ne doit pas être perdu.
        Presets::new(Some(b.path())).update(|o| o.silicones.push(Named { name: "Autre".into(), value: silicone(700.0, 1.0) }));
        // Le nom du préréglage modifié est proposé, pour le remplacer.
        b.container.height = 130.0;
        b.settle();
        b.add_container();
        b.click("Remplacer");
        assert_eq!((b.presets.own.containers.len(), b.presets.own.containers[0].value.height), (1, 130.0));
        assert_eq!(b.presets.own.silicones.len(), 1);

        // Un double-clic sur « Ajouter… » ne supprime rien.
        let pos = b.texts.iter().find(|(t, _)| t == "Ajouter…").unwrap().1;
        b.click_at(pos);
        b.click_at(pos);
        assert_eq!(b.presets.own.containers.len(), 1);
        b.click("Annuler");

        b.click("Mon verre");
        b.click("Pot 1 L");
        b.click("Pot 1 L");
        b.click("Mon verre");
        assert_eq!(b.container.height, 130.0);
        b.click("Supprimer");
        assert!(b.shows("Personnalisé") && b.container.height == 130.0);
        assert!(Presets::new(Some(b.path())).own.containers.is_empty());
    }

    #[test]
    fn values_can_be_set_after_naming() {
        let mut b = Bench::new("ajout");
        b.click("Gobelet 40 cl");
        b.click("Ajouter un préréglage…");
        b.write("Copie");
        b.container.height = 111.0;
        b.settle();
        b.click("Ajouter");
        assert!(b.shows("Copie") && b.presets.own.containers[0].value.height == 111.0);
        // Un second nom pour les mêmes valeurs s'affiche sous ce nom.
        b.add_container();
        b.write("Autre nom");
        b.key(Key::Enter);
        assert!(b.shows("Autre nom") && !b.shows("Copie") && b.presets.own.containers.len() == 2);
    }

    #[test]
    fn builtin_names_are_refused_and_escape_cancels() {
        let mut b = Bench::new("noms");
        b.silicone.viscosity_cps = 5100.0;
        b.settle();
        b.click("Ajouter…");
        b.write("mold star 15");
        b.key(Key::Enter);
        assert!(b.shows("Ce nom est celui d'un préréglage fourni.") && b.presets.own.silicones.is_empty());
        b.key(Key::Escape);
        assert!(!b.shows("Annuler") && !b.path().exists());
    }

    #[test]
    fn damaged_file_is_reported_and_kept() {
        let b = Bench::new("abime");
        std::fs::create_dir_all(b.path().parent().unwrap()).unwrap();
        for bad in ["{ abîmé", r#"{"version":9}"#, r#"{"version":1,"silicones":[{"name":"x","viscosity_cps":-1,"density_g_cm3":1}]}"#] {
            std::fs::write(b.path(), bad).unwrap();
            let mut p = Presets::new(Some(b.path()));
            assert!(p.error.is_some());
            p.update(|o| o.containers.push(Named { name: "x".into(), value: cup(50.0, 50.0, 50.0) }));
            assert!(p.error.is_some() && std::fs::read_to_string(b.path()).unwrap() == bad);
        }
    }
}
