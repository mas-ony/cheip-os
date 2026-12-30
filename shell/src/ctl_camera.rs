//! Camera app: the preview runs while the app is open and the screen on,
//! the shutter takes a photo or starts and stops a video, the buttons flip
//! between front and rear and step through the rear lenses.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::camera::{self, CamInfo, Preview, Rec, Still};
use crate::controller::ui_handle;
use crate::{AppWindow, Cam, Shell};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

/// A photo is being taken: the preview stays off until the frame is in
static CAPTURING: AtomicBool = AtomicBool::new(false);
/// A frame is on its way to the interface: newer ones wait their turn
static PENDING: AtomicBool = AtomicBool::new(false);
/// The microphone works in recordings (off after one failed)
static REC_AUDIO: AtomicBool = AtomicBool::new(true);
/// The focus motor of the camera in use, from the first preview until the
/// app closes or the camera changes: its node and the position asked for
/// (0 far … 4095 near)
static LENS: Mutex<Option<(std::fs::File, i32)>> = Mutex::new(None);
/// Tap to focus at work
static SWEEP: Mutex<Option<Sweep>> = Mutex::new(None);
/// Frames already on their way when the lens moves (sensor, software ISP,
/// the turn): they do not count
const SKIP: u32 = 3;

/// Tap to focus: the lens steps from far to near while the tapped spot is
/// scored on each frame, then a closer look on both sides of the sharpest
struct Sweep {
    /// The spot as fractions of the picture on screen, and its width / height
    at: (f32, f32, f32),
    /// Positions still to try (the next one last), and the one on now
    todo: Vec<i32>,
    cur: i32,
    skip: u32,
    /// The sharpest so far: score and position
    best: (f64, i32),
    fine: bool,
}

/// The lens to a new position, or (None) the same one sent again; a motor
/// that stops answering is let go until the next preview
fn lens_send(new: Option<i32>) {
    let mut l = LENS.lock().unwrap();
    let ok = l.as_mut().map(|(f, pos)| match new {
        Some(v) => {
            *pos = v;
            camera::move_lens(f, v)
        }
        // shortcut: the motor's driver cuts its power a second after the
        // last change and the lens falls back to far, so the position goes
        // out again on every tick (twice: an unchanged value never reaches
        // the driver); upgrade: the driver keeping it on while its node is
        // open, like dw9714
        None => camera::move_lens(f, *pos ^ 1) && camera::move_lens(f, *pos),
    });
    if ok == Some(false) {
        eprintln!("camera: the focus motor does not answer");
        *l = None;
    }
}

/// Focus back to far, the motor let go: leaving the app, changing camera
fn focus_reset(ui: &AppWindow) {
    SWEEP.lock().unwrap().take();
    if let Some((f, _)) = LENS.lock().unwrap().take() {
        // the driver keeps the value for the camera's next start
        camera::move_lens(&f, 0);
    }
    let c = ui.global::<Cam>();
    c.set_focus_pos(0.0);
    c.set_focusing(false);
}

/// One frame for tap to focus, on the camera's thread
fn focus_step(w: u32, h: u32, data: &[u8]) {
    let mut sw = SWEEP.lock().unwrap();
    let Some(s) = sw.as_mut() else { return };
    if s.skip > 0 {
        s.skip -= 1;
        return;
    }
    let score = camera::sharpness(w, h, data, s.at);
    if score > s.best.0 {
        s.best = (score, s.cur);
    }
    if s.todo.is_empty() && !s.fine {
        let b = s.best.1;
        s.todo = [b + 256, b + 128, b - 128, b - 256].into_iter().filter(|p| (0..=4095).contains(p)).collect();
        s.fine = true;
    }
    if let Some(p) = s.todo.pop() {
        s.cur = p;
        s.skip = SKIP;
        lens_send(Some(p));
        return;
    }
    let best = s.best.1;
    *sw = None;
    lens_send(Some(best));
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = ui_handle() {
            let c = ui.global::<Cam>();
            c.set_focusing(false);
            c.set_focus_pos(best as f32 / 4095.0);
        }
    });
}

