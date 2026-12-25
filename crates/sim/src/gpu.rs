//! Accès au GPU, partagé par toutes les simulations.

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub name: String,
}

impl Gpu {
    pub fn new() -> Result<Self, String> {
        pollster::block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    ..Default::default()
                })
                .await
                .map_err(|e| format!("aucun GPU compatible : {e}"))?;
            let info = adapter.get_info();
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("simlicone"),
                    required_limits: adapter.limits(),
                    ..Default::default()
                })
                .await
                .map_err(|e| format!("GPU inaccessible : {e}"))?;
            Ok(Self { device, queue, name: format!("{} ({:?})", info.name, info.backend) })
        })
    }

    pub(crate) fn read<T: bytemuck::Pod>(&self, src: &wgpu::Buffer) -> Vec<T> {
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lecture"),
            size: src.size(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(src, 0, &staging, 0, src.size());
        self.queue.submit([enc.finish()]);
        staging.map_async(wgpu::MapMode::Read, .., |r| r.expect("lecture GPU"));
        self.wait();
        let view = staging.get_mapped_range(..).expect("lecture GPU");
        bytemuck::pod_collect_to_vec(&view)
    }

    pub(crate) fn wait(&self) {
        self.device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
            .expect("GPU perdu");
    }
}
