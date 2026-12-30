//! Camera: libcamera through GStreamer (libcamerasrc). The phone's sensors
//! come from the device tree (each one says where it faces and how it is
//! turned on the board), the picture is turned upright here before it goes
//! to the interface, to the photo or to the video file.
//!
//! Preview: 1280x960 frames, turned, to an appsink in RGBA.
//! Photo: the preview stops, the camera runs once more at the sensor's full
//! size for a few frames (the exposure settles), the last one is saved as
//! JPEG in ~/Pictures.
//! Video: the same preview with a second branch to H.264 + AAC in MP4, in
//! ~/Videos.
//!
//! A camera with its own ISP that libcamera has no pipeline for (the
//! Galaxy S4's m10mo gives finished NV21 frames on a plain capture node) is
//! read with v4l2src instead: the device names that node in its shell.env
//! with CHEIP_CAMERA_DEV, for its rear camera (and CHEIP_CAMERA_ROTATE,
//! degrees clockwise, when its frames do not come the way the device tree
//! rotation says). CHEIP_CAMERA_TURN=90, 180 or 270 turns the pictures of
//! every camera that much more, clockwise.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Current digital zoom percentage (100 = 1x, 200 = 2x, 400 = 4x)
static ZOOM_PCT: AtomicU32 = AtomicU32::new(100);

pub fn set_zoom(pct: u32) {
    ZOOM_PCT.store(pct.clamp(100, 400), Ordering::Relaxed);
}

pub fn zoom() -> u32 {
    ZOOM_PCT.load(Ordering::Relaxed)
}

/// Center-crop RGBA buffer by `zoom_pct` percent (>= 100) for crisp digital zoom
pub fn apply_zoom_rgba(w: u32, h: u32, rgba: Vec<u8>, zoom_pct: u32) -> (u32, u32, Vec<u8>) {
    if zoom_pct <= 100 || w < 8 || h < 8 {
        return (w, h, rgba);
    }
    let nw = ((w * 100 / zoom_pct) & !1).max(2);
    let nh = ((h * 100 / zoom_pct) & !1).max(2);
    if nw >= w || nh >= h {
        return (w, h, rgba);
    }
    let x0 = ((w - nw) / 2) as usize;
    let y0 = ((h - nh) / 2) as usize;
    let src_stride = w as usize * 4;
    let dst_stride = nw as usize * 4;
    let mut out = vec![0u8; dst_stride * nh as usize];
    for y in 0..nh as usize {
        let s = (y0 + y) * src_stride + x0 * 4;
        let d = y * dst_stride;
        if let Some(slice) = rgba.get(s..s + dst_stride) {
            out[d..d + dst_stride].copy_from_slice(slice);
        }
    }
    (nw, nh, out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct CamInfo {
    /// libcamera's camera id: the sensor's device tree path
    pub id: String,
    pub front: bool,
    /// Degrees clockwise the picture needs to stand upright on the phone
    pub rotation: u32,
    /// "imx363", "s5k3m3"... from the compatible
    pub model: String,
    /// Largest frame the sensor gives (0 when unknown)
    pub max: (u32, u32),
    /// The focus motor's node (/dev/v4l-subdevN), when the lens has one
    pub lens: Option<PathBuf>,
    /// A V4L2 capture node read directly, without libcamera (CHEIP_CAMERA_DEV)
    pub dev: Option<String>,
    /// The sensor subdevice when it exposes V4L2_CID_FOCUS_ABSOLUTE
    pub focus_dev: Option<PathBuf>,
}

impl CamInfo {
    /// Rear lenses by what they are, as a zoom label
    pub fn lens_label(&self) -> &'static str {
        match self.model.as_str() {
            "s5k3m3" => "0.5×",
            _ => "1×",
        }
    }
    /// Megapixels of a photo
    pub fn mp(&self) -> u32 {
        ((self.max.0 as u64 * self.max.1 as u64 + 500_000) / 1_000_000) as u32
    }
}

/// Sensors from the V4L2 subdevices that carry a device tree "orientation"
/// (the camera sensors; the camss blocks have none). Rear first, the main
/// lens before the others.
pub fn list() -> Vec<CamInfo> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir("/sys/class/video4linux") else { return out };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("v4l-subdev") {
            continue;
        }
        let Ok(node) = std::fs::canonicalize(e.path().join("device/of_node")) else { continue };
        let Some(orient) = read_u32(&node.join("orientation")) else { continue };
        let node_s = node.to_string_lossy().to_string();
        let Some(i) = node_s.find("/devicetree/base/") else { continue };
        let id = format!("/base/{}", &node_s[i + "/devicetree/base/".len()..]);
        let model = std::fs::read(node.join("compatible"))
            .ok()
            .and_then(|c| c.split(|b| *b == 0).next().map(|s| String::from_utf8_lossy(s).to_string()))
            .map(|c| c.rsplit(',').next().unwrap_or("").to_string())
            .unwrap_or_default();
        let subdev = Path::new("/dev").join(&name);
        let max = max_size(&subdev).unwrap_or((0, 0));
        let focus_dev = has_focus(&subdev).then_some(subdev);
        // a focus motor of its own: the subdevice whose device tree node the sensor's lens-focus names
        let lens = read_u32(&node.join("lens-focus")).and_then(|ph| {
            std::fs::read_dir("/sys/class/video4linux").ok()?.flatten().find(|d| read_u32(&d.path().join("device/of_node/phandle")) == Some(ph)).map(|d| Path::new("/dev").join(d.file_name()))
        });
        out.push(CamInfo { id, front: orient == 0, rotation: read_u32(&node.join("rotation")).unwrap_or(0) % 360, model, max, lens, dev: None, focus_dev });
    }
    // Where the pictures of every camera come out turned (#265: the device
    // tree's degrees are counter-clockwise, and some ports already make up for
    // it in their own), the device's shell.env adds the degrees missing
    if let Some(t) = std::env::var("CHEIP_CAMERA_TURN").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
        for c in &mut out {
            c.rotation = turned(c.rotation, t);
        }
    }
    let rank = |c: &CamInfo| (c.front, c.lens_label() != "1×", c.id.clone());
    out.sort_by_key(rank);
    if let Some(dev) = std::env::var("CHEIP_CAMERA_DEV").ok().filter(|d| !d.is_empty() && Path::new(d).exists()) {
        if let Some(c) = out.iter_mut().find(|c| !c.front) {
            c.dev = Some(dev);
            // the module's ISP may already turn the frames: then the device
            // tree rotation (calibrated for libcamera) is off, and the device
            // gives the right one, degrees clockwise
            if let Some(r) = std::env::var("CHEIP_CAMERA_ROTATE").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
                c.rotation = r % 360 / 90 * 90;
            }
        }
    }
    out
}

