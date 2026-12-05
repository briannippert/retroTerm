//! The room in front of the screen, for the reflection in the glass and the
//! light falling on it: a built-in stand-in room, or the webcam's view.
//!
//! Webcam frames are shrunk to a tiny, mirrored image on the capture thread
//! straight away (`ROOM_SIZE`, 64x36). Nothing else of them is kept, and
//! nothing is saved or sent anywhere.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::render::crt::ROOM_SIZE;

/// A room image: sRGB RGBA pixels (`ROOM_SIZE`) and its average color in
/// linear light.
#[derive(Clone, Debug, PartialEq)]
pub struct Room {
    pub rgba: Vec<u8>,
    pub avg: [f32; 3],
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

impl Room {
    fn from_rgb(px: &[[f32; 3]]) -> Room {
        let mut rgba = Vec::with_capacity(px.len() * 4);
        let mut sum = [0.0f32; 3];
        for p in px {
            for (k, c) in p.iter().enumerate() {
                let c = c.clamp(0.0, 1.0);
                rgba.push((c * 255.0).round() as u8);
                sum[k] += srgb_to_linear(c);
            }
            rgba.push(255);
        }
        let n = px.len().max(1) as f32;
        Room {
            rgba,
            avg: sum.map(|s| s / n),
        }
    }

    /// Move this room a step toward `next` (0..1 of the way), so the
    /// reflection drifts instead of jumping when the camera's exposure
    /// shifts or someone moves.
    pub fn blend_toward(&mut self, next: &Room, k: f32) {
        if self.rgba.len() != next.rgba.len() {
            *self = next.clone();
            return;
        }
        for (a, b) in self.rgba.iter_mut().zip(&next.rgba) {
            *a = (*a as f32 + (*b as f32 - *a as f32) * k).round() as u8;
        }
        for (a, b) in self.avg.iter_mut().zip(next.avg) {
            *a += (b - *a) * k;
        }
    }

    /// A stand-in room for when the webcam is off: a softly lit wall with a
    /// warm lamp to one side and a cooler window to the other, and a darker
    /// floor. Already mirrored, like a reflection.
    pub fn stand_in() -> Room {
        let (w, h) = ROOM_SIZE;
        let blob = |x: f32, y: f32, cx: f32, cy: f32, r: f32| {
            let d = ((x - cx) * (x - cx) * 0.6 + (y - cy) * (y - cy)) / (r * r);
            (-d).exp()
        };
        let px: Vec<[f32; 3]> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                let wall = 0.22 - 0.06 * v;
                let floor = if v > 0.75 { (v - 0.75) * 0.5 } else { 0.0 };
                let lamp = blob(u, v, 0.22, 0.3, 0.16);
                let window = blob(u, v, 0.78, 0.35, 0.22) * (1.0 - v);
                [
                    wall - floor + lamp * 0.75 + window * 0.35,
                    wall * 0.97 - floor + lamp * 0.6 + window * 0.42,
                    wall * 0.92 - floor + lamp * 0.38 + window * 0.55,
                ]
            })
            .collect();
        Room::from_rgb(&px)
    }
}

/// Camera pixel layouts we can read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Yuyv,
    Nv12,
    Rgb,
    Bgr,
    Gray,
}

impl PixelFormat {
    /// Bytes per pixel in the first (or only) plane.
    fn bytes_per_px(self) -> usize {
        match self {
            PixelFormat::Yuyv => 2,
            PixelFormat::Nv12 | PixelFormat::Gray => 1,
            PixelFormat::Rgb | PixelFormat::Bgr => 3,
        }
    }

    /// Plane rows (NV12's chroma plane adds half as many again).
    fn rows(self, h: usize) -> usize {
        if self == PixelFormat::Nv12 {
            h + h / 2
        } else {
            h
        }
    }

    /// The row stride of a `len`-byte frame: frames from some cameras pad
    /// every row, so it's the buffer size over the rows when that divides
    /// evenly into at least a full row, else rows are packed.
    pub fn stride(self, w: usize, h: usize, len: usize) -> usize {
        let rows = self.rows(h).max(1);
        let packed = w * self.bytes_per_px();
        if len.is_multiple_of(rows) && len / rows >= packed {
            len / rows
        } else {
            packed
        }
    }
}

