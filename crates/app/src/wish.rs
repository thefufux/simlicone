//! Résultat souhaité : pinceau sur la pièce 3D. Ne dépend pas du rendu, comme `Editor`.

use crate::scene::Orbit;
use eframe::egui::{self, Color32, PointerButton, Pos2, Rect, Stroke};
use glam::Vec3;
use simlicone_core::Wish;
use simlicone_geometry::{Mesh, Placement, Up};
use simlicone_sim::recipe::Samples;

type Touch = [[f64; 3]; 2];

struct Piece {
    /// Pièce placée dans le moule.
    mesh: Mesh,
    place: Placement,
    samples: Samples,
}

pub struct Painter {
    pub erase: bool,
    pub diameter: f64,
    piece: Option<Piece>,
    /// Gestes déjà pris en compte dans `base`.
    built: Vec<Wish>,
    base: Vec<Option<u8>>,
    /// `base` et le geste en cours.
    shown: Vec<Option<u8>>,
    /// Geste en cours ; plusieurs traits si la souris a quitté la pièce. Vide hors geste.
    live: Vec<Wish>,
    /// Dernière position de la souris pendant le geste, et si le trait se poursuit de là.
    last: Option<(Pos2, bool)>,
    changed: bool,
}

impl Default for Painter {
    fn default() -> Self {
        Self { erase: false, diameter: 10.0, piece: None, built: vec![], base: vec![], shown: vec![], live: vec![], last: None, changed: false }
    }
}

impl Painter {
    pub fn set_piece(&mut self, mesh: &Mesh, up: Up) {
        let turned = mesh.oriented(up);
        let samples = Samples::new(&turned);
        self.base = vec![None; samples.points.len()];
        self.shown.clone_from(&self.base);
        self.piece = Some(Piece { place: mesh.placement(up), samples, mesh: turned });
        self.built.clear();
        self.live.clear();
        self.last = None;
        self.changed = true;
    }

    pub fn samples(&self) -> Option<&Samples> {
        self.piece.as_ref().map(|p| &p.samples)
    }

    /// Couleur voulue à chaque point de la surface, geste en cours compris.
    pub fn wished(&self) -> &[Option<u8>] {
        &self.shown
    }

    /// Rattrape la description du projet. `true` si la couleur d'un point a pu changer.
    pub fn sync(&mut self, wish: &[Wish]) -> bool {
        if let Some(piece) = &self.piece
            && self.built != wish
        {
            if !wish.starts_with(&self.built) {
                self.base.fill(None);
                self.built.clear();
            }
            for w in &wish[self.built.len()..] {
                piece.samples.apply(&mut self.base, w, &piece.place);
            }
            self.built = wish.to_vec();
            self.shown.clone_from(&self.base);
            for w in &self.live {
                piece.samples.apply(&mut self.shown, w, &piece.place);
            }
            self.changed = true;
        }
        std::mem::take(&mut self.changed)
    }

    /// Part de la zone peinte qui se trouve sur le dessus de la coulée.
    pub fn top_share(&self) -> f64 {
        let Some(piece) = &self.piece else { return 0.0 };
        let height = piece.mesh.bounds().1[2];
        let painted = || piece.samples.points.iter().zip(&self.base).filter(|(_, w)| w.is_some());
        let top = painted().filter(|([p, n], _)| n[2] > 0.7 && p[2] > 0.95 * height).count();
        top as f64 / painted().count().max(1) as f64
    }

    /// Peint au clic gauche. Renvoie les traits du geste une fois la souris relâchée.
    pub fn paint(&mut self, ui: &egui::Ui, rect: Rect, response: &egui::Response, camera: &Orbit, (center, radius): (Vec3, f32), (color, tint): (u8, Color32)) -> Vec<Wish> {
        let Some(piece) = &self.piece else { return vec![] };
        let eye = camera.eye(center, radius, rect.width() / rect.height().max(1.0));
        let hit = |at: Pos2| {
            let d = (at - rect.center()) / (0.5 * rect.size());
            let ray = eye.forward + eye.right * d.x - eye.up * d.y;
            piece.mesh.hit(eye.position.as_dvec3().into(), ray.as_dvec3().into())
        };
        let reach = self.diameter * 0.5;
        let down = response.is_pointer_button_down_on() && ui.input(|i| i.pointer.button_down(PointerButton::Primary));
        if let Some(at) = response.interact_pointer_pos().or(response.hover_pos())
            && rect.contains(at)
            && let Some([p, _]) = hit(at)
        {
            let depth = (Vec3::from(p.map(|v| v as f32)) - eye.position).dot(eye.forward);
            let size = reach as f32 / (depth * eye.up.length()) * 0.5 * rect.height();
            let tint = if self.erase { Color32::WHITE } else { tint };
            ui.painter().circle_stroke(at, size, Stroke::new(3.0, Color32::from_black_alpha(120)));
            ui.painter().circle_stroke(at, size, Stroke::new(1.5, tint));
        }
        if !down {
            self.last = None;
            return std::mem::take(&mut self.live);
        }
        let Some(at) = response.interact_pointer_pos() else { return vec![] };
        let (from, mut joined) = self.last.unwrap_or((at, false));
        if self.last.is_some() && from == at {
            return vec![];
        }
        // On suit la souris à l'écran : relier deux points en ligne droite traverserait les creux.
        let budget = (3_000_000 / piece.mesh.triangles.len().max(1)).clamp(1, 24);
        let steps = ((from.distance(at) / 4.0).ceil() as usize).clamp(1, budget);
        let color = (!self.erase).then_some(color);
        for i in 1..=steps {
            let q = from + (at - from) * (i as f32 / steps as f32);
            let Some([p, n]) = hit(q).filter(|_| rect.contains(q)) else {
                joined = false;
                continue;
            };
            let touch: Touch = [piece.place.to_file(p), piece.place.turn_to_file(n)];
            let gap = |a: &Touch| (0..3).map(|k| (a[0][k] - touch[0][k]).powi(2)).sum::<f64>().sqrt();
            // Un saut brusque : la souris est passée d'une face à une autre, plus loin.
            let pixel = 2.0 * radius as f64 / rect.height() as f64;
            let jump = (2.0 * reach).max(10.0 * pixel * (from.distance(at) as f64 / steps as f64));
            let last = match self.live.last() {
                Some(Wish::Stroke { points, .. }) if joined => points.last().copied().filter(|a| gap(a) < jump),
                _ => None,
            };
            joined = true;
            if last.is_some_and(|a| gap(&a) < 0.15 * reach) {
                continue;
            }
            let segment = Wish::Stroke { color, radius: reach, points: last.into_iter().chain([touch]).collect() };
            piece.samples.apply(&mut self.shown, &segment, &piece.place);
            self.changed = true;
            match self.live.last_mut() {
                Some(Wish::Stroke { points, .. }) if last.is_some() => points.push(touch),
                _ => self.live.push(segment),
            }
        }
        self.last = Some((at, joined));
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, vec2};

