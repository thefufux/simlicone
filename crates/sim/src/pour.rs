//! Coulée : vidage du gobelet (incliné, retourné ou percé), chute, remplissage du moule.

use crate::{Gpu, film::{Film, Track, lift, pivot, tilted}, Particle, Solver, SolverConfig, fill};
use simlicone_core::{Container, GRAVITY, Method, Silicone, left_above_hole};
use simlicone_geometry::{Cell, VoxelGrid, pierce, voxelize_container};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct PourConfig {
    pub method: Method,
    /// Diamètre du trou (mm), pour `Method::Hole`.
    pub hole: f64,
    pub container: Container,
    pub silicone: Silicone,
    /// Volume versé dans le contenant (mm³).
    pub volume: f64,
    /// Durée du geste (inclinaison ou retournement), ou temps d'écoulement par le trou (s).
    pub pour_time: f64,
    /// Égouttage à l'inclinaison finale (s) ; sans objet pour le trou.
    pub drain_time: f64,
    /// Inclinaison finale (degrés) du gobelet incliné.
    pub final_tilt: f64,
    /// Hauteur au-dessus du moule du bec, du point le plus bas du gobelet retourné ou du trou (mm).
    pub fall_height: f64,
    /// Point de versement dans le repère du moule (mm).
    pub target: [f64; 2],
    /// Temps de repos simulé après la dernière goutte (s).
    pub settle_time: f64,
    pub dx: f64,
    /// Pas de temps (s) : gobelet, puis remplissage, puis nivellement. Le tas sous le filet
    /// s'écrase en quelques ms : le remplissage exige un pas nettement plus fin.
    pub dt: [f64; 3],
    pub pressure_iters: usize,
    /// Vitesse de correction des écarts de densité (1/s).
    pub density_rate: f64,
    /// Rayon minimal du filet à l'impact (voxels). À 1, le motif se brouille ; de 2 à 3, seul le
    /// détail du dessus change.
    pub min_stream_radius: f64,
    /// Images enregistrées par seconde de coulée ; 0 : aucune.
    pub film_rate: f64,
}

/// Particule du résultat : où elle est dans le moule, d'où elle vient dans le contenant (mm).
#[derive(Clone, Copy, Debug)]
pub struct Tracer {
    pub origin: [f64; 3],
    pub position: [f64; 3],
    /// Instant de sortie du gobelet (s).
    pub exit_time: f64,
    /// Place dans la section du filet : épaisseur et largeur, en rayons.
    pub section: [f64; 2],
}

#[derive(Debug)]
pub struct PourResult {
    /// Silicone présent dans le domaine du moule à la fin.
    pub tracers: Vec<Tracer>,
    pub total: usize,
    pub left_in_container: usize,
    /// Sorties du gobelet mais débordées du moule ou encore en vol.
    pub lost: usize,
    pub cup_steps: usize,
    pub mold_steps: usize,
    pub cup_time: Duration,
    pub mold_time: Duration,
    pub residuals: [f32; 2],
    pub viscosity_iters: usize,
    /// Images de la coulée, si elles ont été demandées.
    pub film: Option<Film>,
}

/// Inclinaison (rad) en fonction du temps, pour un débit à peu près constant :
/// à chaque instant, le gobelet penché ne peut plus retenir que le volume voulu.
struct TiltSchedule {
    table: Vec<f64>,
    pour_time: f64,
    final_tilt: f64,
}