/// Whether the V4L2 subdevice has an absolute focus control
#[cfg(feature = "native")]
fn has_focus(dev: &Path) -> bool {
    use std::os::fd::AsRawFd;
    #[repr(C)]
    struct QueryCtrl {
        id: u32,
        type_: u32,
        name: [u8; 32],
        minimum: i32,
        maximum: i32,
        step: i32,
        default_value: i32,
        flags: u32,
        reserved: [u32; 2],
    }
    // _IOWR('V', 36, struct v4l2_queryctrl)
    const QUERYCTRL: u64 = 0xc0445624;
    const FOCUS_ABSOLUTE: u32 = 0x009a090a;
    let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(dev) else { return false };
    let mut q = QueryCtrl { id: FOCUS_ABSOLUTE, type_: 0, name: [0; 32], minimum: 0, maximum: 0, step: 0, default_value: 0, flags: 0, reserved: [0; 2] };
    // SAFETY: the structure matches the kernel's struct v4l2_queryctrl
    unsafe { libc::ioctl(f.as_raw_fd(), QUERYCTRL as _, &mut q) == 0 }
}

#[cfg(not(feature = "native"))]
fn has_focus(_dev: &Path) -> bool {
    false
}

/// Move the lens to an absolute focus position (sensor driver units)
#[cfg(feature = "native")]
pub fn set_focus(cam: &CamInfo, position: i32) -> bool {
    use std::os::fd::AsRawFd;
    let Some(dev) = &cam.focus_dev else { return false };
    let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(dev) else { return false };
    #[repr(C)]
    struct Control {
        id: u32,
        value: i32,
    }
    // _IOWR('V', 28, struct v4l2_control)
    const S_CTRL: u64 = 0xc008561c;
    const FOCUS_ABSOLUTE: u32 = 0x009a090a;
    let mut ctrl = Control { id: FOCUS_ABSOLUTE, value: position };
    // SAFETY: the structure matches the kernel's struct v4l2_control
    unsafe { libc::ioctl(f.as_raw_fd(), S_CTRL as _, &mut ctrl) == 0 }
}

#[cfg(not(feature = "native"))]
pub fn set_focus(_cam: &CamInfo, _position: i32) -> bool {
    false
}