/// Contrast autofocus is measuring preview frames
static AF_PROBE: AtomicBool = AtomicBool::new(false);
static FRAME_SEQ: AtomicU32 = AtomicU32::new(0);
static SHARP_SCORE: AtomicU32 = AtomicU32::new(0);

// Karma's VCM travels between DAC codes 150 (far stop) and 850 (near stop).
const FOCUS_MIN: i32 = 150;
const FOCUS_MAX: i32 = 850;
const FOCUS_DEFAULT: i32 = 300;

#[derive(Default)]
struct Af {
    active: bool,
    fine: bool,
    codes: Vec<i32>,
    idx: usize,
    best_code: i32,
    best_score: u32,
    wait_until: u32,
    settle_at: Option<Instant>,
}

#[derive(Default)]
struct St {
    cams: Vec<CamInfo>,
    idx: usize,
    /// The rear lens to go back to from the front camera
    rear: usize,
    preview: Option<Preview>,
    /// Screen rotation the preview was started for
    ui_rot: u32,
    retry_at: Option<Instant>,
    rec_path: Option<PathBuf>,
    rec_audio: bool,
    af: Af,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
    static TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

fn image(w: u32, h: u32, data: &[u8]) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(data, w, h))
}

fn on_frame(w: u32, h: u32, data: Vec<u8>) {
    focus_step(w, h, &data);
    if AF_PROBE.load(Ordering::Relaxed) {
        SHARP_SCORE.store(camera::focus_score(w, h, &data), Ordering::Relaxed);
        FRAME_SEQ.fetch_add(1, Ordering::Relaxed);
    }
    if PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = slint::invoke_from_event_loop(move || {
        PENDING.store(false, Ordering::Release);
        if let Some(ui) = ui_handle() {
            let c = ui.global::<Cam>();
            c.set_frame(image(w, h, &data));
            c.set_live(true);
        }
    });
}

/// Clockwise degrees for photos and videos: the sensor's turn, less the
/// screen's when the phone is held on its side
fn total_rot(cam: &CamInfo, ui_rot: u32) -> u32 {
    (cam.rotation + 360 - ui_rot % 360) % 360
}

fn push_labels(ui: &AppWindow, s: &St) {
    let c = ui.global::<Cam>();
    let Some(cam) = s.cams.get(s.idx) else { return };
    let mp = cam.mp();
    c.set_label(if mp > 0 { format!("{mp} MP · 4:3").into() } else { "4:3".into() });
    c.set_front(cam.front);
    let rears = s.cams.iter().filter(|c| !c.front).count();
    c.set_lens(if !cam.front && rears > 1 { cam.lens_label().into() } else { "".into() });
    // every lens on the side in use, as pills over the picture
    let side: Vec<usize> = (0..s.cams.len()).filter(|&i| s.cams[i].front == cam.front).collect();
    if side.len() > 1 {
        let labels: Vec<slint::SharedString> = side.iter().map(|&i| s.cams[i].lens_label().into()).collect();
        c.set_lens_cur(side.iter().position(|&i| i == s.idx).unwrap_or(0) as i32);
        c.set_lenses(slint::ModelRc::new(slint::VecModel::from(labels)));
    } else {
        let labels: Vec<slint::SharedString> = ["1×", "2×", "4×"].iter().map(|l| (*l).into()).collect();
        let cur_idx = match camera::zoom() {
            z if z >= 400 => 2,
            z if z >= 200 => 1,
            _ => 0,
        };
        c.set_lens_cur(cur_idx);
        c.set_lenses(slint::ModelRc::new(slint::VecModel::from(labels)));
    }
    c.set_can_flip(s.cams.iter().any(|c| c.front) && rears > 0);
    c.set_has_flash(!cam.front && camera::torch_led().is_some());
    c.set_has_focus(cam.lens.is_some());
}

fn stop_af(s: &mut St) {
    if s.af.active {
        if s.af.best_score > 0 {
            if let Some(cam) = s.cams.get(s.idx) {
                camera::set_focus(cam, s.af.best_code);
            }
        }
        s.af.active = false;
        AF_PROBE.store(false, Ordering::Relaxed);
    }
}

