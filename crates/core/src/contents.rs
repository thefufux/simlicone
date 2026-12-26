//! Couleurs présentes dans le contenant avant la coulée, sous forme de volume.

use crate::{Container, Deposit, Edit, Layer, PourShape, Volume, layer_volumes, reduced_cell};
use rayon::prelude::*;

const DIM: [usize; 3] = [128, 128, 256];
const SLICE: usize = DIM[0] * DIM[1];

/// Volume 3D d'indices de palette couvrant la boîte du contenant.
#[derive(Clone, Debug, PartialEq)]
pub struct Contents {
    pub ids: Vec<u8>,
    container: Container,
    /// Hauteur de silicone (mm).
    level: f64,
    /// Silicone présent, et volume une fois tout versé (mm³).
    volume: f64,
    full: f64,
}

impl Contents {
    pub const DIM: [usize; 3] = DIM;

    /// Empile les couches ; `total` est le volume versé dans le contenant.
    pub fn from_layers(container: &Container, layers: &[Layer], total: f64) -> Self {
        let height = |v: f64| container.fill_height(v.min(container.volume())).unwrap_or(container.height);
        let mut top = 0.0;
        let tops: Vec<f64> = layer_volumes(layers, total)
            .iter()
            .map(|v| {
                top += v;
                height(top)
            })
            .collect();
        let mut out = Self { ids: vec![0; SLICE * DIM[2]], container: *container, level: height(total), volume: total, full: total };
        let last = layers.last().map_or(0, |l| l.color);
        for (k, slice) in out.ids.chunks_mut(SLICE).enumerate() {
            let z = (k as f64 + 0.5) / DIM[2] as f64 * container.height;
            slice.fill(tops.iter().position(|&t| z < t).map_or(last, |i| layers[i].color));
        }
        out
    }

    /// Annonce le volume final, versements à venir compris.
    pub(crate) fn within(mut self, full: f64) -> Self {
        self.full = full;
        self
    }

    /// Demi-largeur de la boîte couverte.
    pub fn radius(container: &Container) -> f64 {
        0.5 * container.top_diameter.max(container.bottom_diameter)
    }

    pub fn container(&self) -> &Container {
        &self.container
    }

    pub fn level(&self) -> f64 {
        self.level
    }

    pub fn is_inside(&self, p: [f64; 3]) -> bool {
        p[2] >= 0.0 && p[2] <= self.level && p[0].hypot(p[1]) <= self.container.radius_at(p[2])
    }

    fn cell(&self) -> [f64; 3] {
        let r = Self::radius(&self.container);
        [2.0 * r / DIM[0] as f64, 2.0 * r / DIM[1] as f64, self.container.height / DIM[2] as f64]
    }

    /// Point du silicone le plus proche.
    fn clamp(&self, p: [f64; 3]) -> [f64; 3] {
        let z = p[2].clamp(0.0, self.level);
        let (r, max) = (p[0].hypot(p[1]), self.container.radius_at(z));
        let s = if r > max { max / r } else { 1.0 };
        [p[0] * s, p[1] * s, z]
    }

    fn index(&self, p: [f64; 3]) -> usize {
        let (r, d) = (Self::radius(&self.container), self.cell());
        let c = [(p[0] + r) / d[0], (p[1] + r) / d[1], p[2] / d[2]];
        let c = [0, 1, 2].map(|a| (c[a].max(0.0) as usize).min(DIM[a] - 1));
        c[0] + DIM[0] * (c[1] + DIM[1] * c[2])
    }

    /// Couleur en un point ; hors du silicone, celle du point le plus proche.
    pub fn id_at(&self, p: [f64; 3]) -> u8 {
        self.ids[self.index(self.clamp(p))]
    }

    /// Volume de chaque couleur (mm³) ; la somme vaut exactement `total`.
    pub fn volumes(&self, colors: usize, total: f64) -> Vec<f64> {
        let counts = (0..DIM[2])
            .into_par_iter()
            .map(|k| {
                let mut n = vec![0u32; colors];
                for i in 0..SLICE {
                    if self.is_inside(self.center(i + k * SLICE)) {
                        n[self.ids[i + k * SLICE] as usize] += 1;
                    }
                }
                n
            })
            .reduce(|| vec![0; colors], |a, b| a.iter().zip(&b).map(|(x, y)| x + y).collect());
        let sum = counts.iter().sum::<u32>().max(1) as f64;
        counts.iter().map(|&n| n as f64 / sum * total).collect()
    }