impl TiltSchedule {
    fn new(c: &Container, volume: f64, pour_time: f64, final_tilt: f64) -> Self {
        let step = c.top_diameter.max(c.height) / 48.0;
        let r = 0.5 * c.top_diameter.max(c.bottom_diameter);
        let mut points = Vec::new();
        let n = (2.0 * r / step).ceil() as i32;
        for k in 0..(c.height / step).ceil() as i32 {
            for j in 0..n {
                for i in 0..n {
                    let p = [-r + (i as f64 + 0.5) * step, -r + (j as f64 + 0.5) * step, (k as f64 + 0.5) * step];
                    if p[2] < c.height && p[0].hypot(p[1]) < c.radius_at(p[2]) {
                        points.push([p[0], p[2]]);
                    }
                }
            }
        }
        let unit = c.volume() / points.len() as f64;
        // Volume retenu : tout ce qui est plus bas que le bord verseur.
        let capacity = |tilt: f64| {
            let (s, co) = tilt.sin_cos();
            let lip = -0.5 * c.top_diameter * s + c.height * co;
            points.iter().filter(|p| -p[0] * s + p[1] * co < lip).count() as f64 * unit
        };
        let mut tilt = 0.0;
        let table = (0..=100)
            .map(|i| {
                let keep = volume * (1.0 - i as f64 / 100.0);
                while tilt < final_tilt && capacity(tilt) > keep {
                    tilt += 0.005;
                }
                tilt
            })
            .collect();
        Self { table, pour_time, final_tilt }
    }

    fn tilt(&self, t: f64) -> f64 {
        if t < self.pour_time {
            let x = t / self.pour_time * (self.table.len() - 1) as f64;
            let i = x as usize;
            let f = x - i as f64;
            return self.table[i] * (1.0 - f) + self.table[i + 1] * f;
        }
        // Fin du geste en une seconde jusqu'à l'inclinaison d'égouttage.
        let last = *self.table.last().unwrap();
        last + (self.final_tilt - last) * (t - self.pour_time).min(1.0)
    }

}

/// Mouvement du gobelet.
enum Gesture {
    Tilt(TiltSchedule),
    /// Demi-tour en ce nombre de secondes.
    Flip(f64),
    Still,
}

impl Gesture {
    fn new(cfg: &PourConfig) -> Self {
        match cfg.method {
            Method::Tilt => Self::Tilt(TiltSchedule::new(&cfg.container, cfg.volume, cfg.pour_time, cfg.final_tilt.to_radians())),
            Method::Flip => Self::Flip(cfg.pour_time),
            Method::Hole => Self::Still,
        }
    }

    fn tilt(&self, t: f64) -> f64 {
        match self {
            Self::Tilt(s) => s.tilt(t),
            Self::Flip(time) => {
                let x = (t / time).clamp(0.0, 1.0);
                std::f64::consts::PI * x * x * (3.0 - 2.0 * x)
            }
            Self::Still => 0.0,
        }
    }

    fn gravity(&self, t: f64) -> [f64; 3] {
        let (s, c) = self.tilt(t).sin_cos();
        [GRAVITY * s, 0.0, -GRAVITY * c]
    }
}

fn to_mm(grid: &VoxelGrid, p: [f32; 3]) -> [f64; 3] {
    [0, 1, 2].map(|a| grid.origin[a] + p[a] as f64 * grid.dx)
}

/// Vitesse du filet à l'arrivée (mm/s), en chute libre depuis le bord du gobelet.
fn arrival_speed(cfg: &PourConfig) -> f64 {
    (2.0 * GRAVITY * 1000.0 * cfg.fall_height).sqrt().max(20.0)
}

/// Indice d'une particule dans le gobelet et place dans la section du filet.
type Exit = (usize, [f64; 2]);

/// Instant de sortie et indice des particules sorties du gobelet, dans l'ordre.
fn exits(cup_end: &[Particle]) -> Vec<(f64, usize)> {
    let mut exits: Vec<(f64, usize)> = cup_end
        .iter()
        .enumerate()
        .filter(|(_, p)| p.state < 0.0)
        .map(|(i, p)| (-p.state as f64, i))
        .collect();
    exits.sort_by(|a, b| a.0.total_cmp(&b.0));
    exits
}

