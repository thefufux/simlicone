//! Relie chaque point de la pièce aux particules voisines, donc à leurs origines.

use crate::pour::Tracer;
use simlicone_core::Contents;
use simlicone_geometry::{Cell, Mold, VoxelGrid};

/// Particules rangées par voxel du moule : celles du voxel `i` occupent
/// `starts[i]..starts[i + 1]`.
#[derive(Clone, Debug)]
pub struct SurfaceMap {
    pub dim: [usize; 3],
    pub origin: [f64; 3],
    pub dx: f64,
    pub starts: Vec<u32>,
    /// Position dans le moule (mm).
    pub positions: Vec<[f32; 3]>,
    /// Origine dans le contenant (mm).
    pub origins: Vec<[f32; 3]>,
}

/// Portée par défaut du vote entre voisines, en voxels.
pub const SMOOTHING: f64 = 0.7;

impl SurfaceMap {
    pub fn new(grid: &VoxelGrid, tracers: &[Tracer]) -> Self {
        let cell = |t: &Tracer| {
            let c = [0, 1, 2].map(|a| (((t.position[a] - grid.origin[a]) / grid.dx).max(0.0) as usize).min(grid.dim[a] - 1));
            grid.index(c[0], c[1], c[2])
        };
        let mut starts = vec![0u32; grid.cells.len() + 1];
        tracers.iter().for_each(|t| starts[cell(t) + 1] += 1);
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut next = starts.clone();
        let mut positions = vec![[0.0; 3]; tracers.len()];
        let mut origins = positions.clone();
        for t in tracers {
            let slot = &mut next[cell(t)];
            positions[*slot as usize] = t.position.map(|v| v as f32);
            origins[*slot as usize] = t.origin.map(|v| v as f32);
            *slot += 1;
        }
        Self { dim: grid.dim, origin: grid.origin, dx: grid.dx, starts, positions, origins }
    }

    /// Couleur d'origine de chaque particule.
    pub fn ids(&self, contents: &Contents) -> Vec<u32> {
        self.origins.iter().map(|o| contents.id_at(o.map(|v| v as f64)) as u32).collect()
    }

    /// Part des voxels de la cavité contenant du silicone.
    pub fn fill_ratio(&self, mold: &Mold) -> f64 {
        let cavity = (0..mold.grid.cells.len())
            .filter(|&i| mold.grid.cells[i] == Cell::Open && mold.grid.center(i)[2] < mold.height);
        let (mut full, mut total) = (0, 0);
        for i in cavity {
            total += 1;
            full += (self.starts[i + 1] > self.starts[i]) as usize;
        }
        full as f64 / total as f64
    }

    /// Couleur en un point (composantes linéaires), `None` si aucun silicone à proximité.
    /// Les voisines votent pour leur couleur, la part de chacune étant élevée au cube : le
    /// grain plus fin que la maille disparaît et les frontières restent nettes. On ne
    /// moyenne jamais les origines. Même calcul que `pattern` dans `scene.wgsl`.
    pub fn color(&self, p: [f64; 3], ids: &[u32], palette: &[[f32; 3]], smoothing: f64) -> Option<[f32; 3]> {
        let (mut votes, mut weight) = (vec![0.0f64; palette.len()], 0.0);
        self.voters(p, smoothing, |t, w| {
            votes[ids[t] as usize] += w;
            weight += w;
        });
        if weight < 1e-12 {
            return None;
        }
        votes.iter_mut().for_each(|v| *v = (*v / weight).powi(3));
        let total: f64 = votes.iter().sum();
        Some([0, 1, 2].map(|a| votes.iter().zip(palette).map(|(v, c)| (v / total) as f32 * c[a]).sum()))
    }

    /// Particules qui votent pour la couleur en `p`, avec leur poids.
    pub fn voters(&self, p: [f64; 3], smoothing: f64, mut vote: impl FnMut(usize, f64)) {
        let base = [0, 1, 2].map(|a| ((p[a] - self.origin[a]) / self.dx).floor() as i64);
        for n in 0..27 {
            let c = [base[0] + n % 3 - 1, base[1] + n / 3 % 3 - 1, base[2] + n / 9 - 1];
            if (0..3).any(|a| c[a] < 0 || c[a] >= self.dim[a] as i64) {
                continue;
            }
            let i = c[0] as usize + self.dim[0] * (c[1] as usize + self.dim[1] * c[2] as usize);
            for t in self.starts[i] as usize..self.starts[i + 1] as usize {
                let d2 = (0..3).map(|a| (self.positions[t][a] as f64 - p[a]).powi(2)).sum::<f64>() / (self.dx * self.dx);
                vote(t, (-d2 / (smoothing * smoothing)).exp());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simlicone_core::{Container, Layer};
    use simlicone_geometry::{Mesh, Up};

    #[test]
    fn colors_follow_origins() {
        let mold = Mold::from_mesh(&Mesh::example().oriented(Up::ZPlus), 3.0).unwrap();
        let cup = Container { top_diameter: 80.0, bottom_diameter: 80.0, height: 100.0 };
        // Moitié gauche issue du fond du gobelet, moitié droite de la surface.
        let mut tracers = Vec::new();
        for i in 0..mold.grid.cells.len() {
            let c = mold.grid.center(i);
            if mold.grid.cells[i] == Cell::Open && c[2] < mold.height {
                let origin = [0.0, 0.0, if c[0] < 0.0 { 5.0 } else { 45.0 }];
                tracers.push(Tracer { origin, position: c, exit_time: 0.0, section: [0.0; 2] });
            }
        }
        let map = SurfaceMap::new(&mold.grid, &tracers);
        assert_eq!(map.fill_ratio(&mold), 1.0);
        let layer = |color| Layer { color, parts: 1.0 };
        let full = cup.volume_below(50.0);
        let palette = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];

        let one = map.ids(&Contents::from_layers(&cup, &[layer(0)], full));
        assert!(one.iter().all(|&i| i == 0));
        let two = map.ids(&Contents::from_layers(&cup, &[layer(0), layer(1)], full));
        let left = map.color([-15.0, 0.0, 10.0], &two, &palette, SMOOTHING).unwrap();
        let right = map.color([15.0, 0.0, 10.0], &two, &palette, SMOOTHING).unwrap();
        assert!(left[0] > 0.99 && right[2] > 0.99, "{left:?} {right:?}");
        // Une particule isolée d'une autre couleur ne fait pas tache.
        let mut noisy = one.clone();
        let nearest = (0..noisy.len()).min_by_key(|&i| (0..3).map(|a| (map.positions[i][a] - [15.0, 0.0, 10.0][a]).powi(2)).sum::<f32>().to_bits()).unwrap();
        noisy[nearest] = 1;
        let p = map.positions[nearest].map(|v| v as f64 + 0.75);
        assert!(map.color(p, &noisy, &palette, 1.0).unwrap()[0] > 0.9);
        assert!(map.color([500.0, 0.0, 0.0], &two, &palette, SMOOTHING).is_none());
    }
}
