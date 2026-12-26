//! Types métier de Simlicone. Les longueurs sont en mm, les volumes en mm³
//! (1 ml = 1000 mm³), sauf mention contraire.

mod contents;
mod deposit;
mod design;
mod volume;

pub use contents::Contents;
pub use deposit::{Deposit, Reduced};
pub use volume::{Volume, reduced_cell};
pub use design::{Builder, Design, Edit, Layer, PourShape, Wish, added, layer_volumes, squeeze};

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// Accélération de la pesanteur, en m/s².
pub const GRAVITY: f64 = 9.81;

/// Contenant rond, éventuellement évasé (dimensions intérieures).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Container {
    pub top_diameter: f64,
    pub bottom_diameter: f64,
    pub height: f64,
}

impl Container {
    pub fn radius_at(&self, z: f64) -> f64 {
        let t = z / self.height;
        0.5 * (self.bottom_diameter + (self.top_diameter - self.bottom_diameter) * t)
    }

    /// Volume contenu sous la hauteur `z` (contenant droit).
    pub fn volume_below(&self, z: f64) -> f64 {
        let z = z.clamp(0.0, self.height);
        let (a, b) = (self.radius_at(0.0), self.radius_at(z));
        PI * z / 3.0 * (a * a + a * b + b * b)
    }

    pub fn volume(&self) -> f64 {
        self.volume_below(self.height)
    }

    /// Hauteur de remplissage pour un volume donné, `None` si ça déborde.
    pub fn fill_height(&self, volume: f64) -> Option<f64> {
        if !(0.0..=self.volume()).contains(&volume) {
            return None;
        }
        let (mut lo, mut hi) = (0.0, self.height);
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if self.volume_below(mid) < volume { lo = mid } else { hi = mid }
        }
        Some(0.5 * (lo + hi))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Silicone {
    pub viscosity_cps: f64,
    pub density_g_cm3: f64,
}

impl Silicone {
    /// Viscosité dynamique en Pa·s (1 cps = 1 mPa·s).
    pub fn dynamic_viscosity(&self) -> f64 {
        self.viscosity_cps * 1e-3
    }

    /// Viscosité cinématique en m²/s.
    pub fn kinematic_viscosity(&self) -> f64 {
        self.dynamic_viscosity() / (self.density_g_cm3 * 1000.0)
    }

    pub fn mass_g(&self, volume_mm3: f64) -> f64 {
        volume_mm3 * 1e-3 * self.density_g_cm3
    }
}

/// Façon de vider le contenant dans le moule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Method {
    /// Versé par le bord, en l'inclinant peu à peu.
    #[default]
    Tilt,
    /// Renversé d'un coup au-dessus du moule.
    Flip,
    /// Tenu droit, percé d'un trou au centre du fond.
    Hole,
}

/// Volume (mm³) encore dans le contenant après `time` secondes d'écoulement par un trou au fond.
/// Débit très visqueux à travers une paroi mince (Sampson), sortie à l'air libre : 2 a³ rho g h / (3 mu),
/// le double d'un trou noyé, qui freine aussi de l'autre côté. Ignore la couche mince qui reste sur le
/// fond à la fin.
pub fn left_above_hole(c: &Container, s: &Silicone, volume: f64, diameter: f64, time: f64) -> f64 {
    const STEPS: usize = 2000;
    let a = 0.5 * diameter;
    // mm³ . (1/s²) . mm . / (mm²/s) : la viscosité cinématique passe de m² à mm².
    let rate = 2.0 * a.powi(3) * GRAVITY * 1e3 / (3.0 * s.kinematic_viscosity() * 1e6);
    let dt = time / STEPS as f64;
    (0..STEPS).fold(volume, |v, _| (v - rate * c.fill_height(v).unwrap_or(c.height) * dt).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cylinder_and_cone_volumes() {
        let cyl = Container { top_diameter: 80.0, bottom_diameter: 80.0, height: 100.0 };
        assert!((cyl.volume() - PI * 1600.0 * 100.0).abs() < 1e-6);
        let cup = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
        let expected = PI * 100.0 / 3.0 * (900.0 + 1200.0 + 1600.0);
        assert!((cup.volume() - expected).abs() < 1e-6);
    }

    #[test]
    fn fill_height_inverts_volume() {
        let cup = Container { top_diameter: 80.0, bottom_diameter: 60.0, height: 100.0 };
        let z = cup.fill_height(200_000.0).unwrap();
        assert!((cup.volume_below(z) - 200_000.0).abs() < 1e-3);
        assert!(cup.fill_height(1e9).is_none());
    }

    #[test]
    fn units() {
        let s = Silicone { viscosity_cps: 5000.0, density_g_cm3: 1.25 };
        assert!((s.dynamic_viscosity() - 5.0).abs() < 1e-12);
        assert!((s.kinematic_viscosity() - 0.004).abs() < 1e-12);
        assert!((s.mass_g(200_000.0) - 250.0).abs() < 1e-9);
    }
}