/// Contrast score of a preview frame for contrast-detect autofocus: 8x8
/// block-averaged luminance gradients over the central area, normalised by
/// mean luminance so AGC gain changes do not bias the scan.  The large
/// blocks average out the high sensor noise at max gain, where 2x2 blocks
/// were dominated by noise instead of focus.
pub fn focus_score(w: u32, h: u32, rgba: &[u8]) -> u32 {
    let (w, h) = (w as usize, h as usize);
    const B: usize = 8;
    if w < 32 || h < 32 || rgba.len() < w * h * 4 {
        return 0;
    }
    let x0 = w / 5;
    let x1 = (w * 4 / 5).max(x0 + B);
    let y0 = h / 5;
    let y1 = (h * 4 / 5).max(y0 + B);
    let mut sum_diff = 0u64;
    let mut sum_luma = 0u64;
    let mut prev_row: Vec<u32> = Vec::new();
    let mut y = y0;
    while y + B <= y1 {
        let mut row: Vec<u32> = Vec::new();
        let mut prev_x: Option<u32> = None;
        let mut x = x0;
        while x + B <= x1 {
            let mut s = 0u32;
            for dy in 0..B {
                let base = ((y + dy) * w + x) * 4;
                for dx in 0..B {
                    let i = base + dx * 4;
                    s += (rgba[i] as u32 + 2 * rgba[i + 1] as u32 + rgba[i + 2] as u32) >> 2;
                }
            }
            let l = s / (B * B) as u32;
            sum_luma += l as u64;
            if let Some(p) = prev_x {
                sum_diff += l.abs_diff(p) as u64;
            }
            if let Some(&up) = prev_row.get(row.len()) {
                sum_diff += l.abs_diff(up) as u64;
            }
            row.push(l);
            prev_x = Some(l);
            x += B;
        }
        prev_row = row;
        y += B;
    }
    if sum_luma == 0 {
        return 0;
    }
    (sum_diff.saturating_mul(10_000) / sum_luma) as u32
}

/// Degrees clockwise, plus a quarter, half or three quarter turn
fn turned(rotation: u32, by: u32) -> u32 {
    (rotation + by % 360 / 90 * 90) % 360
}

/// A big-endian u32 device tree property
fn read_u32(p: &Path) -> Option<u32> {
    let b = std::fs::read(p).ok()?;
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}

/// The largest frame size the sensor lists on its pad 0
#[cfg(feature = "native")]
fn max_size(dev: &Path) -> Option<(u32, u32)> {
    use std::os::fd::AsRawFd;
    #[repr(C)]
    #[derive(Default)]
    struct CodeEnum {
        index: u32,
        pad: u32,
        code: u32,
        which: u32,
        flags: u32,
        stream: u32,
        reserved: [u32; 6],
    }
    #[repr(C)]
    #[derive(Default)]
    struct SizeEnum {
        index: u32,
        pad: u32,
        code: u32,
        min_width: u32,
        max_width: u32,
        min_height: u32,
        max_height: u32,
        which: u32,
        stream: u32,
        reserved: [u32; 7],
    }
    // _IOWR('V', 2, struct v4l2_subdev_mbus_code_enum), _IOWR('V', 74, struct v4l2_subdev_frame_size_enum)
    const ENUM_CODE: u32 = (3 << 30) | ((std::mem::size_of::<CodeEnum>() as u32) << 16) | (0x56 << 8) | 2;
    const ENUM_SIZE: u32 = (3 << 30) | ((std::mem::size_of::<SizeEnum>() as u32) << 16) | (0x56 << 8) | 74;
    const WHICH_ACTIVE: u32 = 1;
    let f = std::fs::File::open(dev).ok()?;
    let mut best = (0u32, 0u32);
    for ci in 0..16 {
        let mut c = CodeEnum { index: ci, which: WHICH_ACTIVE, ..Default::default() };
        // SAFETY: the struct matches the kernel's layout for this ioctl
        if unsafe { libc::ioctl(f.as_raw_fd(), ENUM_CODE as _, &mut c) } != 0 {
            break;
        }
        for si in 0..16 {
            let mut s = SizeEnum { index: si, code: c.code, which: WHICH_ACTIVE, ..Default::default() };
            // SAFETY: as above
            if unsafe { libc::ioctl(f.as_raw_fd(), ENUM_SIZE as _, &mut s) } != 0 {
                break;
            }
            if s.max_width as u64 * s.max_height as u64 > best.0 as u64 * best.1 as u64 {
                best = (s.max_width, s.max_height);
            }
        }
    }
    (best.0 > 0).then_some(best)
}

#[cfg(not(feature = "native"))]
fn max_size(_dev: &Path) -> Option<(u32, u32)> {
    None
}

