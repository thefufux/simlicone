//! Rendu 3D de la pièce et du contenant dans les panneaux egui.

use bytemuck::{Pod, Zeroable};
use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};
use glam::{Mat4, Vec3, camera::rh};
use simlicone_core::{Container, Contents, GRAVITY};
use simlicone_geometry::Mesh;
use simlicone_sim::{film::Film, surface::SurfaceMap};
use std::sync::Arc;

pub const DEPTH_BITS: u8 = 32;
pub const SAMPLES: u16 = 4;
pub const MAX_COLORS: usize = 64;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    normal: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ViewUniform {
    view_proj: Mat4,
    eye: [f32; 4],
    grid_origin: [f32; 4],
    grid_dim: [u32; 4],
    cup: [f32; 4],
    palette: [[f32; 4]; MAX_COLORS],
}

/// Caméra en orbite autour du centre de l'objet.
#[derive(Clone, Copy, Debug)]
pub struct Orbit {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
}

impl Orbit {
    pub fn new(pitch: f32) -> Self {
        Self { yaw: -0.6, pitch, zoom: 1.0 }
    }

    pub fn interact(&mut self, response: &egui::Response, ui: &egui::Ui) {
        if response.dragged() {
            let d = response.drag_delta();
            self.yaw -= d.x * 0.01;
            self.pitch = (self.pitch + d.y * 0.01).clamp(-1.55, 1.55);
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta().y);
            self.zoom = (self.zoom * (-scroll * 0.002).exp()).clamp(0.25, 4.0);
        }
    }

    fn matrices(&self, center: Vec3, radius: f32, aspect: f32) -> (Mat4, Vec3) {
        let fov = 0.6f32;
        // Cadre la sphère englobante dans la plus petite dimension.
        let fit = radius / (fov * 0.5).sin() / aspect.min(1.0);
        let dist = fit * 1.02 * self.zoom;
        let (sp, cp) = self.pitch.sin_cos();
        let (sy, cy) = self.yaw.sin_cos();
        let eye = center + dist * Vec3::new(cp * sy, -cp * cy, sp);
        let view = rh::view::look_at_mat4(eye, center, Vec3::Z);
        let near = (dist - radius * 1.5).max(dist * 0.02);
        (rh::proj::directx::perspective(fov, aspect, near, dist + radius * 2.0) * view, eye)
    }
}

struct Shape {
    vertices: wgpu::Buffer,
    count: u32,
    center: Vec3,
    radius: f32,
}

struct Pipelines {
    part: wgpu::RenderPipeline,
    liquid: wgpu::RenderPipeline,
    glass: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    ball: wgpu::RenderPipeline,
    film_layout: wgpu::BindGroupLayout,
}