    fn center(&self, index: usize) -> [f64; 3] {
        let (r, d) = (Self::radius(&self.container), self.cell());
        let c = [index % DIM[0], index / DIM[0] % DIM[1], index / SLICE];
        [(c[0] as f64 + 0.5) * d[0] - r, (c[1] as f64 + 0.5) * d[1] - r, (c[2] as f64 + 0.5) * d[2]]
    }

    /// Réécrit les voxels de la boîte `lo..hi` (mm) pour lesquels `f` donne une couleur.
    /// Les voxels à cheval sur la paroi reçoivent la couleur du silicone voisin.
    fn rewrite(&mut self, lo: [f64; 3], hi: [f64; 3], f: impl Fn([f64; 3]) -> Option<u8> + Sync) {
        let (r, d) = (Self::radius(&self.container), self.cell());
        let shift = [r, r, 0.0];
        // Un voxel de marge pour ceux dont le centre est juste hors du silicone.
        let first = [0, 1, 2].map(|a| (((lo[a] + shift[a]) / d[a]).floor() - 1.0).max(0.0) as usize);
        let last = [0, 1, 2].map(|a| ((((hi[a] + shift[a]) / d[a]).ceil() + 1.0).max(0.0) as usize).min(DIM[a]));
        let this = &*self;
        let slices: Vec<(usize, Vec<(u32, u8)>)> = (first[2]..last[2])
            .into_par_iter()
            .map(|k| {
                let mut out = Vec::new();
                for j in first[1]..last[1] {
                    for i in first[0]..last[0] {
                        let n = i + DIM[0] * j;
                        let c = this.center(n + k * SLICE);
                        let q = this.clamp(c);
                        if (0..3).any(|a| (q[a] - c[a]).abs() > 1.5 * d[a]) {
                            continue;
                        }
                        if let Some(id) = f(q) {
                            out.push((n as u32, id));
                        }
                    }
                }
                (k, out)
            })
            .collect();
        for (k, changes) in slices {
            for (n, id) in changes {
                self.ids[n as usize + k * SLICE] = id;
            }
        }
    }

    pub fn apply(&mut self, edit: &Edit) {
        match edit {
            Edit::Add { color, at, volume, shape } => self.add(*color, *at, *volume, *shape),
            Edit::Pour { color, at, volume, shape } => self.pour(*color, *at, *volume, *shape),
            Edit::Brush { color, radius, points } => self.brush(*color, *radius, points),
            Edit::Stir { radius, depth, points } => self.stir(*radius, *depth, points),
            Edit::Exact(volume) => self.fill(volume),
        }
    }

    fn fill(&mut self, volume: &Volume) {
        let ids = volume.ids();
        let (c, d, r, level) = (self.container, self.cell(), Self::radius(&self.container), self.level);
        let full = c.volume_below(level).max(1e-9);
        self.ids.par_chunks_mut(SLICE).enumerate().for_each(|(k, slice)| {
            let z = ((k as f64 + 0.5) * d[2]).min(level);
            let (wall, w) = (c.radius_at(z), c.volume_below(z) / full);
            for (n, id) in slice.iter_mut().enumerate() {
                let p = [(n % DIM[0]) as f64, (n / DIM[0]) as f64];
                let p = [(p[0] + 0.5) * d[0] - r, (p[1] + 0.5) * d[1] - r];
                let far = wall.max(p[0].hypot(p[1]));
                *id = ids[reduced_cell((p.map(|v| v / far), w), volume.dim)];
            }
        });
    }

