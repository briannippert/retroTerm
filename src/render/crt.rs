//! Post-processing, all in linear light:
//! phosphor persistence → bloom (narrow glow + wide halation) → CRT composite.

use bytemuck::{Pod, Zeroable};

use super::timing::{GpuTimer, Group};
use super::{SCENE_FORMAT, sampler_entry, texture_entry, uniform_entry};

/// Menu swatches shown in true color at once: one per phosphor. Must match
/// the array and loop in shaders/crt.wgsl.
pub const MAX_SWATCHES: usize = 7;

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
    pub h: [f32; 4],
    pub i: [f32; 4],
    pub j: [f32; 4],
    pub k: [f32; 4],
    pub l: [f32; 4],
    pub m: [f32; 4],
    /// Cursor drawn here rather than in the scene: rect (px), color (w: 0
    /// none, 1 solid, 2 block), then cell text, cell background and clear
    /// colors (sRGB).
    pub cursor: [[f32; 4]; 5],
    /// Rects (texture uv x0,y0,x1,y1) shown without mono tint.
    pub swatch: [[f32; 4]; MAX_SWATCHES],
}

/// Phosphor decay for the persistence pass.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct PersistUniforms {
    /// Seconds since the last frame, decay time constant (s), weight of the
    /// slow tail, persistence on (0/1).
    pub a: [f32; 4],
    /// Per-channel time-constant multipliers (rgb).
    pub b: [f32; 4],
}

struct Targets {
    scene: wgpu::TextureView,
    /// Phosphor state ping-pong: rgb = brightness at last excitation, a = age.
    state: [wgpu::TextureView; 2],
    /// What the phosphor emits this frame (linear).
    display: wgpu::TextureView,
    bloom_a: wgpu::TextureView,
    bloom_b: wgpu::TextureView,
    wide_a: wgpu::TextureView,
    wide_b: wgpu::TextureView,
    persist_bg: [wgpu::BindGroup; 2],
    blur_h_bg: wgpu::BindGroup,
    blur_v_bg: wgpu::BindGroup,
    /// Halation blur, run twice: h from the glow, v, then h and v again.
    wide_h1_bg: wgpu::BindGroup,
    wide_h2_bg: wgpu::BindGroup,
    wide_v_bg: wgpu::BindGroup,
    crt_bg: wgpu::BindGroup,
}

struct Buffers {
    persist: wgpu::Buffer,
    blur_h: wgpu::Buffer,
    blur_v: wgpu::Buffer,
    wide_h1: wgpu::Buffer,
    wide_h2: wgpu::Buffer,
    wide_v: wgpu::Buffer,
    crt: wgpu::Buffer,
}

/// Size of the room image reflected in the glass.
pub const ROOM_SIZE: (u32, u32) = (64, 36);

pub struct PostChain {
    persist: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    crt: wgpu::RenderPipeline,
    persist_bgl: wgpu::BindGroupLayout,
    blur_bgl: wgpu::BindGroupLayout,
    crt_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    ub: Buffers,
    /// The room in front of the screen (sRGB RGBA, ROOM_SIZE).
    room: wgpu::Texture,
    room_view: wgpu::TextureView,
    targets: Targets,
    size: (u32, u32),
    /// Format of the emitted-light buffers (display, glow): packed floats
    /// where the GPU can render to them, to save memory bandwidth.
    light: wgpu::TextureFormat,
    frame: usize,
    /// The glow buffers were cleared and glow is still off.
    glow_cleared: bool,
    settle: Settle,
}

/// Everything besides the scene that the persistence and glow passes read.
#[derive(Clone, Copy, PartialEq)]
struct GlowKey {
    /// Time constant, tail weight, on/off and per-channel multipliers.
    decay: [f32; 6],
    bloom_spread: f32,
    glow: bool,
}

/// Tracks whether the persistence and glow passes still have anything to
/// do: once the afterglow of the last change has faded, their output stays
/// the same until the scene or a setting changes.
#[derive(Default)]
struct Settle {
    key: Option<GlowKey>,
    /// Picture time drawn since the last change, seconds.
    quiet: f32,
}

impl Settle {
    /// Whether this frame needs the passes.
    fn advance(&mut self, changed: bool, key: GlowKey, dt: f32, fade: f32) -> bool {
        if changed || self.key != Some(key) {
            self.key = Some(key);
            self.quiet = 0.0;
            return true;
        }
        if self.quiet > fade {
            return false;
        }
        self.quiet += dt;
        true
    }
}