struct ResultBuffers {
    starts: wgpu::Buffer,
    positions: wgpu::Buffer,
    ids: wgpu::Buffer,
    origin: [f32; 4],
    dim: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FilmUniform {
    corner: [f32; 4],
    time: [f32; 4],
    jet: [f32; 4],
    axis: [f32; 4],
}

/// Film chargé sur le GPU : seulement les deux images qui encadrent l'instant affiché.
struct FilmBuffers {
    uniform: wgpu::Buffer,
    frames: [wgpu::Buffer; 2],
    ids: wgpu::Buffer,
    group: wgpu::BindGroup,
    count: u32,
    shown: Option<[usize; 2]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Part,
    Cup,
    /// Remplissage du moule, à l'instant donné à `show_film`.
    Film,
}

pub struct Scene {
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    encode_srgb: bool,
    pipelines: Arc<Pipelines>,
    uniforms: [wgpu::Buffer; 3],
    groups: [wgpu::BindGroup; 3],
    contents: wgpu::Texture,
    film: Option<FilmBuffers>,
    result: ResultBuffers,
    part: Option<Arc<Shape>>,
    liquid: Option<Arc<Shape>>,
    glass: Option<Arc<Shape>>,
    cup: [f32; 4],
    palette: [[f32; 4]; MAX_COLORS],
}

fn linear(c: u8) -> f32 {
    let x = c as f32 / 255.0;
    if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}

pub fn linear_rgb(c: [u8; 3]) -> [f32; 3] {
    c.map(linear)
}

impl Scene {
    pub fn new(rs: &egui_wgpu::RenderState) -> Self {
        let device = rs.device.clone();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scène"),
            source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
        });
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let buffer = |ty| wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
        let read = buffer(wgpu::BufferBindingType::Storage { read_only: true });
        let frag = wgpu::ShaderStages::FRAGMENT;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scène"),
            entries: &[
                entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, buffer(wgpu::BufferBindingType::Uniform)),
                entry(1, frag, read),
                entry(2, frag, read),
                entry(3, frag, read),
                entry(4, frag, wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                }),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scène"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let film_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("film"),
            entries: &[
                entry(0, both, buffer(wgpu::BufferBindingType::Uniform)),
                entry(1, wgpu::ShaderStages::VERTEX, read),
                entry(2, wgpu::ShaderStages::VERTEX, read),
                entry(3, wgpu::ShaderStages::VERTEX, read),
                entry(4, wgpu::ShaderStages::VERTEX, read),
            ],
        });
        let film_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("film"),
            bind_group_layouts: &[Some(&layout), Some(&film_layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
        let mesh = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        })];
        let pipeline = |layout: &wgpu::PipelineLayout, vertex: &str, fragment: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: if vertex == "vertex" { &mesh } else { &[] },
                },
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: egui_wgpu::depth_format_from_bits(DEPTH_BITS, 0).expect("format de profondeur"),
                    depth_write_enabled: Some(blend.is_none()),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: SAMPLES as u32, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: rs.target_format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = Arc::new(Pipelines {
            part: pipeline(&pl, "vertex", "part", None),
            liquid: pipeline(&pl, "vertex", "liquid", None),
            glass: pipeline(&pl, "vertex", "glass", Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING)),
            ball: pipeline(&film_pl, "ball_vertex", "ball", None),
            layout,
            film_layout,
        });
        let uniform = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vue"),
                size: std::mem::size_of::<ViewUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        // Pièce, contenant, export d'image.
        let uniforms = [uniform(), uniform(), uniform()];
        let [w, h, d] = Contents::DIM.map(|n| n as u32);
        let contents = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("contenu du gobelet"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: d },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let queue = rs.queue.clone();
        let result = ResultBuffers {
            starts: storage(&device, &queue, &[0u32; 4]),
            positions: storage(&device, &queue, &[[0.0f32; 4]]),
            ids: storage(&device, &queue, &[0u32; 4]),
            origin: [0.0; 4],
            dim: [0; 3],
        };
        let groups = groups(&device, &pipelines.layout, &uniforms, &result, &contents);
        Self {
            format: rs.target_format,
            encode_srgb: !rs.target_format.is_srgb(),
            device, queue, pipelines, uniforms, groups, contents, result,
            film: None,
            part: None, liquid: None, glass: None,
            cup: [1.0; 4],
            palette: [[0.5; 4]; MAX_COLORS],
        }
    }

    fn shape(&self, vertices: Vec<Vertex>) -> Option<Arc<Shape>> {
        let first = Vec3::from(vertices.first()?.pos);
        let (lo, hi) = vertices.iter().fold((first, first), |(lo, hi), v| (lo.min(v.pos.into()), hi.max(v.pos.into())));
        let center = 0.5 * (lo + hi);
        let radius = vertices.iter().map(|v| center.distance(v.pos.into())).fold(0.0, f32::max);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sommets"),
            size: std::mem::size_of_val(&vertices[..]) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&vertices));
        Some(Arc::new(Shape { vertices: buffer, count: vertices.len() as u32, center, radius }))
    }

    /// Change la pièce affichée ; l'ancien résultat ne lui correspond plus.
    pub fn set_part(&mut self, mesh: Option<&Mesh>) {
        self.part = mesh.and_then(|m| {
            let normals = m.corner_normals();
            let corners = m.triangles.iter().zip(&normals).flat_map(|(t, n)| {
                [0, 1, 2].map(|k| Vertex {
                    pos: m.vertices[t[k] as usize].map(|v| v as f32),
                    normal: n[k].map(|v| v as f32),
                })
            });
            self.shape(corners.collect())
        });
        self.result.origin[3] = 0.0;
    }

    /// Contenant et niveau de silicone (mm).
    pub fn set_cup(&mut self, c: &Container, level: f64) {
        self.cup[0] = Contents::radius(c) as f32;
        self.cup[1] = c.height as f32;
        let wall = 1.0;
        self.liquid = self.shape(lathe(&[
            [0.0, 0.0],
            [c.radius_at(0.0), 0.0],
            [c.radius_at(level), level],
            [0.0, level],
        ]));
        self.glass = self.shape(lathe(&[
            [0.0, -wall],
            [c.radius_at(0.0) + wall, -wall],
            [c.radius_at(c.height) + wall, c.height],
            [c.radius_at(c.height), c.height],
        ]));
    }

    pub fn set_contents(&mut self, contents: &Contents) {
        let [w, h, d] = Contents::DIM.map(|n| n as u32);
        self.queue.write_texture(
            self.contents.as_image_copy(),
            &contents.ids,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: d },
        );
    }

    pub fn set_result(&mut self, map: &SurfaceMap, ids: &[u32]) {
        let positions: Vec<[f32; 4]> = map.positions.iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
        let o = map.origin;
        self.result = ResultBuffers {
            starts: storage(&self.device, &self.queue, &map.starts),
            positions: storage(&self.device, &self.queue, &positions),
            ids: storage(&self.device, &self.queue, ids),
            origin: [o[0] as f32, o[1] as f32, o[2] as f32, map.dx as f32],
            dim: map.dim.map(|n| n as u32),
        };
        self.groups = groups(&self.device, &self.pipelines.layout, &self.uniforms, &self.result, &self.contents);
    }

    /// Met à jour l'origine colorée des particules, sans toucher à la coulée.
    pub fn set_ids(&mut self, ids: &[u32]) {
        self.queue.write_buffer(&self.result.ids, 0, bytemuck::cast_slice(ids));
    }

    /// Charge ou retire le film du remplissage ; les couleurs viennent ensuite par `set_film_ids`.
    pub fn set_film(&mut self, film: Option<&Film>) {
        self.film = film.map(|film| {
            let empty = vec![[0u32; 2]; film.origins.len()];
            let uniform = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("film"),
                size: std::mem::size_of::<FilmUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let frames = [0, 1].map(|_| storage(&self.device, &self.queue, &empty));
            let ids = storage(&self.device, &self.queue, &vec![0u32; film.origins.len()]);
            let falls: Vec<[f32; 2]> = film.release.iter().zip(&film.jet.slim).map(|(t, s)| [*t, *s]).collect();
            let release = storage(&self.device, &self.queue, &falls);
            let buffers = [&uniform, &frames[0], &frames[1], &release, &ids];
            let entries: Vec<_> = (0..).zip(buffers).map(|(binding, b)| wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() }).collect();
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("film"),
                layout: &self.pipelines.film_layout,
                entries: &entries,
            });
            FilmBuffers { uniform, frames, ids, group, count: film.origins.len() as u32, shown: None }
        });
    }

    pub fn set_film_ids(&mut self, ids: &[u32]) {
        if let Some(f) = &self.film {
            self.queue.write_buffer(&f.ids, 0, bytemuck::cast_slice(ids));
        }
    }

    /// Prépare l'affichage du film à l'instant `t` (s).
    pub fn show_film(&mut self, film: &Film, t: f32) {
        let Some(f) = &mut self.film else { return };
        let frames = film.around(t);
        for k in 0..2 {
            if f.shown.is_none_or(|s| s[k] != frames[k]) {
                self.queue.write_buffer(&f.frames[k], 0, bytemuck::cast_slice(&film.packed(frames[k])));
            }
        }
        f.shown = Some(frames);
        let g = (GRAVITY * 1000.0) as f32;
        let [x, y, z] = film.corner;
        let uniform = FilmUniform {
            corner: [x, y, z, film.step],
            time: [t, film.times[frames[0]], film.times[frames[1]], 0.6 * film.dx],
            jet: [film.top, film.jet.speed, g, film.jet.speed / g],
            axis: [film.jet.axis[0], film.jet.axis[1], film.jet.spread, 0.0],
        };
        self.queue.write_buffer(&f.uniform, 0, bytemuck::bytes_of(&uniform));
    }

    pub fn set_palette(&mut self, colors: impl ExactSizeIterator<Item = [u8; 3]>) {
        self.cup[2] = colors.len() as f32;
        for (slot, c) in self.palette.iter_mut().zip(colors) {
            let [r, g, b] = linear_rgb(c);
            *slot = [r, g, b, 1.0];
        }
    }

    /// Portée du vote entre particules voisines, en voxels.
    pub fn set_smoothing(&mut self, voxels: f64) {
        self.cup[3] = voxels as f32;
    }

    /// Dessine un sujet dans `rect`, vu par `camera`.
    pub fn paint(&self, ui: &egui::Ui, rect: egui::Rect, subject: Subject, camera: &Orbit) {
        let shapes = match subject {
            Subject::Part => vec![(Material::Part, self.part.clone())],
            // Le moule apparaît comme du verre autour des billes.
            Subject::Film => vec![(Material::Glass, self.part.clone())],
            Subject::Cup => vec![(Material::Liquid, self.liquid.clone()), (Material::Glass, self.glass.clone())],
        };
        let shapes: Vec<_> = shapes.into_iter().filter_map(|(m, s)| Some((m, s?))).collect();
        let Some((_, frame)) = shapes.last() else { return };
        let aspect = rect.width() / rect.height().max(1.0);
        let slot = (subject == Subject::Cup) as usize;
        self.set_view(slot, frame, camera, aspect);
        let balls = self.film.as_ref().filter(|_| subject == Subject::Film).map(|f| (f.group.clone(), f.count));
        let draw = Draw { pipelines: self.pipelines.clone(), group: self.groups[slot].clone(), shapes, balls };
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, draw));
    }

    fn set_view(&self, slot: usize, frame: &Shape, camera: &Orbit, aspect: f32) {
        let (view_proj, eye) = camera.matrices(frame.center, frame.radius, aspect.max(0.05));
        let d = self.result.dim;
        let uniform = ViewUniform {
            view_proj,
            eye: [eye.x, eye.y, eye.z, 1.0],
            grid_origin: self.result.origin,
            grid_dim: [d[0], d[1], d[2], self.encode_srgb as u32],
            cup: self.cup,
            palette: self.palette,
        };
        self.queue.write_buffer(&self.uniforms[slot], 0, bytemuck::bytes_of(&uniform));
    }

    /// Dessine la pièce hors écran, sur fond transparent. Renvoie des pixels RGBA (sRGB).
    pub fn render_part(&self, camera: &Orbit, [w, h]: [u32; 2]) -> Result<Vec<u8>, String> {
        let part = self.part.clone().ok_or("aucune pièce à dessiner")?;
        let swap = match self.format.remove_srgb_suffix() {
            wgpu::TextureFormat::Rgba8Unorm => false,
            wgpu::TextureFormat::Bgra8Unorm => true,
            other => return Err(format!("format d'écran non pris en charge pour l'export : {other:?}")),
        };
        self.set_view(2, &part, camera, w as f32 / h as f32);
        let texture = |samples, format, usage| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("export"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let target = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let depth_format = egui_wgpu::depth_format_from_bits(DEPTH_BITS, 0).expect("format de profondeur");
        let smooth = texture(SAMPLES as u32, self.format, target);
        let depth = texture(SAMPLES as u32, depth_format, target);
        let flat = texture(1, self.format, target | wgpu::TextureUsages::COPY_SRC);
        let views = [&smooth, &depth, &flat].map(|t| t.create_view(&Default::default()));
        let stride = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("export"),
            size: stride as u64 * h as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("export"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &views[0],
                depth_slice: None,
                resolve_target: Some(&views[2]),
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Discard },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &views[1],
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        let draw = Draw { pipelines: self.pipelines.clone(), group: self.groups[2].clone(), shapes: vec![(Material::Part, part)], balls: None };
        draw.record(&mut pass.forget_lifetime());
        encoder.copy_texture_to_buffer(
            flat.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            },
            flat.size(),
        );
        self.queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| drop(sender.send(r)));
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).map_err(|e| e.to_string())?;
        receiver.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let view = buffer.get_mapped_range(..).map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in view.chunks(stride as usize) {
            for p in row[..(w * 4) as usize].as_chunks::<4>().0 {
                let [r, g, b, a] = if swap { [p[2], p[1], p[0], p[3]] } else { *p };
                // Le lissage des bords a prémultiplié les couleurs ; le PNG les veut entières.
                let whole = |c: u8| if a == 0 { 0 } else { (c as u32 * 255 / a as u32).min(255) as u8 };
                out.extend([whole(r), whole(g), whole(b), a]);
            }
        }
        Ok(out)
    }
}

