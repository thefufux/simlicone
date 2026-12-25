//! Surface continue du silicone dans l'animation, calculée dans l'espace de l'écran : profondeur
//! des billes, lissage, couleur des particules voisines. `scene.wgsl` compose ensuite le tout.

use bytemuck::{Pod, Zeroable};
use eframe::egui_wgpu::wgpu;
use glam::Vec3;

const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Finesse par rapport à l'écran, pour des contours nets, et nombre de pixels à ne pas dépasser.
const OVERSAMPLING: f32 = 2.0;
const MAX_PIXELS: f32 = 6e6;
/// Passes, de la première à la dernière : contours, lissage large (deux fois), puis fin.
const ROUNDS: [usize; 4] = [0, 1, 1, 2];

/// Position de l'œil et rayons vers les bords de l'image (pour une profondeur de 1).
#[derive(Clone, Copy)]
pub struct Eye {
    pub position: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
    /// Distance au centre de la scène.
    pub distance: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    forward: [f32; 4],
}

struct Targets {
    size: [u32; 2],
    raw: wgpu::TextureView,
    smooth: wgpu::TextureView,
    color: wgpu::TextureView,
    z: wgpu::TextureView,
    from_raw: wgpu::BindGroup,
    from_smooth: wgpu::BindGroup,
    result: wgpu::BindGroup,
}

pub struct Surface {
    pub layout: wgpu::BindGroupLayout,
    depth: wgpu::RenderPipeline,
    /// Contours (large, serré), puis lissages large et fin (horizontal, vertical).
    filters: [[wgpu::RenderPipeline; 2]; 3],
    color: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    targets: Option<Targets>,
}

/// Particules à dessiner : groupe du film et nombre.
pub type Balls = Vec<(wgpu::BindGroup, u32)>;

impl Surface {
    pub fn new(device: &wgpu::Device, module: &wgpu::ShaderModule, view: &wgpu::BindGroupLayout, film: &wgpu::BindGroupLayout) -> Self {
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: both,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("surface"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: both,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                texture(1),
                texture(2),
            ],
        });
        let pipeline = |vertex: &str, fragment: &str, groups: &[Option<&wgpu::BindGroupLayout>], format, depth: bool, blend| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(fragment),
                bind_group_layouts: groups,
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module, entry_point: Some(vertex), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: depth.then(|| wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let balls = [Some(view), Some(film), Some(&layout)];
        let screen = [Some(view), None, Some(&layout)];
        Self {
            depth: pipeline("ball_vertex", "ball_depth", &balls, DEPTH, true, None),
            filters: [["contour_wide", "contour_fine"], ["wide_x", "wide_y"], ["polish_x", "polish_y"]].map(|pair| pair.map(|f| pipeline("screen_vertex", f, &screen, DEPTH, false, None))),
            color: pipeline("tint_vertex", "tint", &balls, COLOR, false, Some(wgpu::BlendState { color: add, alpha: add })),
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("surface"),
                size: std::mem::size_of::<Uniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            layout,
            targets: None,
        }
    }

    fn resize(&mut self, device: &wgpu::Device, size: [u32; 2]) {
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let texture = |[width, height]: [u32; 2], format| {
            let sampled = if format == wgpu::TextureFormat::Depth32Float { wgpu::TextureUsages::empty() } else { wgpu::TextureUsages::TEXTURE_BINDING };
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("surface"),
                    size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | sampled,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let (raw, smooth, color) = (texture(size, DEPTH), texture(size, DEPTH), texture(size, COLOR));
        // Tient la place de la couleur pendant qu'on la dessine.
        let none = texture([1, 1], COLOR);
        let group = |depth: &wgpu::TextureView, color: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("surface"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.uniform.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(depth) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(color) },
                ],
            })
        };
        self.targets = Some(Targets {
            size,
            z: texture(size, wgpu::TextureFormat::Depth32Float),
            from_raw: group(&raw, &none),
            from_smooth: group(&smooth, &none),
            result: group(&raw, &color),
            raw, smooth, color,
        });
    }

    /// Calcule la surface pour une vue de `pixels` ; renvoie le groupe à lier pour la composer.
    pub fn render(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, view: &wgpu::BindGroup, (balls, dx): (&Balls, f32), eye: Eye, pixels: [f32; 2]) -> wgpu::BindGroup {
        let scale = OVERSAMPLING.min((MAX_PIXELS / (pixels[0] * pixels[1]).max(1.0)).sqrt());
        self.resize(device, pixels.map(|p| (p * scale).round().clamp(1.0, 8192.0) as u32));
        let t = self.targets.as_ref().unwrap();
        // Pixels par mm à une profondeur de 1 mm.
        let focal = 0.5 * t.size[1] as f32 / eye.up.length();
        let pack = |v: Vec3, w: f32| [v.x, v.y, v.z, w];
        let uniform = Uniform { eye: pack(eye.position, dx), right: pack(eye.right, focal), up: pack(eye.up, eye.distance), forward: pack(eye.forward, 0.0) };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));

        let mut encoder = device.create_command_encoder(&Default::default());
        let mut pass = |target: &wgpu::TextureView, z: Option<&wgpu::TextureView>, pipeline: &wgpu::RenderPipeline, group: &wgpu::BindGroup, balls: Option<&Balls>| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("surface"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: z.map(|view| wgpu::RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, view, &[]);
            pass.set_bind_group(2, group, &[]);
            match balls {
                Some(balls) => {
                    for (film, count) in balls {
                        pass.set_bind_group(1, film, &[]);
                        pass.draw(0..6, 0..*count);
                    }
                }
                None => pass.draw(0..3, 0..1),
            }
        };
        pass(&t.raw, Some(&t.z), &self.depth, &t.from_smooth, Some(balls));
        for k in ROUNDS {
            pass(&t.smooth, None, &self.filters[k][0], &t.from_raw, None);
            pass(&t.raw, None, &self.filters[k][1], &t.from_smooth, None);
        }
        pass(&t.color, None, &self.color, &t.from_raw, Some(balls));
        queue.submit([encoder.finish()]);
        t.result.clone()
    }
}