    fn add(&mut self, color: u8, at: [f64; 2], volume: f64, shape: PourShape) {
        let c = self.container;
        let height = |v: f64| c.fill_height(v.clamp(0.0, c.volume())).unwrap_or(c.height);
        let before = self.clone();
        self.volume += volume;
        if (self.volume / self.full - 1.0).abs() < 1e-9 {
            self.volume = self.full; // arrondi des sommes
        }
        self.level = height(self.volume);
        let top = c.radius_at(self.level);
        let deposit = Deposit::new(&c, at.map(|v| v / top), volume / self.volume, self.volume, shape);
        let (r, d, level, after) = (Self::radius(&c), self.cell(), self.level, self.volume);
        self.ids.par_chunks_mut(SLICE).enumerate().for_each(|(k, slice)| {
            let z = (k as f64 + 0.5) * d[2];
            if z > level + 1.5 * d[2] {
                return;
            }
            let z = z.min(level);
            let wall = c.radius_at(z);
            let (share, below) = deposit.slice(c.volume_below(z) / after);
            let from = height(below * before.volume);
            let old = c.radius_at(from);
            for (n, id) in slice.iter_mut().enumerate() {
                let p = [(n % DIM[0]) as f64, (n / DIM[0]) as f64];
                let p = [(p[0] + 0.5) * d[0] - r, (p[1] + 0.5) * d[1] - r];
                let far = p[0].hypot(p[1]);
                // Un peu au-delà de la paroi, pour les voxels à cheval.
                if far > wall + 1.5 * d[0] {
                    continue;
                }
                let u = p.map(|v| v / wall.max(far));
                *id = deposit.before(u, share).map_or(color, |v| before.id_at([v[0] * old, v[1] * old, from]));
            }
        });
    }

    /// Le volume demandé est respecté même contre la paroi : la forme s'étend ailleurs.
    fn pour(&mut self, color: u8, at: [f64; 2], volume: f64, shape: PourShape) {
        let level = self.level;
        let metric = move |p: [f64; 3]| {
            let r2 = (p[0] - at[0]).powi(2) + (p[1] - at[1]).powi(2);
            match shape {
                PourShape::Column => r2,
                PourShape::Puddle => r2 + (2.0 * (level - p[2])).powi(2),
            }
        };
        let mut reach: Vec<f64> = (0..self.ids.len())
            .into_par_iter()
            .filter_map(|i| {
                let c = self.center(i);
                self.is_inside(c).then(|| metric(c))
            })
            .collect();
        let n = (volume / self.cell().iter().product::<f64>()).round() as usize;
        if n == 0 || reach.is_empty() {
            return;
        }
        let n = n.min(reach.len()) - 1;
        let limit = *reach.select_nth_unstable_by(n, f64::total_cmp).1;
        let r = Self::radius(&self.container);
        self.rewrite([-r, -r, 0.0], [r, r, level], |p| (metric(p) <= limit).then_some(color));
    }

    fn brush(&mut self, color: u8, radius: f64, points: &[[f64; 3]]) {
        let Some(&first) = points.first() else { return };
        let segments: Vec<[[f64; 3]; 2]> =
            if points.len() == 1 { vec![[first; 2]] } else { points.windows(2).map(|w| [w[0], w[1]]).collect() };
        let bound = |f: fn(f64, f64) -> f64, m: f64| [0, 1, 2].map(|a| points.iter().map(|p| p[a]).fold(first[a], f) + m);
        // Le trait a été dessiné dans le gobelet plein : s'il reste à verser, il est plus bas, avec
        // les couches, et remontera avec elles.
        let ratio = self.volume / self.full;
        let c = self.container;
        let lift = |z: f64, by: f64| if by == 1.0 { z } else { c.fill_height((c.volume_below(z) * by).min(c.volume())).unwrap_or(z) };
        let (mut lo, mut hi) = (bound(f64::min, -radius), bound(f64::max, radius));
        (lo[2], hi[2]) = (lift(lo[2], ratio), lift(hi[2], ratio));
        self.rewrite(lo, hi, |p| {
            let p = [p[0], p[1], lift(p[2], 1.0 / ratio)];
            segments.iter().any(|&[a, b]| distance2(p, a, b) <= radius * radius).then_some(color)
        });
    }