/// Convertit les sorties du gobelet en filet rond tombant dans le moule.
/// Renvoie les particules et, pour chacune, son indice dans le gobelet, sa place dans la section
/// et de quoi dessiner sa chute (`Film::slim`).
fn stream(cup_end: &[Particle], cfg: &PourConfig, sched: &Gesture, mold: &VoxelGrid) -> (Vec<Particle>, Vec<Exit>, Vec<[f32; 2]>) {
    const WINDOW: f64 = 0.1;
    let exits = exits(cup_end);
    let top = mold.dim[2] as f64 - 1.5;
    let v = arrival_speed(cfg);
    let fall = v / (GRAVITY * 1000.0);
    let particle_volume = cfg.dx.powi(3) / crate::PER_CELL as f64;
    let (mut out, mut ids, mut slim) = (Vec::new(), Vec::new(), Vec::new());
    let mut start = 0;
    while start < exits.len() {
        let bin = (exits[start].0 / WINDOW).floor();
        let len = exits[start..].iter().take_while(|e| (e.0 / WINDOW).floor() == bin).count();
        let slice = &exits[start..start + len];
        start += len;
        // Coordonnées dans la section du filet : largeur (y) et épaisseur, normale à la chute.
        let section: Vec<[f64; 2]> = slice
            .iter()
            .map(|&(t, i)| {
                let p = cup_end[i].pos.map(|v| v as f64 * cfg.dx);
                let (s, c) = sched.tilt(t).sin_cos();
                [p[0] * c + p[2] * s, p[1]]
            })
            .collect();
        let stats = [0, 1].map(|a| {
            let m = section.iter().map(|p| p[a]).sum::<f64>() / len as f64;
            let var = section.iter().map(|p| (p[a] - m).powi(2)).sum::<f64>() / len as f64;
            (m, var.sqrt().max(1e-6))
        });
        // Rayon imposé par le débit et la vitesse d'arrivée ; écart type d'un disque = r/2.
        let flow = len as f64 * particle_volume / WINDOW;
        let real = (flow / v / std::f64::consts::PI).sqrt();
        let radius = real.max(cfg.min_stream_radius * mold.dx);
        for (&(t, i), p) in slice.iter().zip(&section) {
            let o = [0, 1].map(|a| ((p[a] - stats[a].0) / stats[a].1).clamp(-2.5, 2.5) * 0.5 * radius);
            let x = (cfg.target[0] + o[0] - mold.origin[0]) / mold.dx;
            let y = (cfg.target[1] + o[1] - mold.origin[1]) / mold.dx;
            let mut q = Particle::at_rest([x as f32, y as f32, top as f32]);
            q.state = (t + fall) as f32;
            q.affine[2][3] = (-v / mold.dx) as f32;
            out.push(q);
            ids.push((i, o.map(|v| v / radius)));
            // Les quelques particules hors du disque y sont ramenées.
            slim.push([(real / radius.max(o[0].hypot(o[1]))) as f32, 0.0]);
        }
    }
    (out, ids, slim)
}

