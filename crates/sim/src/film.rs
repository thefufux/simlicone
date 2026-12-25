//! Images enregistrées pendant la coulée, pour la rejouer : vidage du gobelet, puis remplissage
//! du moule. Le filet n'est pas simulé ; on garde de quoi le dessiner entre les deux.

use crate::Particle;
use simlicone_core::{Container, Method};
use simlicone_geometry::VoxelGrid;

/// Taille maximale des images d'une piste en mémoire (octets) : au-delà, on enregistre moins souvent.
const BUDGET: f64 = 6e8;
/// Cotes réservées : particule encore dans le filet, ou sortie du domaine.
const FLYING: u16 = u16::MAX;
const GONE: u16 = u16::MAX - 1;
/// Instant de sortie d'une particule qui reste dans le gobelet.
const NEVER: f32 = 1e30;

/// Positions successives d'un ensemble de particules, chacune gardant son rang.
#[derive(Clone, Debug)]
pub struct Track {
    /// Point (mm) et instant (s) où chaque particule quitte le gobelet. Repère du gobelet pour
    /// la piste du gobelet ; écart au bec, moule droit, pour celle du moule.
    pub leave: Vec<[f32; 4]>,
    /// Coin du domaine (mm) et taille d'un pas de position (mm).
    pub corner: [f32; 3],
    pub step: f32,
    pub dx: f32,
    /// Instant de chaque image (s).
    pub times: Vec<f32>,
    frames: Vec<Vec<[u16; 3]>>,
    interval: f64,
}

