//! Moule ouvert déduit d'une pièce, avec les problèmes de coulée prévisibles.

use crate::{Cell, Mesh, VoxelGrid, mold_dims, voxelize_open_mold};
use std::collections::VecDeque;

#[derive(Clone, Debug)]
pub struct Mold {
    pub grid: VoxelGrid,
    /// Hauteur du bord du moule (mm).
    pub height: f64,
    /// Volume de la cavité telle que simulée (mm³).
    pub cavity: f64,
    /// Part de la cavité où l'air resterait coincé.
    pub trapped: f64,
    /// Part de la cavité sans aucun passage depuis l'ouverture.
    pub unreachable: f64,
    /// Point de l'ouverture le plus éloigné des bords, et cette distance (mm).
    pub target: [f64; 2],
    pub opening_radius: f64,
    /// Colonnes de voxels où la surface de la pièce n'est pas fermée.
    pub broken_columns: usize,
}

/// Traversées de la surface par chaque verticale : (altitude, sens).
fn crossings(mesh: &Mesh, dim: [usize; 3], dx: f64) -> Vec<Vec<(f64, i32)>> {
    let mut columns = vec![Vec::new(); dim[0] * dim[1]];
    let half = [dim[0] as f64 * dx * 0.5, dim[1] as f64 * dx * 0.5];
    // Léger décalage : évite de passer exactement par une arête ou un sommet.
    let shift = [dx * 1.234e-4, dx * 2.718e-4];
    for t in &mesh.triangles {
        let [a, b, c] = t.map(|i| mesh.vertices[i as usize]);
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area == 0.0 {
            continue;
        }
        let range = |k: usize| {
            let lo = a[k].min(b[k]).min(c[k]);
            let hi = a[k].max(b[k]).max(c[k]);
            let first = ((lo + half[k]) / dx - 1.0).floor().max(0.0) as usize;
            let last = ((hi + half[k]) / dx + 1.0).ceil().max(0.0) as usize;
            first..last.min(dim[k])
        };
        for j in range(1) {
            for i in range(0) {
                let x = (i as f64 + 0.5) * dx - half[0] + shift[0];
                let y = (j as f64 + 0.5) * dx - half[1] + shift[1];
                let edge = |p: [f64; 3], q: [f64; 3]| ((q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])) / area;
                let (u, v, w) = (edge(b, c), edge(c, a), edge(a, b));
                if u >= 0.0 && v >= 0.0 && w >= 0.0 {
                    columns[i + dim[0] * j].push((u * a[2] + v * b[2] + w * c[2], area.signum() as i32));
                }
            }
        }
    }
    columns.iter_mut().for_each(|c| c.sort_by(|a, b| a.0.total_cmp(&b.0)));
    columns
}

