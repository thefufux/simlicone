//! Grilles de voxels décrivant le contenant et le moule.

mod mesh;
mod mold;

pub use mesh::{Mesh, Placement, Up};
pub use mold::Mold;

use simlicone_core::Container;
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Cell {
    /// Espace libre, que le silicone peut occuper.
    Open = 0,
    Solid = 1,
    /// Une particule qui entre ici quitte la simulation.
    Sink = 2,
}

/// Grille cartésienne. `origin` est le coin (mm) du voxel (0, 0, 0).
#[derive(Clone, Debug)]
pub struct VoxelGrid {
    pub dim: [usize; 3],
    pub dx: f64,
    pub origin: [f64; 3],
    pub cells: Vec<Cell>,
}

impl VoxelGrid {
    pub fn from_fn(
        dim: [usize; 3],
        dx: f64,
        origin: [f64; 3],
        f: impl Fn([f64; 3]) -> Cell,
    ) -> Self {
        let mut cells = Vec::with_capacity(dim[0] * dim[1] * dim[2]);
        for k in 0..dim[2] {
            for j in 0..dim[1] {
                for i in 0..dim[0] {
                    cells.push(f([
                        origin[0] + (i as f64 + 0.5) * dx,
                        origin[1] + (j as f64 + 0.5) * dx,
                        origin[2] + (k as f64 + 0.5) * dx,
                    ]));
                }
            }
        }
        Self { dim, dx, origin, cells }
    }

    pub fn index(&self, i: usize, j: usize, k: usize) -> usize {
        i + self.dim[0] * (j + self.dim[1] * k)
    }

    pub fn center(&self, idx: usize) -> [f64; 3] {
        let (i, rest) = (idx % self.dim[0], idx / self.dim[0]);
        let (j, k) = (rest % self.dim[1], rest / self.dim[1]);
        [
            self.origin[0] + (i as f64 + 0.5) * self.dx,
            self.origin[1] + (j as f64 + 0.5) * self.dx,
            self.origin[2] + (k as f64 + 0.5) * self.dx,
        ]
    }

    /// Ajoute `n` plans de voxels libres au-dessus des parois, sans déplacer le reste.
    pub fn raised(&self, n: usize) -> Self {
        let layer = self.dim[0] * self.dim[1];
        // Le dernier plan est le puits qui ferme le domaine ; on duplique un plan libre dessous.
        let at = layer * (self.dim[2] - 3);
        let mut cells = self.cells[..at].to_vec();
        for _ in 0..n {
            cells.extend_from_slice(&self.cells[at..at + layer]);
        }
        cells.extend_from_slice(&self.cells[at..]);
        Self { dim: [self.dim[0], self.dim[1], self.dim[2] + n], cells, ..*self }
    }

    pub fn cell_volume(&self) -> f64 {
        self.dx.powi(3)
    }
}

/// Contenant, axe z vers l'ouverture, avec une marge libre au-dessus du bord.
/// Ce qui passe le bord vers l'extérieur tombe dans un puits (`Sink`).
pub fn voxelize_container(c: &Container, dx: f64) -> VoxelGrid {
    let wall = 2.0 * dx;
    let r_out = 0.5 * c.top_diameter.max(c.bottom_diameter) + wall;
    let n = 2 * ((r_out / dx).ceil() as usize + 3);
    let nz = 3 + (c.height / dx).ceil() as usize + 8;
    let half = n as f64 * dx * 0.5;
    VoxelGrid::from_fn([n, n, nz], dx, [-half, -half, -3.0 * dx], |[x, y, z]| {
        let r = x.hypot(y);
        if z > c.height {
            let top = z > c.height + 6.0 * dx;
            if top || r > 0.5 * c.top_diameter + wall { Cell::Sink } else { Cell::Open }
        } else if z > 0.0 && r < c.radius_at(z) {
            Cell::Open
        } else {
            Cell::Solid
        }
    })
}