impl Track {
    pub fn new(grid: &VoxelGrid, particles: &[Particle], duration: f64, rate: f64) -> Self {
        let size = grid.dim.into_iter().max().unwrap() as f64 * grid.dx;
        let frame = std::mem::size_of::<[u16; 3]>() * particles.len();
        let mut track = Self {
            leave: vec![[0.0, 0.0, 0.0, NEVER]; particles.len()],
            corner: grid.origin.map(|v| v as f32),
            step: (size / (GONE - 1) as f64) as f32,
            dx: grid.dx as f32,
            times: Vec::new(),
            frames: Vec::new(),
            interval: (1.0 / rate).max(duration * frame as f64 / BUDGET),
        };
        track.push(0.0, particles);
        track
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

    pub fn duration(&self) -> f32 {
        self.times.last().copied().unwrap_or(0.0)
    }

    /// Images encadrant l'instant `t`.
    pub fn around(&self, t: f32) -> [usize; 2] {
        let last = self.times.len() - 1;
        let b = self.times.partition_point(|&x| x <= t).clamp(1.min(last), last);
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

#[derive(Clone, Debug)]
pub struct Film {
    pub cup: Track,
    pub mold: Track,
    /// Origine dans le contenant de chaque particule du gobelet (mm).
    pub origins: Vec<[f32; 3]>,
    /// Rang dans le gobelet de chaque particule du moule.
    pub from: Vec<u32>,
    pub container: Container,
    /// Point du gobelet (x, z, dans son repère) tenu à l'aplomb du point visé.
    pub pivot: [f64; 2],
    pub method: Method,
    /// Diamètre du trou au fond (mm), 0 sinon.
    pub hole: f64,
    /// Inclinaison du gobelet (rad) à chaque image de `cup`.
    pub tilts: Vec<f32>,
    /// Hauteur de ce point au-dessus du bord du moule, et point visé (mm).
    pub fall_height: f32,
    pub axis: [f32; 2],
    /// Vitesse du filet à l'arrivée (mm/s).
    pub speed: f32,
    /// Par particule du moule : vrai rayon du filet, rapporté à celui du calcul (0 : elle tombe droit
    /// vers son point de chute, sans filet), et vitesse vers le bas à la sortie (mm/s).
    pub slim: Vec<[f32; 2]>,
}

/// Point du gobelet (x, z, dans son repère) tenu à l'aplomb du point visé : le bec, côté +x, le
/// centre de l'ouverture ou le trou.
pub fn pivot(c: &Container, method: Method) -> [f64; 2] {
    match method {
        Method::Tilt => [0.5 * c.top_diameter, c.height],
        Method::Flip => [0.0, c.height],
        Method::Hole => [0.0, 0.0],
    }
}

/// Hauteur du pivot au-dessus de la hauteur de chute (mm). On soulève le gobelet en le retournant :
/// c'est son point le plus bas qui reste à cette hauteur.
pub fn lift(c: &Container, method: Method, tilt: f64) -> f64 {
    if method != Method::Flip {
        return 0.0;
    }
    let (s, co) = tilt.sin_cos();
    let low = |r: f64, z: f64| (z - c.height) * co - r * s.abs();
    -low(0.5 * c.top_diameter, c.height).min(low(0.5 * c.bottom_diameter, 0.0))
}

/// Du repère du gobelet à celui de la pièce, gobelet incliné de `tilt` autour de `pivot`, mis à l'origine.
pub fn tilted([lx, lz]: [f64; 2], tilt: f64, p: [f64; 3]) -> [f64; 3] {
    let (s, co) = tilt.sin_cos();
    let (x, z) = (p[0] - lx, p[2] - lz);
    [x * co + z * s, p[1], z * co - x * s]
}

impl Film {
    pub fn duration(&self) -> f32 {
        self.mold.duration()
    }

    /// Le premier silicone quitte le gobelet peu après cet instant.
    pub fn first_drop(&self) -> f32 {
        let first = self.mold.leave.iter().map(|l| l[3]).fold(f32::MAX, f32::min);
        (first - 0.2).clamp(0.0, self.duration())
    }

    /// Inclinaison du gobelet à l'instant `t` ; `None` une fois le gobelet retiré.
    pub fn tilt(&self, t: f32) -> Option<f32> {
        if t > self.cup.duration() {
            return None;
        }
        let [a, b] = self.cup.around(t);
        let (ta, tb) = (self.cup.times[a], self.cup.times[b]);
        let f = ((t - ta) / (tb - ta).max(1e-3)).clamp(0.0, 1.0);
        Some(self.tilts[a] + (self.tilts[b] - self.tilts[a]) * f)
    }

    pub fn bytes(&self) -> usize {
        self.cup.bytes() + self.mold.bytes()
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
        let mut track = Track::new(&grid, &parts, 10.0, 5.0);
        for t in [0.2, 0.4] {
            assert!(!track.due(t - 0.1) && track.due(t));
            track.push(t, &parts);
        }
        assert_eq!((track.around(0.0), track.around(0.3), track.around(9.0)), ([0, 1], [1, 2], [1, 2]));
        let p = track.packed(1);
        let mm = |v: u32, a: usize| track.corner[a] + v as f32 * track.step;
        assert!((mm(p[0][0] & 0xffff, 0) - (-7.5 + 1.25 * 1.5)).abs() < 1e-3);
        assert!((mm(p[0][0] >> 16, 1) - (-15.0 + 19.5 * 1.5)).abs() < 1e-3);
        assert!((mm(p[0][1], 2) - 28.5 * 1.5).abs() < 1e-3);
        assert_eq!((p[1][1], p[2][1]), (0xffff, 0xfffe));
    }

    #[test]
    fn flipped_cup_never_goes_below_its_height() {
        let c = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
        let hold = pivot(&c, Method::Flip);
        for i in 0..=60 {
            let tilt = std::f64::consts::PI * i as f64 / 60.0;
            let corners = [[40.0, 0.0, 100.0], [-40.0, 0.0, 100.0], [30.0, 0.0, 0.0], [-30.0, 0.0, 0.0]];
            let low = corners.map(|p| tilted(hold, tilt, p)[2]).into_iter().fold(f64::MAX, f64::min);
            assert!((low + lift(&c, Method::Flip, tilt)).abs() < 1e-9);
        }
    }

    #[test]
    fn cup_turns_around_its_lip() {
        let c = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
        let lip = pivot(&c, Method::Tilt);
        let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-9);
        for tilt in [0.0, 1.0, 2.3] {
            assert!(near(tilted(lip, tilt, [40.0, 0.0, 100.0]), [0.0; 3]));
        }
        // Couché à 90°, le fond part à l'opposé du sens de versement.
        assert!(near(tilted(lip, std::f64::consts::FRAC_PI_2, [40.0, 5.0, 0.0]), [-100.0, 5.0, 0.0]));
    }
}
