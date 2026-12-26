//! Description des couleurs du contenant : palette, couches, puis retouches dans l'ordre.

use crate::{Container, Contents, Volume};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Couche horizontale. Les parts sont relatives : seul leur rapport compte.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    /// Indice dans la palette.
    pub color: u8,
    pub parts: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PourShape {
    /// Tache étalée sous la surface.
    Puddle,
    /// Colonne de la surface jusqu'au fond.
    Column,
}

/// Retouche du contenu. Longueurs en mm, axe du contenant en x = y = 0. Le volume total est fixé
/// d'avance : ce que `Add` ajoute est retiré des couches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Edit {
    /// Silicone versé : il s'ajoute, écarte celui en place et fait monter le niveau.
    /// `at` se lit à la surface, une fois versé.
    Add { color: u8, at: [f64; 2], volume: f64, shape: PourShape },
    /// Ancien versement, qui remplace la couleur en place. Gardé pour les projets existants.
    Pour { color: u8, at: [f64; 2], volume: f64, shape: PourShape },
    Brush { color: u8, radius: f64, points: Vec<[f64; 3]> },
    /// `depth` : part de la hauteur de silicone atteinte par la pointe (0 à 1).
    Stir { radius: f64, depth: f64, points: Vec<[f64; 2]> },
    /// Contenu calculé, qui remplace tout ce qui précède. Impossible à verser à la main.
    Exact(Arc<Volume>),
}

impl Edit {
    pub fn color(&self) -> Option<u8> {
        match self {
            Edit::Add { color, .. } | Edit::Pour { color, .. } | Edit::Brush { color, .. } => Some(*color),
            Edit::Stir { .. } | Edit::Exact(_) => None,
        }
    }

    fn color_mut(&mut self) -> Option<&mut u8> {
        match self {
            Edit::Add { color, .. } | Edit::Pour { color, .. } | Edit::Brush { color, .. } => Some(color),
            Edit::Stir { .. } | Edit::Exact(_) => None,
        }
    }

    fn uses(&self, color: u8) -> bool {
        if let Edit::Exact(v) = self { v.uses(color) } else { self.color() == Some(color) }
    }
}

/// Couleur voulue sur la pièce, dans le repère de son fichier (mm). Le dernier geste l'emporte.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Wish {
    /// Toute la pièce.
    Fill { color: u8 },
    /// Passage du pinceau : points de la surface et leur normale. `None` rend la zone libre.
    Stroke { color: Option<u8>, radius: f64, points: Vec<[[f64; 3]; 2]> },
}

impl Wish {
    pub fn color(&self) -> Option<u8> {
        match self {
            Wish::Fill { color } => Some(*color),
            Wish::Stroke { color, .. } => *color,
        }
    }