impl Mold {
    /// `mesh` doit être orienté : base à z = 0 et centré (`Mesh::oriented`). La maille est
    /// ajustée de quelques pourcents pour que le bord tombe entre deux voxels : sinon la cavité
    /// serait trop haute ou trop basse d'une fraction de voxel.
    pub fn from_mesh(mesh: &Mesh, dx: f64) -> Result<Self, String> {
        let (_, hi) = mesh.bounds();
        let height = hi[2];
        let dx = if height > dx { height / (height / dx).round() } else { dx };
        let dim = mold_dims([hi[0], hi[1]], height, dx);
        if dim.iter().product::<usize>() > 8_000_000 {
            return Err("la pièce est trop étendue pour cette finesse : choisis une qualité plus basse".into());
        }
        let columns = crossings(mesh, dim, dx);
        let broken_columns = columns.iter().filter(|c| c.iter().map(|x| x.1).sum::<i32>() != 0).count();
        let half = [dim[0] as f64 * dx * 0.5, dim[1] as f64 * dx * 0.5];
        let grid = voxelize_open_mold([hi[0], hi[1]], height, dx, |p| {
            let i = ((p[0] + half[0]) / dx) as usize;
            let j = ((p[1] + half[1]) / dx) as usize;
            columns[i + dim[0] * j].iter().take_while(|c| c.0 < p[2]).map(|c| c.1).sum::<i32>() != 0
        });

        let cavity_cells: Vec<usize> =
            (0..grid.cells.len()).filter(|&i| grid.cells[i] == Cell::Open && grid.center(i)[2] < height).collect();
        if cavity_cells.is_empty() {
            return Err("la pièce est trop fine pour cette finesse de calcul".into());
        }
        let layer = dim[0] * dim[1];
        let rim: Vec<usize> = cavity_cells.iter().copied().filter(|&i| grid.center(i + layer)[2] >= height).collect();
        // L'air s'échappe d'un voxel si un chemin mène à l'ouverture sans jamais redescendre.
        let steps = [1, -1, dim[0] as isize, -(dim[0] as isize), -(layer as isize), layer as isize];
        let flood = |steps: &[isize]| {
            let mut seen = vec![false; grid.cells.len()];
            let mut queue: VecDeque<usize> = rim.iter().copied().collect();
            rim.iter().for_each(|&i| seen[i] = true);
            let mut n = 0;
            while let Some(i) = queue.pop_front() {
                n += 1;
                for s in steps {
                    let k = i.wrapping_add_signed(*s);
                    if !seen[k] && grid.cells[k] == Cell::Open && grid.center(k)[2] < height {
                        seen[k] = true;
                        queue.push_back(k);
                    }
                }
            }
            n
        };
        let (vented, reached) = (flood(&steps[..5]), flood(&steps));
        let total = cavity_cells.len() as f64;

        let (target, opening_radius) = widest_point(&grid, &rim);
        Ok(Mold {
            cavity: total * grid.cell_volume(),
            trapped: (reached - vented) as f64 / total,
            unreachable: (cavity_cells.len() - reached) as f64 / total,
            target,
            opening_radius,
            broken_columns,
            height,
            grid,
        })
    }

    /// Distance du point au bord de l'ouverture (mm), 0 s'il est en dehors.
    pub fn clearance(&self, p: [f64; 2]) -> f64 {
        let g = &self.grid;
        let k = (0..g.dim[2]).rev().find(|&k| g.center(g.index(0, 0, k))[2] < self.height).unwrap_or(0);
        let inside = (0..2).all(|a| (0.0..g.dim[a] as f64 * g.dx).contains(&(p[a] - g.origin[a])));
        let cell = [0, 1].map(|a| ((p[a] - g.origin[a]) / g.dx) as usize);
        if !inside || g.cells[g.index(cell[0], cell[1], k)] != Cell::Open {
            return 0.0;
        }
        let mut best = f64::MAX;
        for j in 0..g.dim[1] {
            for i in 0..g.dim[0] {
                let idx = g.index(i, j, k);
                if g.cells[idx] == Cell::Solid {
                    let c = g.center(idx);
                    best = best.min((c[0] - p[0]).hypot(c[1] - p[1]));
                }
            }
        }
        (best - 0.5 * g.dx).max(0.0)
    }
}

