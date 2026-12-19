pub mod atlas;
mod charsets;
pub mod crt;
pub mod grid;
mod timing;

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use winit::window::Window;

use atlas::FontRaster;
use crt::{CrtUniforms, PersistUniforms, PostChain};
use grid::{FrameCells, GridPipeline};
use timing::{GpuTimer, Group};

pub const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// How much of the window the bezel takes: >1 shrinks the tube face.
pub const OVERSCAN: f32 = 1.045;

/// The monitor's geometry controls (each -1..1) and the window's aspect
/// ratio, which tilt needs to rotate without skewing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Geometry {
    pub tilt: f32,
    pub pincushion: f32,
    pub trapezoid: f32,
    pub aspect: f32,
}

/// Barrel mapping from window uv to screen-texture uv. Mirrors `crt_map`
/// in crt.wgsl so mouse picking lands on the glyph the user sees. A
/// cylindrical (flat-vertical) tube only bows the horizontal lines.
pub fn crt_map(uv: [f32; 2], k: f32, overscan: f32, cylindrical: bool, geo: Geometry) -> [f32; 2] {
    let dx = uv[0] * 2.0 - 1.0;
    let dy = uv[1] * 2.0 - 1.0;
    let wx = if cylindrical {
        dx
    } else {
        dx * (1.0 + k * dy * dy)
    };
    let wy = dy * (1.0 + k * dx * dx);
    // Geometry controls, as in `geometry` in crt.wgsl.
    let wx = wx * (1.0 + geo.trapezoid * 0.05 * wy) * (1.0 + geo.pincushion * 0.04 * wy * wy);
    let a = geo.tilt * 0.02;
    let asp = if geo.aspect > 0.0 { geo.aspect } else { 1.0 };
    let qx = wx * asp;
    let (rx, ry) = (qx * a.cos() - wy * a.sin(), qx * a.sin() + wy * a.cos());
    let (wx, wy) = (rx / asp, ry);
    [wx * 0.5 * overscan + 0.5, wy * 0.5 * overscan + 0.5]
}

/// Where the cell grid sits inside the offscreen screen texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    pub origin_x: f32,
    pub origin_y: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    pub cols: usize,
    pub rows: usize,
}

const MARGIN_X: f32 = 0.035;
const MARGIN_Y: f32 = 0.045;
/// Fullscreen has no bezel, so the text only keeps a sliver of margin.
const FULLSCREEN_MARGIN: f32 = 0.012;

impl Layout {
    /// `fullscreen` lets the text run nearly to the screen edges.
    pub fn new(width: u32, height: u32, cell_w: f32, cell_h: f32, fullscreen: bool) -> Self {
        let (w, h) = (width as f32, height as f32);
        let (mx, my) = if fullscreen {
            (FULLSCREEN_MARGIN, FULLSCREEN_MARGIN)
        } else {
            (MARGIN_X, MARGIN_Y)
        };
        let avail_w = w * (1.0 - 2.0 * mx);
        let avail_h = h * (1.0 - 2.0 * my);
        let cols = ((avail_w / cell_w).floor() as usize).max(2);
        let rows = ((avail_h / cell_h).floor() as usize).max(1);
        Layout {
            width,
            height,
            origin_x: ((w - cols as f32 * cell_w) / 2.0).floor(),
            origin_y: ((h - rows as f32 * cell_h) / 2.0).floor(),
            cell_w,
            cell_h,
            cols,
            rows,
        }
    }

    /// Window size (physical px) needed to fit `cols` x `rows`.
    pub fn window_size_for(cols: u16, rows: u16, cell_w: f32, cell_h: f32) -> (u32, u32) {
        let w = cols as f32 * cell_w / (1.0 - 2.0 * MARGIN_X) + 2.0;
        let h = rows as f32 * cell_h / (1.0 - 2.0 * MARGIN_Y) + 2.0;
        (w.ceil() as u32, h.ceil() as u32)
    }