    /// Le bâtonnet entraîne le silicone voisin. Champ dérivé d'une fonction de courant dans
    /// chaque plan horizontal : volumes conservés, rien ne traverse la paroi.
    fn stir(&mut self, radius: f64, depth: f64, points: &[[f64; 2]]) {
        let reach = 2.0 * radius;
        let mut steps: Vec<([f64; 2], [f64; 2])> = Vec::new();
        for w in points.windows(2) {
            let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
            let n = (d[0].hypot(d[1]) / (0.35 * reach)).ceil().max(1.0);
            for i in 0..n as usize {
                let t = (i as f64 + 0.5) / n;
                steps.push(([w[0][0] + d[0] * t, w[0][1] + d[1] * t], [d[0] / n, d[1] / n]));
            }
        }
        if steps.is_empty() {
            return;
        }
        // Au-delà de `cutoff`, l'entraînement est négligeable (moins de 0,1 %).
        let cutoff = 2.7 * reach;
        let tip = self.level * (1.0 - depth);
        let span = |a: usize, f: fn(f64, f64) -> f64| points.iter().map(|p| p[a]).fold(points[0][a], f);
        let before = self.clone();
        let lo = [span(0, f64::min) - cutoff, span(1, f64::min) - cutoff, (tip - cutoff).max(0.0)];
        let hi = [span(0, f64::max) + cutoff, span(1, f64::max) + cutoff, self.level];
        self.rewrite(lo, hi, |p| {
            let wall = before.container.radius_at(p[2]);
            let below = (tip - p[2]).max(0.0) / reach;
            let strength = (-below * below).exp();
            let flow = |x: [f64; 2], (at, d): ([f64; 2], [f64; 2])| {
                let r = [x[0] - at[0], x[1] - at[1]];
                let r2 = r[0] * r[0] + r[1] * r[1];
                let center = x[0].hypot(x[1]);
                let gap = wall - center;
                if r2 > cutoff * cutoff || gap <= 0.0 {
                    return [0.0; 2];
                }
                // Fonction de courant : (d × r) g(r) w(gap), avec w nulle à la paroi.
                let g = (-r2 / (reach * reach)).exp() * strength;
                let s = gap / radius;
                let e = (-s * s).exp();
                let w = 1.0 - e;
                let dw = -2.0 * s / radius * e / center.max(1e-9);
                let psi = d[0] * r[1] - d[1] * r[0];
                let grad = [0, 1].map(|a| g * (dw * x[a] - 2.0 * r[a] / (reach * reach) * w));
                [d[0] * g * w + psi * grad[1], d[1] * g * w - psi * grad[0]]
            };
            // On remonte le trajet : d'où vient le silicone arrivé ici ?
            let mut x = [p[0], p[1]];
            let mut moved = false;
            for &step in steps.iter().rev() {
                let a = flow(x, step);
                if a == [0.0; 2] {
                    continue;
                }
                let b = flow([x[0] - 0.5 * a[0], x[1] - 0.5 * a[1]], step);
                x = [x[0] - b[0], x[1] - b[1]];
                moved = true;
            }
            moved.then(|| before.id_at([x[0], x[1], p[2]]))
        });
    }
}