/// BT.601 limited-range YCbCr to RGB, 0..1.
fn yuv(y: u8, u: u8, v: u8) -> [f32; 3] {
    let y = (y as f32 - 16.0) * (1.0 / 219.0);
    let u = (u as f32 - 128.0) * (1.0 / 224.0);
    let v = (v as f32 - 128.0) * (1.0 / 224.0);
    [y + 1.402 * v, y - 0.344 * u - 0.714 * v, y + 1.772 * u]
}

/// Shrink a camera frame to a mirrored `ROOM_SIZE` room image by averaging
/// boxes of pixels. `stride` is the bytes per row. None if the buffer is too
/// small for the format and size.
pub fn shrink(fmt: PixelFormat, w: usize, h: usize, stride: usize, data: &[u8]) -> Option<Room> {
    if w < 2 || h < 2 || stride < w * fmt.bytes_per_px() || data.len() < stride * fmt.rows(h) {
        return None;
    }
    let pixel = |x: usize, y: usize| -> [f32; 3] {
        match fmt {
            PixelFormat::Rgb | PixelFormat::Bgr => {
                let i = y * stride + x * 3;
                let (r, b) = if fmt == PixelFormat::Rgb {
                    (data[i], data[i + 2])
                } else {
                    (data[i + 2], data[i])
                };
                [
                    r as f32 / 255.0,
                    data[i + 1] as f32 / 255.0,
                    b as f32 / 255.0,
                ]
            }
            PixelFormat::Gray => [data[y * stride + x] as f32 / 255.0; 3],
            PixelFormat::Yuyv => {
                let base = y * stride + (x & !1) * 2;
                yuv(data[base + (x & 1) * 2], data[base + 1], data[base + 3])
            }
            PixelFormat::Nv12 => {
                let uv = stride * h + (y / 2) * stride + (x & !1);
                yuv(data[y * stride + x], data[uv], data[uv + 1])
            }
        }
    };
    let (ow, oh) = (ROOM_SIZE.0 as usize, ROOM_SIZE.1 as usize);
    let mut px = vec![[0.0f32; 3]; ow * oh];
    for oy in 0..oh {
        let (y0, y1) = (oy * h / oh, ((oy + 1) * h / oh).max(oy * h / oh + 1));
        for ox in 0..ow {
            let (x0, x1) = (ox * w / ow, ((ox + 1) * w / ow).max(ox * w / ow + 1));
            let mut sum = [0.0f32; 3];
            let mut n = 0.0;
            // Every other pixel is plenty for a 64x36 average.
            for y in (y0..y1).step_by(2) {
                for x in (x0..x1).step_by(2) {
                    let p = pixel(x, y);
                    sum = [sum[0] + p[0], sum[1] + p[1], sum[2] + p[2]];
                    n += 1.0;
                }
            }
            // Mirrored, as the glass would show it.
            px[oy * ow + (ow - 1 - ox)] = sum.map(|s| s / n);
        }
    }
    Some(Room::from_rgb(&px))
}

#[derive(Clone, Debug, PartialEq)]
pub enum CamStatus {
    Starting,
    /// Waiting for the user to answer the system's camera-access prompt.
    AwaitingPermission,
    Running,
    Failed(String),
}

struct Shared {
    stop: AtomicBool,
    latest: Mutex<Option<Room>>,
    status: Mutex<CamStatus>,
}

/// The webcam, capturing a few tiny frames a second on its own thread
/// while this lives. Dropping it closes the camera.
pub struct Webcam {
    shared: Arc<Shared>,
}

/// Why the webcam can't be used from this process, if it can't.
///
/// macOS terminates any process that touches the camera without a camera
/// usage description, and only an app bundle carries one (retroTerm.app's
/// Info.plist). A bare binary run from a terminal would be killed outright,
/// so the webcam is refused there instead.
pub fn unavailable_reason() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        let exe = std::env::current_exe().ok()?;
        if !in_app_bundle(&exe) {
            return Some("the webcam needs retroTerm.app on macOS");
        }
    }
    None
}

/// Whether `exe` sits in an app bundle: Something.app/Contents/MacOS/exe.
fn in_app_bundle(exe: &std::path::Path) -> bool {
    let mut parts = exe.ancestors().skip(1);
    let macos = parts.next().and_then(|p| p.file_name());
    let contents = parts.next().and_then(|p| p.file_name());
    let app = parts.next().and_then(|p| p.extension());
    macos.is_some_and(|n| n == "MacOS")
        && contents.is_some_and(|n| n == "Contents")
        && app.is_some_and(|e| e == "app")
}

