//! Lettore audio/video su GStreamer (playbin). I fotogrammi video escono da
//! un appsink in RGBA e arrivano alla UI tramite la callback `on_frame`.
//! Sul Lumia non c'è decodifica hardware in mainline: meglio restare sul 480p.

#[cfg(not(feature = "native"))]
#[allow(unused_imports)]
use std::path::Path;

pub enum Event {
    None,
    Eos,
    Error(String),
}

#[cfg(feature = "native")]
pub use real::{follow_headphones, set_media_gain, Player};
#[cfg(not(feature = "native"))]
pub fn set_media_gain(_g: f32) {}
#[cfg(not(feature = "native"))]
pub use stub::Player;

/// Demo web: niente decodifica, il tempo avanza a ogni controllo del timer (250 ms)
#[cfg(not(feature = "native"))]
mod stub {
    use super::Event;
    use std::cell::Cell;
    use std::path::Path;

    pub struct Player {
        playing: bool,
        pos: Cell<f64>,
        dur: u64,
    }

    impl Player {
        pub fn new<F>(_max_width: u32, _on_frame: F) -> Result<Self, String>
        where
            F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
        {
            Ok(Player { playing: false, pos: Cell::new(0.0), dur: 0 })
        }
        pub fn load(&mut self, path: &Path) -> Result<(), String> {
            #[cfg(target_arch = "wasm32")]
            let secs = crate::vfs::find(path).map(|e| e.secs).unwrap_or(0);
            #[cfg(not(target_arch = "wasm32"))]
            let secs = {
                let _ = path;
                0
            };
            self.dur = if secs > 0 { secs } else { 180 };
            self.pos.set(0.0);
            self.playing = true;
            Ok(())
        }
        pub fn load_uri(&mut self, _uri: &str) -> Result<(), String> {
            self.dur = 0;
            self.pos.set(0.0);
            self.playing = true;
            Ok(())
        }
        pub fn is_playing(&self) -> bool {
            self.playing
        }
        pub fn set_playing(&mut self, play: bool) {
            self.playing = play;
        }
        pub fn stop(&mut self) {
            self.playing = false;
            self.pos.set(0.0);
        }
        pub fn position(&self) -> u64 {
            self.pos.get() as u64
        }
        pub fn duration(&self) -> u64 {
            self.dur
        }
        pub fn seek_fraction(&self, f: f32) {
            self.pos.set(self.dur as f64 * f.clamp(0.0, 1.0) as f64);
        }
        pub fn seconds(&self) -> f64 {
            self.pos.get()
        }
        pub fn set_rate(&mut self, _rate: f64) {}
        pub fn keep_pitch(&self) {}
        pub fn poll(&self) -> Event {
            if self.playing {
                self.pos.set(self.pos.get() + 0.25);
            }
            if self.dur > 0 && self.pos.get() >= self.dur as f64 {
                return Event::Eos;
            }
            Event::None
        }
    }
}

#[cfg(feature = "native")]
mod real {
use super::Event;
use crate::media;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use std::path::Path;

pub struct Player {
    playbin: gst::Element,
    _sink: gst_app::AppSink,
    playing: bool,
    /// the speed: every seek keeps it
    rate: f64,
    /// paused: the place to go back to, once it is open again (poll)
    back: std::cell::Cell<Option<gst::ClockTime>>,
    /// where it was last, and its length: it cannot say so while it jumps
    /// or is paused
    last: std::cell::Cell<Option<gst::ClockTime>>,
    len: std::cell::Cell<Option<gst::ClockTime>>,
}

/// Media volume of the players, against the hardware level (the system
/// sounds have their own): every player follows it at once
static GAIN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000); // 1.0
static PLAYBINS: std::sync::Mutex<Vec<gst::glib::WeakRef<gst::Element>>> = std::sync::Mutex::new(Vec::new());

fn gain() -> f64 {
    f32::from_bits(GAIN.load(std::sync::atomic::Ordering::Relaxed)) as f64
}

pub fn set_media_gain(g: f32) {
    GAIN.store(g.clamp(0.0, 1.0).to_bits(), std::sync::atomic::Ordering::Relaxed);
    let mut list = PLAYBINS.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|w| match w.upgrade() {
        Some(pb) => {
            pb.set_property("volume", gain());
            true
        }
        None => false,
    });
}

/// Headphones just connected: what plays opens again, on them (poll). A
/// paused player is closed and takes no message: play finds them by itself
pub fn follow_headphones() {
    for pb in PLAYBINS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(|w| w.upgrade()) {
        let _ = pb.post_message(gst::message::Application::new(gst::Structure::new_empty("headphones")));
    }
}

