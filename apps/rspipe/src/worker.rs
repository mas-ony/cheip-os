//! Work that must never stop the interface: the service's calls and saving
//! the library on one thread, pictures on another. Results come back onto
//! the interface thread through slint's event loop.

use super::Win;
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer};
use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::sync::mpsc::{channel, Sender};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

type Job = Box<dyn FnOnce() + Send>;

static CALLS: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
static PICTURES: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();

fn lane(cell: &'static OnceLock<Mutex<Sender<Job>>>, name: &str) -> Sender<Job> {
    let tx = cell.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let _ = std::thread::Builder::new().name(name.to_string()).spawn(move || {
            for job in rx {
                job();
            }
        });
        Mutex::new(tx)
    });
    tx.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `work` on the calls thread, then `done` on the interface thread (if the
/// window is still there). Calls run one after the other, in order
pub fn run<T: Send + 'static>(ui: &Win, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&Win, T) + Send + 'static) {
    let weak = ui.as_weak();
    let _ = lane(&CALLS, "rspipe-calls").send(Box::new(move || {
        let out = work();
        let _ = weak.upgrade_in_event_loop(move |ui| done(&ui, out));
    }));
}

/// Something to do off the interface thread with no answer (saving the
/// library): in the same queue as the calls, so saves stay in order
pub fn later(work: impl FnOnce() + Send + 'static) {
    let _ = lane(&CALLS, "rspipe-calls").send(Box::new(work));
}

/// Decoded pictures kept in memory: at most this many (a thumbnail is
/// 320x180, about 230 KB)
const KEEP: usize = 100;

struct Pictures {
    kept: VecDeque<(String, SharedPixelBuffer<Rgba8Pixel>)>,
    asked: HashSet<String>,
}

static PICS: LazyLock<Mutex<Pictures>> = LazyLock::new(|| Mutex::new(Pictures { kept: VecDeque::new(), asked: HashSet::new() }));

fn pics() -> MutexGuard<'static, Pictures> {
    PICS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A picture already in memory
pub fn picture(url: &str) -> Option<slint::Image> {
    pics().kept.iter().find(|(u, _)| u == url).map(|(_, b)| slint::Image::from_rgba8(b.clone()))
}

/// A picture made on the phone (the demo's), kept like a downloaded one
pub fn keep(url: &str, buf: SharedPixelBuffer<Rgba8Pixel>) {
    let mut p = pics();
    p.kept.retain(|(u, _)| u != url);
    p.kept.push_back((url.to_string(), buf));
    while p.kept.len() > KEEP {
        p.kept.pop_front();
    }
}

/// Downloads the pictures not in memory yet, one at a time; each one that
/// arrives goes to `ready` on the interface thread
pub fn fetch(ui: &Win, urls: Vec<String>, ready: fn(&Win, &str, slint::Image)) {
    for url in urls {
        {
            let mut p = pics();
            if url.is_empty() || p.kept.iter().any(|(u, _)| *u == url) || !p.asked.insert(url.clone()) {
                continue;
            }
        }
        let weak = ui.as_weak();
        let _ = lane(&PICTURES, "rspipe-pictures").send(Box::new(move || {
            let buf = download(&url);
            let mut p = pics();
            p.asked.remove(&url);
            let Some(buf) = buf else { return };
            p.kept.push_back((url.clone(), buf.clone()));
            while p.kept.len() > KEEP {
                p.kept.pop_front();
            }
            drop(p);
            let _ = weak.upgrade_in_event_loop(move |ui| ready(&ui, &url, slint::Image::from_rgba8(buf)));
        }));
    }
}

fn download(url: &str) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    // only pictures the service's answers pointed to, over https
    if !url.starts_with("https://") {
        return None;
    }
    let r = ureq::get(url).timeout(Duration::from_secs(20)).call().ok()?;
    let mut bytes = Vec::new();
    r.into_reader().take(4 << 20).read_to_end(&mut bytes).ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    // big pictures shrink to what a row shows: less memory, the same look
    let img = if img.width() > 480 { img.thumbnail(480, 480) } else { img };
    let rgba = img.to_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
}