/// Voxel de l'ouverture le plus loin du bord (distance au plus proche voxel plein).
fn widest_point(grid: &VoxelGrid, rim: &[usize]) -> ([f64; 2], f64) {
    let (nx, layer) = (grid.dim[0], grid.dim[0] * grid.dim[1]);
    let Some(&first) = rim.first() else { return ([0.0; 2], 0.0) };
    let base = first / layer * layer;
    // Seuls les voxels pleins en bordure de l'ouverture peuvent être les plus proches.
    let edge: Vec<[f64; 3]> = (base..base + layer)
        .filter(|&i| grid.cells[i] == Cell::Solid)
        .filter(|&i| {
            let (x, y) = (i % nx, (i - base) / nx);
            let near = [(x > 0, i.wrapping_sub(1)), (x + 1 < nx, i + 1), (y > 0, i.wrapping_sub(nx)), (y + 1 < grid.dim[1], i + nx)];
            near.iter().any(|&(ok, k)| ok && grid.cells[k] == Cell::Open)
        })
        .map(|i| grid.center(i))
        .collect();
    let mut best = ([0.0; 2], -1.0, f64::MAX);
    for &i in rim {
        let c = grid.center(i);
        let d = edge.iter().map(|e| (e[0] - c[0]).hypot(e[1] - c[1])).fold(f64::MAX, f64::min) - 0.5 * grid.dx;
        // À distance égale, on préfère le point le plus central.
        let central = c[0].hypot(c[1]);
        if d > best.1 + 1e-9 || (d > best.1 - 1e-9 && central < best.2) {
            best = ([c[0], c[1]], d, central);
        }
    }
    (best.0, best.1.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Up;

    #[test]
    fn rim_falls_between_voxels() {
        for dx in [1.1, 1.6, 2.3] {
            let m = Mold::from_mesh(&Mesh::example().oriented(Up::ZPlus), dx).unwrap();
            assert!((m.grid.dx / dx - 1.0).abs() < 0.1);
            let layers = m.height / m.grid.dx;
            assert!((layers - layers.round()).abs() < 1e-9);
        }
    }

    /// Boîte fermée, coins opposés donnés.
    fn cuboid(m: &mut Mesh, lo: [f64; 3], hi: [f64; 3]) {
        let b = m.vertices.len() as u32;
        m.vertices.extend((0..8).map(|n| [n & 1, n >> 1 & 1, n >> 2].iter().enumerate().map(|(a, &s)| if s == 1 { hi[a] } else { lo[a] }).collect::<Vec<_>>().try_into().unwrap()).collect::<Vec<[f64; 3]>>());
        for q in [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]] {
            m.triangles.extend([[b + q[0], b + q[1], b + q[2]], [b + q[0], b + q[2], b + q[3]]]);
        }
    }

    #[test]
    fn example_mold_matches_mesh() {
        let mesh = Mesh::example().oriented(Up::ZPlus);
        let mold = Mold::from_mesh(&mesh, 1.5).unwrap();
        assert!((mold.cavity / mesh.volume() - 1.0).abs() < 0.03, "{} / {}", mold.cavity, mesh.volume());
        assert_eq!((mold.trapped, mold.unreachable, mold.broken_columns), (0.0, 0.0, 0));
        assert!(mold.opening_radius > 25.0 && mold.target[0].hypot(mold.target[1]) < 5.0);
        assert!((mold.clearance(mold.target) - mold.opening_radius).abs() < 1e-6);
        assert_eq!((mold.clearance([1000.0, 0.0]), mold.clearance([46.0, 0.0])), (0.0, 0.0));
    }

    #[test]
    fn detects_trapped_air_and_overlaps() {
        // Un puits étroit débouche dans une chambre plus large, dont le plafond retient l'air.
        let mut m = Mesh::default();
        cuboid(&mut m, [-20.0, -20.0, 0.0], [20.0, 20.0, 20.0]);
        cuboid(&mut m, [-8.0, -8.0, 10.0], [8.0, 8.0, 40.0]);
        let mold = Mold::from_mesh(&m.oriented(Up::ZPlus), 2.0).unwrap();
        // Les deux boîtes se chevauchent : la cavité est leur réunion.
        let union = 40.0 * 40.0 * 20.0 + 16.0 * 16.0 * 20.0;
        assert!((mold.cavity / union - 1.0).abs() < 0.02, "{}", mold.cavity);
        // Le plafond est plat : l'air glisse latéralement jusqu'au puits.
        assert_eq!(mold.trapped, 0.0);

        // Retournée, avec une seconde colonne qui n'atteint pas l'ouverture.
        cuboid(&mut m, [12.0, -8.0, 10.0], [18.0, 8.0, 32.0]);
        let mold = Mold::from_mesh(&m.oriented(Up::ZPlus), 2.0).unwrap();
        assert!(mold.trapped > 0.02 && mold.unreachable == 0.0, "{}", mold.trapped);
    }

    #[test]
    fn reports_open_surface() {
        let mut m = Mesh::example();
        m.triangles.truncate(m.triangles.len() - 60);
        assert!(m.open_edges() > 0);
        assert!(Mold::from_mesh(&m.oriented(Up::ZPlus), 2.0).unwrap().broken_columns > 0);
    }
}