fn storage<T: Pod>(device: &wgpu::Device, queue: &wgpu::Queue, data: &[T]) -> wgpu::Buffer {
    let bytes: &[u8] = bytemuck::cast_slice(data);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("résultat"),
        size: bytes.len().max(16) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, bytes);
    buffer
}

fn groups(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniforms: &[wgpu::Buffer; 3],
    r: &ResultBuffers,
    contents: &wgpu::Texture,
) -> [wgpu::BindGroup; 3] {
    let view = contents.create_view(&Default::default());
    [0, 1, 2].map(|i| {
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scène"),
            layout,
            entries: &[
                entry(0, uniforms[i].as_entire_binding()),
                entry(1, r.starts.as_entire_binding()),
                entry(2, r.positions.as_entire_binding()),
                entry(3, r.ids.as_entire_binding()),
                entry(4, wgpu::BindingResource::TextureView(&view)),
            ],
        })
    })
}

/// Surface de révolution autour de z, profil (rayon, hauteur) à arêtes vives.
fn lathe(profile: &[[f64; 2]]) -> Vec<Vertex> {
    const TURNS: usize = 96;
    let mut out = Vec::new();
    for s in profile.windows(2) {
        let (dr, dz) = (s[1][0] - s[0][0], s[1][1] - s[0][1]);
        let len = dr.hypot(dz).max(1e-9);
        let point = |p: [f64; 2], i: usize| {
            let (sin, cos) = (i as f64 / TURNS as f64 * std::f64::consts::TAU).sin_cos();
            Vertex {
                pos: [(p[0] * cos) as f32, (p[0] * sin) as f32, p[1] as f32],
                normal: [(dz / len * cos) as f32, (dz / len * sin) as f32, (-dr / len) as f32],
            }
        };
        for i in 0..TURNS {
            let (a, b, c, d) = (point(s[0], i), point(s[0], i + 1), point(s[1], i + 1), point(s[1], i));
            out.extend([a, b, c, a, c, d]);
        }
    }
    out
}

#[derive(Clone, Copy)]
enum Material {
    Part,
    Liquid,
    Glass,
}

struct Draw {
    pipelines: Arc<Pipelines>,
    group: wgpu::BindGroup,
    shapes: Vec<(Material, Arc<Shape>)>,
    balls: Option<(wgpu::BindGroup, u32)>,
}

impl Draw {
    fn record(&self, pass: &mut wgpu::RenderPass<'static>) {
        pass.set_bind_group(0, &self.group, &[]);
        if let Some((group, count)) = &self.balls {
            pass.set_pipeline(&self.pipelines.ball);
            pass.set_bind_group(1, group, &[]);
            pass.draw(0..6, 0..*count);
        }
        for (material, shape) in &self.shapes {
            pass.set_pipeline(match material {
                Material::Part => &self.pipelines.part,
                Material::Liquid => &self.pipelines.liquid,
                Material::Glass => &self.pipelines.glass,
            });
            pass.set_vertex_buffer(0, shape.vertices.slice(..));
            pass.draw(0..shape.count, 0..1);
        }
    }
}

impl egui_wgpu::CallbackTrait for Draw {
    fn paint(&self, _: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, _: &egui_wgpu::CallbackResources) {
        self.record(pass);
    }
}