fn start_af(s: &mut St) {
    let Some(cam) = s.cams.get(s.idx) else { return };
    if cam.focus_dev.is_none() {
        return;
    }
    // coarse sweep over the whole travel, then a finer sweep around the peak
    s.af = Af {
        active: true,
        fine: false,
        codes: (FOCUS_MIN..=FOCUS_MAX).step_by(70).collect(),
        idx: 0,
        best_code: FOCUS_DEFAULT,
        best_score: 0,
        wait_until: 0,
        // let auto-exposure/auto-gain settle before comparing sharpness
        settle_at: Some(Instant::now() + Duration::from_millis(2000)),
    };
    // start from the resting (far) position rather than wherever it was left
    camera::set_focus(cam, FOCUS_DEFAULT);
    AF_PROBE.store(true, Ordering::Relaxed);
}

fn stop_preview(s: &mut St) {
    stop_af(s);
    if let Some(p) = s.preview.take() {
        p.finish();
    }
}

fn step_af(cam: &CamInfo, af: &mut Af) {
    if !af.active || af.codes.is_empty() {
        return;
    }
    if let Some(t) = af.settle_at {
        if Instant::now() < t {
            return;
        }
        af.settle_at = None;
    }
    let seq = FRAME_SEQ.load(Ordering::Relaxed);
    if af.wait_until == 0 {
        if camera::set_focus(cam, af.codes[af.idx]) {
            af.wait_until = seq + 2;
        }
        return;
    }
    if seq < af.wait_until {
        return;
    }
    let score = SHARP_SCORE.load(Ordering::Relaxed);
    if score > af.best_score {
        af.best_score = score;
        af.best_code = af.codes[af.idx];
    }
    af.idx += 1;
    if af.idx < af.codes.len() {
        if camera::set_focus(cam, af.codes[af.idx]) {
            af.wait_until = seq + 2;
        } else {
            af.wait_until = 0;
        }
        return;
    }
    if !af.fine {
        let mut fine: Vec<i32> = (-3..=3)
            .map(|k| af.best_code + k * 20)
            .filter(|&c| c >= FOCUS_MIN && c <= FOCUS_MAX && c != af.best_code)
            .collect();
        fine.sort_unstable();
        if !fine.is_empty() {
            af.fine = true;
            af.codes = fine;
            af.idx = 0;
            if camera::set_focus(cam, af.codes[0]) {
                af.wait_until = seq + 2;
            } else {
                af.wait_until = 0;
            }
            return;
        }
    }
    camera::set_focus(cam, af.best_code);
    eprintln!("camera: autofocus {} (score {})", af.best_code, af.best_score);
    af.active = false;
    AF_PROBE.store(false, Ordering::Relaxed);
}

/// Leaving the app or switching camera: a recording ends and is kept
fn stop_all(ui: &AppWindow, s: &mut St) {
    if s.preview.as_ref().is_some_and(|p| p.recording) {
        stop_recording(ui, s);
    }
    stop_preview(s);
    camera::set_torch(false);
    focus_reset(ui);
    ui.global::<Cam>().set_live(false);
}

fn start_preview(ui: &AppWindow, s: &mut St) {
    let Some(cam) = s.cams.get(s.idx).cloned() else { return };
    // Settings > Apps > Camera: the camera itself can be turned off
    if !crate::perms::allowed("camera", "cam") {
        ui.global::<Cam>().set_message(crate::i18n::tr("The camera is turned off for this app in Settings > Apps").into());
        s.retry_at = Some(Instant::now() + Duration::from_secs(3));
        return;
    }
    s.ui_rot = crate::ctl_rotate::current();
    let rot = total_rot(&cam, s.ui_rot);
    match Preview::start(&cam, rot, cam.front, None, on_frame) {
        Ok(p) => {
            s.preview = Some(p);
            s.retry_at = None;
            // the focus motor: on until the app closes or the camera changes
            let mut l = LENS.lock().unwrap();
            if l.is_none() {
                let at = (ui.global::<Cam>().get_focus_pos() * 4095.0).round() as i32;
                *l = cam.lens.as_ref().and_then(|p| std::fs::OpenOptions::new().read(true).write(true).open(p).ok()).map(|f| (f, at));
            }
            drop(l);
            start_af(s);
            let c = ui.global::<Cam>();
            c.set_message("".into());
            if c.get_flash() == 2 && !cam.front {
                camera::set_torch(true);
            }
        }
        Err(e) => {
            eprintln!("camera: {e}");
            ui.global::<Cam>().set_message(format!("Camera not ready: {e}").into());
            s.retry_at = Some(Instant::now() + Duration::from_secs(3));
        }
    }
}

