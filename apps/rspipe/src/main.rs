//! RSPipe for Cheip OS: YouTube through its web pages (FORK ONLY) or its official Data API, written in
//! Rust and Slint for phones with 1 GB of memory, with content filters and
//! services as plugins (service.rs). Videos play in YouTube's own player.
//! This is the program of its own; the shell can hold the same files.

slint::include_modules!();

mod cast;
mod extras;
mod filter;
mod innertube;
mod library;
mod service;
mod sites;
mod stream;
mod ui;
mod worker;
mod youtube;

pub type Win = RsPipeWindow;

/// Pictures of the app without a screen: RSPIPE_SHOT=file.png RSPIPE_DEMO=video
/// (and RSPIPE_W, RSPIPE_H in pixels, drawn at twice the size like the phone;
/// RSPIPE_LIGHT=1 for the light theme)
#[cfg(feature = "shot")]
mod shot {
    use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
    use slint::platform::{Platform, WindowAdapter};
    use std::rc::Rc;

    struct Headless(Rc<MinimalSoftwareWindow>, std::time::Instant);
    impl Platform for Headless {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
        fn duration_since_start(&self) -> core::time::Duration {
            self.1.elapsed()
        }
    }

    pub fn window() -> Rc<MinimalSoftwareWindow> {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(w.clone(), std::time::Instant::now()))).expect("platform");
        w
    }

    pub fn save(w: &MinimalSoftwareWindow, path: &str) {
        let size = w.size();
        let (pw, ph) = (size.width as usize, size.height as usize);
        let mut buf = vec![PremultipliedRgbaColor::default(); pw * ph];
        // a few rounds: timers and animations settle
        for _ in 0..12 {
            slint::platform::update_timers_and_animations();
            std::thread::sleep(std::time::Duration::from_millis(40));
            w.request_redraw();
            w.draw_if_needed(|r| {
                r.render(&mut buf, pw);
            });
        }
        let file = std::fs::File::create(path).expect("png file");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), pw as u32, ph as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let bytes: Vec<u8> = buf.iter().flat_map(|p| [p.red, p.green, p.blue, 255]).collect();
        enc.write_header().and_then(|mut wr| wr.write_image_data(&bytes)).expect("png");
    }
}

fn main() -> Result<(), slint::PlatformError> {
    #[cfg(feature = "shot")]
    if let Ok(path) = std::env::var("RSPIPE_SHOT") {
        let win = shot::window();
        let px = |k: &str, d: u32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let ui = RsPipeWindow::new()?;
        win.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
        win.set_size(slint::PhysicalSize::new(px("RSPIPE_W", 720), px("RSPIPE_H", 1280)));
        slint::ComponentHandle::show(&ui)?;
        ui::demo(&ui, &std::env::var("RSPIPE_DEMO").unwrap_or_default());
        shot::save(&win, &path);
        return Ok(());
    }
    // the shell's compositor finds the window by this id (set before the window exists)
    slint::BackendSelector::new().select()?;
    if let Err(e) = slint::set_xdg_app_id("org.cheipos.rspipe") {
        eprintln!("cheip-rspipe: app id: {e}");
    }
    let ui = RsPipeWindow::new()?;
    match std::env::var("RSPIPE_DEMO") {
        Ok(screen) => ui::demo(&ui, &screen),
        Err(_) => {
            ui::wire(&ui);
            // the screen's own "opened" came before the callbacks existed
            ui::opened(&ui);
        }
    }
    slint::ComponentHandle::run(&ui)
}