/// Perce le fond d'un contenant voxelisé : ce qui passe sous z = 0 quitte la simulation. Le trou
/// prend, du centre vers le bord, le nombre de voxels qui approche le mieux son aire.
pub fn pierce(grid: &mut VoxelGrid, diameter: f64) {
    let layer = grid.dim[0] * grid.dim[1];
    let mut below: Vec<(f64, usize)> = (2 * layer..3 * layer)
        .map(|i| {
            let c = grid.center(i);
            (((c[0].powi(2) + c[1].powi(2)) * 1e6).round(), i)
        })
        .collect();
    below.sort_by(|a, b| a.0.total_cmp(&b.0));
    let wanted = 0.25 * PI * diameter * diameter / (grid.dx * grid.dx);
    // Par couronnes entières, pour un trou symétrique.
    let mut taken = 0;
    while taken < below.len() {
        let ring = below[taken..].iter().take_while(|b| b.0 == below[taken].0).count();
        if taken > 0 && wanted - (taken as f64) < 0.5 * ring as f64 {
            break;
        }
        taken += ring;
    }
    below[..taken].iter().for_each(|b| grid.cells[b.1] = Cell::Sink);
}

/// Taille de grille d'un moule ouvert.
pub(crate) fn mold_dims(half_extent: [f64; 2], height: f64, dx: f64) -> [usize; 3] {
    let n = |h: f64| 2 * ((h / dx).ceil() as usize + 4);
    [n(half_extent[0]), n(half_extent[1]), 3 + (height / dx).ceil() as usize + 10]
}

/// Moule ouvert dont la cavité est décrite par `inside` sur [0, height].
/// Les parois de l'ouverture montent de 6 voxels au-dessus du bord : l'excédent se nivelle
/// au lieu de s'étaler. Au-delà, le silicone déborde.
pub fn voxelize_open_mold(
    half_extent: [f64; 2],
    height: f64,
    dx: f64,
    inside: impl Fn([f64; 3]) -> bool,
) -> VoxelGrid {
    let [nx, ny, nz] = mold_dims(half_extent, height, dx);
    let (hx, hy) = (nx as f64 * dx * 0.5, ny as f64 * dx * 0.5);
    // Dernier plan de voxels de la cavité : il dessine l'ouverture.
    let rim = ((height / dx - 0.5).ceil() - 1.0).max(0.0) * dx + 0.5 * dx;
    VoxelGrid::from_fn([nx, ny, nz], dx, [-hx, -hy, -3.0 * dx], |p| {
        if p[2] > height && p[2] < height + 6.0 * dx {
            if inside([p[0], p[1], rim]) { Cell::Open } else { Cell::Solid }
        } else if p[2] > height {
            let edge = hx - p[0].abs() < dx || hy - p[1].abs() < dx;
            if edge || p[2] > height + 9.0 * dx { Cell::Sink } else { Cell::Open }
        } else if p[2] > 0.0 && inside(p) {
            Cell::Open
        } else {
            Cell::Solid
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hole_area() {
        let c = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
        for (dx, limit) in [(2.1, 0.2), (1.2, 0.08)] {
            for d in [10.0, 15.0, 24.0] {
                let mut g = voxelize_container(&c, dx);
                let count = |g: &VoxelGrid| (0..g.cells.len()).filter(|&i| g.cells[i] == Cell::Sink && g.center(i)[2] < 0.0).count();
                assert_eq!(count(&g), 0);
                pierce(&mut g, d);
                let err = count(&g) as f64 * dx * dx / (0.25 * PI * d * d) - 1.0;
                assert!(err.abs() < limit, "trou de {d} mm, maille {dx} : aire fausse de {err:.2}");
            }
        }
    }

    #[test]
    fn container_voxel_volume() {
        let c = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
        let g = voxelize_container(&c, 1.5);
        let n = (0..g.cells.len())
            .filter(|&i| g.cells[i] == Cell::Open && g.center(i)[2] < c.height)
            .count();
        let err = n as f64 * g.cell_volume() / c.volume() - 1.0;
        assert!(err.abs() < 0.01, "erreur de volume {err}");
    }
}