fn start_recording(ui: &AppWindow, s: &mut St) {
    let Some(cam) = s.cams.get(s.idx).cloned() else { return };
    stop_preview(s);
    let path = camera::new_path("Videos", "VID", "mp4");
    s.ui_rot = crate::ctl_rotate::current();
    let rot = total_rot(&cam, s.ui_rot);
    let audio = REC_AUDIO.load(Ordering::Relaxed) && crate::perms::allowed("camera", "mic");
    let rec = Rec { path: &path, rot, audio };
    match Preview::start(&cam, rot, cam.front, Some(rec), on_frame) {
        Ok(p) => {
            eprintln!("camera: recording {} (audio {audio})", path.display());
            s.preview = Some(p);
            s.rec_path = Some(path);
            s.rec_audio = audio;
            start_af(s);
            let c = ui.global::<Cam>();
            c.set_recording(true);
            c.set_rec_time("0:00".into());
        }
        Err(e) => {
            eprintln!("camera: recording did not start: {e}");
            let _ = std::fs::remove_file(&path);
            if audio {
                // most likely the microphone: try again without it
                REC_AUDIO.store(false, Ordering::Relaxed);
                start_recording(ui, s);
            } else {
                ui.global::<Cam>().set_message(crate::i18n::tr("Video recording is not available").into());
            }
        }
    }
}

fn stop_recording(ui: &AppWindow, s: &mut St) {
    let Some(p) = s.preview.take() else { return };
    let c = ui.global::<Cam>();
    c.set_recording(false);
    // the last preview frame stands for the video in the thumbnail
    c.set_last(c.get_frame());
    c.set_has_last(true);
    let path = s.rec_path.take();
    // closing the file takes a moment: off the interface thread, and the
    // preview waits until the camera is free again
    CAPTURING.store(true, Ordering::Release);
    std::thread::spawn(move || {
        p.finish();
        if let Some(path) = path {
            eprintln!("camera: saved {}", path.display());
        }
        CAPTURING.store(false, Ordering::Release);
    });
}

fn take_photo(ui: &AppWindow, s: &mut St) {
    let Some(cam) = s.cams.get(s.idx).cloned() else { return };
    let c = ui.global::<Cam>();
    if c.get_busy() {
        return;
    }
    c.set_busy(true);
    CAPTURING.store(true, Ordering::Release);
    let flash = c.get_flash() == 1 && !cam.front;
    let torch = c.get_flash() == 2 && !cam.front;
    // never leave the LED on across the preview-stop/stream-start gap
    if torch {
        camera::set_torch(false);
    }
    stop_preview(s);
    let rot = total_rot(&cam, crate::ctl_rotate::current());
    let wide = c.get_aspect() == 1;
    std::thread::spawn(move || {
        let got = Still::grab(&cam, 8, flash || torch);
        // the camera is free: the preview comes back while the photo is saved
        CAPTURING.store(false, Ordering::Release);
        let res = got.and_then(|(w, h, data)| {
            let path = camera::new_path("Pictures", "IMG", "jpg");
            let (w, h, data) = camera::apply_zoom_rgba(w, h, data, camera::zoom());
            let (w, h, data) = if wide { camera::crop_16_9(w, h, data) } else { (w, h, data) };
            camera::save_jpeg(w, h, data, rot, &path).map(|thumb| (path, thumb))
        });
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = ui_handle() else { return };
            let c = ui.global::<Cam>();
            c.set_busy(false);
            match res {
                Ok((path, (tw, th, td))) => {
                    eprintln!("camera: saved {}", path.display());
                    c.set_last(image(tw, th, &td));
                    c.set_has_last(true);
                }
                Err(e) => {
                    eprintln!("camera: photo failed: {e}");
                    c.set_message(crate::i18n::tr("The photo could not be taken").into());
                }
            }
        });
    });
}