impl Player {
    pub fn new<F>(max_width: u32, on_frame: F) -> Result<Self, String>
    where
        F: Fn(u32, u32, Vec<u8>) + Send + Sync + 'static,
    {
        if !media::gst_ready() {
            return Err("GStreamer non disponibile".into());
        }
        let playbin = gst::ElementFactory::make("playbin").build().map_err(|e| e.to_string())?;
        let (bin, sink) = media::video_branch(None)?;
        // Il limite di larghezza lo mette videoscale tramite le caps dell'appsink
        sink.set_caps(Some(
            &gst::Caps::builder("video/x-raw")
                .field("format", "RGBA")
                .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
                .field("width", gst::IntRange::new(16, max_width as i32))
                .build(),
        ));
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
        playbin.set_property("video-sink", &bin);
        // The processor decodes: it copies every picture anyway (RGBA). The
        // Pixel 3a XL's video chip gave 12 a second at 720p instead of 30, and
        // none at all after a jump (its driver, venus)
        // shortcut: no video chip here, until pictures reach the screen uncopied
        playbin.set_property_from_str("flags", "soft-colorbalance+deinterlace+soft-volume+text+audio+video+force-sw-decoders");
        if let Ok(name) = std::env::var("CHEIP_AUDIO_SINK") {
            if let Ok(a) = gst::ElementFactory::make(&name).build() {
                playbin.set_property("audio-sink", &a);
            }
        }
        playbin.set_property("volume", gain());
        PLAYBINS.lock().unwrap_or_else(|e| e.into_inner()).push(playbin.downgrade());
        Ok(Player { playbin, _sink: sink, playing: false, rate: 1.0, back: Default::default(), last: Default::default(), len: Default::default() })
    }

    pub fn load(&mut self, path: &Path) -> Result<(), String> {
        self.load_uri(&media::file_uri(path).ok_or("percorso non valido")?)
    }