/// Carré de la distance d'un point au segment [a, b].
fn distance2(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let ab = [0, 1, 2].map(|i| b[i] - a[i]);
    let ap = [0, 1, 2].map(|i| p[i] - a[i]);
    let len2: f64 = ab.iter().map(|v| v * v).sum();
    let t = if len2 > 0.0 { (0..3).map(|i| ab[i] * ap[i]).sum::<f64>() / len2 } else { 0.0 }.clamp(0.0, 1.0);
    (0..3).map(|i| (ap[i] - t * ab[i]).powi(2)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUP: Container = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
    const TOTAL: f64 = 200_000.0;

    fn layers(parts: &[f64]) -> Contents {
        let l: Vec<Layer> = parts.iter().enumerate().map(|(i, &parts)| Layer { color: i as u8, parts }).collect();
        Contents::from_layers(&CUP, &l, TOTAL)
    }

    #[test]
    fn layers_split_the_volume() {
        let c = layers(&[1.0, 2.0, 1.0]);
        let z = [CUP.fill_height(50_000.0).unwrap(), CUP.fill_height(150_000.0).unwrap()];
        assert_eq!(c.id_at([0.0, 0.0, 1.0]), 0);
        assert_eq!((c.id_at([5.0, 5.0, z[0] - 0.5]), c.id_at([5.0, 5.0, z[0] + 0.5])), (0, 1));
        assert_eq!((c.id_at([-20.0, 0.0, z[1] - 0.5]), c.id_at([-20.0, 0.0, z[1] + 0.5])), (1, 2));
        let v = c.volumes(3, TOTAL);
        assert!((v.iter().sum::<f64>() - TOTAL).abs() < 1e-6);
        assert!((v[1] / 100_000.0 - 1.0).abs() < 0.02, "{v:?}");
    }

    #[test]
    fn added_silicone_has_the_requested_volume() {
        for shape in [PourShape::Puddle, PourShape::Column] {
            for (at, volume) in [([12.0, 5.0], 10_000.0), ([34.0, 0.0], 20_000.0), ([0.0, 0.0], 60_000.0)] {
                let mut c = Contents::from_layers(&CUP, &[Layer { color: 0, parts: 1.0 }], TOTAL - volume).within(TOTAL);
                c.apply(&Edit::Add { color: 1, at, volume, shape });
                let v = c.volumes(2, TOTAL)[1];
                assert!((v / volume - 1.0).abs() < 0.02, "{shape:?} {at:?} : {v}");
                assert!((c.level() - CUP.fill_height(TOTAL).unwrap()).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn pour_keeps_the_requested_volume_even_at_the_wall() {
        for shape in [PourShape::Puddle, PourShape::Column] {
            for at in [[0.0, 0.0], [34.0, 0.0]] {
                let mut c = layers(&[1.0]);
                c.apply(&Edit::Pour { color: 1, at, volume: 20_000.0, shape });
                let v = c.volumes(2, TOTAL)[1];
                assert!((v / 20_000.0 - 1.0).abs() < 0.02, "{shape:?} {at:?} : {v}");
                let bottom = c.id_at([at[0] * 0.8, at[1], 1.0]);
                assert_eq!(bottom, (shape == PourShape::Column) as u8, "{shape:?} {at:?}");
                assert_eq!(c.id_at([at[0], at[1], c.level()]), 1);
            }
        }
    }

    #[test]
    fn brush_paints_a_tube() {
        let mut c = layers(&[1.0]);
        c.apply(&Edit::Brush { color: 1, radius: 5.0, points: vec![[-15.0, 0.0, 25.0], [15.0, 0.0, 25.0]] });
        let expected = std::f64::consts::PI * (25.0 * 30.0 + 4.0 / 3.0 * 125.0);
        let v = c.volumes(2, TOTAL)[1];
        assert!((v / expected - 1.0).abs() < 0.03, "{v} au lieu de {expected}");
        assert_eq!((c.id_at([0.0, 4.0, 25.0]), c.id_at([0.0, 6.0, 25.0])), (1, 0));
    }

    #[test]
    fn stir_drags_colors_and_keeps_volumes() {
        let mut c = layers(&[1.0]);
        c.apply(&Edit::Pour { color: 1, at: [-15.0, 0.0], volume: 25_000.0, shape: PourShape::Column });
        let before = c.volumes(2, TOTAL);
        assert_eq!(c.id_at([12.0, 0.0, 40.0]), 0);
        let start = c.clone();
        c.apply(&Edit::Stir { radius: 4.0, depth: 0.5, points: vec![[-15.0, 0.0], [15.0, 0.0]] });
        assert_eq!(c.id_at([12.0, 0.0, 40.0]), 1, "la couleur suit le bâtonnet");
        assert_eq!(c.id_at([12.0, 0.0, 1.0]), 0, "le fond n'est pas touché");
        let after = c.volumes(2, TOTAL);
        assert!((after[1] / before[1] - 1.0).abs() < 0.03, "{before:?} {after:?}");

        // Plusieurs tours au ras de la paroi : le volume tient toujours.
        let turns: Vec<[f64; 2]> = (0..200).map(|i| { let a = i as f64 * 0.1; [28.0 * a.cos(), 28.0 * a.sin()] }).collect();
        let clock = std::time::Instant::now();
        c.apply(&Edit::Stir { radius: 4.0, depth: 1.0, points: turns });
        println!("bâtonnet, 3 tours : {:.0} ms", clock.elapsed().as_secs_f64() * 1e3);
        let after = c.volumes(2, TOTAL);
        assert!((after[1] / before[1] - 1.0).abs() < 0.05, "{before:?} {after:?}");
        assert!(start != c);
    }
}
