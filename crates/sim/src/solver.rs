use crate::gpu::Gpu;
use bytemuck::{Pod, Zeroable};
use simlicone_geometry::{Cell, VoxelGrid};
use std::collections::HashMap;

/// Particules par voxel plein (2 × 2 × 2).
pub const PER_CELL: usize = 8;
const UNIFORM_STRIDE: u64 = 256;
const MAX_BATCH: usize = 64;
/// Suffit jusqu'à environ 200 000 cps à 1 mm et 5 ms.
const MAX_VISC_ITERS: usize = 256;

/// Même disposition que `Particle` dans `solver.wgsl` ; positions en voxels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Particle {
    pub pos: [f32; 3],
    /// 0 : active ; > 0 : en vol, lâchée à cet instant ; < 0 : sortie à l'instant `-state`.
    pub state: f32,
    pub affine: [[f32; 4]; 3],
}

impl Particle {
    pub fn at_rest(pos: [f32; 3]) -> Self {
        Self { pos, state: 0.0, affine: [[0.0; 4]; 3] }
    }
    pub fn velocity(&self) -> [f32; 3] {
        [self.affine[0][3], self.affine[1][3], self.affine[2][3]]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SolverConfig {
    /// Pas de temps (s).
    pub dt: f64,
    /// Viscosité cinématique (m²/s).
    pub viscosity: f64,
    /// Itérations de viscosité ; `None` : choisies d'après le conditionnement.
    pub viscosity_iters: Option<usize>,
    pub pressure_iters: usize,
    /// Vitesse de correction des écarts de densité (1/s).
    pub density_rate: f64,
    pub periodic_x: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    dim: [u32; 4],
    gravity: [f32; 4],
    num: [f32; 4],
    count: [u32; 4],
}

pub struct Solver<'g> {
    gpu: &'g Gpu,
    cfg: SolverConfig,
    dim: [usize; 3],
    dx_m: f64,
    beta: f64,
    n_particles: usize,
    time: f64,
    visc_iters: usize,
    pipelines: HashMap<&'static str, wgpu::ComputePipeline>,
    main_group: wgpu::BindGroup,
    coef_group: wgpu::BindGroup,
    coefs: wgpu::Buffer,
    params: wgpu::Buffer,
    particles: wgpu::Buffer,
    reduction: wgpu::Buffer,
}

const ENTRY_POINTS: [&str; 18] = [
    "clear", "p2g", "classify_cells", "classify_faces", "classify_edges", "store_flags", "setup",
    "cheb_dir", "cheb_add", "cg_init", "cg_start", "cg_apply", "cg_alpha", "cg_update", "cg_beta",
    "cg_dir", "project", "g2p",
];

/// Coefficients de Chebyshev (reprise, résidu) pour un spectre dans [lo, hi].
fn chebyshev(lo: f64, hi: f64, n: usize) -> Vec<[f32; 2]> {
    let (theta, delta) = (0.5 * (hi + lo), 0.5 * (hi - lo));
    let sigma = theta / delta;
    let mut rho = 1.0 / sigma;
    let mut out = vec![[0.0, (1.0 / theta) as f32]];
    for _ in 1..n {
        let next = 1.0 / (2.0 * sigma - rho);
        out.push([(next * rho) as f32, (2.0 * next / delta) as f32]);
        rho = next;
    }
    out
}

/// Poids reçu par chaque face quand tous les voxels libres sont pleins (par particule de repos).
fn rest_weights(grid: &VoxelGrid, periodic_x: bool) -> Vec<[f32; 4]> {
    let d = grid.dim.map(|n| n as i64);
    let open = |i: i64, j: i64, k: i64| {
        let i = if periodic_x { i.rem_euclid(d[0]) } else { i };
        let inside = (0..d[0]).contains(&i) && (0..d[1]).contains(&j) && (0..d[2]).contains(&k);
        inside && grid.cells[grid.index(i as usize, j as usize, k as usize)] != Cell::Solid
    };
    let mut out = Vec::with_capacity(grid.cells.len());
    for (idx, cell) in grid.cells.iter().enumerate() {
        let c = [idx as i64 % d[0], idx as i64 / d[0] % d[1], idx as i64 / (d[0] * d[1])];
        let mut w = [0.0f32; 4];
        for a in 0..3 {
            let (b, e) = ((a + 1) % 3, (a + 2) % 3);
            for n in -1..=0 {
                for s in -1i64..=1 {
                    for t in -1i64..=1 {
                        let mut p = c;
                        p[a] += n;
                        p[b] += s;
                        p[e] += t;
                        if open(p[0], p[1], p[2]) {
                            // Noyau linéaire intégré sur un voxel décalé de 0 ou ±1.
                            let k = |v: i64| if v == 0 { 0.75 } else { 0.125 };
                            w[a] += 0.5 * k(s) * k(t);
                        }
                    }
                }
            }
            w[a] = w[a].max(1e-3);
        }
        w[3] = *cell as u8 as f32;
        out.push(w);
    }
    out
}

impl<'g> Solver<'g> {
    pub fn new(gpu: &'g Gpu, grid: &VoxelGrid, particles: &[Particle], cfg: SolverConfig) -> Self {
        use wgpu::BufferUsages as U;
        assert!(!particles.is_empty(), "aucune particule");
        let dev = &gpu.device;
        let n = grid.cells.len();
        let dx_m = grid.dx * 1e-3;
        let storage = |label, size: usize| {
            dev.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: U::STORAGE | U::COPY_SRC | U::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let uniform = |label, size| {
            dev.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: U::UNIFORM | U::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let coef_buf = uniform("coefficients", UNIFORM_STRIDE * MAX_VISC_ITERS as u64);
        let params = uniform("paramètres", UNIFORM_STRIDE * MAX_BATCH as u64);
        let parts = storage("particules", std::mem::size_of_val(particles));
        gpu.queue.write_buffer(&parts, 0, bytemuck::cast_slice(particles));
        let stat = storage("statique", n * 16);
        gpu.queue.write_buffer(&stat, 0, bytemuck::cast_slice(&rest_weights(grid, cfg.periodic_x)));
        let reduction = storage("réductions", (8 + n.div_ceil(2048)) * 4);
        let buffers = [
            &params,
            &parts,
            &storage("accumulateurs", n * 32),
            &storage("types", n * 4),
            &storage("drapeaux", n * 4),
            &storage("vitesse", n * 16),
            &storage("second membre", n * 16),
            &storage("direction", n * 16),
            &storage("diagonale", n * 16),
            &storage("pression", n * 4),
            &storage("gradient conjugué", n * 16),
            &reduction,
            &stat,
        ];

        let entry = |binding, ty, dynamic, size| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: dynamic, min_binding_size: size },
            count: None,
        };
        let uniform_size = |s| std::num::NonZeroU64::new(s);
        let layout_entries: Vec<_> = (0..buffers.len() as u32)
            .map(|b| match b {
                0 => entry(b, wgpu::BufferBindingType::Uniform, true, uniform_size(64)),
                _ => entry(b, wgpu::BufferBindingType::Storage { read_only: b == 12 }, false, None),
            })
            .collect();
        let main_layout = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("solveur"),
            entries: &layout_entries,
        });
        let coef_layout = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("coefficients"),
            entries: &[entry(0, wgpu::BufferBindingType::Uniform, true, uniform_size(16))],
        });
        let slice = |b, size| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: b, offset: 0, size: uniform_size(size) })
        };
        let group_entries: Vec<_> = buffers
            .iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: if i == 0 { slice(b, 64) } else { b.as_entire_binding() },
            })
            .collect();
        let main_group = dev.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("solveur"),
            layout: &main_layout,
            entries: &group_entries,
        });
        let coef_group = dev.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("coefficients"),
            layout: &coef_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: slice(&coef_buf, 16) }],
        });
        let module = dev.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("solveur"),
            source: wgpu::ShaderSource::Wgsl(include_str!("solver.wgsl").into()),
        });
        let layout = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("solveur"),
            bind_group_layouts: &[Some(&main_layout), Some(&coef_layout)],
            immediate_size: 0,
        });
        let pipelines = ENTRY_POINTS
            .iter()
            .map(|&name| {
                let p = dev.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&layout),
                    module: &module,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache: None,
                });
                (name, p)
            })
            .collect();
        let mut solver = Self {
            gpu, cfg, dim: grid.dim, dx_m, beta: 0.0, n_particles: particles.len(), time: 0.0, visc_iters: 0,
            pipelines, main_group, coef_group, coefs: coef_buf, params, particles: parts, reduction,
        };
        solver.set_dt(cfg.dt);
        solver
    }

    /// Change le pas de temps (s) pour la suite de la simulation.
    pub fn set_dt(&mut self, dt: f64) {
        self.cfg.dt = dt;
        self.beta = self.cfg.viscosity * dt / (self.dx_m * self.dx_m);
        // Spectre de l'opérateur normalisé : majoré par Gershgorin, minoré par la masse.
        let lo = 1.0 / (1.0 + 8.0 * self.beta);
        let hi = 3.35;
        let auto = ((hi / lo).sqrt() * 1.5).ceil() as usize + 4;
        self.visc_iters = self.cfg.viscosity_iters.unwrap_or(auto).min(MAX_VISC_ITERS);
        for (i, c) in chebyshev(lo, hi, self.visc_iters).iter().enumerate() {
            let v = [c[0], c[1], 0.0, 0.0];
            self.gpu.queue.write_buffer(&self.coefs, i as u64 * UNIFORM_STRIDE, bytemuck::cast_slice(&v));
        }
    }

    pub fn time(&self) -> f64 {
        self.time
    }
    pub fn viscosity_iters(&self) -> usize {
        self.visc_iters
    }

    /// Avance d'un pas par vecteur de gravité fourni (m/s², repère de la grille).
    pub fn advance(&mut self, gravity: &[[f64; 3]]) {
        for batch in gravity.chunks(MAX_BATCH) {
            self.advance_batch(batch);
        }
    }

    fn advance_batch(&mut self, gravity: &[[f64; 3]]) {
        let n = self.dim.iter().product::<usize>() as u32;
        for (i, g) in gravity.iter().enumerate() {
            self.time += self.cfg.dt;
            let a = g.map(|v| (v / self.dx_m) as f32);
            let p = Params {
                dim: [self.dim[0] as u32, self.dim[1] as u32, self.dim[2] as u32, self.cfg.periodic_x as u32],
                gravity: [a[0], a[1], a[2], self.time as f32],
                num: [self.cfg.dt as f32, self.beta as f32, (self.cfg.density_rate * self.cfg.dt).min(0.5) as f32, PER_CELL as f32],
                count: [self.n_particles as u32, n, 0, 0],
            };
            self.gpu.queue.write_buffer(&self.params, i as u64 * UNIFORM_STRIDE, bytemuck::bytes_of(&p));
        }
        let cells = n.div_ceil(256);
        let blocks = n.div_ceil(2048);
        let parts = (self.n_particles as u32).div_ceil(256);
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        for i in 0..gravity.len() {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_bind_group(0, &self.main_group, &[i as u32 * UNIFORM_STRIDE as u32]);
            pass.set_bind_group(1, &self.coef_group, &[0]);
            let run = |pass: &mut wgpu::ComputePass, name: &str, groups: u32| {
                pass.set_pipeline(&self.pipelines[name]);
                pass.dispatch_workgroups(groups, 1, 1);
            };
            run(&mut pass, "clear", cells);
            run(&mut pass, "p2g", parts);
            for name in ["classify_cells", "classify_faces", "classify_edges", "store_flags", "setup"] {
                run(&mut pass, name, cells);
            }
            for it in 0..self.visc_iters {
                pass.set_bind_group(1, &self.coef_group, &[it as u32 * UNIFORM_STRIDE as u32]);
                run(&mut pass, "cheb_dir", cells);
                run(&mut pass, "cheb_add", cells);
            }
            run(&mut pass, "cg_init", blocks);
            run(&mut pass, "cg_start", 1);
            for _ in 0..self.cfg.pressure_iters {
                run(&mut pass, "cg_apply", blocks);
                run(&mut pass, "cg_alpha", 1);
                run(&mut pass, "cg_update", blocks);
                run(&mut pass, "cg_beta", 1);
                run(&mut pass, "cg_dir", cells);
            }
            run(&mut pass, "project", cells);
            run(&mut pass, "g2p", parts);
        }
        self.gpu.queue.submit([enc.finish()]);
        // Borne la file d'attente du GPU, pour que l'écran reste fluide.
        self.gpu.wait();
    }

    pub fn particles(&self) -> Vec<Particle> {
        self.gpu.read(&self.particles)
    }

    /// Réduction du résidu de pression au dernier pas (norme relative).
    pub fn pressure_residual(&self) -> f32 {
        let r: Vec<f32> = self.gpu.read(&self.reduction);
        if r[3] > 0.0 { (r[0].max(0.0) / r[3]).sqrt() } else { 0.0 }
    }
}

/// Remplit de particules les voxels libres, aux positions retenues par `keep` (mm).
pub fn fill(grid: &VoxelGrid, keep: impl Fn([f64; 3]) -> bool) -> Vec<Particle> {
    let mut rng = 0x9E37_79B9u32;
    let mut jitter = || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        (rng as f32 / u32::MAX as f32 - 0.5) * 0.3
    };
    let mut out = Vec::new();
    for idx in 0..grid.cells.len() {
        if grid.cells[idx] != Cell::Open {
            continue;
        }
        let c = [idx % grid.dim[0], idx / grid.dim[0] % grid.dim[1], idx / (grid.dim[0] * grid.dim[1])];
        for n in 0..PER_CELL {
            let p = [0, 1, 2].map(|a| c[a] as f32 + 0.25 + 0.5 * ((n >> a) & 1) as f32 + jitter());
            if keep([0, 1, 2].map(|a| grid.origin[a] + p[a] as f64 * grid.dx)) {
                out.push(Particle::at_rest(p));
            }
        }
    }
    out
}