    /// A stream or a podcast episode on the network (http, https)
    pub fn load_uri(&mut self, uri: &str) -> Result<(), String> {
        self.stop();
        crate::ctl_wl::free_speaker();
        self.playbin.set_property("uri", uri);
        self.playbin.set_state(gst::State::Playing).map_err(|e| e.to_string())?;
        self.playing = true;
        self.rate = 1.0;
        Ok(())
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// A pause closes everything: the phone's sound card takes one program at
    /// a time, and a paused player kept the browser silent. Play opens it
    /// again, on the headphones that came meanwhile too, and poll() goes back
    /// to the place (live radio has no length: it starts)
    pub fn set_playing(&mut self, play: bool) {
        self.playing = play;
        self.open(play);
    }

    fn open(&self, play: bool) {
        if play {
            crate::ctl_wl::free_speaker();
        } else {
            let at = self.length().and(self.place());
            self.back.set(at);
            self.last.set(at);
        }
        let _ = self.playbin.set_state(match self.back.get() {
            _ if !play => gst::State::Null,
            Some(_) => gst::State::Paused,
            None => gst::State::Playing,
        });
    }

    pub fn stop(&mut self) {
        let _ = self.playbin.set_state(gst::State::Null);
        self.playing = false;
        self.back.set(None);
        self.last.set(None);
        self.len.set(None);
    }

    fn place(&self) -> Option<gst::ClockTime> {
        self.last.set(self.back.get().or_else(|| self.playbin.query_position()).or(self.last.get()));
        self.last.get()
    }

    pub fn position(&self) -> u64 {
        self.place().map(|t| t.seconds()).unwrap_or(0)
    }

    fn length(&self) -> Option<gst::ClockTime> {
        self.len.set(self.playbin.query_duration().or(self.len.get()));
        self.len.get()
    }

    pub fn duration(&self) -> u64 {
        self.length().map(|t| t.seconds()).unwrap_or(0)
    }

    pub fn seek_fraction(&self, f: f32) {
        let d = self.length().unwrap_or(gst::ClockTime::ZERO);
        let t = gst::ClockTime::from_nseconds((d.nseconds() as f64 * f.clamp(0.0, 1.0) as f64) as u64);
        if self.back.get().is_some() {
            return self.back.set(Some(t)); // paused, or not open again yet
        }
        let _ = self.playbin.seek(self.rate, gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::SeekType::Set, t, gst::SeekType::None, gst::ClockTime::NONE);
        self.last.set(Some(t));
    }

    /// The place to the millisecond (subtitles, SponsorBlock)
    pub fn seconds(&self) -> f64 {
        self.place().map_or(0.0, |t| t.nseconds() as f64 / 1e9)
    }

    /// Faster or slower from where it is (a seek: GStreamer's way)
    pub fn set_rate(&mut self, rate: f64) {
        self.rate = rate;
        if let Some(t) = self.playbin.query_position::<gst::ClockTime>() {
            let _ = self.playbin.seek(rate, gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::SeekType::Set, t, gst::SeekType::None, gst::ClockTime::NONE);
        }
    }

    /// Voices keep their pitch at other speeds; before load_uri (playbin
    /// takes its filter when it starts)
    pub fn keep_pitch(&self) {
        if let Ok(f) = gst::parse::bin_from_description("audioconvert ! scaletempo ! audioconvert", true) {
            self.playbin.set_property("audio-filter", &f);
        }
    }

    /// Da chiamare ogni tanto dal thread della UI
    pub fn poll(&self) -> Event {
        let Some(bus) = self.playbin.bus() else { return Event::None };
        while let Some(msg) = bus.pop() {
            match msg.view() {
                gst::MessageView::Eos(_) => return Event::Eos,
                gst::MessageView::Error(e) => return Event::Error(e.error().to_string()),
                // headphones came (follow_headphones)
                gst::MessageView::Application(_) if self.playing => {
                    self.open(false);
                    self.open(true);
                }
                // open again after a pause (set_playing)
                gst::MessageView::AsyncDone(_) => {
                    if let Some(t) = self.back.take() {
                        let _ = self.playbin.seek(self.rate, gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::SeekType::Set, t, gst::SeekType::None, gst::ClockTime::NONE);
                        let _ = self.playbin.set_state(gst::State::Playing);
                    }
                }
                _ => {}
            }
        }
        Event::None
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.playbin.set_state(gst::State::Null);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A pause lets the sound card go; play goes on from the same place or
    /// the one chosen meanwhile, and a pause wins if it comes before that
    #[test]
    fn paused_player_lets_the_sound_card_go_and_comes_back() {
        if !media::gst_ready() {
            return;
        }
        let f = std::env::temp_dir().join(format!("cheip-pause-{}.wav", std::process::id()));
        std::fs::write(&f, crate::feedback::wav(&[0; 80_000], 8_000)).unwrap();
        let mut p = Player::new(64, |_, _, _| {}).unwrap();
        // at the speed of a sound card
        p.playbin.set_property("audio-sink", gst::ElementFactory::make("fakesink").property("sync", true).build().unwrap());
        p.load(&f).unwrap();
        let wait = |p: &Player, what: &str, done: &dyn Fn(&Player) -> bool| {
            let t = Instant::now();
            while !done(p) {
                assert!(t.elapsed() < Duration::from_secs(10), "{what}: stuck at {}", p.seconds());
                p.poll();
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait(&p, "start", &|p| p.seconds() > 1.0);
        for jump in [None, Some(0.3), Some(0.0)] {
            let mut at = p.seconds();
            for early in [true, false] {
                p.set_playing(false);
                follow_headphones(); // not for a paused one
                p.poll();
                assert_eq!(p.playbin.state(gst::ClockTime::ZERO).1, gst::State::Null, "the sound card is free");
                if let Some(f) = jump {
                    p.seek_fraction(f);
                    at = 10.0 * f64::from(f);
                }
                assert!((p.seconds() - at).abs() < 0.2, "the place stays: {} {at}", p.seconds());
                assert_eq!(p.duration(), 10, "and the length");
                p.poll();
                p.set_playing(true);
                if early {
                    continue; // paused again before it was open
                }
                wait(&p, "open again", &|p| p.back.get().is_none());
                assert_eq!(p.playbin.state(gst::ClockTime::from_seconds(10)).1, gst::State::Playing);
                assert!((at - 0.2..at + 1.5).contains(&p.seconds()), "from {at} to {}", p.seconds());
                wait(&p, "goes on", &|p| p.seconds() > at + 0.3);
            }
        }
        // headphones come while it plays: open again, from the same place
        let at = p.seconds();
        follow_headphones();
        p.poll();
        assert!(p.back.get().is_some(), "opened again");
        wait(&p, "goes on in the headphones", &|p| p.back.get().is_none() && p.seconds() > at + 0.3);
        assert!(p.is_playing() && p.seconds() < at + 1.5, "from {at} to {}", p.seconds());
        // a jump: the place is the new one at once, never the start
        p.seek_fraction(0.5);
        for _ in 0..30 {
            assert!((4.9..6.5).contains(&p.seconds()), "{}", p.seconds());
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_file(&f);
    }
}

}

#[cfg(all(test, feature = "native"))]
mod tests {
    use super::*;
    use crate::media;
    use std::process::Command;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn plays_video_frames_and_reaches_eos() {
        let dir = std::env::temp_dir().join(format!("cheip-player-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("clip.mp4");
        let ok = Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=25:duration=1", "-c:v", "mpeg4"])
            .arg(&src)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok || !media::gst_ready() {
            return;
        }
        std::env::set_var("CHEIP_AUDIO_SINK", "fakesink");
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let mut p = Player::new(480, move |w, h, data| {
            let _ = tx.lock().unwrap().send((w, h, data.len()));
        })
        .unwrap();
        p.load(&src).unwrap();
        let (w, h, len) = rx.recv_timeout(Duration::from_secs(10)).expect("nessun fotogramma");
        assert_eq!((w, h), (480, 270), "ridimensionato a 480 mantenendo le proporzioni");
        assert_eq!(len, 480 * 270 * 4);
        let mut eos = false;
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(100));
            if let Event::Eos = p.poll() {
                eos = true;
                break;
            }
        }
        assert!(eos, "il video da 1 s deve finire");
    }
}