/// Gobelet retourné : la masse sort par toute l'ouverture. Chaque particule tombe librement depuis
/// son point de sortie, avec sa vitesse ; l'ensemble se resserre en accélérant, à débit conservé.
fn dump(cup_end: &[Particle], cup: &VoxelGrid, cfg: &PourConfig, gesture: &Gesture, mold: &VoxelGrid, rim: f64) -> (Vec<Particle>, Vec<Exit>, Vec<[f32; 2]>) {
    const WINDOW: f64 = 0.05;
    const G: f64 = GRAVITY * 1000.0;
    struct Fall {
        index: usize,
        arrival: f64,
        /// Point de chute par rapport au point visé, et hauteur d'entrée dans le domaine du moule.
        at: [f64; 2],
        z: f64,
        leaving: f64,
        landing: f64,
    }
    let center = pivot(&cfg.container, Method::Flip);
    let ceiling = mold.origin[2] + (mold.dim[2] as f64 - 1.5) * mold.dx;
    let exits = exits(cup_end);
    let (mut out, mut ids, mut slim) = (Vec::new(), Vec::new(), Vec::new());
    for group in exits.chunk_by(|a, b| (a.0 / WINDOW).floor() == (b.0 / WINDOW).floor()) {
        let falls: Vec<Fall> = group
            .iter()
            .map(|&(t, index)| {
                // Vitesse dans l'atelier : celle du silicone dans le gobelet, plus la rotation.
                const E: f64 = 1e-4;
                let p = to_mm(cup, cup_end[index].pos);
                let v = cup_end[index].velocity().map(|v| v as f64 * cfg.dx);
                let place = |t: f64, p: [f64; 3]| {
                    let [x, y, z] = tilted(center, gesture.tilt(t), p);
                    [x, y, z + lift(&cfg.container, Method::Flip, gesture.tilt(t))]
                };
                let from = place(t, p);
                let next = place(t + E, [0, 1, 2].map(|a| p[a] + v[a] * E));
                let v = [0, 1, 2].map(|a| (next[a] - from[a]) / E);
                let start = rim + (cfg.fall_height + from[2]).max(0.5 * mold.dx);
                let z = start.min(ceiling);
                let landing = (v[2] * v[2] + 2.0 * G * (start - z)).sqrt();
                let time = (v[2] + landing) / G * ((start > z) as u8 as f64);
                Fall { index, arrival: t + time, at: [0, 1].map(|a| from[a] + v[a] * time), z, leaving: (-v[2]).max(0.0), landing }
            })
            .collect();
        let mean = |f: &dyn Fn(&Fall) -> f64| falls.iter().map(f).sum::<f64>() / falls.len() as f64;
        let axis = [mean(&|f| f.at[0]), mean(&|f| f.at[1])];
        let spread = mean(&|f| (f.at[0] - axis[0]).powi(2) + (f.at[1] - axis[1]).powi(2)).sqrt();
        // Écart quadratique d'un disque de rayon r : r / racine de 2.
        let least = (cfg.min_stream_radius * mold.dx / (spread * std::f64::consts::SQRT_2).max(1e-6)).min(1.0);
        let shrink = (mean(&|f| f.leaving) / mean(&|f| f.landing).max(1e-6)).sqrt().clamp(least, 1.0);
        for f in &falls {
            let [x, y] = [0, 1].map(|a| cfg.target[a] + axis[a] + (f.at[a] - axis[a]) * shrink);
            let q = [x, y, f.z];
            let mut p = Particle::at_rest([0, 1, 2].map(|a| ((q[a] - mold.origin[a]) / mold.dx) as f32));
            p.state = f.arrival as f32;
            let inside = p.pos.iter().zip(mold.dim).all(|(v, n)| (0.0..n as f32).contains(v));
            if !inside {
                p.state = -p.state; // à côté du moule
            }
            // Au-dessus d'une paroi, la particule se pose dessus.
            while inside && mold.cells[mold.index(p.pos[0] as usize, p.pos[1] as usize, p.pos[2] as usize)] == Cell::Solid {
                p.pos[2] += 1.0;
            }
            p.affine[2][3] = (-f.landing / mold.dx) as f32;
            out.push(p);
            ids.push((f.index, [0.0; 2]));
            slim.push([0.0, f.leaving as f32]);
        }
    }
    (out, ids, slim)
}

/// Hauteur libre à prévoir pour le tas qui se forme sous le filet (mm) : son poids doit
/// l'écraser aussi vite que le silicone arrive, soit rho g h = 3 mu v / h. Marge de 3.
fn heap_height(cfg: &PourConfig, level: f64) -> f64 {
    let flow = match cfg.method {
        Method::Tilt => cfg.volume / cfg.pour_time,
        // Tout tombe presque d'un bloc : le tas ne dépasse guère la hauteur qu'il avait.
        Method::Flip => return (1.5 * level).clamp(20.0, 200.0),
        Method::Hole => (cfg.volume - left_above_hole(&cfg.container, &cfg.silicone, cfg.volume, cfg.hole, 0.1)) / 0.1,
    };
    let radius = cfg.min_stream_radius * cfg.dx * 1e-3;
    let v = flow * 1e-9 / (std::f64::consts::PI * radius * radius);
    let h = (3.0 * cfg.silicone.kinematic_viscosity() * v / GRAVITY).sqrt();
    (3.0 * h * 1e3).min(120.0)
}

