//! Contenu décrit point par point, sur une grille qui suit la forme du silicone.

use crate::Reduced;
use serde::{Deserialize, Serialize};

/// Grille en coordonnées réduites (voir `deposit`) : elle s'adapte au contenant et au volume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    pub dim: [usize; 3],
    /// Suites de cases de même couleur, en x puis y puis z.
    runs: Vec<(u8, u32)>,
}

/// Case d'une grille réduite contenant ce point.
pub fn reduced_cell((u, w): Reduced, dim: [usize; 3]) -> usize {
    let c = [(u[0] + 1.0) * 0.5, (u[1] + 1.0) * 0.5, w];
    let c = [0, 1, 2].map(|a| ((c[a] * dim[a] as f64) as usize).min(dim[a] - 1));
    c[0] + dim[0] * (c[1] + dim[1] * c[2])
}

impl Volume {
    /// Côté le plus fin accepté d'un fichier.
    const MAX_SIDE: usize = 256;

    pub fn new(dim: [usize; 3], ids: &[u8]) -> Self {
        assert_eq!(ids.len(), dim.iter().product());
        Self { dim, runs: ids.chunk_by(|a, b| a == b).map(|r| (r[0], r.len() as u32)).collect() }
    }

    pub fn ids(&self) -> Vec<u8> {
        self.runs.iter().flat_map(|&(c, n)| std::iter::repeat_n(c, n as usize)).collect()
    }

    pub fn uses(&self, color: u8) -> bool {
        self.runs.iter().any(|r| r.0 == color)
    }

    pub(crate) fn colors_mut(&mut self) -> impl Iterator<Item = &mut u8> {
        self.runs.iter_mut().map(|r| &mut r.0)
    }

    pub(crate) fn is_valid(&self, colors: usize) -> bool {
        self.dim.iter().all(|d| (1..=Self::MAX_SIDE).contains(d))
            && self.runs.iter().map(|r| r.1 as u64).sum::<u64>() == self.dim.iter().product::<usize>() as u64
            && self.runs.iter().all(|r| (r.0 as usize) < colors)
    }
}
