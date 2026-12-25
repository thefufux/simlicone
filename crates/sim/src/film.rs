//! Images enregistrées pendant le remplissage du moule, pour rejouer la coulée.

use crate::Particle;
use simlicone_geometry::VoxelGrid;

/// Taille maximale des images en mémoire (octets) : au-delà, on enregistre moins souvent.
const BUDGET: f64 = 1e9;
/// Cote réservée : particule encore dans le filet, ou sortie du moule.
const FLYING: u16 = u16::MAX;
const GONE: u16 = u16::MAX - 1;

/// Ce qu'il faut pour dessiner le filet, que le solveur ne simule pas.
#[derive(Clone, Debug)]
pub struct Jet {
    /// Par particule : vrai rayon du filet, rapporté à celui du calcul.
    pub slim: Vec<f32>,
    /// Point visé (mm).
    pub axis: [f32; 2],
    /// Vitesse à l'arrivée, vers le bas (mm/s).
    pub speed: f32,
    /// Précision des instants de sortie du gobelet (s).
    pub spread: f32,
}

/// Positions successives des particules sorties du gobelet. Chacune garde son rang.
#[derive(Clone, Debug)]
pub struct Film {
    /// Origine dans le contenant (mm).
    pub origins: Vec<[f32; 3]>,
    /// Instant de passage à la hauteur `top` (s).
    pub release: Vec<f32>,
    /// Hauteur du filet à cet instant (mm).
    pub top: f32,
    pub jet: Jet,
    /// Coin du domaine (mm) et taille d'un pas de position (mm).
    pub corner: [f32; 3],
    pub step: f32,
    pub dx: f32,
    /// Instant de chaque image (s).
    pub times: Vec<f32>,
    frames: Vec<Vec<[u16; 3]>>,
    interval: f64,
}

impl Film {
    pub fn new(grid: &VoxelGrid, falling: &[Particle], origins: Vec<[f32; 3]>, jet: Jet, duration: f64, rate: f64) -> Self {
        let size = grid.dim.into_iter().max().unwrap() as f64 * grid.dx;
        let frame = std::mem::size_of_val(&[[0u16; 3]]) * falling.len();
        Self {
            origins,
            release: falling.iter().map(|p| p.state).collect(),
            top: falling.first().map_or(0.0, |p| (grid.origin[2] + p.pos[2] as f64 * grid.dx) as f32),
            jet,
            corner: grid.origin.map(|v| v as f32),
            step: (size / (GONE - 1) as f64) as f32,
            dx: grid.dx as f32,
            times: Vec::new(),
            frames: Vec::new(),
            interval: (1.0 / rate).max(duration * frame as f64 / BUDGET),
        }
    }

    /// Vrai s'il est temps d'enregistrer une nouvelle image.
    pub fn due(&self, time: f64) -> bool {
        time + 1e-6 >= self.times.len() as f64 * self.interval
    }

    pub fn push(&mut self, time: f64, particles: &[Particle]) {
        let scale = self.dx / self.step;
        let frame = particles.iter().map(|p| {
            let [x, y, z] = p.pos.map(|v| (v * scale).round().clamp(0.0, (GONE - 1) as f32) as u16);
            [x, y, if p.state > 0.0 { FLYING } else if p.state < 0.0 { GONE } else { z }]
        });
        self.frames.push(frame.collect());
        self.times.push(time as f32);
    }

    /// Le premier silicone quitte le gobelet peu après cet instant.
    pub fn start(&self) -> f32 {
        let first = self.release.iter().copied().fold(f32::MAX, f32::min);
        (first - 0.3).clamp(0.0, self.duration())
    }

    pub fn duration(&self) -> f32 {
        self.times.last().copied().unwrap_or(0.0)
    }

    /// Images encadrant l'instant `t`.
    pub fn around(&self, t: f32) -> [usize; 2] {
        let b = self.times.partition_point(|&x| x <= t).clamp(1.min(self.times.len() - 1), self.times.len() - 1);
        [b.saturating_sub(1), b]
    }

    /// Image au format du GPU : x et y sur 16 bits, puis z.
    pub fn packed(&self, i: usize) -> Vec<[u32; 2]> {
        self.frames[i].iter().map(|p| [p[0] as u32 | (p[1] as u32) << 16, p[2] as u32]).collect()
    }

    pub fn bytes(&self) -> usize {
        self.frames.iter().map(|f| std::mem::size_of_val(&f[..])).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simlicone_geometry::Cell;

    #[test]
    fn frames_keep_positions_and_states() {
        let grid = VoxelGrid::from_fn([10, 20, 30], 1.5, [-7.5, -15.0, 0.0], |_| Cell::Open);
        let mut parts = vec![Particle::at_rest([1.25, 19.5, 28.5]); 3];
        parts[1].state = 2.0;
        parts[2].state = -1.0;
        let mut film = Film::new(&grid, &parts, vec![[0.0; 3]; 3], Jet { slim: vec![1.0; 3], axis: [0.0; 2], speed: 1000.0, spread: 0.005 }, 10.0, 5.0);
        for t in [0.0, 0.2, 0.4] {
            assert!(film.due(t));
            film.push(t, &parts);
            assert!(!film.due(t + 0.1));
        }
        assert_eq!((film.around(0.0), film.around(0.3), film.around(9.0)), ([0, 1], [1, 2], [1, 2]));
        let p = film.packed(1);
        let mm = |v: u32, a: usize| film.corner[a] + v as f32 * film.step;
        assert!((mm(p[0][0] & 0xffff, 0) - (-7.5 + 1.25 * 1.5)).abs() < 1e-3);
        assert!((mm(p[0][0] >> 16, 1) - (-15.0 + 19.5 * 1.5)).abs() < 1e-3);
        assert!((mm(p[0][1], 2) - 28.5 * 1.5).abs() < 1e-3);
        assert_eq!((p[1][1], p[2][1]), (0xffff, 0xfffe));
    }
}