/// videoflip method for `deg` clockwise, then a left-right mirror
pub fn flip_method(deg: u32, mirror: bool) -> &'static str {
    match (deg % 360, mirror) {
        (0, false) => "none",
        (90, false) => "clockwise",
        (180, false) => "rotate-180",
        (270, false) => "counterclockwise",
        (0, true) => "horizontal-flip",
        (90, true) => "upper-left-diagonal",
        (180, true) => "vertical-flip",
        _ => "upper-right-diagonal",
    }
}

/// Turn an RGBA frame `deg` clockwise, then mirror it left-right if asked.
/// In small squares: a quarter turn that walks whole lines misses the cache
/// at every pixel, and on a slow CPU that alone held the preview at 4 fps.
pub fn turn(w: u32, h: u32, rgba: Vec<u8>, deg: u32, mirror: bool) -> (u32, u32, Vec<u8>) {
    let deg = deg % 360;
    let (sw, sh) = (w as usize, h as usize);
    if (deg == 0 && !mirror) || sw == 0 || sh == 0 || rgba.len() != sw * sh * 4 {
        return (w, h, rgba);
    }
    let (dw, dh) = if deg == 90 || deg == 270 { (sh, sw) } else { (sw, sh) };
    // the source pixel of the top left corner, and the steps from there to
    // the next one on the right and to the one below
    let (iw, ih) = (sw as isize, sh as isize);
    let (mut first, mut right, down) = match deg {
        90 => ((ih - 1) * iw, -iw, 1),
        180 => (ih * iw - 1, -1, -iw),
        270 => (iw - 1, iw, -1),
        _ => (0, 1, iw),
    };
    if mirror {
        first += right * (dw as isize - 1);
        right = -right;
    }
    let mut out = vec![0u8; rgba.len()];
    const B: usize = 16;
    for by in (0..dh).step_by(B) {
        for bx in (0..dw).step_by(B) {
            let ex = (bx + B).min(dw);
            for y in by..(by + B).min(dh) {
                let mut from = first + right * bx as isize + down * y as isize;
                for px in out[(y * dw + bx) * 4..(y * dw + ex) * 4].chunks_exact_mut(4) {
                    let i = from as usize * 4;
                    px.copy_from_slice(&rgba[i..i + 4]);
                    from += right;
                }
            }
        }
    }
    (dw as u32, dh as u32, out)
}

