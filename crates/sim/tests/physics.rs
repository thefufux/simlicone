//! Comparaison du solveur à des écoulements dont la solution est connue.

use simlicone_geometry::{Cell, VoxelGrid};
use simlicone_sim::{Gpu, Particle, Solver, SolverConfig, fill};

const NU: f64 = 0.005;
const G: f64 = 9.81;

fn config(dt: f64, periodic_x: bool) -> SolverConfig {
    SolverConfig { dt, viscosity: NU, viscosity_iters: None, pressure_iters: 40, density_rate: 10.0, periodic_x }
}

/// Canal périodique en x et y large, parois en z, `open_top` pour une surface libre.
/// Périodique en x seulement : y est assez large pour que le centre soit bidimensionnel.
fn channel(layers: usize, open_top: bool) -> VoxelGrid {
    let ny = 10 * layers + 2;
    let nz = layers + if open_top { 6 } else { 2 };
    VoxelGrid::from_fn([8, ny, nz], 1.0, [0.0; 3], |[_, y, z]| {
        let wall = y < 1.0 || y > ny as f64 - 1.0 || z < 1.0 || (!open_top && z > nz as f64 - 1.0);
        if wall { Cell::Solid } else { Cell::Open }
    })
}

/// Profil de vitesse moyen (m/s) au centre du canal, par couche de voxels.
fn profile(parts: &[Particle], grid: &VoxelGrid, layers: usize) -> Vec<f64> {
    let mid = grid.dim[1] as f32 * 0.5;
    (0..layers)
        .map(|k| {
            let v: Vec<f64> = parts
                .iter()
                .filter(|p| (p.pos[1] - mid).abs() < 4.0 && p.pos[2].floor() as usize == k + 1)
                .map(|p| p.velocity()[0] as f64 * grid.dx * 1e-3)
                .collect();
            v.iter().sum::<f64>() / v.len() as f64
        })
        .collect()
}

#[test]
fn poiseuille_between_plates() {
    let gpu = Gpu::new().unwrap();
    let layers = 8;
    let grid = channel(layers, false);
    let mut s = Solver::new(&gpu, &grid, &fill(&grid, |_| true), config(0.002, true));
    let gx = 0.5;
    s.advance(&vec![[gx, 0.0, 0.0]; 100]);
    let h = layers as f64 * 1e-3;
    let peak = gx * h * h / (8.0 * NU);
    for (k, v) in profile(&s.particles(), &grid, layers).iter().enumerate() {
        let z = (k as f64 + 0.5) * 1e-3;
        let exact = gx / (2.0 * NU) * z * (h - z);
        println!("couche {k}: {v:.6} exact {exact:.6}");
        assert!((v - exact).abs() < 0.05 * peak, "couche {k}: {v} au lieu de {exact}");
    }
}

#[test]
fn film_on_inclined_plane() {
    let gpu = Gpu::new().unwrap();
    let layers = 8;
    let grid = channel(layers, true);
    let parts = fill(&grid, |c| c[2] < 1.0 + layers as f64);
    let mut s = Solver::new(&gpu, &grid, &parts, config(0.002, true));
    let gx = 0.05 * G;
    s.advance(&vec![[gx, 0.0, -G]; 200]);
    let h = layers as f64 * 1e-3;
    let peak = gx * h * h / (2.0 * NU);
    for (k, v) in profile(&s.particles(), &grid, layers).iter().enumerate() {
        let z = (k as f64 + 0.5) * 1e-3;
        let exact = gx / NU * (h * z - 0.5 * z * z);
        println!("couche {k}: {v:.6} exact {exact:.6}");
        assert!((v - exact).abs() < 0.08 * peak, "couche {k}: {v} au lieu de {exact}");
    }
}

/// Le silicone adhère : tout près du fond, une particule avance en proportion de sa hauteur.
#[test]
fn particles_stick_to_walls() {
    let gpu = Gpu::new().unwrap();
    let layers = 8;
    let grid = channel(layers, true);
    let parts = fill(&grid, |c| c[2] < 1.0 + layers as f64);
    let mut s = Solver::new(&gpu, &grid, &parts, config(0.002, true));
    let gx = 0.05 * G;
    s.advance(&vec![[gx, 0.0, -G]; 100]);
    let before = s.particles();
    s.advance(&[[gx, 0.0, -G]; 5]);
    let (h, mid) = (layers as f64, grid.dim[1] as f32 * 0.5);
    let (mut moved, mut expected) = (0.0, 0.0);
    for (a, b) in before.iter().zip(&s.particles()) {
        let z = a.pos[2] as f64 - 1.0;
        if z < 0.35 && (a.pos[1] - mid).abs() < 4.0 {
            moved += (b.pos[0] - a.pos[0]).rem_euclid(grid.dim[0] as f32) as f64;
            expected += gx / NU * (h * z - 0.5 * z * z) * 1e-3 * 0.01;
        }
    }
    println!("déplacement {moved:.3} voxels, exact {expected:.3}");
    assert!((moved / expected - 1.0).abs() < 0.1, "{moved} au lieu de {expected}");
}

#[test]
fn fluid_at_rest_stays_at_rest() {
    let gpu = Gpu::new().unwrap();
    let grid = VoxelGrid::from_fn([22, 22, 26], 2.0, [0.0; 3], |[x, y, z]| {
        let wall = x < 2.0 || x > 42.0 || y < 2.0 || y > 42.0 || z < 2.0 || z > 50.0;
        if wall { Cell::Solid } else { Cell::Open }
    });
    let start = fill(&grid, |c| c[2] < 34.0);
    let mut s = Solver::new(&gpu, &grid, &start, config(0.005, false));
    s.advance(&vec![[0.0, 0.0, -G]; 400]);
    let end = s.particles();
    let shift = start.iter().zip(&end).map(|(a, b)| {
        (0..3).map(|i| (a.pos[i] - b.pos[i]).powi(2)).sum::<f32>().sqrt()
    });
    let mean = shift.sum::<f32>() / end.len() as f32;
    println!("déplacement moyen en 2 s : {mean:.4} voxel");
    assert!(mean < 0.25, "le fluide au repos dérive de {mean} voxel");
}
