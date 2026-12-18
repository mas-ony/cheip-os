//! RSPipe inside the shell: the YouTube app whose files live in apps/rspipe.
//! Here only what ties it to the system: the browser for YouTube's player,
//! the Share sheet, the network permission and the phone's language.
#[path = "../../apps/rspipe/src/filter.rs"]
mod filter;
#[path = "../../apps/rspipe/src/library.rs"]
mod library;
#[path = "../../apps/rspipe/src/service.rs"]
mod service;
#[path = "../../apps/rspipe/src/ui.rs"]
mod ui;
#[path = "../../apps/rspipe/src/worker.rs"]
mod worker;
#[path = "../../apps/rspipe/src/youtube.rs"]
mod youtube;

pub type Win = crate::AppWindow;

pub fn wire(ui: &Win) {
    let _ = ui::TR.set(crate::i18n::tr);
    let _ = ui::HOST.set(ui::Host {
        open_url: |ui, url| crate::ctl_wl::open_url(ui, url),
        share: |ui, title, text| crate::ctl_share::share(ui, title, text),
        net_ok: || crate::perms::allowed("rspipe", "net"),
    });
    ui::wire(ui);
}

/// Removed from the phone: subscriptions, history and the API key go
pub fn forget() {
    ui::forget();
}

/// The sample screens, for the pictures (screens)
pub fn preview(ui: &Win, screen: &str) {
    ui::demo(ui, screen);
}