/// Seconds until persist.wgsl cuts any afterglow to zero (below 1/2048),
/// from its decay curve: a fast exponential plus a power-law tail.
fn fade_secs(p: &PersistUniforms) -> f32 {
    let [_, tau, tail, on] = p.a;
    if on < 0.5 {
        return 0.0;
    }
    let slowest = p.b[..3].iter().copied().fold(0.0, f32::max);
    let tau = (tau * slowest).max(1e-4);
    // Give each part half of the cutoff.
    let exponential = 4096f32.ln();
    let power_law = 3.0 * ((4096.0 * tail).sqrt() - 1.0);
    tau * exponential.max(power_law)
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
    vertex: &str,
    src: &str,
    bgl: &wgpu::BindGroupLayout,
    formats: &[wgpu::TextureFormat],
) -> wgpu::RenderPipeline {
    let source = format!(
        "{}\n{}\n{}",
        include_str!("../shaders/fullscreen.wgsl"),
        include_str!("../shaders/color.wgsl"),
        src
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    let targets: Vec<Option<wgpu::ColorTargetState>> = formats
        .iter()
        .map(|&format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        })
        .collect();
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some(vertex),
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
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn target(
    device: &wgpu::Device,
    label: &str,
    (w, h): (u32, u32),
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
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
            format,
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

fn buf(binding: u32, b: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: b.as_entire_binding(),
    }
}

impl PostChain {
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Self {
        let light = if device
            .features()
            .contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE)
        {
            wgpu::TextureFormat::Rg11b10Ufloat
        } else {
            SCENE_FORMAT
        };
        log::info!("light buffers: {light:?}");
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
                // The vertex stage reads the halo for the picture level.
                wgpu::BindGroupLayoutEntry {
                    visibility: S::VERTEX_FRAGMENT,
                    ..sampler_entry(2)
                },
                uniform_entry(3, S::FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    visibility: S::VERTEX_FRAGMENT,
                    ..texture_entry(4, true)
                },
                texture_entry(5, true),
            ],
        });
        let persist = pipeline(
            device,
            "persist",
            "vs_main",
            include_str!("../shaders/persist.wgsl"),
            &persist_bgl,
            &[SCENE_FORMAT, light],
        );
        let blur = pipeline(
            device,
            "blur",
            "vs_main",
            include_str!("../shaders/blur.wgsl"),
            &blur_bgl,
            &[light],
        );
        let crt = pipeline(
            device,
            "crt",
            "vs_crt",
            include_str!("../shaders/crt.wgsl"),
            &crt_bgl,
            &[surface_format],
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let ub = Buffers {
            persist: uniform_buffer(
                device,
                "persist ub",
                std::mem::size_of::<PersistUniforms>() as u64,
            ),
            blur_h: uniform_buffer(device, "blur h ub", 16),
            blur_v: uniform_buffer(device, "blur v ub", 16),
            wide_h1: uniform_buffer(device, "wide h1 ub", 16),
            wide_h2: uniform_buffer(device, "wide h2 ub", 16),
            wide_v: uniform_buffer(device, "wide v ub", 16),
            crt: uniform_buffer(device, "crt ub", std::mem::size_of::<CrtUniforms>() as u64),
        };
        let room = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("room"),
            size: wgpu::Extent3d {
                width: ROOM_SIZE.0,
                height: ROOM_SIZE.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let room_view = room.create_view(&Default::default());
        let targets = Self::make_targets(
            device,
            size,
            light,
            &persist_bgl,
            &blur_bgl,
            &crt_bgl,
            &sampler,
            &ub,
            &room_view,
        );
        PostChain {
            persist,
            blur,
            crt,
            persist_bgl,
            blur_bgl,
            crt_bgl,
            sampler,
            ub,
            room,
            room_view,
            targets,
            size,
            light,
            frame: 0,
            glow_cleared: false,
            settle: Settle::default(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make_targets(
        device: &wgpu::Device,
        (w, h): (u32, u32),
        light: wgpu::TextureFormat,
        persist_bgl: &wgpu::BindGroupLayout,
        blur_bgl: &wgpu::BindGroupLayout,
        crt_bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        ub: &Buffers,
        room: &wgpu::TextureView,
    ) -> Targets {
        let full = (w, h);
        let scene = target(device, "scene", full, SCENE_FORMAT);
        let state = [
            target(device, "phosphor state 0", full, SCENE_FORMAT),
            target(device, "phosphor state 1", full, SCENE_FORMAT),
        ];
        let display = target(device, "display", full, light);
        let half = ((w / 2).max(1), (h / 2).max(1));
        let bloom_a = target(device, "bloom a", half, light);
        let bloom_b = target(device, "bloom b", half, light);
        let quarter = ((w / 4).max(1), (h / 4).max(1));
        let wide_a = target(device, "wide a", quarter, light);
        let wide_b = target(device, "wide b", quarter, light);
        let samp = |b| wgpu::BindGroupEntry {
            binding: b,
            resource: wgpu::BindingResource::Sampler(sampler),
        };
        let persist_bg = [0, 1].map(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("persist bg"),
                layout: persist_bgl,
                entries: &[tex(0, &scene), tex(1, &state[1 - i]), buf(2, &ub.persist)],
            })
        });
        let blur_bg = |label, src: &wgpu::TextureView, b: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: blur_bgl,
                entries: &[tex(0, src), samp(1), buf(2, b)],
            })
        };
        let blur_h_bg = blur_bg("blur h bg", &display, &ub.blur_h);
        let blur_v_bg = blur_bg("blur v bg", &bloom_a, &ub.blur_v);
        let wide_h1_bg = blur_bg("wide h1 bg", &bloom_b, &ub.wide_h1);
        let wide_h2_bg = blur_bg("wide h2 bg", &wide_b, &ub.wide_h2);
        let wide_v_bg = blur_bg("wide v bg", &wide_a, &ub.wide_v);
        let crt_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("crt bg"),
            layout: crt_bgl,
            entries: &[
                tex(0, &display),
                tex(1, &bloom_b),
                samp(2),
                buf(3, &ub.crt),
                tex(4, &wide_b),
                tex(5, room),
            ],
        });
        Targets {
            scene,
            state,
            display,
            bloom_a,
            bloom_b,
            wide_a,
            wide_b,
            persist_bg,
            blur_h_bg,
            blur_v_bg,
            wide_h1_bg,
            wide_h2_bg,
            wide_v_bg,
            crt_bg,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.glow_cleared = false;
        self.settle = Settle::default();
        self.targets = Self::make_targets(
            device,
            size,
            self.light,
            &self.persist_bgl,
            &self.blur_bgl,
            &self.crt_bgl,
            &self.sampler,
            &self.ub,
            &self.room_view,
        );
    }

    /// Replace the room image: ROOM_SIZE sRGB RGBA pixels.
    pub fn set_room(&self, queue: &wgpu::Queue, rgba: &[u8]) {
        let (w, h) = ROOM_SIZE;
        if rgba.len() != (w * h * 4) as usize {
            log::warn!("room image has the wrong size");
            return;
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.room,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }

    /// The offscreen texture the grid should be drawn into.
    pub fn scene(&self) -> &wgpu::TextureView {
        &self.targets.scene
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        changed: bool,
        persist: &PersistUniforms,
        bloom_spread: f32,
        glow: bool,
        uniforms: &CrtUniforms,
        timer: Option<&GpuTimer>,
    ) {
        let time = |g, first, last| timer.and_then(|t| t.writes(g, first, last));
        queue.write_buffer(&self.ub.crt, 0, bytemuck::bytes_of(uniforms));
        let key = GlowKey {
            decay: [
                persist.a[1],
                persist.a[2],
                persist.a[3],
                persist.b[0],
                persist.b[1],
                persist.b[2],
            ],
            bloom_spread,
            glow,
        };
        if self
            .settle
            .advance(changed, key, persist.a[0], fade_secs(persist))
        {
            self.light_passes(queue, encoder, persist, bloom_spread, glow, timer);
        }
        let crt_time = time(Group::Crt, true, true);
        fullscreen_pass(
            encoder,
            "crt",
            output,
            &self.crt,
            &self.targets.crt_bg,
            crt_time,
        );
    }

    /// Phosphor persistence, then the glow blurred from its result.
    fn light_passes(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        persist: &PersistUniforms,
        bloom_spread: f32,
        glow: bool,
        timer: Option<&GpuTimer>,
    ) {
        let time = |g, first, last| timer.and_then(|t| t.writes(g, first, last));
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let step = |x: f32, y: f32| bytemuck::cast_slice::<f32, u8>(&[x, y, 0.0, 0.0]).to_vec();
        queue.write_buffer(&self.ub.persist, 0, bytemuck::bytes_of(persist));
        queue.write_buffer(&self.ub.blur_h, 0, &step(bloom_spread / w, 0.0));
        queue.write_buffer(&self.ub.blur_v, 0, &step(0.0, bloom_spread / h));
        // Halation: light scattered inside the faceplate, much wider. Steps
        // stay under ~2 source texels so the taps don't leave gaps (streaks).
        let k = (bloom_spread / 1.6).clamp(0.5, 1.5);
        queue.write_buffer(&self.ub.wide_h1, 0, &step(4.0 * k / w, 0.0));
        queue.write_buffer(&self.ub.wide_h2, 0, &step(6.0 * k / w, 0.0));
        queue.write_buffer(&self.ub.wide_v, 0, &step(0.0, 6.0 * k / h));

        self.frame ^= 1;
        let i = self.frame;
        let t = &self.targets;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("persist"),
                color_attachments: &[Some(attachment(&t.state[i])), Some(attachment(&t.display))],
                depth_stencil_attachment: None,
                timestamp_writes: time(Group::Persist, true, true),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.persist);
            pass.set_bind_group(0, &t.persist_bg[i], &[]);
            pass.draw(0..3, 0..1);
        }
        // The glow buffers also feed the bezel reflection and the picture
        // level; without glow (or effects) they're cleared once and skipped.
        if glow || !self.glow_cleared {
            self.glow_cleared = !glow;
            let passes = [
                ("blur h", &t.bloom_a, &t.blur_h_bg),
                ("blur v", &t.bloom_b, &t.blur_v_bg),
                ("wide h1", &t.wide_a, &t.wide_h1_bg),
                ("wide v1", &t.wide_b, &t.wide_v_bg),
                ("wide h2", &t.wide_a, &t.wide_h2_bg),
                ("wide v2", &t.wide_b, &t.wide_v_bg),
            ];
            for (k, (label, view, bg)) in passes.into_iter().enumerate() {
                if glow {
                    let t = time(Group::Blur, k == 0, k == 5);
                    fullscreen_pass(encoder, label, view, &self.blur, bg, t);
                } else {
                    clear_pass(encoder, label, view);
                }
            }
        }
    }
}