    /// Cell under a screen-texture pixel: (column, row, past the cell midpoint).
    pub fn cell_at(&self, x: f32, y: f32) -> (usize, usize, bool) {
        let fx = ((x - self.origin_x) / self.cell_w).max(0.0);
        let fy = ((y - self.origin_y) / self.cell_h).max(0.0);
        let col = (fx as usize).min(self.cols - 1);
        let row = (fy as usize).min(self.rows - 1);
        (col, row, fx.fract() >= 0.5 || fx as usize > col)
    }
}

pub(crate) fn uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

pub(crate) fn texture_entry(binding: u32, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

pub(crate) fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

pub struct Renderer {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_config: wgpu::SurfaceConfiguration,
    grid: GridPipeline,
    post: PostChain,
    pub raster: FontRaster,
    bench: bool,
    /// Per-pass GPU times, while benchmarking.
    timer: Option<GpuTimer>,
    /// How long the last `render` sat waiting for the display.
    pub waited: Duration,
    /// When set, the next presented frame is also written to this PNG.
    pub capture: Option<std::path::PathBuf>,
}

impl Renderer {
    pub async fn new(window: Arc<Window>, raster: FontRaster) -> Result<Self> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let size = window.inner_size();
        let surface = instance
            .create_surface(window.clone())
            .context("creating surface")?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .context("no suitable GPU adapter")?;
        log::info!("GPU: {:?}", adapter.get_info());
        let bench = std::env::var_os("RETROTERM_BENCH").is_some();
        // Packed-float render targets save bandwidth in the CRT chain.
        let mut features = wgpu::Features::RG11B10UFLOAT_RENDERABLE;
        if bench {
            features |= wgpu::Features::TIMESTAMP_QUERY;
        }
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("retroterm"),
                required_features: adapter.features() & features,
                required_limits: wgpu::Limits::downlevel_defaults()
                    .using_resolution(adapter.limits()),
                ..Default::default()
            })
            .await
            .context("requesting device")?;

        let (w, h) = (size.width.max(1), size.height.max(1));
        let mut surface_config = surface
            .get_default_config(&adapter, w, h)
            .context("surface unsupported by adapter")?;
        // The CRT pass works in linear light: an sRGB swapchain encodes the
        // output for free. (Without one, the shader encodes it.)
        let caps = surface.get_capabilities(&adapter);
        log::debug!("surface formats: {:?}", caps.formats);
        let preferred = [
            wgpu::TextureFormat::Bgra8UnormSrgb,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8Unorm,
        ];
        if let Some(f) = preferred.iter().find(|f| caps.formats.contains(f)) {
            surface_config.format = *f;
        }
        log::info!("surface format: {:?}", surface_config.format);
        // RETROTERM_BENCH: draw as fast as possible to measure frame time.
        surface_config.present_mode = if bench {
            wgpu::PresentMode::AutoNoVsync
        } else {
            wgpu::PresentMode::Fifo
        };
        if caps.usages.contains(wgpu::TextureUsages::COPY_SRC) {
            surface_config.usage |= wgpu::TextureUsages::COPY_SRC;
        }
        surface_config.desired_maximum_frame_latency = 2;
        surface.configure(&device, &surface_config);

        let grid = GridPipeline::new(&device);
        let post = PostChain::new(&device, surface_config.format, (w, h));
        let timer = bench.then(|| GpuTimer::new(&device, &queue)).flatten();
        Ok(Renderer {
            window,
            bench,
            timer,
            waited: Duration::ZERO,
            adapter,
            surface,
            device,
            queue,
            surface_config,
            grid,
            post,
            raster,
            capture: None,
        })
    }

    /// Replace the room image reflected in the glass (see `crt::ROOM_SIZE`).
    pub fn set_room(&self, rgba: &[u8]) {
        self.post.set_room(&self.queue, rgba);
    }

    /// Whether the swapchain encodes sRGB itself.
    pub fn srgb_output(&self) -> bool {
        self.surface_config.format.is_srgb()
    }

    pub fn size(&self) -> (u32, u32) {
        (self.surface_config.width, self.surface_config.height)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) == self.size() {
            return;
        }
        self.surface_config.width = w;
        self.surface_config.height = h;
        self.surface.configure(&self.device, &self.surface_config);
        self.post.resize(&self.device, (w, h));
    }

    /// Mean GPU time per pass, for the benchmark.
    pub fn gpu_report(&self) -> Option<String> {
        self.timer.as_ref().map(GpuTimer::report)
    }

    /// Draw one frame; returns false if no frame could be presented.
    /// `changed` says whether `cells` differ from the last presented frame.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        cells: &FrameCells,
        changed: bool,
        persist: &PersistUniforms,
        bloom_spread: f32,
        glow: bool,
        uniforms: &CrtUniforms,
    ) -> bool {
        let acquire = Instant::now();
        let texture = self.surface.get_current_texture();
        self.waited = acquire.elapsed();
        let frame = match texture {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                // On X11 a destroyed window can lose its surface before
                // winit delivers Destroyed. Reconfiguring it panics in wgpu.
                if !self.adapter.is_surface_supported(&self.surface) {
                    return false;
                }
                log::debug!("surface outdated/lost, reconfiguring");
                self.surface.configure(&self.device, &self.surface_config);
                return false;
            }
            _ => {
                log::debug!("surface unavailable (timeout/occluded), skipping frame");
                return false;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        if let Some(t) = &mut self.timer {
            t.begin_frame(&self.device);
        }
        let timer = self.timer.as_ref();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        if changed {
            self.grid.upload_atlas(&self.queue, &mut self.raster);
            self.grid.draw(
                &self.device,
                &self.queue,
                &mut encoder,
                self.post.scene(),
                self.size(),
                cells,
                timer.and_then(|t| t.writes(Group::Grid, true, true)),
            );
        }
        self.post.run(
            &self.queue,
            &mut encoder,
            &view,
            changed,
            persist,
            bloom_spread,
            glow,
            uniforms,
            timer,
        );
        let readback = self.capture.take().and_then(|path| {
            let fmt = self.surface_config.format;
            if fmt.block_copy_size(None) != Some(4) {
                log::error!("screenshot unsupported for surface format {fmt:?}");
                return None;
            }
            if !self
                .surface_config
                .usage
                .contains(wgpu::TextureUsages::COPY_SRC)
            {
                log::error!("screenshot unsupported: swapchain lacks COPY_SRC");
                return None;
            }
            Some((path, self.copy_out(&mut encoder, &frame.texture)))
        });
        if let Some(t) = &self.timer {
            t.resolve(&mut encoder);
        }
        self.queue.submit([encoder.finish()]);
        if let Some(t) = &mut self.timer {
            t.submitted();
        }
        if let Some((path, (buffer, padded_row))) = readback {
            match self.save_png(&path, &buffer, padded_row) {
                Ok(()) => log::info!("screenshot written to {}", path.display()),
                Err(e) => log::error!("screenshot failed: {e:#}"),
            }
        }
        let present = Instant::now();
        if !self.bench {
            // On Wayland this holds back redraws while the window is hidden.
            self.window.pre_present_notify();
        }
        self.queue.present(frame);
        self.waited += present.elapsed();
        true
    }

    fn copy_out(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
    ) -> (wgpu::Buffer, u32) {
        let (w, h) = self.size();
        let padded_row = (w * 4).div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screenshot"),
            size: (padded_row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        (buffer, padded_row)
    }

    fn save_png(
        &self,
        path: &std::path::Path,
        buffer: &wgpu::Buffer,
        padded_row: u32,
    ) -> Result<()> {
        let (w, h) = self.size();
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map_err(|e| anyhow::anyhow!("poll: {e:?}"))?;
        let data = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| anyhow::anyhow!("map: {e:?}"))?;
        let bgra = matches!(
            self.surface_config.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h {
            let start = (row * padded_row) as usize;
            for px in data[start..start + (w * 4) as usize].as_chunks::<4>().0 {
                if bgra {
                    rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
                } else {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
        }
        let file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let mut enc = png::Encoder::new(file, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()?.write_image_data(&rgba)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crt_map_fixed_points() {
        let c = crt_map([0.5, 0.5], 0.1, 1.0, false, Geometry::default());
        assert!((c[0] - 0.5).abs() < 1e-6 && (c[1] - 0.5).abs() < 1e-6);
        // Edge midpoints are not bent without overscan.
        let e = crt_map([1.0, 0.5], 0.1, 1.0, false, Geometry::default());
        assert!((e[0] - 1.0).abs() < 1e-6 && (e[1] - 0.5).abs() < 1e-6);
        // Corners bulge outward.
        let k = crt_map([1.0, 1.0], 0.1, 1.0, false, Geometry::default());
        assert!(k[0] > 1.0 && k[1] > 1.0);
        // Symmetric.
        let a = crt_map([0.2, 0.3], 0.1, OVERSCAN, false, Geometry::default());
        let b = crt_map([0.8, 0.7], 0.1, OVERSCAN, false, Geometry::default());
        assert!((a[0] + b[0] - 1.0).abs() < 1e-5 && (a[1] + b[1] - 1.0).abs() < 1e-5);
        // A cylindrical tube keeps vertical lines straight.
        let cyl = crt_map([1.0, 1.0], 0.1, 1.0, true, Geometry::default());
        assert!((cyl[0] - 1.0).abs() < 1e-6 && cyl[1] > 1.0);
    }

    #[test]
    fn geometry_controls_move_the_picture() {
        let geo = |tilt, pincushion, trapezoid| Geometry {
            tilt,
            pincushion,
            trapezoid,
            aspect: 1.6,
        };
        let at = |uv, g| crt_map(uv, 0.0, 1.0, false, g);
        // Neutral controls change nothing.
        let n = at([0.9, 0.2], geo(0.0, 0.0, 0.0));
        assert!((n[0] - 0.9).abs() < 1e-6 && (n[1] - 0.2).abs() < 1e-6);
        // Trapezoid: the top and bottom edges differ in width.
        let top = at([1.0, 0.0], geo(0.0, 0.0, 1.0));
        let bottom = at([1.0, 1.0], geo(0.0, 0.0, 1.0));
        assert!(top[0] < 1.0 && bottom[0] > 1.0);
        // Pincushion: the corners move, the edge middles don't.
        assert!(at([1.0, 0.0], geo(0.0, 1.0, 0.0))[0] > 1.0);
        assert!((at([1.0, 0.5], geo(0.0, 1.0, 0.0))[0] - 1.0).abs() < 1e-6);
        // Tilt: the center stays, an edge point turns.
        let c = at([0.5, 0.5], geo(1.0, 0.0, 0.0));
        assert!((c[0] - 0.5).abs() < 1e-6 && (c[1] - 0.5).abs() < 1e-6);
        assert!(at([1.0, 0.5], geo(1.0, 0.0, 0.0))[1] > 0.5);
    }

    #[test]
    fn layout_fits_requested_grid() {
        let (cw, ch) = (16.0, 32.0);
        let (w, h) = Layout::window_size_for(100, 30, cw, ch);
        let l = Layout::new(w, h, cw, ch, false);
        assert_eq!((l.cols, l.rows), (100, 30));
        // Fullscreen uses more of the same area.
        let f = Layout::new(w, h, cw, ch, true);
        assert!(f.cols > l.cols && f.rows >= l.rows);
        assert!(f.origin_x >= 0.0 && f.origin_x < l.origin_x);
        assert!(l.origin_x >= 0.0 && l.origin_y >= 0.0);
        let (c, r, _) = l.cell_at(l.origin_x + cw * 3.2, l.origin_y + ch * 5.5);
        assert_eq!((c, r), (3, 5));
        assert_eq!(l.cell_at(-50.0, 1e6).1, 29);
    }
}
