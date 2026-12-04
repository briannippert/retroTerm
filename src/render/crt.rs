//! Post-processing: phosphor persistence → bloom blur → CRT composite.

use bytemuck::{Pod, Zeroable};

use super::{SCENE_FORMAT, sampler_entry, texture_entry, uniform_entry};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct CrtUniforms {
    pub a: [f32; 4],
    pub b: [f32; 4],
    pub c: [f32; 4],
    pub d: [f32; 4],
    pub e: [f32; 4],
    pub f: [f32; 4],
    pub g: [f32; 4],
    /// Up to four rects (texture uv x0,y0,x1,y1) shown without mono tint.
    pub swatch: [[f32; 4]; 4],
}

struct Targets {
    scene: wgpu::TextureView,
    history: [wgpu::TextureView; 2],
    bloom_a: wgpu::TextureView,
    persist_bg: [wgpu::BindGroup; 2],
    blur_h_bg: [wgpu::BindGroup; 2],
    blur_v_bg: wgpu::BindGroup,
    crt_bg: [wgpu::BindGroup; 2],
    bloom_b: wgpu::TextureView,
}

pub struct PostChain {
    persist: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    crt: wgpu::RenderPipeline,
    persist_bgl: wgpu::BindGroupLayout,
    blur_bgl: wgpu::BindGroupLayout,
    crt_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    persist_ub: wgpu::Buffer,
    blur_h_ub: wgpu::Buffer,
    blur_v_ub: wgpu::Buffer,
    crt_ub: wgpu::Buffer,
    targets: Targets,
    size: (u32, u32),
    frame: usize,
}