    fn color_mut(&mut self) -> Option<&mut u8> {
        match self {
            Wish::Fill { color } => Some(color),
            Wish::Stroke { color, .. } => color.as_mut(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Design {
    pub colors: Vec<[u8; 3]>,
    /// De la première versée (au fond) à la dernière.
    pub layers: Vec<Layer>,
    pub edits: Vec<Edit>,
    /// Résultat souhaité sur la pièce ; sans effet sur le contenu.
    #[serde(default)]
    pub wish: Vec<Wish>,
}

impl Design {
    pub const MAX_COLORS: usize = 24;

    pub fn uses(&self, color: u8) -> bool {
        self.layers.iter().any(|l| l.color == color)
            || self.edits.iter().any(|e| e.uses(color))
            || self.wish.iter().any(|w| w.color() == Some(color))
    }

    /// Vérifie une description venue d'un fichier.
    pub fn validate(&self) -> Result<(), String> {
        let known = |c: u8| (c as usize) < self.colors.len();
        let finite = |v: &[f64]| v.iter().all(|x| x.is_finite());
        if self.colors.is_empty() || self.colors.len() > Self::MAX_COLORS || self.layers.is_empty() {
            return Err("palette ou couches invalides".into());
        }
        let layers = self.layers.iter().all(|l| known(l.color) && l.parts.is_finite() && l.parts > 0.0);
        let edits = self.edits.iter().all(|e| {
            e.color().is_none_or(known)
                && match e {
                    Edit::Add { at, volume, .. } | Edit::Pour { at, volume, .. } => finite(at) && volume.is_finite() && *volume > 0.0,
                    Edit::Brush { radius, points, .. } => *radius > 0.0 && radius.is_finite() && points.iter().all(|p| finite(p)),
                    Edit::Stir { radius, depth, points } => *radius > 0.0 && finite(&[*radius, *depth]) && points.iter().all(|p| finite(p)),
                    Edit::Exact(v) => v.is_valid(self.colors.len()),
                }
        });
        let wish = self.wish.iter().all(|w| {
            w.color().is_none_or(known)
                && match w {
                    Wish::Fill { .. } => true,
                    Wish::Stroke { radius, points, .. } => *radius > 0.0 && radius.is_finite() && points.iter().flatten().all(|p| finite(p)),
                }
        });
        if !wish {
            return Err("résultat souhaité invalide".into());
        }
        if layers && edits { Ok(()) } else { Err("couches ou retouches invalides".into()) }
    }

    /// Retire une couleur inutilisée ; sans effet si elle sert encore.
    pub fn remove_color(&mut self, color: u8) {
        if self.uses(color) || self.colors.len() < 2 || color as usize >= self.colors.len() {
            return;
        }
        self.colors.remove(color as usize);
        for edit in &mut self.edits {
            if let Edit::Exact(v) = edit {
                Arc::make_mut(v).colors_mut().filter(|c| **c > color).for_each(|c| *c -= 1);
            }
        }
        let used = self.layers.iter_mut().map(|l| &mut l.color).chain(self.edits.iter_mut().filter_map(Edit::color_mut));
        let used = used.chain(self.wish.iter_mut().filter_map(Wish::color_mut));
        used.filter(|c| **c > color).for_each(|c| *c -= 1);
    }
}

/// Volume de chaque couche avant retouches (mm³).
pub fn layer_volumes(layers: &[Layer], total: f64) -> Vec<f64> {
    let sum: f64 = layers.iter().map(|l| l.parts.max(0.0)).sum();
    layers.iter().map(|l| if sum > 0.0 { total * l.parts.max(0.0) / sum } else { 0.0 }).collect()
}

/// Volume apporté par les versements (mm³), à retirer des couches.
pub fn added(edits: &[Edit]) -> f64 {
    edits.iter().map(|e| if let Edit::Add { volume, .. } = e { *volume } else { 0.0 }).sum()
}

/// Facteur appliqué aux versements quand ils ne tiennent pas dans le volume total : 1 d'ordinaire.
pub fn squeeze(edits: &[Edit], total: f64) -> f64 {
    (0.95 * total / added(edits).max(1e-9)).min(1.0)
}

/// Reconstruit le contenu en ne rejouant que les retouches qui ont changé.
#[derive(Default)]
pub struct Builder {
    /// Contenant, volume total, volume des couches et ces couches.
    base: Option<(Container, [f64; 3], Vec<Layer>)>,
    edits: Vec<Edit>,
    /// Contenu après les `n` premières retouches.
    stages: Vec<(usize, Contents)>,
}

impl Builder {
    const MAX_STAGES: usize = 24;

    pub fn build(&mut self, container: &Container, total: f64, design: &Design) -> &Contents {
        // Un versement de plus réduit les couches : tout est alors à refaire.
        let scale = squeeze(&design.edits, total);
        let rest = total - scale * added(&design.edits);
        let base = (*container, [total, rest, scale], design.layers.clone());
        if self.base.as_ref() != Some(&base) {
            self.stages = vec![(0, Contents::from_layers(container, &design.layers, rest).within(total))];
            self.base = Some(base);
            self.edits.clear();
        }
        let common = self.edits.iter().zip(&design.edits).take_while(|(a, b)| a == b).count();
        self.stages.retain(|s| s.0 <= common);
        self.edits.clone_from(&design.edits);
        let done = self.stages.last().unwrap().0;
        for (n, edit) in design.edits.iter().enumerate().skip(done) {
            let mut next = self.stages.last().unwrap().1.clone();
            match edit {
                Edit::Add { color, at, volume, shape } => next.apply(&Edit::Add { color: *color, at: *at, volume: volume * scale, shape: *shape }),
                other => next.apply(other),
            }
            self.stages.push((n + 1, next));
            if self.stages.len() > Self::MAX_STAGES {
                // On garde la base et les étapes récentes, les plus utiles pour annuler.
                self.stages.remove(1);
            }
        }
        &self.stages.last().unwrap().1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn design() -> Design {
        Design {
            colors: vec![[0; 3]; 3],
            layers: vec![Layer { color: 0, parts: 1.0 }, Layer { color: 2, parts: 1.0 }],
            edits: vec![],
            wish: vec![],
        }
    }

    #[test]
    fn removing_a_color_renumbers_the_others() {
        let mut d = design();
        d.edits.push(Edit::Brush { color: 2, radius: 1.0, points: vec![] });
        d.remove_color(0);
        assert_eq!(d.colors.len(), 3, "couleur utilisée conservée");
        d.remove_color(1);
        assert_eq!((d.colors.len(), d.layers[1].color, d.edits[0].color()), (2, 1, Some(1)));
    }

    #[test]
    fn wished_colors_are_kept_and_renumbered() {
        let mut d = design();
        d.colors.push([9; 3]);
        d.wish = vec![Wish::Fill { color: 3 }, Wish::Stroke { color: None, radius: 1.0, points: vec![] }];
        d.remove_color(3);
        assert_eq!(d.colors.len(), 4, "couleur souhaitée conservée");
        d.remove_color(1);
        assert_eq!((d.wish[0].color(), d.wish[1].color(), d.validate()), (Some(2), None, Ok(())));
        d.wish[0] = Wish::Fill { color: 3 };
        assert!(d.validate().is_err());
    }

    #[test]
    fn exact_contents_fill_the_cup_and_can_be_edited() {
        let cup = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
        let total = 150_000.0;
        let mut d = design();
        d.colors.push([9; 3]);
        // Quatre quarts : moitié gauche ou droite, bas ou haut du volume.
        let dim = [16, 16, 10];
        let ids: Vec<u8> = (0..2560).map(|i| if (i % 16 < 8) == (i / 256 < 5) { 3 } else { 2 }).collect();
        d.edits.push(Edit::Exact(Arc::new(Volume::new(dim, &ids))));
        assert!(d.uses(3) && d.validate() == Ok(()));
        let c = Builder::default().build(&cup, total, &d).clone();
        let half = cup.fill_height(0.5 * total).unwrap();
        let at = [[-29.0, 0.0, 0.5], [29.0, 0.0, 0.5], [-10.0, 0.0, half - 0.6], [-10.0, 0.0, half + 0.6], [39.0, 0.0, c.level()]];
        assert_eq!(at.map(|p| c.id_at(p)), [3, 2, 3, 2, 3]);
        assert!((c.volumes(4, total)[3] / total - 0.5).abs() < 0.01);
        // Verser dessus l'écarte, sans en perdre.
        d.edits.push(Edit::Add { color: 0, at: [0.0; 2], volume: 30_000.0, shape: PourShape::Column });
        let v = Builder::default().build(&cup, total, &d).volumes(4, total);
        assert!((v[0] / 30_000.0 - 1.0).abs() < 0.02 && (v[3] / v[2] - 1.0).abs() < 0.03, "{v:?}");
        d.remove_color(1);
        assert!(d.uses(2) && !d.uses(3) && d.validate() == Ok(()));
        d.colors.pop();
        assert!(d.validate().is_err());
    }

    #[test]
    fn builder_matches_a_full_rebuild() {
        let cup = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
        let total = 150_000.0;
        let mut d = design();
        let mut b = Builder::default();
        let fresh = |d: &Design| Builder::default().build(&cup, total, d).clone();
        b.build(&cup, total, &d);
        d.edits.push(Edit::Pour { color: 1, at: [10.0, 0.0], volume: 20_000.0, shape: PourShape::Column });
        d.edits.push(Edit::Stir { radius: 4.0, depth: 0.8, points: vec![[-20.0, 0.0], [20.0, 5.0]] });
        assert!(*b.build(&cup, total, &d) == fresh(&d));
        // Annuler, puis partir sur une autre retouche.
        let undone = d.edits.pop().unwrap();
        assert!(*b.build(&cup, total, &d) == fresh(&d));
        d.edits.push(Edit::Brush { color: 0, radius: 5.0, points: vec![[0.0, 0.0, 20.0]] });
        assert!(*b.build(&cup, total, &d) == fresh(&d));
        d.edits.push(undone);
        d.layers[0].parts = 3.0;
        assert!(*b.build(&cup, total, &d) == fresh(&d));
        for volume in [15_000.0, 30_000.0, 200_000.0, 300_000.0] {
            d.edits.push(Edit::Add { color: 1, at: [10.0, 0.0], volume, shape: PourShape::Puddle });
            assert!(*b.build(&cup, total, &d) == fresh(&d));
        }
    }

    #[test]
    fn poured_volumes_add_up_and_push_the_rest() {
        let cup = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
        let total = 150_000.0;
        let mut d = design();
        let add = |color, at, volume, shape| Edit::Add { color, at, volume, shape };
        // Un trait à mi-hauteur suit les couches quand on verse ensuite.
        let z = cup.fill_height(0.5 * total).unwrap();
        d.edits.push(Edit::Brush { color: 1, radius: 4.0, points: vec![[0.0, 0.0, z]] });
        d.edits.push(add(1, [20.0, 0.0], 30_000.0, PourShape::Column));
        d.edits.push(add(1, [-20.0, 0.0], 20_000.0, PourShape::Puddle));
        let c = Builder::default().build(&cup, total, &d).clone();
        assert!((c.level() - cup.fill_height(total).unwrap()).abs() < 1e-6);
        let v = c.volumes(3, total);
        assert!((v[1] / 50_300.0 - 1.0).abs() < 0.02 && (v[0] / v[2] - 1.0).abs() < 0.03, "{v:?}");
        assert_eq!([c.id_at([20.0, 0.0, 1.0]), c.id_at([-20.0, 0.0, 1.0]), c.id_at([-20.0, 0.0, c.level()])], [1, 0, 1]);
        // Trop de versements : ils sont réduits, les couches gardent 5 %.
        d.edits.push(add(1, [0.0, 0.0], 400_000.0, PourShape::Column));
        assert!((Builder::default().build(&cup, total, &d).volumes(3, total)[1] / total - 0.95).abs() < 0.01);
    }
}
