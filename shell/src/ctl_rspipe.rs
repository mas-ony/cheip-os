//! RSPipe inside the shell: the YouTube app whose files live in apps/rspipe.
//! Here only what ties it to the system: the browser, the Share sheet, the
//! network permission, the phone's language and (FORK ONLY) the video player.
#[path = "../../apps/rspipe/src/cast.rs"]
mod cast;
#[path = "../../apps/rspipe/src/extras.rs"]
mod extras;
#[path = "../../apps/rspipe/src/filter.rs"]
mod filter;
#[path = "../../apps/rspipe/src/innertube.rs"]
mod innertube;
#[path = "../../apps/rspipe/src/library.rs"]
mod library;
#[path = "../../apps/rspipe/src/service.rs"]
mod service;
#[path = "../../apps/rspipe/src/sites.rs"]
mod sites;
#[path = "../../apps/rspipe/src/stream.rs"]
mod stream;
#[path = "../../apps/rspipe/src/ui.rs"]
mod ui;
#[path = "../../apps/rspipe/src/worker.rs"]
mod worker;
#[path = "../../apps/rspipe/src/youtube.rs"]
mod youtube;

use slint::ComponentHandle;

pub type Win = crate::AppWindow;

pub fn wire(ui: &Win) {
    let _ = ui::TR.set(crate::i18n::tr);
    let _ = ui::HOST.set(ui::Host {
        open_url: |ui, url| crate::ctl_wl::open_url(ui, url),
        share: |ui, title, text| crate::ctl_share::share(ui, title, text),
        net_ok: || crate::perms::allowed("rspipe", "net"),
        player: true,
        video_open: video::open,
        video_toggle: video::toggle,
        video_seek: video::seek,
        video_close: video::close,
        video_state: video::state,
        screen_off: crate::ctl_wl::standby,
        // a playing video on screen keeps the screen on, as a touch would
        awake: crate::keys::touch_activity,
        shown: |ui| {
            let s = ui.global::<crate::Shell>();
            s.get_app_open() && s.get_app_id() == "rspipe" && !crate::ctl_wl::standby()
        },
        video_rate: video::rate,
        // the media volume and the light, as the shell's own sliders set them
        level: |ui, volume| {
            let s = ui.global::<crate::Sys>();
            if volume { s.get_media_volume() } else { s.get_brightness() }
        },
        set_level: |ui, volume, v| {
            let s = ui.global::<crate::Sys>();
            if volume {
                s.set_media_volume(v);
                s.invoke_media_volume_changed(v);
            } else {
                // never a black screen
                let v = v.max(0.02);
                s.set_brightness(v);
                s.invoke_brightness_changed(v);
            }
        },
    });
    ui::wire(ui);
}

/// FORK ONLY: RSPipe's player lets the sound go, for another player
pub fn release(ui: &Win) {
    ui::release_player(ui);
}

/// FORK ONLY: a video or a download that sleep would stop
pub fn at_work(ui: &Win) -> bool {
    ui::at_work(ui)
}

/// Removed from the phone: subscriptions, history and the API key go
pub fn forget() {
    ui::forget();
}

/// The sample screens, for the pictures (screens)
pub fn preview(ui: &Win, screen: &str) {
    ui::demo(ui, screen);
}

/// FORK ONLY: RSPipe's video player, the shell's (as for Novagram's videos)
mod video {
    use super::Win;
    use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
    use std::cell::RefCell;

    thread_local! {
        static P: RefCell<Option<crate::player::Player>> = const { RefCell::new(None) };
    }

    pub fn open(ui: &Win, url: &str) -> bool {
        close();
        // FORK ONLY: the phone's sound card serves one player at a time: the
        // others stop, by their own Stop (Music and Radio), stop (Files) and
        // close (a Novagram video)
        let a = ui.global::<crate::Audio>();
        if a.get_active() {
            a.invoke_stop();
        }
        let f = ui.global::<crate::Files>();
        if f.get_audio_active() || f.get_viewer() == "video" {
            f.invoke_stop_audio();
        }
        if ui.global::<crate::Nova>().get_video_on() {
            ui.global::<crate::Nova>().invoke_video_close();
        }
        let weak = std::sync::Mutex::new(ui.as_weak());
        // up to 720p (a quality chosen); smaller pictures pass as they are
        let p = crate::player::Player::new(1280, move |w, h, data| {
            let weak = weak.lock().map(|g| g.clone()).ok();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = weak.and_then(|w| w.upgrade()) else { return };
                let g = ui.global::<crate::RsPipe>();
                if g.get_video_on() {
                    g.set_video_frame(Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&data, w, h)));
                }
            });
        });
        let Ok(mut p) = p else { return false };
        p.keep_pitch();
        if p.load_uri(url).is_err() {
            return false;
        }
        P.with(|x| *x.borrow_mut() = Some(p));
        true
    }

    pub fn toggle() {
        P.with(|x| {
            if let Some(p) = x.borrow_mut().as_mut() {
                let on = !p.is_playing();
                p.set_playing(on);
            }
        });
    }

    pub fn rate(r: f64) {
        P.with(|x| {
            if let Some(p) = x.borrow_mut().as_mut() {
                p.set_rate(r);
            }
        });
    }

    pub fn seek(f: f32) {
        P.with(|x| {
            if let Some(p) = x.borrow().as_ref() {
                p.seek_fraction(f);
            }
        });
    }

    pub fn close() {
        P.with(|x| {
            if let Some(mut p) = x.borrow_mut().take() {
                p.stop();
            }
        });
    }

    /// seconds played, length, playing, the end reached (it stops there), an error
    pub fn state() -> (f64, f64, bool, bool, String) {
        P.with(|x| {
            let mut g = x.borrow_mut();
            let Some(p) = g.as_mut() else { return (0.0, 0.0, false, false, String::new()) };
            let mut ended = false;
            match p.poll() {
                crate::player::Event::Eos => {
                    p.set_playing(false);
                    p.seek_fraction(0.0);
                    ended = true;
                }
                crate::player::Event::Error(e) => return (0.0, 0.0, false, false, e),
                _ => {}
            }
            (p.seconds(), p.duration() as f64, p.is_playing(), ended, String::new())
        })
    }
}