impl Webcam {
    pub fn start() -> Webcam {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            latest: Mutex::new(None),
            status: Mutex::new(CamStatus::Starting),
        });
        let s = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("webcam".into())
            .spawn(move || {
                let result = capture(&s);
                let status = match result {
                    Ok(()) => CamStatus::Starting,
                    Err(e) => {
                        log::warn!("webcam: {e:#}");
                        CamStatus::Failed(e.to_string())
                    }
                };
                if let Ok(mut st) = s.status.lock() {
                    *st = status;
                }
            });
        if let Err(e) = spawned
            && let Ok(mut st) = shared.status.lock()
        {
            *st = CamStatus::Failed(e.to_string());
        }
        Webcam { shared }
    }

    /// The newest room image since the last call, if any.
    pub fn take(&self) -> Option<Room> {
        self.shared.latest.lock().ok()?.take()
    }

    pub fn status(&self) -> CamStatus {
        self.shared
            .status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(CamStatus::Starting)
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        // The thread notices within a frame or two and closes the camera.
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// A camera mode: width, height, frames per second.
pub type Mode = (u32, u32, u32);

/// The camera mode to capture in: the smallest at least 320 px wide (or
/// the largest there is, if all are smaller), at its highest frame rate.
/// A 64x36 image needs no more, and small frames cost little to read. The
/// highest rate because nokhwa's macOS backend lists each frame-rate range
/// as its minimum and maximum but can only set the maximum.
pub fn pick_mode(modes: &[Mode]) -> Option<Mode> {
    let big_enough = modes
        .iter()
        .filter(|m| m.0 >= 320)
        .min_by_key(|m| (m.0, m.1));
    let size = big_enough.or_else(|| modes.iter().max_by_key(|m| (m.0, m.1)))?;
    modes
        .iter()
        .filter(|m| (m.0, m.1) == (size.0, size.1))
        .max_by_key(|m| m.2)
        .copied()
}

/// How often a frame is used. The room changes slowly, and the picture
/// blends each one in gradually anyway.
const FRAME_INTERVAL: Duration = Duration::from_millis(200);

fn capture(s: &Shared) -> anyhow::Result<()> {
    use nokhwa::Camera;
    use nokhwa::utils::{
        CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
    };

    #[cfg(target_os = "macos")]
    {
        // Ask for camera access (macOS shows its prompt the first time).
        if !nokhwa::nokhwa_check()
            && let Ok(mut st) = s.status.lock()
        {
            *st = CamStatus::AwaitingPermission;
        }
        log::info!("webcam: requesting camera access");
        let (tx, rx) = std::sync::mpsc::channel();
        nokhwa::nokhwa_initialize(move |ok| {
            let _ = tx.send(ok);
        });
        match rx.recv_timeout(Duration::from_secs(120)) {
            Ok(true) => log::info!("webcam: camera access granted"),
            Ok(false) => anyhow::bail!(
                "camera access was denied (System Settings → Privacy & Security → Camera)"
            ),
            Err(_) => anyhow::bail!("no answer to the camera access request"),
        }
    }

    const FORMATS: [FrameFormat; 5] = [
        FrameFormat::YUYV,
        FrameFormat::NV12,
        FrameFormat::RAWRGB,
        FrameFormat::RAWBGR,
        FrameFormat::GRAY,
    ];
    // Open at the highest frame rate (a mode every backend can set), then
    // choose a small mode ourselves: nokhwa's "closest" request fails unless
    // the camera has the exact size asked for.
    let req =
        RequestedFormat::with_formats(RequestedFormatType::AbsoluteHighestFrameRate, &FORMATS);
    let mut cam = Camera::new(CameraIndex::Index(0), req)?;
    let current = cam.camera_format().format();
    let mut modes: Vec<Mode> = cam
        .compatible_camera_formats()
        .map(|all| {
            all.iter()
                .filter(|f| f.format() == current)
                .map(|f| (f.width(), f.height(), f.frame_rate()))
                .collect()
        })
        .unwrap_or_default();
    if modes.is_empty() {
        // nokhwa's macOS backend lists the modes of every format *except*
        // the one asked about, so ask about one it never reports (BGR).
        if let Ok(map) = cam.compatible_list_by_resolution(FrameFormat::RAWBGR) {
            modes = map
                .iter()
                .flat_map(|(r, fps)| fps.iter().map(|&f| (r.width(), r.height(), f)))
                .collect();
        }
    }
    let pick = pick_mode(&modes);
    log::info!("webcam: {} modes, picked {pick:?}", modes.len());
    if let Some((w, h, fps)) = pick {
        let fmt = CameraFormat::new_from(w, h, current, fps);
        if fmt != cam.camera_format()
            && let Err(e) = cam.set_camera_requset(RequestedFormat::with_formats(
                RequestedFormatType::Exact(fmt),
                &FORMATS,
            ))
        {
            log::info!("webcam: keeping {}: {e}", cam.camera_format());
        }
    }
    log::info!("webcam: {}", cam.camera_format());
    cam.open_stream()?;
    let mut logged = false;
    let mut frames = 0u32;
    if let Ok(mut st) = s.status.lock() {
        *st = CamStatus::Running;
    }
    let mut result = Ok(());
    let mut last = std::time::Instant::now() - FRAME_INTERVAL;
    while !s.stop.load(Ordering::Relaxed) {
        // Take every frame as it comes: nokhwa's macOS backend queues them
        // all, oldest first, so reading slowly would fall ever further
        // behind (and hold every frame in memory). Only some are used.
        let frame = match cam.frame() {
            Ok(f) => f,
            Err(e) => {
                result = Err(e.into());
                break;
            }
        };
        if last.elapsed() < FRAME_INTERVAL {
            continue;
        }
        last = std::time::Instant::now();
        let fmt = match frame.source_frame_format() {
            FrameFormat::YUYV => PixelFormat::Yuyv,
            FrameFormat::NV12 => PixelFormat::Nv12,
            FrameFormat::RAWRGB => PixelFormat::Rgb,
            FrameFormat::RAWBGR => PixelFormat::Bgr,
            FrameFormat::GRAY => PixelFormat::Gray,
            other => {
                result = Err(anyhow::anyhow!("unsupported camera format {other}"));
                break;
            }
        };
        let res = frame.resolution();
        let (w, h) = (res.width() as usize, res.height() as usize);
        let data = frame.buffer();
        let stride = fmt.stride(w, h, data.len());
        let room = shrink(fmt, w, h, stride, data);
        if !logged {
            logged = true;
            log::info!(
                "webcam: first frame {fmt:?} {w}x{h}, {} bytes, stride {stride}, room {:?}",
                data.len(),
                room.as_ref().map(|r| r.avg)
            );
        }
        frames += 1;
        if frames.is_multiple_of(25)
            && let Some(r) = &room
        {
            log::debug!("webcam: room average {:?}", r.avg);
        }
        match room {
            Some(room) => {
                if let Ok(mut latest) = s.latest.lock() {
                    *latest = Some(room);
                }
            }
            None => {
                result = Err(anyhow::anyhow!(
                    "unexpected frame: {} bytes for {w}x{h} {fmt:?}",
                    data.len()
                ));
                break;
            }
        }
    }
    let _ = cam.stop_stream();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size() -> usize {
        (ROOM_SIZE.0 * ROOM_SIZE.1) as usize
    }

    #[test]
    fn stand_in_room_is_dim_and_warm() {
        let r = Room::stand_in();
        assert_eq!(r.rgba.len(), size() * 4);
        let lum = 0.2126 * r.avg[0] + 0.7152 * r.avg[1] + 0.0722 * r.avg[2];
        assert!(lum > 0.02 && lum < 0.3, "{lum}");
        // The lamp is brighter than the floor.
        let at = |x: u32, y: u32| r.rgba[((y * ROOM_SIZE.0 + x) * 4) as usize];
        assert!(at(14, 11) > at(32, 34));
    }

    #[test]
    fn shrink_reads_each_format_and_mirrors() {
        let (w, h) = (128, 72);
        // Left half bright red, right half black.
        let mut rgb = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in 0..w / 2 {
                rgb[(y * w + x) * 3] = 255;
            }
        }
        let r = shrink(PixelFormat::Rgb, w, h, w * 3, &rgb).unwrap();
        assert_eq!(r.rgba.len(), size() * 4);
        fn px(r: &Room, x: u32) -> &[u8] {
            &r.rgba[(x * 4) as usize..(x * 4 + 3) as usize]
        }
        // Mirrored: the red is on the right now.
        assert_eq!(px(&r, ROOM_SIZE.0 - 1), &[255, 0, 0]);
        assert_eq!(px(&r, 0), &[0, 0, 0]);
        assert!((r.avg[0] - 0.5).abs() < 0.01 && r.avg[1] < 0.01);

        let bgr: Vec<u8> = rgb.chunks(3).flat_map(|p| [p[2], p[1], p[0]]).collect();
        assert_eq!(shrink(PixelFormat::Bgr, w, h, w * 3, &bgr).unwrap(), r);

        // Mid-gray in each YUV layout and in plain gray.
        let yuyv: Vec<u8> = (0..w * h / 2).flat_map(|_| [126, 128, 126, 128]).collect();
        let nv12: Vec<u8> = std::iter::repeat_n(126, w * h)
            .chain(std::iter::repeat_n(128, w * h / 2))
            .collect();
        let gray = vec![128u8; w * h];
        for (fmt, data) in [
            (PixelFormat::Yuyv, &yuyv),
            (PixelFormat::Nv12, &nv12),
            (PixelFormat::Gray, &gray),
        ] {
            let g = shrink(fmt, w, h, fmt.stride(w, h, data.len()), data).unwrap();
            let p = px(&g, 10);
            assert!(
                p.iter().all(|&c| (c as i32 - 128).abs() <= 2),
                "{fmt:?} {p:?}"
            );
        }
    }

    #[test]
    fn app_bundle_detection() {
        use std::path::Path;
        assert!(in_app_bundle(Path::new(
            "/Applications/retroTerm.app/Contents/MacOS/retroterm"
        )));
        assert!(!in_app_bundle(Path::new(
            "/Users/me/retroTerm/target/release/retroterm"
        )));
        assert!(!in_app_bundle(Path::new("/x/Contents/MacOS/retroterm")));
    }

    #[test]
    fn blending_moves_part_way() {
        let mut a = Room::stand_in();
        let mut b = a.clone();
        b.rgba.iter_mut().for_each(|p| *p = 200);
        b.avg = [0.5; 3];
        let start = a.rgba[0];
        a.blend_toward(&b, 0.5);
        assert_eq!(a.rgba[0], ((start as f32 + 200.0) / 2.0).round() as u8);
        assert!(a.avg[0] > Room::stand_in().avg[0] && a.avg[0] < 0.5);
    }

    #[test]
    fn shrink_rejects_short_buffers() {
        assert!(shrink(PixelFormat::Yuyv, 64, 36, 128, &[0; 100]).is_none());
        assert!(shrink(PixelFormat::Rgb, 1, 1, 3, &[0; 3]).is_none());
    }

    #[test]
    fn padded_rows_are_read_by_stride() {
        // 4 px wide YUYV rows padded from 8 to 16 bytes; padding is bright
        // junk that must not leak into the picture.
        let (w, h) = (64, 36);
        let stride = w * 2 + 64;
        let mut data = vec![255u8; stride * h];
        for y in 0..h {
            for x in 0..w / 2 {
                data[y * stride + x * 4..y * stride + x * 4 + 4]
                    .copy_from_slice(&[16, 128, 16, 128]);
            }
        }
        assert_eq!(PixelFormat::Yuyv.stride(w, h, data.len()), stride);
        let r = shrink(PixelFormat::Yuyv, w, h, stride, &data).unwrap();
        assert!(r.avg.iter().all(|&c| c < 0.01), "{:?}", r.avg);
        // An unpadded buffer has the packed stride.
        assert_eq!(PixelFormat::Nv12.stride(w, h, w * h * 3 / 2), w);
    }

    #[test]
    fn picks_a_small_mode_at_its_top_frame_rate() {
        let modes = [
            (1920, 1080, 30),
            (640, 480, 30),
            (640, 480, 15),
            (352, 288, 30),
            (320, 180, 30),
            (160, 120, 30),
        ];
        assert_eq!(pick_mode(&modes), Some((320, 180, 30)));
        assert_eq!(pick_mode(&modes[..3]), Some((640, 480, 30)));
        assert_eq!(
            pick_mode(&[(160, 120, 30), (176, 144, 25)]),
            Some((176, 144, 25))
        );
        assert_eq!(pick_mode(&[]), None);
    }
}