fn pref_i(key: &str) -> i32 {
    crate::controller::shared().and_then(|st| st.try_borrow().ok().and_then(|s| s.store.data.prefs.get(key).and_then(|v| v.parse().ok()))).unwrap_or(0)
}

fn set_pref_i(key: &str, v: i32) {
    if let Some(st) = crate::controller::shared() {
        if let Ok(mut st) = st.try_borrow_mut() {
            st.store.data.prefs.insert(key.into(), v.to_string());
            st.store.save();
        }
    }
}

thread_local! {
    static COUNT: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

/// The self-timer stops (a second tap on the shutter, leaving the app)
fn stop_countdown(ui: &AppWindow) {
    COUNT.with(|c| c.borrow_mut().take());
    ui.global::<Cam>().set_counting(0);
}

/// The self-timer: the seconds over the picture, then the photo
fn start_countdown(ui: &AppWindow, secs: i32) {
    ui.global::<Cam>().set_counting(secs);
    let t = slint::Timer::default();
    t.start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let sh = ui.global::<Shell>();
        if !(sh.get_app_open() && sh.get_app_id() == "camera") {
            stop_countdown(&ui);
            return;
        }
        let left = c.get_counting() - 1;
        if left > 0 {
            c.set_counting(left);
            ui.global::<Shell>().invoke_haptic();
            return;
        }
        stop_countdown(&ui);
        ST.with(|st| take_photo(&ui, &mut st.borrow_mut()));
    });
    COUNT.with(|c| *c.borrow_mut() = Some(t));
}

/// Every 250 ms on the interface thread
fn tick() {
    let Some(ui) = ui_handle() else { return };
    let sh = ui.global::<Shell>();
    let c = ui.global::<Cam>();
    let want = c.get_available() && sh.get_app_open() && sh.get_app_id() == "camera" && !sh.get_screen_off();
    ST.with(|st| {
        let mut s = st.borrow_mut();
        if !want {
            if s.preview.is_some() || c.get_live() {
                stop_all(&ui, &mut s);
            }
            if c.get_review() && !sh.get_app_open() {
                c.set_review(false);
            }
            return;
        }
        lens_send(None);
        if c.get_level() {
            match crate::ctl_rotate::roll_deg() {
                Some(r) => {
                    // a little smoothing: the sensor is read four times a second
                    c.set_roll(if c.get_roll_ok() { c.get_roll() * 0.4 + r * 0.6 } else { r });
                    c.set_roll_ok(true);
                }
                None => c.set_roll_ok(false),
            }
        }
        let running = s.preview.as_ref().map(|p| (p.error(), p.recording, p.elapsed()));
        if let Some((err, recording, elapsed)) = running {
            if let Some(e) = err {
                eprintln!("camera: {e}");
                let early = recording && s.rec_audio && elapsed < Duration::from_secs(3);
                if early {
                    // the microphone failed: the same video again without sound
                    REC_AUDIO.store(false, Ordering::Relaxed);
                    let path = s.rec_path.take();
                    s.preview.take();
                    if let Some(path) = path {
                        let _ = std::fs::remove_file(path);
                    }
                    start_recording(&ui, &mut s);
                } else {
                    if recording {
                        stop_recording(&ui, &mut s);
                    }
                    stop_preview(&mut s);
                    c.set_message(crate::i18n::tr("Camera stopped").into());
                    s.retry_at = Some(Instant::now() + Duration::from_secs(3));
                }
                return;
            }
            if recording {
                let t = elapsed.as_secs();
                c.set_rec_time(format!("{}:{:02}", t / 60, t % 60).into());
            } else if crate::ctl_rotate::current() != s.ui_rot {
                // the phone turned: the picture turns with it
                stop_preview(&mut s);
            } else if s.af.active {
                if let Some(cam) = s.cams.get(s.idx).cloned() {
                    step_af(&cam, &mut s.af);
                }
            }
            return;
        }
        if CAPTURING.load(Ordering::Acquire) || s.retry_at.is_some_and(|t| Instant::now() < t) {
            return;
        }
        start_preview(&ui, &mut s);
    });
}