fn attachment(view: &wgpu::TextureView) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            store: wgpu::StoreOp::Store,
        },
    }
}

fn clear_pass(encoder: &mut wgpu::CommandEncoder, label: &str, view: &wgpu::TextureView) {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(attachment(view))],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

fn fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites>,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(attachment(view))],
        depth_stencil_attachment: None,
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn persist(tau: f32, tail: f32, on: bool) -> PersistUniforms {
        PersistUniforms {
            a: [1.0 / 60.0, tau, tail, on as u32 as f32],
            b: [1.0, 0.6, 0.3, 0.0],
        }
    }

    #[test]
    fn afterglow_is_gone_after_fade_secs() {
        // The curve in persist.wgsl.
        let decay = |age: f32, tau: f32, tail: f32| {
            let x = 1.0 + age / (tau * 3.0);
            (1.0 - tail) * (-age / tau).exp() + tail / (x * x)
        };
        for tau in [0.02, 0.07, 0.25, 0.5] {
            for tail in [0.10, 0.15, 0.25, 0.45] {
                let t = fade_secs(&persist(tau, tail, true));
                assert!(decay(t, tau, tail) < 1.0 / 2048.0, "{tau} {tail}");
                assert!(decay(t * 0.5, tau, tail) > 1.0 / 2048.0, "{tau} {tail}");
            }
        }
        assert_eq!(fade_secs(&persist(0.07, 0.25, false)), 0.0);
    }

    #[test]
    fn light_passes_rest_once_settled() {
        let key = GlowKey {
            decay: [0.0; 6],
            bloom_spread: 1.6,
            glow: true,
        };
        let mut s = Settle::default();
        assert!(s.advance(false, key, 0.1, 0.25), "first frame");
        for _ in 0..3 {
            assert!(s.advance(false, key, 0.1, 0.25), "still fading");
        }
        assert!(!s.advance(false, key, 0.1, 0.25), "settled");
        assert!(s.advance(true, key, 0.1, 0.25), "scene changed");
        for _ in 0..4 {
            s.advance(false, key, 0.1, 0.25);
        }
        let brighter = GlowKey {
            bloom_spread: 2.0,
            ..key
        };
        assert!(s.advance(false, brighter, 0.1, 0.25), "setting changed");
    }
}
