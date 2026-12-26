//! Calcul de la coulée en arrière-plan.

use crate::project::{Balance, Outcome};
use simlicone_core::{Design, Volume, Wish};
use simlicone_geometry::Mold;
use simlicone_sim::{Gpu, film::Film, pour, recipe::{self, Links, Recipe}, surface::SurfaceMap};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::time::Instant;

pub struct Finished {
    pub map: SurfaceMap,
    pub balance: Balance,
    pub film: Option<Film>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Goal {
    /// Couches et versements, avec ce nombre de versements au plus.
    Recipe(usize),
    Exact,
}

pub enum Found {
    Recipe(Recipe),
    Exact(Volume),
}

/// Recherche d'un contenu, sans refaire la coulée.
pub struct Search {
    receiver: mpsc::Receiver<Option<Found>>,
    /// Ce que la recherche a pris pour but : une réponse à un autre souhait est à jeter.
    pub wish: Vec<Wish>,
    pub colors: usize,
}

impl Search {
    pub fn start(outcome: &Outcome, links: Arc<Links>, wished: Vec<Option<u8>>, design: &Design, goal: Goal, wake: impl Fn() + Send + 'static) -> Self {
        let (sender, receiver) = mpsc::channel();
        let (map, container, total) = (outcome.map.clone(), outcome.settings.container, outcome.contents_total);
        std::thread::spawn(move || {
            let _ = sender.send(match goal {
                Goal::Recipe(pours) => recipe::find(&map, &links, &wished, &container, total, pours).map(Found::Recipe),
                Goal::Exact => recipe::exact(&map, &links, &wished, &container, total).map(Found::Exact),
            });
            wake();
        });
        Self { receiver, wish: design.wish.clone(), colors: design.colors.len() }
    }

    pub fn poll(&self) -> Option<Result<Found, String>> {
        match self.receiver.try_recv() {
            Ok(Some(r)) => Some(Ok(r)),
            Ok(None) => Some(Err("aucun silicone n'atteint la zone peinte".into())),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("la recherche s'est arrêtée de façon inattendue".into())),
        }
    }
}

pub struct Job {
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    receiver: mpsc::Receiver<Result<Finished, String>>,
    pub started: Instant,
}

impl Job {
    pub fn start(cfg: pour::PourConfig, mold: Arc<Mold>, wake: impl Fn() + Send + 'static) -> Self {
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let started = Instant::now();
        let (p, c) = (progress.clone(), cancel.clone());
        std::thread::spawn(move || {
            let result = Gpu::new().and_then(|gpu| {
                let r = pour::simulate(&gpu, &cfg, &mold.grid, |x| {
                    p.store((x * 1000.0) as u32, Relaxed);
                    wake();
                    !c.load(Relaxed)
                })?;
                let map = SurfaceMap::new(&mold.grid, &r.tracers);
                let particle = mold.grid.cell_volume() / simlicone_sim::PER_CELL as f64;
                let above = r.tracers.iter().filter(|t| t.position[2] > mold.height).count();
                let balance = Balance {
                    fill: map.fill_ratio(&mold),
                    left: r.left_in_container as f64 * particle,
                    excess: above as f64 * particle,
                    spilled: r.lost as f64 * particle,
                    elapsed: started.elapsed().as_secs_f64(),
                };
                Ok(Finished { map, balance, film: r.film })
            });
            // Le récepteur a pu être abandonné si l'application se ferme.
            let _ = sender.send(result);
            wake();
        });
        Self { progress, cancel, receiver, started }
    }

    pub fn progress(&self) -> f32 {
        self.progress.load(Relaxed) as f32 / 1000.0
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }

    pub fn poll(&self) -> Option<Result<Finished, String>> {
        match self.receiver.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("le calcul s'est arrêté de façon inattendue".into())),
        }
    }
}