fn switch_to(ui: &AppWindow, idx: usize) {
    ST.with(|st| {
        let mut s = st.borrow_mut();
        if idx == s.idx || idx >= s.cams.len() || s.preview.as_ref().is_some_and(|p| p.recording) {
            return;
        }
        stop_preview(&mut s);
        camera::set_torch(false);
        focus_reset(ui);
        s.idx = idx;
        camera::set_zoom(100);
        if !s.cams[idx].front {
            s.rear = idx;
        }
        s.retry_at = None;
        ui.global::<Cam>().set_live(false);
        push_labels(ui, &s);
    });
}

/// `live`: on the phone (not the demo)
pub fn wire(ui: &AppWindow, live: bool) {
    let cams = if live { camera::list() } else { Vec::new() };
    for c in &cams {
        eprintln!("camera: {} {} {} rot {} max {:?}", c.id, c.model, if c.front { "front" } else { "rear" }, c.rotation, c.max);
    }
    let c = ui.global::<Cam>();
    c.set_available(!cams.is_empty());
    ST.with(|st| {
        let mut s = st.borrow_mut();
        s.cams = cams;
        push_labels(ui, &s);
    });
    if let Some(p) = camera::latest() {
        // the thumbnail of the newest photo, small, off the interface thread
        std::thread::spawn(move || {
            let Ok(img) = image::open(&p) else { return };
            let t = img.thumbnail(160, 160).to_rgba8();
            let (w, h) = (t.width(), t.height());
            let data = t.into_raw();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui_handle() {
                    let c = ui.global::<Cam>();
                    c.set_last(image(w, h, &data));
                    c.set_has_last(true);
                }
            });
        });
    }

    c.on_shutter(|| {
        let Some(ui) = ui_handle() else { return };
        ST.with(|st| {
            let mut s = st.borrow_mut();
            if ui.global::<Cam>().get_mode() == 1 {
                if s.preview.as_ref().is_some_and(|p| p.recording) {
                    stop_recording(&ui, &mut s);
                } else if !CAPTURING.load(Ordering::Acquire) {
                    start_recording(&ui, &mut s);
                }
            } else {
                let c = ui.global::<Cam>();
                if c.get_counting() > 0 {
                    stop_countdown(&ui);
                } else if c.get_timer() > 0 && !c.get_busy() {
                    start_countdown(&ui, c.get_timer());
                } else {
                    take_photo(&ui, &mut s);
                }
            }
        });
    });
    c.set_timer(match pref_i("cam_timer") { 3 => 3, 10 => 10, _ => 0 });
    c.set_aspect(pref_i("cam_aspect").clamp(0, 1));
    c.set_grid(pref_i("cam_grid") == 1);
    c.set_level(pref_i("cam_level") == 1);
    c.on_timer_next(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let t = match c.get_timer() { 0 => 3, 3 => 10, _ => 0 };
        c.set_timer(t);
        set_pref_i("cam_timer", t);
    });
    c.on_aspect_next(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let a = 1 - c.get_aspect().clamp(0, 1);
        c.set_aspect(a);
        set_pref_i("cam_aspect", a);
    });
    c.on_grid_toggle(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let g = !c.get_grid();
        c.set_grid(g);
        set_pref_i("cam_grid", g as i32);
    });
    c.on_focus_to(|v| {
        // a hand on the slider ends tap to focus
        SWEEP.lock().unwrap().take();
        lens_send(Some((v.clamp(0.0, 1.0) * 4095.0).round() as i32));
        if let Some(ui) = ui_handle() {
            ui.global::<Cam>().set_focusing(false);
        }
    });
    c.on_focus_at(|x, y, ratio| {
        let Some(ui) = ui_handle() else { return };
        if LENS.lock().unwrap().is_none() {
            return;
        }
        // far to near in eight steps, taken from the end
        let mut todo: Vec<i32> = (0..=8).rev().map(|i| (i * 512).min(4095)).collect();
        let cur = todo.pop().unwrap_or(0);
        let mut sw = SWEEP.lock().unwrap();
        lens_send(Some(cur));
        *sw = Some(Sweep { at: (x, y, ratio), todo, cur, skip: SKIP, best: (-1.0, cur), fine: false });
        drop(sw);
        ui.global::<Cam>().set_focusing(true);
    });
    c.on_pick_lens(|i| {
        let Some(ui) = ui_handle() else { return };
        enum Pick {
            Camera(usize),
            Zoom(i32),
        }
        let action = ST.with(|st| {
            let s = st.borrow();
            let front = s.cams.get(s.idx)?.front;
            let side: Vec<usize> = (0..s.cams.len()).filter(|&k| s.cams[k].front == front).collect();
            if side.len() > 1 {
                side.get(i.max(0) as usize).copied().map(Pick::Camera)
            } else {
                Some(Pick::Zoom(i.clamp(0, 2)))
            }
        });
        match action {
            Some(Pick::Camera(k)) => switch_to(&ui, k),
            Some(Pick::Zoom(z_idx)) => {
                let pct = [100u32, 200, 400][z_idx as usize];
                camera::set_zoom(pct);
                ui.global::<Cam>().set_lens_cur(z_idx);
            }
            None => {}
        }
    });
    c.on_flip(|| {
        let Some(ui) = ui_handle() else { return };
        let next = ST.with(|st| {
            let s = st.borrow();
            let cur = s.cams.get(s.idx)?;
            if cur.front {
                Some(s.rear)
            } else {
                s.cams.iter().position(|c| c.front)
            }
        });
        if let Some(i) = next {
            switch_to(&ui, i);
        }
    });
    c.on_next_lens(|| {
        let Some(ui) = ui_handle() else { return };
        let next = ST.with(|st| {
            let s = st.borrow();
            let rears: Vec<usize> = (0..s.cams.len()).filter(|&i| !s.cams[i].front).collect();
            let at = rears.iter().position(|&i| i == s.idx)?;
            Some(rears[(at + 1) % rears.len()])
        });
        if let Some(i) = next {
            switch_to(&ui, i);
        }
    });
    c.on_flash_mode(|| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        let m = (c.get_flash() + 1) % 3;
        c.set_flash(m);
        let running = ST.with(|st| st.borrow().preview.is_some());
        camera::set_torch(m == 2 && running && !c.get_front());
    });
    c.on_focus(|| {
        ST.with(|st| {
            let mut s = st.borrow_mut();
            if s.preview.is_some() && !s.preview.as_ref().is_some_and(|p| p.recording) {
                start_af(&mut s);
            }
        });
    });
    c.on_set_mode(|m| {
        let Some(ui) = ui_handle() else { return };
        let c = ui.global::<Cam>();
        if !c.get_recording() && !c.get_busy() {
            c.set_mode(m);
        }
    });
    c.on_open_last(|| {
        let Some(p) = camera::latest() else { return };
        let is_video = p.extension().is_some_and(|e| e == "mp4");
        if is_video {
            std::thread::spawn(move || {
                // Wait briefly if recording EOS mux finalization is still running.
                for _ in 0..40 {
                    if !CAPTURING.load(Ordering::Acquire) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(ui) = ui_handle() else { return };
                    if let Some(shared) = crate::controller::shared() {
                        let mut st = shared.borrow_mut();
                        crate::ctl_files::open_video(&ui, &mut st, &p);
                    }
                    let sz = ui.window().size().to_logical(ui.window().scale_factor());
                    ui.global::<Shell>().invoke_open_app("files".into(), sz.width / 2.0, sz.height / 2.0, 56.0);
                });
            });
            return;
        }
        let title = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        std::thread::spawn(move || {
            let img = image::open(&p).ok();
            let pic = img.map(|i| i.thumbnail(1080, 1920).to_rgba8()).map(|t| (t.width(), t.height(), t.into_raw()));
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = ui_handle() else { return };
                let c = ui.global::<Cam>();
                if let Some((w, h, d)) = pic {
                    c.set_review_image(image(w, h, &d));
                }
                c.set_review_title(format!("{title} · in Pictures").into());
                c.set_review(true);
            });
        });
    });
    c.on_close_review(|| {
        if let Some(ui) = ui_handle() {
            ui.global::<Cam>().set_review(false);
        }
    });

    if live {
        let t = slint::Timer::default();
        t.start(slint::TimerMode::Repeated, Duration::from_millis(250), tick);
        TIMER.with(|x| *x.borrow_mut() = Some(t));
    }
}