/// ~/Pictures/IMG_20261207_153012.jpg (a _2, _3... when taken in the same second)
pub fn new_path(dir: &str, prefix: &str, ext: &str) -> PathBuf {
    let d = crate::files::home().join(dir);
    let _ = std::fs::create_dir_all(&d);
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
    let mut p = d.join(format!("{prefix}_{stamp}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = d.join(format!("{prefix}_{stamp}_{n}.{ext}"));
        n += 1;
    }
    p
}

/// The newest photo or video the camera saved, for the thumbnail
pub fn latest() -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for (dir, pre) in [("Pictures", "IMG_"), ("Videos", "VID_")] {
        let Ok(rd) = std::fs::read_dir(crate::files::home().join(dir)) else { continue };
        for e in rd.flatten() {
            if !e.file_name().to_string_lossy().starts_with(pre) {
                continue;
            }
            let Ok(t) = e.metadata().and_then(|m| m.modified()) else { continue };
            if best.as_ref().is_none_or(|(bt, _)| t > *bt) {
                best = Some((t, e.path()));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// The torch/flash LED (white:flash on the G8X), with its top brightness
pub fn torch_led() -> Option<(PathBuf, u32)> {
    let rd = std::fs::read_dir("/sys/class/leds").ok()?;
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_lowercase();
        if n.contains("flash") || n.contains("torch") {
            let max = std::fs::read_to_string(e.path().join("max_brightness")).ok()?.trim().parse().ok()?;
            return Some((e.path(), max));
        }
    }
    None
}

pub fn set_torch(on: bool) {
    if let Some((p, max)) = torch_led() {
        let _ = std::fs::write(p.join("brightness"), if on { max.to_string() } else { "0".into() });
    }
}

/// The focus motor to `v`, 0 far … 4095 near (VIDIOC_S_CTRL with
/// V4L2_CID_FOCUS_ABSOLUTE in a struct v4l2_control { id, value })
#[cfg(feature = "native")]
pub fn move_lens(lens: &std::fs::File, v: i32) -> bool {
    use std::os::fd::AsRawFd;
    let mut ctrl = [0x009a_090a_i32, v];
    unsafe { libc::ioctl(lens.as_raw_fd(), 0xc008_561c_u32 as _, ctrl.as_mut_ptr()) == 0 }
}

/// How sharp a spot of an RGBA frame is, for tap to focus: the squared
/// steps between neighbouring pixels over the brightness squared, so the
/// exposure moving between frames does not count. `at`: the spot as
/// fractions of the picture on screen, and that picture's width / height
/// (the frame covers it, what overflows is cut off)
pub fn sharpness(w: u32, h: u32, rgba: &[u8], at: (f32, f32, f32)) -> f64 {
    let (w, h) = (w as usize, h as usize);
    if w < 16 || h < 16 || rgba.len() < w * h * 4 {
        return 0.0;
    }
    let (x, y, ratio) = at;
    let fr = w as f32 / h as f32;
    let (fx, fy) = if fr > ratio { (0.5 + (x - 0.5) * ratio / fr, y) } else { (x, 0.5 + (y - 0.5) * fr / ratio) };
    let side = w.min(h) / 5;
    let x0 = ((fx.clamp(0.0, 1.0) * w as f32) as usize).saturating_sub(side / 2).min(w - side - 1);
    let y0 = ((fy.clamp(0.0, 1.0) * h as f32) as usize).saturating_sub(side / 2).min(h - side - 1);
    let luma = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        rgba[i] as f64 + 2.0 * rgba[i + 1] as f64 + rgba[i + 2] as f64
    };
    let (mut grad, mut sum) = (0.0, 0.0);
    for y in y0..y0 + side {
        for x in x0..x0 + side {
            let v = luma(x, y);
            grad += (luma(x + 1, y) - v).powi(2) + (luma(x, y + 1) - v).powi(2);
            sum += v;
        }
    }
    let n = (side * side) as f64;
    let mean = sum / n;
    grad / n / (mean * mean + 1.0)
}

/// The middle of a frame at 16:9 (the sensor gives 4:3): the long side
/// stays, the short one is cut
pub fn crop_16_9(w: u32, h: u32, rgba: Vec<u8>) -> (u32, u32, Vec<u8>) {
    let Some(img) = image::RgbaImage::from_raw(w, h, rgba.clone()) else { return (w, h, rgba) };
    let (nw, nh) = if w >= h { (w, (w * 9 / 16).min(h)) } else { ((h * 9 / 16).min(w), h) };
    if nw == w && nh == h {
        return (w, h, rgba);
    }
    let cut = image::imageops::crop_imm(&img, (w - nw) / 2, (h - nh) / 2, nw, nh).to_image();
    (nw, nh, cut.into_raw())
}

/// Turn a captured RGBA frame upright and save it as JPEG; gives back a
/// small RGBA thumbnail of it
pub fn save_jpeg(w: u32, h: u32, rgba: Vec<u8>, rot: u32, dst: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let img = image::RgbaImage::from_raw(w, h, rgba).ok_or("bad frame")?;
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let rgb = match rot % 360 {
        90 => image::imageops::rotate90(&rgb),
        180 => image::imageops::rotate180(&rgb),
        270 => image::imageops::rotate270(&rgb),
        _ => rgb,
    };
    let tmp = dst.with_extension("part");
    let f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut wr = std::io::BufWriter::new(f);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut wr, 92).encode_image(&rgb).map_err(|e| e.to_string())?;
    drop(wr);
    std::fs::rename(&tmp, dst).map_err(|e| e.to_string())?;
    let t = image::DynamicImage::ImageRgb8(rgb).thumbnail(160, 160).to_rgba8();
    Ok((t.width(), t.height(), t.into_raw()))
}

#[cfg(feature = "native")]
pub use real::{Preview, Rec, Still};

#[cfg(feature = "native")]
mod real {
    use super::{flip_method, turn, CamInfo};
    use crate::media;
    use gstreamer as gst;
    use gstreamer::prelude::*;
    use gstreamer_app as gst_app;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn make(name: &str) -> Result<gst::Element, String> {
        gst::ElementFactory::make(name).build().map_err(|_| format!("GStreamer element {name} missing"))
    }

    fn source(cam: &CamInfo) -> Result<gst::Element, String> {
        if let Some(dev) = &cam.dev {
            // the ISP's own format, scaled and converted on all the cores
            // (one core does ~8 fps at 1440x1080 on a Krait)
            let desc = format!("v4l2src device={dev} ! videoscale n-threads=4 ! videoconvert n-threads=4");
            return gst::parse::bin_from_description(&desc, true).map(|b| b.upcast()).map_err(|e| format!("camera {dev}: {e}"));
        }
        let src = make("libcamerasrc")?;
        src.set_property("camera-name", &cam.id);
        Ok(src)
    }

    fn rgba_caps(w: u32, h: u32) -> gst::Caps {
        gst::Caps::builder("video/x-raw").field("format", "RGBA").field("width", w as i32).field("height", h as i32).build()
    }

    fn appsink<F>(on_frame: F) -> gst_app::AppSink
    where
        F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
    {
        let sink = gst_app::AppSink::builder()
            .caps(&gst::Caps::builder("video/x-raw").field("format", "RGBA").build())
            .max_buffers(1)
            .drop(true)
            .sync(false)
            .build();
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some((w, h, data)) = media::sample_rgba(&sample) {
                        on_frame(w, h, data);
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        sink
    }

    /// The running camera: preview only, or preview and recording
    pub struct Preview {
        pipe: gst::Pipeline,
        pub recording: bool,
        started: Instant,
    }

    pub struct Rec<'a> {
        pub path: &'a Path,
        /// Degrees clockwise for the file
        pub rot: u32,
        pub audio: bool,
    }

    impl Preview {
        /// `rot` clockwise and `mirror` for the screen; with `rec`, the file
        /// gets its own turned (never mirrored) copy of the frames
        pub fn start<F>(cam: &CamInfo, rot: u32, mirror: bool, rec: Option<Rec>, on_frame: F) -> Result<Self, String>
        where
            F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
        {
            if !media::gst_ready() {
                return Err("GStreamer not available".into());
            }
            let pipe = gst::Pipeline::new();
            let src = source(cam)?;
            let caps = make("capsfilter")?;
            caps.set_property("caps", rgba_caps(1280, 960));
            let sink = appsink(move |w, h, data| {
                let (w, h, data) = turn(w, h, data, rot, mirror);
                let (zw, zh, zdata) = super::apply_zoom_rgba(w, h, data, super::zoom());
                on_frame(zw, zh, zdata)
            });
            pipe.add_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            let recording = rec.is_some();
            if let Some(r) = rec {
                let tee = make("tee")?;
                let q1 = make("queue")?;
                q1.set_property_from_str("leaky", "downstream");
                q1.set_property("max-size-buffers", 2u32);
                let q2 = make("queue")?;
                q2.set_property("max-size-time", 2_000_000_000u64);
                q2.set_property("max-size-buffers", 0u32);
                q2.set_property("max-size-bytes", 0u32);
                let vflip = make("videoflip")?;
                vflip.set_property_from_str("method", flip_method(r.rot, false));
                let conv = make("videoconvert")?;
                if conv.find_property("n-threads").is_some() {
                    conv.set_property("n-threads", 4u32);
                }
                let i420 = make("capsfilter")?;
                i420.set_property("caps", gst::Caps::builder("video/x-raw").field("format", "I420").build());
                let q_enc = make("queue")?;
                q_enc.set_property("max-size-time", 2_000_000_000u64);
                q_enc.set_property("max-size-buffers", 0u32);
                q_enc.set_property("max-size-bytes", 0u32);
                let enc = make("openh264enc")?;
                enc.set_property("bitrate", 6_000_000u32);
                enc.set_property_from_str("complexity", "low");
                let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
                if enc.find_property("multi-thread").is_some() {
                    enc.set_property("multi-thread", cores as u32);
                }
                if enc.find_property("slice-mode").is_some() {
                    enc.set_property_from_str("slice-mode", "auto");
                }
                if enc.find_property("usage-type").is_some() {
                    enc.set_property_from_str("usage-type", "camera");
                }
                if enc.find_property("background-detection").is_some() {
                    enc.set_property("background-detection", false);
                }
                if enc.find_property("adaptive-quantization").is_some() {
                    enc.set_property("adaptive-quantization", false);
                }
                if enc.find_property("gop-size").is_some() {
                    enc.set_property("gop-size", 30u32);
                }
                let parse = make("h264parse")?;
                let mux = make("mp4mux")?;
                let file = make("filesink")?;
                file.set_property("location", r.path.to_string_lossy().to_string());
                pipe.add_many([&tee, &q1, &q2, &vflip, &conv, &i420, &q_enc, &enc, &parse, &mux, &file]).map_err(|e| e.to_string())?;
                gst::Element::link_many([&src, &caps, &tee]).map_err(|e| e.to_string())?;
                gst::Element::link_many([&tee, &q1, sink.upcast_ref()]).map_err(|e| e.to_string())?;
                // turned after the conversion: videoflip is several times
                // faster on I420 planes than on RGBA
                gst::Element::link_many([&tee, &q2, &conv, &i420, &vflip, &q_enc, &enc, &parse, &mux]).map_err(|e| e.to_string())?;
                mux.link(&file).map_err(|e| e.to_string())?;
                if r.audio {
                    let asrc = make("alsasrc")?;
                    let aconv = make("audioconvert")?;
                    let ares = make("audioresample")?;
                    let acaps = make("capsfilter")?;
                    acaps.set_property("caps", gst::Caps::builder("audio/x-raw").field("rate", 48000i32).field("channels", 1i32).build());
                    let aq = make("queue")?;
                    let aenc = make("fdkaacenc").or_else(|_| make("avenc_aac"))?;
                    pipe.add_many([&asrc, &aconv, &ares, &acaps, &aq, &aenc]).map_err(|e| e.to_string())?;
                    gst::Element::link_many([&asrc, &aconv, &ares, &acaps, &aq, &aenc, &mux]).map_err(|e| e.to_string())?;
                }
            } else {
                gst::Element::link_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            }
            pipe.set_state(gst::State::Playing).map_err(|e| format!("camera did not start: {e}"))?;
            Ok(Preview { pipe, recording, started: Instant::now() })
        }

        pub fn elapsed(&self) -> Duration {
            self.started.elapsed()
        }

        /// The first error on the bus, if any
        pub fn error(&self) -> Option<String> {
            let bus = self.pipe.bus()?;
            while let Some(msg) = bus.pop() {
                if let gst::MessageView::Error(e) = msg.view() {
                    return Some(format!("{} ({})", e.error(), e.debug().map(|d| d.to_string()).unwrap_or_default()));
                }
            }
            None
        }

        /// End the file cleanly (the muxer writes its index on EOS), then stop
        pub fn finish(self) {
            if self.recording {
                self.pipe.send_event(gst::event::Eos::new());
                if let Some(bus) = self.pipe.bus() {
                    let _ = bus.timed_pop_filtered(gst::ClockTime::from_seconds(5), &[gst::MessageType::Eos, gst::MessageType::Error]);
                }
            }
            let _ = self.pipe.set_state(gst::State::Null);
        }
    }

    impl Drop for Preview {
        fn drop(&mut self) {
            let _ = self.pipe.set_state(gst::State::Null);
        }
    }

    /// One full-size frame, after `settle` frames for the exposure
    pub struct Still;

    impl Still {
        /// `light` turns the torch/flash on after the first sensor frame
        /// (turning it on before stream start faults the shared camera rails).
        pub fn grab(cam: &CamInfo, settle: u32, light: bool) -> Result<(u32, u32, Vec<u8>), String> {
            if !media::gst_ready() {
                return Err("GStreamer not available".into());
            }
            let (mw, mh) = if cam.max.0 > 0 { cam.max } else { (1280, 960) };
            if cam.dev.is_some() {
                // a camera with its own ISP gives its full size as it is
                return Self::try_size(cam, mw, mh, settle, light);
            }
            // the software ISP leaves a few columns out at the edge: try the
            // sensor's size less 8, then smaller steps
            let mut last_err = String::new();
            for (w, h) in [((mw - 8) & !3, mh & !1), ((mw - 16) & !3, (mh - 8) & !1), (mw / 2 & !3, mh / 2 & !1)] {
                match Self::try_size(cam, w, h, settle, light) {
                    Ok(f) => return Ok(f),
                    Err(e) => last_err = e,
                }
            }
            Err(last_err)
        }

        fn try_size(cam: &CamInfo, w: u32, h: u32, settle: u32, light: bool) -> Result<(u32, u32, Vec<u8>), String> {
            let pipe = gst::Pipeline::new();
            let src = source(cam)?;
            let caps = make("capsfilter")?;
            caps.set_property("caps", rgba_caps(w, h));
            let sink = gst_app::AppSink::builder().max_buffers(2).drop(true).sync(false).build();
            pipe.add_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            gst::Element::link_many([&src, &caps, sink.upcast_ref()]).map_err(|e| e.to_string())?;
            let stop = |p: &gst::Pipeline| {
                let _ = p.set_state(gst::State::Null);
                if light {
                    super::set_torch(false);
                }
            };
            if pipe.set_state(gst::State::Playing).is_err() {
                stop(&pipe);
                return Err(format!("{w}x{h}: did not start"));
            }
            let t0 = Instant::now();
            let mut n = 0;
            let mut lit = false;
            let mut got = None;
            while t0.elapsed() < Duration::from_secs(4) {
                if let Some(bus) = pipe.bus() {
                    while let Some(msg) = bus.pop() {
                        if let gst::MessageView::Error(e) = msg.view() {
                            stop(&pipe);
                            return Err(format!("{w}x{h}: {}", e.error()));
                        }
                    }
                }
                if let Some(s) = sink.try_pull_sample(gst::ClockTime::from_mseconds(200)) {
                    if light && !lit {
                        super::set_torch(true);
                        lit = true;
                        n = 0;
                    }
                    n += 1;
                    got = Some(s);
                    if n > settle {
                        break;
                    }
                }
            }
            let frame = got.as_ref().and_then(media::sample_rgba);
            stop(&pipe);
            frame.ok_or_else(|| format!("{w}x{h}: no frame"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{sharpness, turn, turned};
    use image::imageops::{flip_horizontal, rotate180, rotate270, rotate90};

    #[test]
    fn sharpness_prefers_edges_whatever_the_exposure() {
        let (w, h) = (64usize, 48usize);
        // stripes four pixels wide: hard edges, or a soft wave between the same two levels
        let make = |level: f64, soft: bool| -> Vec<u8> {
            let mut v = Vec::with_capacity(w * h * 4);
            for _ in 0..h {
                for x in 0..w {
                    let p = (x % 8) as f64;
                    let s = if soft { (1.0 + (p * std::f64::consts::PI / 4.0).sin()) / 2.0 } else if p < 4.0 { 1.0 } else { 0.0 };
                    let c = (level * (0.2 + 0.8 * s)) as u8;
                    v.extend([c, c, c, 255]);
                }
            }
            v
        };
        let at = (0.5, 0.5, 4.0 / 3.0);
        let sharp = sharpness(w as u32, h as u32, &make(200.0, false), at);
        let soft = sharpness(w as u32, h as u32, &make(200.0, true), at);
        let dim = sharpness(w as u32, h as u32, &make(100.0, false), at);
        assert!(sharp > soft * 1.5, "{sharp} {soft}");
        assert!((sharp - dim).abs() < sharp * 0.1, "{sharp} {dim}");
        assert_eq!(sharpness(4, 4, &[0; 64], at), 0.0);
    }

    #[test]
    fn a_device_can_turn_its_cameras() {
        // the Pixel 3a XL: rear 90 and front 270, both upside down (#265)
        assert_eq!((turned(90, 180), turned(270, 180)), (270, 90));
        assert_eq!((turned(90, 0), turned(0, 450)), (90, 90));
    }

    #[test]
    fn turn_matches_the_image_crate() {
        // sizes that do not fill the last square
        for (w, h) in [(37u32, 21u32), (16, 48), (1, 5)] {
            let src = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, (x * y) as u8, 255]));
            for deg in [0, 90, 180, 270] {
                for mirror in [false, true] {
                    let want = match deg {
                        90 => rotate90(&src),
                        180 => rotate180(&src),
                        270 => rotate270(&src),
                        _ => src.clone(),
                    };
                    let want = if mirror { flip_horizontal(&want) } else { want };
                    let (gw, gh, got) = turn(w, h, src.clone().into_raw(), deg, mirror);
                    assert_eq!((gw, gh), want.dimensions(), "{w}x{h} {deg} {mirror}");
                    assert_eq!(got, want.into_raw(), "{w}x{h} {deg} {mirror}");
                }
            }
        }
    }

    #[test]
    fn turn_leaves_a_bad_frame_alone() {
        assert_eq!(turn(4, 4, vec![1, 2, 3], 90, false), (4, 4, vec![1, 2, 3]));
    }

    #[test]
    fn apply_zoom_rgba_noop_and_center_crop() {
        let mut src = Vec::with_capacity(8 * 8 * 4);
        for y in 0..8u8 {
            for x in 0..8u8 {
                src.extend_from_slice(&[x, y, 0, 255]);
            }
        }
        assert_eq!(super::apply_zoom_rgba(8, 8, src.clone(), 100), (8, 8, src.clone()));
        let (zw, zh, cropped) = super::apply_zoom_rgba(8, 8, src, 200);
        assert_eq!((zw, zh), (4, 4));
        // Top-left pixel of 4x4 center crop from 8x8 is (x=2, y=2)
        assert_eq!(&cropped[0..4], &[2, 2, 0, 255]);
        // Bottom-right pixel of 4x4 center crop from 8x8 is (x=5, y=5)
        let last = (4 * 4 - 1) * 4;
        assert_eq!(&cropped[last..last + 4], &[5, 5, 0, 255]);
    }
}
