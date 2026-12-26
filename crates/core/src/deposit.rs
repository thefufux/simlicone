//! Silicone ajouté dans le gobelet : il prend sa place et repousse celui qui s'y trouvait.
//!
//! Modèle géométrique, pas une simulation. On raisonne en coordonnées réduites : place dans la
//! tranche horizontale (disque de rayon 1) et part du volume située dessous (0 à 1). Le silicone
//! en place s'écarte dans sa tranche et monte ; chaque volume est conservé exactement.

use crate::{Container, PourShape};
use std::sync::Arc;

/// Point réduit : place dans le disque unité, part du volume située dessous.
pub type Reduced = ([f64; 2], f64);

#[derive(Clone, Debug)]
pub struct Deposit {
    at: [f64; 2],
    /// Pour chaque hauteur réduite, part de la tranche occupée et hauteur réduite avant l'ajout.
    table: Arc<[[f64; 2]]>,
}

const STEPS: usize = 512;
/// Part d'une tranche que l'ajout peut occuper au plus.
const WIDEST: f64 = 0.98;

impl Deposit {
    /// `at` : point de versement réduit. `share` : part du volume `after` (mm³) apportée par l'ajout.
    pub fn new(container: &Container, at: [f64; 2], share: f64, after: f64, shape: PourShape) -> Self {
        let share = share.clamp(0.0, 0.95);
        let shares: Vec<f64> = match shape {
            PourShape::Column => vec![share; STEPS],
            PourShape::Puddle => {
                let height = |v: f64| container.fill_height(v.min(container.volume())).unwrap_or(container.height);
                let level = height(after);
                let depths: Vec<f64> = (0..STEPS).map(|i| level - height((i as f64 + 0.5) / STEPS as f64 * after)).collect();
                let radius = container.radius_at(level);
                // Demi-galette, deux fois plus large que profonde. Elle s'enfonce si elle emplit la largeur.
                let profile = |size: f64| {
                    let wide = WIDEST * size.min(1.0);
                    let depth = 0.5 * radius * wide.sqrt() / (2.0 - size.max(1.0)).max(1e-9);
                    depths.iter().map(move |d| wide * (1.0 - (d / depth).powi(2)).max(0.0))
                };
                let (mut lo, mut hi) = (0.0, 2.0);
                for _ in 0..50 {
                    let mid = 0.5 * (lo + hi);
                    if profile(mid).sum::<f64>() < share * STEPS as f64 { lo = mid } else { hi = mid }
                }
                profile(hi).collect()
            }
        };
        let kept: f64 = shares.iter().map(|s| 1.0 - s).sum();
        let mut below = 0.0;
        let table = shares.iter().map(|s| {
            let row = [*s, below / kept];
            below += 1.0 - s;
            row
        });
        let mut table: Vec<[f64; 2]> = table.collect();
        table.push([*shares.last().unwrap(), 1.0]);
        Self { table: table.into(), at: [0.0; 2] }.moved(at)
    }

    /// Le même ajout, versé ailleurs.
    pub fn moved(&self, at: [f64; 2]) -> Self {
        let r = at[0].hypot(at[1]);
        let s = if r > 0.98 { 0.98 / r } else { 1.0 };
        Self { at: at.map(|v| v * s), table: self.table.clone() }
    }

    /// Part de la tranche occupée à cette hauteur, et hauteur d'où vient le silicone voisin.
    pub fn slice(&self, w: f64) -> (f64, f64) {
        let x = w.clamp(0.0, 1.0) * STEPS as f64;
        let i = (x as usize).min(STEPS - 1);
        let (a, b) = (self.table[i], self.table[i + 1]);
        (a[0], a[1] + (b[1] - a[1]) * (x - i as f64))
    }

    /// Place, avant l'ajout, du silicone qui se trouve en `u` ; `None` si c'est le silicone ajouté.
    /// L'ajout occupe l'image réduite de la tranche, vue du point de versement : chaque direction
    /// cède la même proportion, donc les aires sont conservées jusqu'à la paroi.
    pub fn before(&self, u: [f64; 2], share: f64) -> Option<[f64; 2]> {
        if share <= 0.0 {
            return Some(u);
        }
        let d = [u[0] - self.at[0], u[1] - self.at[1]];
        let r = d[0].hypot(d[1]);
        if r < 1e-9 {
            return None;
        }
        let e = d.map(|v| v / r);
        let b = self.at[0] * e[0] + self.at[1] * e[1];
        let wall = -b + (b * b + 1.0 - self.at[0].powi(2) - self.at[1].powi(2)).sqrt();
        let t = (r / wall).powi(2).min(1.0);
        (t > share).then(|| {
            let back = wall * ((t - share) / (1.0 - share)).sqrt();
            [self.at[0] + e[0] * back, self.at[1] + e[1] * back]
        })
    }

    pub fn undo(&self, (u, w): Reduced) -> Option<Reduced> {
        let (share, below) = self.slice(w);
        Some((self.before(u, share)?, below))
    }

    /// Contour réduit à la surface : centre et rayon.
    pub fn outline(&self) -> ([f64; 2], f64) {
        let s = self.table[STEPS][0].sqrt();
        (self.at.map(|v| v * (1.0 - s)), s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_of_the_cup_keeps_its_volume() {
        let cup = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
        for shape in [PourShape::Column, PourShape::Puddle] {
            for (at, share) in [([0.0, 0.0], 0.1), ([0.9, 0.0], 0.3), ([-0.3, 0.5], 0.7)] {
                let d = Deposit::new(&cup, at, share, 150_000.0, shape);
                // Silicone réparti également après l'ajout : il devait l'être aussi avant.
                let (mut added, mut all) = (0, 0);
                let mut regions = [0usize; 8];
                const N: usize = 80;
                for i in 0..N * N * N {
                    let c = [i % N, i / N % N, i / N / N].map(|v| (v as f64 + 0.5) / N as f64);
                    let u = [2.0 * c[0] - 1.0, 2.0 * c[1] - 1.0];
                    if u[0].hypot(u[1]) > 1.0 {
                        continue;
                    }
                    all += 1;
                    match d.undo((u, c[2])) {
                        None => added += 1,
                        Some((v, w)) => {
                            assert!(v[0].hypot(v[1]) < 1.0 + 1e-9 && (0.0..=1.0).contains(&w));
                            regions[(v[0] > 0.0) as usize + 2 * (v[1] > 0.0) as usize + 4 * (w > 0.5) as usize] += 1;
                        }
                    }
                }
                assert!((added as f64 / all as f64 - share).abs() < 0.01, "{shape:?} {at:?} : {added} sur {all}");
                let expected = (all - added) as f64 / 8.0;
                assert!(regions.iter().all(|&n| (n as f64 / expected - 1.0).abs() < 0.05), "{shape:?} {at:?} {share} : {regions:?}");
            }
        }
    }
}