/// Simule la coulée complète. `progress` reçoit l'avancement (0 à 1) ; renvoyer `false` annule.
pub fn simulate(
    gpu: &Gpu,
    cfg: &PourConfig,
    mold: &VoxelGrid,
    mut progress: impl FnMut(f64) -> bool,
) -> Result<PourResult, String> {
    let level = cfg.container.fill_height(cfg.volume).ok_or("le contenant est trop petit pour ce volume")?;
    // Le domaine du moule va jusqu'à 9 voxels au-dessus du bord, plus le puits qui le ferme.
    let rim = mold.origin[2] + (mold.dim[2] as f64 - 10.0) * mold.dx;
    let mold = &mold.raised((heap_height(cfg, level) / cfg.dx).ceil() as usize);
    let mut cup = voxelize_container(&cfg.container, cfg.dx);
    if cfg.method == Method::Hole {
        pierce(&mut cup, cfg.hole);
    }
    let start = fill(&cup, |c| c[2] < level);
    let sched = Gesture::new(cfg);
    // Fin du geste, égouttage compris. Le retournement est bref : pas plus fin.
    let (cup_time, cup_dt) = match cfg.method {
        Method::Tilt => (cfg.pour_time + 1.0 + cfg.drain_time, cfg.dt[0]),
        Method::Flip => (cfg.pour_time + cfg.drain_time, cfg.dt[0].min(cfg.dt[1])),
        Method::Hole => (cfg.pour_time, cfg.dt[0]),
    };
    let solver_cfg = SolverConfig {
        dt: cup_dt,
        viscosity: cfg.silicone.kinematic_viscosity(),
        viscosity_iters: None,
        pressure_iters: cfg.pressure_iters,
        density_rate: cfg.density_rate,
        periodic_x: false,
    };
    // Petits lots : l'interface partage le GPU et doit rester fluide.
    const CHUNK: usize = 8;
    let cup_steps = (cup_time / cup_dt).ceil() as usize;
    let mut run = |s: &mut Solver, dt: f64, steps: usize, span: [f64; 2], g: &dyn Fn(f64) -> [f64; 3], track: &mut Option<Track>| {
        for first in (0..steps).step_by(CHUNK) {
            let n = CHUNK.min(steps - first);
            let batch: Vec<_> = (0..n).map(|i| g((first + i + 1) as f64 * dt)).collect();
            s.advance(&batch);
            if let Some(track) = track.as_mut().filter(|f| f.due(s.time())) {
                track.push(s.time(), &s.particles());
            }
            if !progress(span[0] + (span[1] - span[0]) * (first + n) as f64 / steps as f64) {
                return Err("simulation annulée".to_string());
            }
        }
        Ok(())
    };

    // Avancement annoncé en proportion du nombre de pas.
    let steps = [cup_steps as f64, cup_time / cfg.dt[1], cfg.settle_time / cfg.dt[2]];
    let all = steps.iter().sum::<f64>();
    let split = [steps[0] / all, (steps[0] + steps[1]) / all];

    let clock = Instant::now();
    // Un retournement dure une seconde : il faut plus d'images pour le suivre.
    let film_rate = Some(cfg.film_rate * if cfg.method == Method::Flip { 3.0 } else { 1.0 }).filter(|r| *r > 0.0);
    let mut cup_track = film_rate.map(|r| Track::new(&cup, &start, cup_steps as f64 * cup_dt, r));
    let mut solver = Solver::new(gpu, &cup, &start, solver_cfg);
    run(&mut solver, cup_dt, cup_steps, [0.0, split[0]], &|t| sched.gravity(t), &mut cup_track)?;
    let cup_end = solver.particles();
    if let Some(track) = &mut cup_track {
        track.push(solver.time(), &cup_end);
        for (i, p) in cup_end.iter().enumerate().filter(|(_, p)| p.state < 0.0) {
            // Les sorties ne sont connues qu'au pas de temps près : on les étale pour un filet continu.
            let time = -p.state as f64 - cup_dt * (i as f64 * 0.618034).fract();
            let [x, y, z] = to_mm(&cup, p.pos).map(|v| v as f32);
            track.leave[i] = [x, y, z, time as f32];
        }
    }
    let cup_residual = solver.pressure_residual();
    let viscosity_iters = solver.viscosity_iters();
    drop(solver);
    let cup_clock = clock.elapsed();

    let clock = Instant::now();
    let (falling, ids, slim) = match cfg.method {
        Method::Flip => dump(&cup_end, &cup, cfg, &sched, mold, rim),
        _ => stream(&cup_end, cfg, &sched, mold),
    };
    if falling.is_empty() {
        return Err("aucun silicone n'est sorti du contenant".into());
    }
    let last = falling.iter().map(|p| p.state).fold(0.0, f32::max) as f64;
    let fill_steps = (last / cfg.dt[1]).ceil() as usize + 1;
    let settle_steps = (cfg.settle_time / cfg.dt[2]).ceil() as usize;
    let mold_steps = fill_steps + settle_steps;
    let mut solver = Solver::new(gpu, mold, &falling, SolverConfig { dt: cfg.dt[1], ..solver_cfg });
    let mut mold_track = film_rate.map(|r| Track::new(mold, &falling, last + cfg.settle_time, r));
    let down = |_| [0.0, 0.0, -GRAVITY];
    run(&mut solver, cfg.dt[1], fill_steps, split, &down, &mut mold_track)?;
    solver.set_dt(cfg.dt[2]);
    run(&mut solver, cfg.dt[2], settle_steps, [split[1], 1.0], &down, &mut mold_track)?;
    let mold_end = solver.particles();
    let hold = pivot(&cfg.container, cfg.method);
    let film = cup_track.zip(mold_track).map(|(cup_track, mut track)| {
        track.push(solver.time(), &mold_end);
        for (leave, &(i, _)) in track.leave.iter_mut().zip(&ids) {
            let [x, y, z, time] = cup_track.leave[i];
            let tilt = sched.tilt(time as f64);
            let [x, y, z] = tilted(hold, tilt, [x as f64, y as f64, z as f64]);
            *leave = [x as f32, y as f32, (z + lift(&cfg.container, cfg.method, tilt)) as f32, time];
        }
        Film {
            origins: start.iter().map(|p| to_mm(&cup, p.pos).map(|v| v as f32)).collect(),
            from: ids.iter().map(|&(i, _)| i as u32).collect(),
            container: cfg.container,
            pivot: hold,
            method: cfg.method,
            hole: if cfg.method == Method::Hole { cfg.hole } else { 0.0 },
            tilts: cup_track.times.iter().map(|&t| sched.tilt(t as f64) as f32).collect(),
            fall_height: cfg.fall_height as f32,
            axis: cfg.target.map(|v| v as f32),
            speed: arrival_speed(cfg) as f32,
            slim,
            cup: cup_track,
            mold: track,
        }
    });
    let mold_residual = solver.pressure_residual();
    let mold_time = clock.elapsed();

    let tracers: Vec<Tracer> = mold_end
        .iter()
        .zip(&ids)
        .filter(|(p, _)| p.state == 0.0)
        .map(|(p, &(i, section))| Tracer { origin: to_mm(&cup, start[i].pos), position: to_mm(mold, p.pos), exit_time: -cup_end[i].state as f64, section })
        .collect();
    Ok(PourResult {
        lost: falling.len() - tracers.len(),
        tracers,
        total: start.len(),
        left_in_container: start.len() - falling.len(),
        cup_steps,
        mold_steps,
        cup_time: cup_clock,
        mold_time,
        residuals: [cup_residual, mold_residual],
        viscosity_iters,
        film,
    })
}

/// Volume libre de la cavité, sous la hauteur `height` (mm³).
pub fn cavity_volume(mold: &VoxelGrid, height: f64) -> f64 {
    let n = (0..mold.cells.len())
        .filter(|&i| mold.cells[i] == Cell::Open && mold.center(i)[2] < height)
        .count();
    n as f64 * mold.cell_volume()
}