    const SIDE: f32 = 600.0;

    struct Bench {
        ctx: egui::Context,
        painter: Painter,
        camera: Orbit,
        wish: Vec<Wish>,
        time: f64,
    }

    impl Bench {
        /// Pièce d'exemple vue du dessus, dans le sens `up`.
        fn new(up: Up) -> Self {
            let mut painter = Painter::default();
            painter.set_piece(&Mesh::example(), up);
            let mut b = Self { ctx: Default::default(), painter, camera: Orbit::new(1.55), wish: vec![], time: 0.0 };
            b.frame(vec![]);
            b.frame(vec![]);
            b
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.02;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(SIDE, SIDE))), time: Some(self.time), events, ..Default::default() };
            let mut out = self.ctx.run_ui(input, |ui| {
                let rect = Rect::from_min_size(Pos2::ZERO, vec2(SIDE, SIDE));
                let response = ui.allocate_rect(rect, egui::Sense::drag());
                self.camera.interact(&response, ui, true);
                let done = self.painter.paint(ui, rect, &response, &self.camera, (Vec3::new(0.0, 0.0, 16.0), 45.0), (1, Color32::RED));
                self.wish.extend(done);
            });
            out.textures_delta.clear();
            self.painter.sync(&self.wish);
        }

        fn drag(&mut self, button: PointerButton, points: &[[f32; 2]]) {
            let p: Vec<Pos2> = points.iter().map(|p| Pos2::new(p[0], p[1])).collect();
            let press = |pos, pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(p[0])]);
            self.frame(vec![press(p[0], true)]);
            for q in &p[1..] {
                self.frame(vec![Event::PointerMoved(*q)]);
            }
            let live = self.painter.wished().to_vec();
            self.frame(vec![press(*p.last().unwrap(), false)]);
            self.frame(vec![]);
            assert!(live == self.painter.wished(), "l'aperçu pendant le geste diffère du résultat");
        }

        fn painted(&self) -> usize {
            self.painter.wished().iter().flatten().count()
        }
    }

    #[test]
    fn brush_paints_the_visible_face_only() {
        for up in [Up::ZPlus, Up::ZMinus, Up::XPlus] {
            let mut b = Bench::new(up);
            b.drag(PointerButton::Primary, &[[250.0, 300.0], [350.0, 300.0]]);
            assert_eq!(b.wish.len(), 1);
            assert!(b.painted() > 300, "{up:?} : {}", b.painted());
            let points = &b.painter.samples().unwrap().points;
            assert!(points.iter().zip(b.painter.wished()).all(|([_, n], w)| w.is_none() || n[2] > 0.0), "{up:?}");
        }
        let b = Bench::new(Up::ZPlus);
        assert_eq!(b.painter.top_share(), 0.0);
    }

    #[test]
    fn eraser_frees_and_undo_restores() {
        let mut b = Bench::new(Up::ZPlus);
        b.drag(PointerButton::Primary, &[[300.0, 300.0]]);
        let full = b.painted();
        assert!(full > 0 && b.painter.top_share() == 1.0);
        b.painter.erase = true;
        b.painter.diameter = 5.0;
        b.drag(PointerButton::Primary, &[[300.0, 300.0]]);
        assert!(b.painted() < full && b.painted() > 0);
        b.wish.pop();
        b.frame(vec![]);
        assert_eq!(b.painted(), full);
    }

    #[test]
    fn leaving_the_part_breaks_the_stroke_and_right_button_turns() {
        let mut b = Bench::new(Up::ZPlus);
        // De la pièce vers le vide, puis retour ailleurs.
        b.drag(PointerButton::Primary, &[[300.0, 300.0], [300.0, 5.0], [5.0, 5.0], [5.0, 300.0], [280.0, 300.0]]);
        assert_eq!(b.wish.len(), 2);
        let (wish, yaw) = (b.wish.clone(), b.camera.yaw);
        b.drag(PointerButton::Secondary, &[[300.0, 300.0], [340.0, 300.0]]);
        assert!(b.wish == wish && b.camera.yaw != yaw);
    }
}