fn uniform_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn pipeline(
    device: &wgpu::Device,
    label: &str,
    src: &str,
    bgl: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let source = format!("{}\n{}", include_str!("../shaders/fullscreen.wgsl"), src);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn target(device: &wgpu::Device, label: &str, w: u32, h: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w.max(1),
                height: h.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn tex(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

impl PostChain {
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Self {
        use wgpu::ShaderStages as S;
        let persist_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("persist bgl"),
            entries: &[
                texture_entry(0, false),
                texture_entry(1, false),
                uniform_entry(2, S::FRAGMENT),
            ],
        });
        let blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blur bgl"),
            entries: &[
                texture_entry(0, true),
                sampler_entry(1),
                uniform_entry(2, S::FRAGMENT),
            ],
        });
        let crt_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("crt bgl"),
            entries: &[
                texture_entry(0, true),
                texture_entry(1, true),
                sampler_entry(2),
                uniform_entry(3, S::FRAGMENT),
            ],
        });
        let persist = pipeline(
            device,
            "persist",
            include_str!("../shaders/persist.wgsl"),
            &persist_bgl,
            SCENE_FORMAT,
        );
        let blur = pipeline(
            device,
            "blur",
            include_str!("../shaders/blur.wgsl"),
            &blur_bgl,
            SCENE_FORMAT,
        );
        let crt = pipeline(
            device,
            "crt",
            include_str!("../shaders/crt.wgsl"),
            &crt_bgl,
            surface_format,
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let persist_ub = uniform_buffer(device, "persist ub", 16);
        let blur_h_ub = uniform_buffer(device, "blur h ub", 16);
        let blur_v_ub = uniform_buffer(device, "blur v ub", 16);
        let crt_ub = uniform_buffer(device, "crt ub", std::mem::size_of::<CrtUniforms>() as u64);

        let targets = Self::make_targets(
            device,
            size,
            &persist_bgl,
            &blur_bgl,
            &crt_bgl,
            &sampler,
            &persist_ub,
            &blur_h_ub,
            &blur_v_ub,
            &crt_ub,
        );
        PostChain {
            persist,
            blur,
            crt,
            persist_bgl,
            blur_bgl,
            crt_bgl,
            sampler,
            persist_ub,
            blur_h_ub,
            blur_v_ub,
            crt_ub,
            targets,
            size,
            frame: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make_targets(
        device: &wgpu::Device,
        (w, h): (u32, u32),
        persist_bgl: &wgpu::BindGroupLayout,
        blur_bgl: &wgpu::BindGroupLayout,
        crt_bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        persist_ub: &wgpu::Buffer,
        blur_h_ub: &wgpu::Buffer,
        blur_v_ub: &wgpu::Buffer,
        crt_ub: &wgpu::Buffer,
    ) -> Targets {
        let scene = target(device, "scene", w, h);
        let history = [
            target(device, "history 0", w, h),
            target(device, "history 1", w, h),
        ];
        let (bw, bh) = ((w / 2).max(1), (h / 2).max(1));
        let bloom_a = target(device, "bloom a", bw, bh);
        let bloom_b = target(device, "bloom b", bw, bh);
        let samp = |b| wgpu::BindGroupEntry {
            binding: b,
            resource: wgpu::BindingResource::Sampler(sampler),
        };
        let persist_bg = [0, 1].map(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("persist bg"),
                layout: persist_bgl,
                entries: &[
                    tex(0, &scene),
                    tex(1, &history[1 - i]),
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: persist_ub.as_entire_binding(),
                    },
                ],
            })
        });
        let blur_h_bg = [0, 1].map(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("blur h bg"),
                layout: blur_bgl,
                entries: &[
                    tex(0, &history[i]),
                    samp(1),
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: blur_h_ub.as_entire_binding(),
                    },
                ],
            })
        });
        let blur_v_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blur v bg"),
            layout: blur_bgl,
            entries: &[
                tex(0, &bloom_a),
                samp(1),
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: blur_v_ub.as_entire_binding(),
                },
            ],
        });
        let crt_bg = [0, 1].map(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("crt bg"),
                layout: crt_bgl,
                entries: &[
                    tex(0, &history[i]),
                    tex(1, &bloom_b),
                    samp(2),
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: crt_ub.as_entire_binding(),
                    },
                ],
            })
        });
        Targets {
            scene,
            history,
            bloom_a,
            bloom_b,
            persist_bg,
            blur_h_bg,
            blur_v_bg,
            crt_bg,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.targets = Self::make_targets(
            device,
            size,
            &self.persist_bgl,
            &self.blur_bgl,
            &self.crt_bgl,
            &self.sampler,
            &self.persist_ub,
            &self.blur_h_ub,
            &self.blur_v_ub,
            &self.crt_ub,
        );
    }

    /// The offscreen texture the grid should be drawn into.
    pub fn scene(&self) -> &wgpu::TextureView {
        &self.targets.scene
    }

    pub fn run(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        decay: f32,
        bloom_spread: f32,
        uniforms: &CrtUniforms,
    ) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        queue.write_buffer(
            &self.persist_ub,
            0,
            bytemuck::cast_slice(&[decay, 0.0, 0.0, 0.0]),
        );
        queue.write_buffer(
            &self.blur_h_ub,
            0,
            bytemuck::cast_slice(&[bloom_spread / w, 0.0, 0.0, 0.0]),
        );
        queue.write_buffer(
            &self.blur_v_ub,
            0,
            bytemuck::cast_slice(&[0.0, 2.0 * bloom_spread / h, 0.0, 0.0]),
        );
        queue.write_buffer(&self.crt_ub, 0, bytemuck::bytes_of(uniforms));

        self.frame ^= 1;
        let i = self.frame;
        let t = &self.targets;
        fullscreen_pass(
            encoder,
            "persist",
            &t.history[i],
            &self.persist,
            &t.persist_bg[i],
        );
        fullscreen_pass(encoder, "blur h", &t.bloom_a, &self.blur, &t.blur_h_bg[i]);
        fullscreen_pass(encoder, "blur v", &t.bloom_b, &self.blur, &t.blur_v_bg);
        fullscreen_pass(encoder, "crt", output, &self.crt, &t.crt_bg[i]);
    }
}

fn fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}
