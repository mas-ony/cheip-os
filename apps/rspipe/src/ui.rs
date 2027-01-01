//! RSPipe's screens: what the interface shows and what a tap does. Calls to
//! the service and saving go to the worker (worker.rs); `Host` is what the
//! system around the app does for it.

use super::filter::{Active, Rule};
use super::innertube::InnerTube;
use super::library::{Download, Library, List, Saved, Settings, Sub, Watched};
use super::service::{Channel, Comment, Error, Item, Kind, Order, Playlist, Service, Video};
use super::worker;
use super::youtube::YouTube;
use super::Win;
use crate::{RpChannel, RpComment, RpItem, RpList, RpRule, RpVideo, RpWatched, RsPipe, Theme};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

// ---- words ----

/// The words in the phone's language: the shell gives its translations, the
/// program of its own shows them as written
pub static TR: OnceLock<fn(&str) -> String> = OnceLock::new();

pub fn tr(s: &str) -> String {
    TR.get().map(|f| f(s)).unwrap_or_else(|| s.to_string())
}

/// A sentence with %1, %2 where the values go
pub fn trf(s: &str, args: &[&str]) -> String {
    let mut t = tr(s);
    for (i, a) in args.iter().enumerate() {
        t = t.replace(&format!("%{}", i + 1), a);
    }
    t
}

// ---- the system around the app ----

/// What the system does for the app. The shell fills it in; the program of
/// its own opens pages with xdg-open and has no share sheet
pub struct Host {
    /// a page in the browser: the video's player, the terms
    pub open_url: fn(&Win, &str),
    /// the system's share sheet: a title and a link
    pub share: fn(&Win, &str, &str),
    /// the system's permission to use the network
    pub net_ok: fn() -> bool,
    /// FORK ONLY: the shell's video player, for the video page (`player` is
    /// false on the program of its own: videos open in the browser). Open an
    /// address (false when it cannot), play or pause, go to a point (0 to 1),
    /// close, and the seconds played, the length, playing, the end reached,
    /// an error. The screen is off; a playing video keeps it on
    pub player: bool,
    pub video_open: fn(&Win, &str) -> bool,
    pub video_toggle: fn(),
    pub video_seek: fn(f32),
    pub video_close: fn(),
    pub video_state: fn() -> (f64, f64, bool, bool, String),
    pub screen_off: fn() -> bool,
    pub awake: fn(),
    /// the app is on screen and the screen is on
    pub shown: fn(&Win) -> bool,
    /// FORK ONLY: the player's speed; the media volume (true) or the screen's
    /// light, 0 to 1, read and set (slides on the whole-screen player)
    pub video_rate: fn(f64),
    pub level: fn(&Win, bool) -> f32,
    pub set_level: fn(&Win, bool, f32),
}

pub static HOST: OnceLock<Host> = OnceLock::new();

fn host() -> &'static Host {
    HOST.get_or_init(|| Host {
        open_url: |_, u| {
            let _ = std::process::Command::new("xdg-open").arg(u).spawn();
        },
        share: |_, title, url| println!("{title}\n{url}"),
        net_ok: || true,
        player: false,
        video_open: |_, _| false,
        video_toggle: || {},
        video_seek: |_| {},
        video_close: || {},
        video_state: || (0.0, 0.0, false, false, String::new()),
        screen_off: || false,
        awake: || {},
        video_rate: |_| {},
        level: |_, _| 0.5,
        set_level: |_, _, _| {},
        shown: |_| true,
    })
}

// ---- time and numbers, as people read them ----

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// RFC 3339 ("2024-03-05T12:34:56Z", with fractions or an offset) to unix seconds
pub fn unix(t: &str) -> Option<u64> {
    let num = |a: usize, l: usize| t.get(a..a + l)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (h, mi, s) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    // days from 1970-01-01 (Howard Hinnant's civil calendar)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * ((mo + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let mut secs = days * 86400 + h * 3600 + mi * 60 + s;
    let rest = t.get(19..).unwrap_or("");
    if let Some(p) = rest.find(['+', '-']) {
        let o = &rest[p..];
        if let (Some(oh), Some(om)) = (o.get(1..3).and_then(|x| x.parse::<i64>().ok()), o.get(4..6).and_then(|x| x.parse::<i64>().ok())) {
            let off = oh * 3600 + om * 60;
            secs -= if o.starts_with('+') { off } else { -off };
        }
    }
    u64::try_from(secs).ok()
}

/// Unix seconds to RFC 3339 in UTC (the inverse of `unix`)
pub fn rfc3339(t: u64) -> String {
    let (days, s) = ((t / 86400) as i64, t % 86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

pub fn ago(t: &str, now: u64) -> String {
    let Some(then) = unix(t) else { return String::new() };
    let d = now.saturating_sub(then);
    let n = |unit: u64| (d / unit).to_string();
    match d {
        0..=59 => tr("just now"),
        60..=3599 => if d / 60 == 1 { tr("1 minute ago") } else { trf("%1 minutes ago", &[&n(60)]) },
        3600..=86_399 => if d / 3600 == 1 { tr("1 hour ago") } else { trf("%1 hours ago", &[&n(3600)]) },
        86_400..=604_799 => if d / 86_400 == 1 { tr("1 day ago") } else { trf("%1 days ago", &[&n(86_400)]) },
        604_800..=2_591_999 => if d / 604_800 == 1 { tr("1 week ago") } else { trf("%1 weeks ago", &[&n(604_800)]) },
        2_592_000..=31_535_999 => if d / 2_592_000 == 1 { tr("1 month ago") } else { trf("%1 months ago", &[&n(2_592_000)]) },
        _ => if d / 31_536_000 == 1 { tr("1 year ago") } else { trf("%1 years ago", &[&n(31_536_000)]) },
    }
}

/// 950, 1.2K, 34K, 1.5M, 2B
pub fn short_count(n: u64) -> String {
    let (x, unit) = match n {
        0..=999 => return n.to_string(),
        1_000..=999_999 => (n as f64 / 1e3, "K"),
        1_000_000..=999_999_999 => (n as f64 / 1e6, "M"),
        _ => (n as f64 / 1e9, "B"),
    };
    if x < 10.0 {
        let one = (x * 10.0).floor() / 10.0;
        if one.fract() == 0.0 { format!("{one:.0}{unit}") } else { format!("{one:.1}{unit}") }
    } else {
        format!("{}{unit}", x.floor() as u64)
    }
}

/// 4:05, 1:02:03
pub fn clock(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// A steady colour (0..7) for something without a picture
fn hue(id: &str) -> i32 {
    (id.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b))) % 8) as i32
}

/// The first letter of a name, for a round avatar
fn initial(name: &str) -> SharedString {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect::<String>()).unwrap_or_else(|| "?".into()).into()
}

fn views(n: Option<u64>) -> String {
    match n {
        None => String::new(),
        Some(1) => tr("1 view"),
        Some(n) => trf("%1 views", &[&short_count(n)]),
    }
}

fn subscribers(n: Option<u64>) -> String {
    match n {
        None => String::new(),
        Some(1) => tr("1 subscriber"),
        Some(n) => trf("%1 subscribers", &[&short_count(n)]),
    }
}

fn videos_count(n: usize) -> String {
    if n == 1 { tr("1 video") } else { trf("%1 videos", &[&n.to_string()]) }
}

fn join(parts: &[String]) -> String {
    parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
}

// ---- rows ----

fn pic(url: &str, thumbs: bool) -> Image {
    if thumbs { worker::picture(url).unwrap_or_default() } else { Image::default() }
}

// ---- FORK ONLY: DeArrow and Return YouTube Dislike ----

#[derive(Default)]
struct Extra {
    /// DeArrow is on (Settings)
    on: bool,
    /// its title and picture for each video asked (none: nothing better)
    brand: HashMap<String, (Option<String>, Option<String>)>,
    /// videos on screen not asked yet, and one round of questions at a time
    wanted: Vec<String>,
    asking: bool,
    /// the estimates asked (none: no answer)
    dislikes: HashMap<String, Option<u64>>,
}

thread_local! {
    static EXTRA: RefCell<Extra> = RefCell::new(Extra::default());
}

/// The title and picture a row shows: DeArrow's when it has them
fn branded(v: &Video) -> (String, String) {
    EXTRA.with(|e| {
        let mut e = e.borrow_mut();
        if !e.on || v.id.is_empty() {
            return (v.title.clone(), v.thumb.clone());
        }
        match e.brand.get(&v.id) {
            Some((t, p)) => (t.clone().unwrap_or_else(|| v.title.clone()), p.clone().unwrap_or_else(|| v.thumb.clone())),
            None => {
                if !e.wanted.contains(&v.id) {
                    e.wanted.push(v.id.clone());
                }
                (v.title.clone(), v.thumb.clone())
            }
        }
    })
}

/// DeArrow is asked about the rows on screen, one video after the other on
/// a thread; the answers redraw the lists
fn ask_extras(ui: &Win) {
    let ids = EXTRA.with(|e| {
        let mut e = e.borrow_mut();
        if e.asking || e.wanted.is_empty() || !e.on {
            return Vec::new();
        }
        e.asking = true;
        let n = e.wanted.len().min(40);
        e.wanted.drain(..n).collect::<Vec<_>>()
    });
    if ids.is_empty() {
        return;
    }
    if with(|st| st.demo).unwrap_or(true) || !(host().net_ok)() {
        return EXTRA.with(|e| e.borrow_mut().asking = false);
    }
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let got: Vec<(String, (Option<String>, Option<String>))> = ids.into_iter().map(|id| {
            let b = super::extras::branding(&id).unwrap_or((None, None));
            (id, b)
        }).collect();
        let _ = w.upgrade_in_event_loop(move |ui| {
            let any = got.iter().any(|(_, (t, p))| t.is_some() || p.is_some());
            EXTRA.with(|e| {
                let mut e = e.borrow_mut();
                e.asking = false;
                e.brand.extend(got);
            });
            if any {
                show_home(&ui);
                show_search(&ui);
                show_detail(&ui);
            } else {
                ask_extras(&ui);
            }
        });
    });
}

/// "12K dislikes (estimate)" for the video page; the first look asks
fn dislike_text(ui: &Win, id: &str, on: bool, demo: bool) -> String {
    if !on {
        return String::new();
    }
    let known = EXTRA.with(|e| e.borrow().dislikes.get(id).cloned());
    match known {
        Some(Some(n)) => trf("%1 dislikes (estimate)", &[&short_count(n)]),
        Some(None) => String::new(),
        None => {
            if demo || !(host().net_ok)() {
                return String::new();
            }
            EXTRA.with(|e| e.borrow_mut().dislikes.insert(id.to_string(), None));
            let (w, id) = (ui.as_weak(), id.to_string());
            std::thread::spawn(move || {
                let n = super::extras::dislikes(&id).ok().flatten();
                let _ = w.upgrade_in_event_loop(move |ui| {
                    EXTRA.with(|e| e.borrow_mut().dislikes.insert(id.clone(), n));
                    if n.is_some() && ui.global::<RsPipe>().get_video().id == id.as_str() {
                        show_detail(&ui);
                    }
                });
            });
            String::new()
        }
    }
}

fn rp_video(v: &Video, now: u64, thumbs: bool) -> RpVideo {
    let when = if v.live { tr("Live now") } else { ago(&v.published, now) };
    let (title, thumb) = branded(v);
    RpVideo {
        id: v.id.as_str().into(),
        title: if title.is_empty() { tr("Video no longer available").into() } else { title.as_str().into() },
        channel: v.channel.as_str().into(),
        channel_id: v.channel_id.as_str().into(),
        meta: join(&[views(v.views), when]).into(),
        duration: if v.live { tr("LIVE").into() } else if v.duration > 0 { clock(v.duration).into() } else { SharedString::new() },
        thumb: pic(&thumb, thumbs),
        thumb_url: thumb.as_str().into(),
        hue: hue(&v.id),
        live: v.live,
    }
}

fn rp_channel(c: &Channel, lib: &Library, thumbs: bool) -> RpChannel {
    let sub = lib.subs.iter().find(|s| s.id == c.id);
    RpChannel {
        id: c.id.as_str().into(),
        name: c.name.as_str().into(),
        initial: initial(&c.name),
        meta: subscribers(c.subscribers).into(),
        avatar: pic(&c.avatar, thumbs),
        avatar_url: c.avatar.as_str().into(),
        hue: hue(&c.id),
        group: sub.map(|s| s.group.as_str()).unwrap_or("").into(),
        subscribed: sub.is_some(),
    }
}

fn rp_sub(s: &Sub, thumbs: bool) -> RpChannel {
    RpChannel {
        id: s.id.as_str().into(),
        name: s.name.as_str().into(),
        initial: initial(&s.name),
        meta: s.group.as_str().into(),
        avatar: pic(&s.avatar, thumbs),
        avatar_url: s.avatar.as_str().into(),
        hue: hue(&s.id),
        group: s.group.as_str().into(),
        subscribed: true,
    }
}

fn rp_list(p: &Playlist, thumbs: bool) -> RpList {
    RpList {
        id: p.id.as_str().into(),
        title: p.title.as_str().into(),
        meta: join(&[p.count.map(|c| videos_count(c as usize)).unwrap_or_default(), p.channel.clone()]).into(),
        thumb: pic(&p.thumb, thumbs),
        thumb_url: p.thumb.as_str().into(),
        hue: hue(&p.id),
        local: false,
    }
}

fn rp_local(id: &str, name: &str, videos: &[Saved], thumbs: bool) -> RpList {
    let first = videos.first().map(|s| s.thumb.as_str()).unwrap_or("");
    RpList {
        id: id.into(),
        title: name.into(),
        meta: videos_count(videos.len()).into(),
        thumb: pic(first, thumbs),
        thumb_url: first.into(),
        hue: hue(name),
        local: true,
    }
}

fn rp_comment(c: &Comment, now: u64) -> RpComment {
    let likes = match c.likes {
        0 => String::new(),
        1 => tr("1 like"),
        n => trf("%1 likes", &[&short_count(n)]),
    };
    RpComment { author: c.author.as_str().into(), initial: initial(&c.author), meta: join(&[ago(&c.published, now), likes]).into(), text: c.text.as_str().into(), hue: hue(&c.author) }
}

fn rp_rule(r: &Rule) -> RpRule {
    RpRule { text: r.text.as_str().into(), regex: r.regex, bad: !r.valid() }
}

// ---- state (interface thread only) ----

#[derive(Clone, Copy, PartialEq)]
enum Local {
    Later,
    Index(usize),
    /// FORK ONLY: the files on the phone
    Downloads,
}

enum Detail {
    Video { v: Video, channel: Option<Channel>, comments: Vec<Comment>, next: Option<String>, note: String, related: Vec<Video> },
    Channel { c: Channel, videos: Vec<Video>, lists: Vec<Playlist>, vnext: Option<String>, lnext: Option<String> },
    List { p: Playlist, local: Option<Local>, videos: Vec<Video>, next: Option<String> },
}

struct Models {
    trending: Rc<VecModel<RpVideo>>,
    feed: Rc<VecModel<RpVideo>>,
    subs: Rc<VecModel<RpChannel>>,
    groups: Rc<VecModel<SharedString>>,
    lists: Rc<VecModel<RpList>>,
    searches: Rc<VecModel<SharedString>>,
    found: Rc<VecModel<RpItem>>,
    comments: Rc<VecModel<RpComment>>,
    channel_videos: Rc<VecModel<RpVideo>>,
    channel_lists: Rc<VecModel<RpList>>,
    list_videos: Rc<VecModel<RpVideo>>,
    history: Rc<VecModel<RpWatched>>,
    words: Rc<VecModel<RpRule>>,
    blocked: Rc<VecModel<SharedString>>,
    comment_words: Rc<VecModel<RpRule>>,
    comment_users: Rc<VecModel<SharedString>>,
    queue: Rc<VecModel<RpVideo>>,
    related: Rc<VecModel<RpVideo>>,
}

fn model<T: Clone + 'static>(set: impl FnOnce(ModelRc<T>)) -> Rc<VecModel<T>> {
    let m = Rc::new(VecModel::default());
    set(ModelRc::from(m.clone()));
    m
}

impl Models {
    fn new(ui: &Win) -> Models {
        let g = ui.global::<RsPipe>();
        Models {
            trending: model(|m| g.set_trending(m)),
            feed: model(|m| g.set_feed(m)),
            subs: model(|m| g.set_subs(m)),
            groups: model(|m| g.set_groups(m)),
            lists: model(|m| g.set_lists(m)),
            searches: model(|m| g.set_searches(m)),
            found: model(|m| g.set_found(m)),
            comments: model(|m| g.set_comments(m)),
            channel_videos: model(|m| g.set_channel_videos(m)),
            channel_lists: model(|m| g.set_channel_lists(m)),
            list_videos: model(|m| g.set_list_videos(m)),
            history: model(|m| g.set_history(m)),
            words: model(|m| g.set_words(m)),
            blocked: model(|m| g.set_blocked(m)),
            comment_words: model(|m| g.set_comment_words(m)),
            comment_users: model(|m| g.set_comment_users(m)),
            queue: model(|m| g.set_queue(m)),
            related: model(|m| g.set_related(m)),
        }
    }
}

struct State {
    lib: Library,
    svc: Arc<dyn Service>,
    active: Active,
    trending: Vec<Video>,
    trending_next: Option<String>,
    feed: Vec<Video>,
    found: Vec<Item>,
    found_next: Option<String>,
    query: String,
    /// the detail on screen is the last one; back goes to the one before
    stack: Vec<Detail>,
    /// history rows on screen → their place in the library
    hist_map: Vec<usize>,
    calls: u32,
    /// sample data, no network (screenshots)
    demo: bool,
    /// FORK ONLY: downloads under way, with their percent
    downloading: HashMap<String, u8>,
    /// FORK ONLY: SponsorBlock's parts of the playing video still to skip
    skips: Vec<(f64, f64)>,
    /// FORK ONLY: the streamed video's file and playlist (None: it plays from
    /// the phone), the lines of its subtitles, the speed the player runs at,
    /// where to go on after a change of quality, the last place and length
    /// seen, a slide's level at its start
    src: Option<super::stream::Source>,
    /// FORK ONLY: the subtitles the playing video has, streamed or saved
    /// beside its download (code, name, address)
    tracks: Vec<(String, String, String)>,
    cues: Vec<(f64, f64, String)>,
    rate: f32,
    resume: f64,
    at: (f64, f64),
    swipe: f32,
    /// FORK ONLY: the videos to play next, the sleep timer (0 off, 1 at the
    /// video's end, else the time it pauses), the TVs found, the one playing
    queue: Vec<Video>,
    sleep: u64,
    tvs: Vec<super::cast::Tv>,
    tv: Option<super::cast::Tv>,
    /// the time the rows are written against (fixed in the demo)
    clock: u64,
    /// the app has been opened once: the library is read, the start tab loaded
    started: bool,
    m: Models,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.borrow_mut().as_mut().map(f))
}

fn time(st: &State) -> u64 {
    if st.demo { st.clock } else { now() }
}

fn save(st: &State) {
    if st.demo {
        return;
    }
    let json = st.lib.to_json();
    worker::later(move || {
        if let Err(e) = Library::write(&json) {
            eprintln!("rspipe: library not saved: {e}");
        }
    });
}

fn notice(ui: &Win, text: &str) {
    ui.global::<RsPipe>().set_notice(text.into());
}

fn busy(ui: &Win, on: bool) {
    let n = with(|st| {
        st.calls = if on { st.calls + 1 } else { st.calls.saturating_sub(1) };
        st.calls
    })
    .unwrap_or(0);
    ui.global::<RsPipe>().set_busy(n > 0);
}

/// The network may be used: the system allows it and this is not the demo
fn net(ui: &Win) -> bool {
    if with(|st| st.demo).unwrap_or(true) {
        return false;
    }
    if !(host().net_ok)() {
        notice(ui, &tr("RSPipe may not use the network. Allow it in the system's Settings"));
        return false;
    }
    true
}

fn say(e: &Error) -> String {
    match e {
        Error::NoKey => tr("Type your YouTube API key in Settings to start"),
        Error::BadKey => tr("YouTube refused the API key. Check it in Settings, and that YouTube Data API v3 is turned on for it"),
        Error::Quota => tr("Today's YouTube allowance for this key is used up. It starts again tomorrow"),
        Error::CommentsOff => tr("Comments are turned off for this video"),
        Error::NotFound => tr("YouTube doesn't have this any more"),
        Error::Network(_) => tr("No connection to YouTube. Check the internet and try again"),
        Error::Other(m) => trf("YouTube answered: %1", &[m]),
        Error::Site(m) => trf("The site answered: %1", &[m]),
        Error::OnlyYouTube => tr("RSPipe shows comments only for YouTube videos"),
    }
}

// ---- showing ----

fn wanted_pictures(ui: &Win, urls: Vec<String>) {
    if with(|st| st.lib.settings.thumbs && !st.demo).unwrap_or(false) {
        worker::fetch(ui, urls, on_picture);
    }
    ask_extras(ui);
}

fn show_home(ui: &Win) {
    let g = ui.global::<RsPipe>();
    let urls = with(|st| {
        let (t, thumbs) = (time(st), st.lib.settings.thumbs);
        let trending: Vec<RpVideo> = st.trending.iter().filter(|v| !st.active.hides(v)).map(|v| rp_video(v, t, thumbs)).collect();
        let feed: Vec<RpVideo> = st.feed.iter().filter(|v| !st.active.hides(v)).map(|v| rp_video(v, t, thumbs)).collect();
        let mut urls: Vec<String> = trending.iter().chain(&feed).map(|r| r.thumb_url.to_string()).collect();
        st.m.trending.set_vec(trending);
        st.m.feed.set_vec(feed);
        let groups = st.lib.groups();
        let pick = g.get_group();
        let want = if pick > 0 { groups.get(pick as usize - 1).cloned() } else { None };
        let subs: Vec<RpChannel> = st.lib.subs.iter().filter(|s| want.as_ref().map_or(true, |w| &s.group == w)).map(|s| rp_sub(s, thumbs)).collect();
        urls.extend(subs.iter().map(|s| s.avatar_url.to_string()));
        st.m.subs.set_vec(subs);
        let mut gl: Vec<SharedString> = vec![tr("All").into()];
        gl.extend(groups.iter().map(|x| SharedString::from(x.as_str())));
        st.m.groups.set_vec(gl);
        EXTRA.with(|e| e.borrow_mut().on = st.lib.settings.dearrow);
        let mut lists = vec![rp_local("later", &tr("Watch later"), &st.lib.later, thumbs)];
        let files: Vec<Saved> = st.lib.downloads.iter().map(|d| d.v.clone()).collect();
        lists.push(rp_local("downloads", &tr("Downloads"), &files, thumbs));
        lists.extend(st.lib.lists.iter().enumerate().map(|(i, l)| rp_local(&i.to_string(), &l.name, &l.videos, thumbs)));
        urls.extend(lists.iter().map(|l| l.thumb_url.to_string()));
        st.m.lists.set_vec(lists);
        g.set_trending_more(st.trending_next.is_some());
        g.set_has_key(st.demo || !st.lib.settings.use_api || !st.lib.settings.key.trim().is_empty());
        urls
    })
    .unwrap_or_default();
    wanted_pictures(ui, urls);
}

fn rp_item(i: &Item, st: &State, t: u64) -> RpItem {
    let thumbs = st.lib.settings.thumbs;
    match i {
        Item::Video(v) => RpItem { kind: 0, video: rp_video(v, t, thumbs), ..RpItem::default() },
        Item::Channel(c) => RpItem { kind: 1, channel: rp_channel(c, &st.lib, thumbs), ..RpItem::default() },
        Item::Playlist(p) => RpItem { kind: 2, list: rp_list(p, thumbs), ..RpItem::default() },
    }
}

fn show_search(ui: &Win) {
    let g = ui.global::<RsPipe>();
    let urls = with(|st| {
        let t = time(st);
        let rows: Vec<RpItem> = st
            .found
            .iter()
            .filter(|i| !matches!(i, Item::Video(v) if st.active.hides(v)))
            .filter(|i| !matches!(i, Item::Channel(c) if st.active.hides(&Video { channel: c.name.clone(), channel_id: c.id.clone(), ..Video::default() })))
            .map(|i| rp_item(i, st, t))
            .collect();
        let urls = rows.iter().map(|r| [r.video.thumb_url.to_string(), r.channel.avatar_url.to_string(), r.list.thumb_url.to_string()]).flatten().collect();
        st.m.found.set_vec(rows);
        st.m.searches.set_vec(st.lib.searches.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>());
        g.set_found_more(st.found_next.is_some());
        let sites: Vec<String> = std::iter::once("YouTube".to_string()).chain(super::sites::plugins().into_iter().map(|p| p.name)).collect();
        g.set_site(sites.iter().skip(1).position(|n| *n == st.lib.settings.site).map_or(0, |i| i as i32 + 1));
        g.set_sites(ModelRc::new(VecModel::from(sites.into_iter().map(SharedString::from).collect::<Vec<_>>())));
        urls
    })
    .unwrap_or_default();
    wanted_pictures(ui, urls);
}

fn show_detail(ui: &Win) {
    let g = ui.global::<RsPipe>();
    // FORK ONLY: the player stops when its video leaves the screen
    let on = g.get_video().id;
    if g.get_video_on() && !with(|st| matches!(st.stack.last(), Some(Detail::Video { v, .. }) if v.id == on.as_str())).unwrap_or(false) {
        stop_video(ui);
    }
    if !with(|st| matches!(st.stack.last(), Some(Detail::Video { .. }))).unwrap_or(false) {
        g.set_full(false);
        g.set_locked(false);
    }
    let urls = with(|st| {
        let (t, thumbs) = (time(st), st.lib.settings.thumbs);
        let mut urls = Vec::new();
        match st.stack.last() {
            None => g.set_detail("".into()),
            Some(Detail::Video { v, channel, comments, next, note, related }) => {
                EXTRA.with(|e| e.borrow_mut().on = st.lib.settings.dearrow);
                let row = rp_video(v, t, thumbs);
                urls.push(row.thumb_url.to_string());
                g.set_video_original(if row.title.as_str() != v.title && !v.title.is_empty() { v.title.as_str().into() } else { SharedString::new() });
                g.set_video(row);
                g.set_video_download(download_label(st, &v.id).into());
                let date = v.published.get(..10).unwrap_or("").to_string();
                let likes = match v.likes {
                    None => String::new(),
                    Some(1) => tr("1 like"),
                    Some(n) => trf("%1 likes", &[&short_count(n)]),
                };
                let dislikes = dislike_text(ui, &v.id, st.lib.settings.dislikes, st.demo);
                g.set_video_stats(join(&[views(v.views), likes, dislikes, date]).into());
                g.set_video_desc(v.description.as_str().into());
                let c = channel.clone().unwrap_or_else(|| Channel { id: v.channel_id.clone(), name: v.channel.clone(), ..Channel::default() });
                let rc = rp_channel(&c, &st.lib, thumbs);
                urls.push(rc.avatar_url.to_string());
                g.set_video_channel(rc);
                g.set_video_later(st.lib.in_later(&v.id));
                g.set_video_queued(st.queue.iter().any(|q| q.id == v.id));
                let queued: Vec<RpVideo> = st.queue.iter().map(|q| rp_video(q, t, thumbs)).collect();
                urls.extend(queued.iter().map(|r| r.thumb_url.to_string()));
                st.m.queue.set_vec(queued);
                let similar: Vec<RpVideo> = related.iter().filter(|r| !st.active.hides(r)).map(|r| rp_video(r, t, thumbs)).collect();
                urls.extend(similar.iter().map(|r| r.thumb_url.to_string()));
                st.m.related.set_vec(similar);
                let shown: Vec<RpComment> = comments.iter().filter(|c| !st.active.hides_comment(c)).map(|c| rp_comment(c, t)).collect();
                let note = if !note.is_empty() {
                    note.clone()
                } else if comments.is_empty() {
                    String::new()
                } else if shown.is_empty() {
                    tr("Your filters hide all the comments here")
                } else {
                    String::new()
                };
                st.m.comments.set_vec(shown);
                g.set_comments_note(note.into());
                g.set_comments_more(next.is_some());
                g.set_detail("video".into());
            }
            Some(Detail::Channel { c, videos, lists, vnext, lnext }) => {
                let rc = rp_channel(c, &st.lib, thumbs);
                urls.push(rc.avatar_url.to_string());
                g.set_channel(rc);
                g.set_channel_desc(c.description.as_str().into());
                let vids: Vec<RpVideo> = videos.iter().filter(|v| !st.active.hides(v)).map(|v| rp_video(v, t, thumbs)).collect();
                let pls: Vec<RpList> = lists.iter().map(|p| rp_list(p, thumbs)).collect();
                urls.extend(vids.iter().map(|r| r.thumb_url.to_string()).chain(pls.iter().map(|r| r.thumb_url.to_string())));
                st.m.channel_videos.set_vec(vids);
                st.m.channel_lists.set_vec(pls);
                g.set_channel_more(if g.get_channel_tab() == 0 { vnext.is_some() } else { lnext.is_some() });
                g.set_detail("channel".into());
            }
            Some(Detail::List { p, local, videos, next }) => {
                let mut row = rp_list(p, thumbs);
                row.local = local.is_some();
                if local.is_some() {
                    row.meta = videos_count(videos.len()).into();
                }
                g.set_list(row);
                let vids: Vec<RpVideo> = videos.iter().filter(|v| local.is_some() || !st.active.hides(v)).map(|v| rp_video(v, t, thumbs)).collect();
                urls.extend(vids.iter().map(|r| r.thumb_url.to_string()));
                st.m.list_videos.set_vec(vids);
                g.set_list_more(next.is_some());
                g.set_detail("list".into());
            }
        }
        urls
    })
    .unwrap_or_default();
    wanted_pictures(ui, urls);
}

fn day_group(at: u64, now: u64) -> String {
    let (day, today) = (at / 86400, now / 86400);
    match today.saturating_sub(day) {
        0 => tr("Today"),
        1 => tr("Yesterday"),
        2..=6 => tr("This week"),
        7..=29 => tr("This month"),
        _ => tr("Older"),
    }
}

fn show_history(ui: &Win) {
    let g = ui.global::<RsPipe>();
    let range = g.get_history_range();
    let urls = with(|st| {
        let (t, thumbs) = (time(st), st.lib.settings.thumbs);
        // 0 everything, 1 today, 2 this week, 3 this month
        let limit = match range {
            1 => t - t % 86400,
            2 => t.saturating_sub(7 * 86400),
            3 => t.saturating_sub(30 * 86400),
            _ => 0,
        };
        let mut rows = Vec::new();
        let mut map = Vec::new();
        let mut last = String::new();
        for (i, w) in st.lib.history.iter().enumerate().filter(|(_, w)| w.at >= limit) {
            let group = day_group(w.at, t);
            let header = if group != last { group.clone() } else { String::new() };
            last = group;
            let mut v = w.video.video();
            v.published.clear();
            let mut row = rp_video(&v, t, thumbs);
            // when it was watched (the channel is on the line above)
            row.meta = ago(&rfc3339(w.at), t).into();
            rows.push(RpWatched { header: header.into(), video: row });
            map.push(i);
        }
        let urls = rows.iter().map(|r| r.video.thumb_url.to_string()).collect();
        st.m.history.set_vec(rows);
        st.hist_map = map;
        st.m.searches.set_vec(st.lib.searches.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>());
        urls
    })
    .unwrap_or_default();
    wanted_pictures(ui, urls);
}

fn show_settings(ui: &Win) {
    let g = ui.global::<RsPipe>();
    with(|st| {
        let f = &st.lib.filters;
        st.m.words.set_vec(f.words.iter().map(rp_rule).collect::<Vec<_>>());
        st.m.blocked.set_vec(f.channels.iter().map(|c| SharedString::from(c.as_str())).collect::<Vec<_>>());
        st.m.comment_words.set_vec(f.comment_words.iter().map(rp_rule).collect::<Vec<_>>());
        st.m.comment_users.set_vec(f.comment_users.iter().map(|c| SharedString::from(c.as_str())).collect::<Vec<_>>());
        g.set_hide_shorts(f.hide_shorts);
        g.set_hide_paid(f.hide_paid);
        g.set_min_likes(f.comment_min_likes.min(i32::MAX as u64) as i32);
        let s = &st.lib.settings;
        let key = s.key.trim();
        g.set_key_shown(match key.len() {
            0 => SharedString::new(),
            1..=8 => "••••••••".into(),
            n => format!("{}••••{}", &key[..4], &key[n - 4..]).into(),
        });
        g.set_region(s.region.as_str().into());
        g.set_safe(s.safe);
        g.set_start_tab(i32::from(s.start_tab));
        g.set_thumbs(s.thumbs);
        g.set_audio_only(s.audio_only);
        g.set_background(s.background);
        g.set_floating_on(s.floating);
        g.set_dearrow(s.dearrow);
        g.set_dislikes(s.dislikes);
        g.set_sponsorblock(s.sponsorblock);
        g.set_slide_left(i32::from(s.slide_left));
        g.set_slide_right(i32::from(s.slide_right));
        g.set_jump(JUMPS.iter().position(|&j| j == s.jump).unwrap_or(2) as i32);
        g.set_sub_files(s.sub_files);
        g.set_use_api(s.use_api);
        g.set_topic(i32::from(s.topic));
        g.set_service_name(st.svc.name().into());
    });
}

fn show_all(ui: &Win) {
    show_home(ui);
    show_search(ui);
    show_detail(ui);
    show_history(ui);
    show_settings(ui);
}

/// A picture arrived: every row that waits for it shows it
fn on_picture(ui: &Win, url: &str, img: Image) {
    fn each<T: Clone + 'static>(m: &VecModel<T>, mut f: impl FnMut(&mut T) -> bool) {
        for i in 0..m.row_count() {
            if let Some(mut r) = m.row_data(i) {
                if f(&mut r) {
                    m.set_row_data(i, r);
                }
            }
        }
    }
    let video = |r: &mut RpVideo| {
        let hit = r.thumb_url == url;
        if hit {
            r.thumb = img.clone();
        }
        hit
    };
    let list = |r: &mut RpList| {
        let hit = r.thumb_url == url;
        if hit {
            r.thumb = img.clone();
        }
        hit
    };
    let chan = |r: &mut RpChannel| {
        let hit = r.avatar_url == url;
        if hit {
            r.avatar = img.clone();
        }
        hit
    };
    let g = ui.global::<RsPipe>();
    with(|st| {
        for m in [&st.m.trending, &st.m.feed, &st.m.channel_videos, &st.m.list_videos, &st.m.queue, &st.m.related] {
            each(m, video);
        }
        for m in [&st.m.lists, &st.m.channel_lists] {
            each(m, list);
        }
        each(&st.m.subs, chan);
        each(&st.m.found, |r| video(&mut r.video) | chan(&mut r.channel) | list(&mut r.list));
        each(&st.m.history, |r| video(&mut r.video));
    });
    let mut v = g.get_video();
    if video(&mut v) {
        g.set_video(v);
    }
    let mut c = g.get_video_channel();
    if chan(&mut c) {
        g.set_video_channel(c);
    }
    let mut c = g.get_channel();
    if chan(&mut c) {
        g.set_channel(c);
    }
    let mut l = g.get_list();
    if list(&mut l) {
        g.set_list(l);
    }
}

// ---- loading ----

fn load_trending(ui: &Win, more: bool) {
    let Some((svc, region, topic, page)) = with(|st| (st.svc.clone(), st.lib.settings.region.clone(), usize::from(st.lib.settings.topic), if more { st.trending_next.clone() } else { None })) else { return };
    if (more && page.is_none()) || !net(ui) {
        return;
    }
    busy(ui, true);
    worker::run(ui, move || svc.trending(&region, topic, page.as_deref()), move |ui, r| {
        busy(ui, false);
        match r {
            Ok(p) => {
                with(|st| {
                    if !more {
                        st.trending.clear();
                    }
                    st.trending.extend(p.items);
                    st.trending_next = p.next;
                });
                notice(ui, "");
            }
            Err(e) => notice(ui, &say(&e)),
        }
        show_home(ui);
    });
}

fn load_feed(ui: &Win) {
    let Some((svc, ids)) = with(|st| (st.svc.clone(), st.lib.subs.iter().map(|s| s.id.clone()).collect::<Vec<_>>())) else { return };
    if ids.is_empty() || !net(ui) {
        return;
    }
    busy(ui, true);
    worker::run(
        ui,
        move || {
            let (mut all, mut err) = (Vec::new(), None);
            for id in &ids {
                match svc.channel_videos(id, None) {
                    Ok(p) => all.extend(p.items.into_iter().take(10)),
                    // these stop every other call too
                    Err(e @ (Error::Quota | Error::BadKey | Error::NoKey | Error::Network(_))) => {
                        err = Some(e);
                        break;
                    }
                    Err(e) => {
                        err.get_or_insert(e);
                    }
                }
            }
            // RFC 3339 times in UTC sort as text
            all.sort_by(|a: &Video, b: &Video| b.published.cmp(&a.published));
            all.truncate(60);
            svc.fill(&mut all);
            (all, err)
        },
        move |ui, (all, err)| {
            busy(ui, false);
            with(|st| st.feed = all);
            notice(ui, &err.map(|e| say(&e)).unwrap_or_default());
            show_home(ui);
        },
    );
}

fn kind_of(i: i32) -> Kind {
    match i {
        1 => Kind::Videos,
        2 => Kind::Channels,
        3 => Kind::Playlists,
        _ => Kind::All,
    }
}

fn order_of(i: i32) -> Order {
    match i {
        1 => Order::Date,
        2 => Order::Views,
        _ => Order::Relevance,
    }
}

fn search(ui: &Win, q: &str, more: bool) {
    let q = q.trim().to_string();
    if q.is_empty() {
        return;
    }
    let g = ui.global::<RsPipe>();
    let (kind, order) = (kind_of(g.get_kind()), order_of(g.get_order()));
    let Some((svc, safe, page)) = with(|st| {
        if !more {
            st.lib.searched(&q);
            st.query = q.clone();
            save(st);
        }
        (st.svc.clone(), st.lib.settings.safe, if more { st.found_next.clone() } else { None })
    }) else {
        return;
    };
    g.set_query(q.as_str().into());
    g.set_searched(true);
    g.set_page("search".into());
    show_search(ui);
    if (more && page.is_none()) || !net(ui) {
        return;
    }
    busy(ui, true);
    worker::run(
        ui,
        move || {
            let mut p = svc.search(&q, kind, order, safe, page.as_deref())?;
            // durations, counts and paid promotions, for the rows and the filters
            let mut vids: Vec<Video> = p.items.iter().filter_map(|i| if let Item::Video(v) = i { Some(v.clone()) } else { None }).collect();
            svc.fill(&mut vids);
            for i in p.items.iter_mut() {
                if let Item::Video(v) = i {
                    if let Some(f) = vids.iter().find(|f| f.id == v.id) {
                        *v = f.clone();
                    }
                }
            }
            Ok::<_, Error>(p)
        },
        move |ui, r| {
            busy(ui, false);
            match r {
                Ok(p) => {
                    with(|st| {
                        if !more {
                            st.found.clear();
                        }
                        st.found.extend(p.items);
                        st.found_next = p.next;
                    });
                    notice(ui, "");
                }
                Err(e) => notice(ui, &say(&e)),
            }
            show_search(ui);
        },
    );
}

/// What the lists on screen already know of a video
fn known_video(st: &State, id: &str) -> Option<Video> {
    let in_found = st.found.iter().find_map(|i| match i {
        Item::Video(v) if v.id == id => Some(v.clone()),
        _ => None,
    });
    let in_details = st.stack.iter().find_map(|d| match d {
        Detail::Channel { videos, .. } | Detail::List { videos, .. } => videos.iter().find(|v| v.id == id).cloned(),
        Detail::Video { related, .. } => related.iter().find(|v| v.id == id).cloned(),
    });
    st.trending
        .iter()
        .chain(&st.feed)
        .find(|v| v.id == id)
        .cloned()
        .or(in_found)
        .or(in_details)
        .or_else(|| st.lib.history.iter().map(|w| &w.video).chain(&st.lib.later).find(|s| s.id == id).map(Saved::video))
        .or_else(|| st.queue.iter().find(|v| v.id == id).cloned())
}

fn open_video(ui: &Win, id: &str) {
    let Some((svc, known)) = with(|st| {
        let v = known_video(st, id).unwrap_or(Video { id: id.to_string(), ..Video::default() });
        st.stack.push(Detail::Video { v: v.clone(), channel: None, comments: Vec::new(), next: None, note: String::new(), related: Vec::new() });
        (st.svc.clone(), v)
    }) else {
        return;
    };
    ui.global::<RsPipe>().set_saving(false);
    show_detail(ui);
    if !net(ui) {
        return;
    }
    let id = id.to_string();
    busy(ui, true);
    worker::run(
        ui,
        move || {
            let length = known.duration;
            let mut v = svc.videos(std::slice::from_ref(&id)).ok().and_then(|mut l| l.pop()).unwrap_or(known);
            // the web pages leave out the length the list showed
            if v.duration == 0 {
                v.duration = length;
            }
            let ch = svc.channels(std::slice::from_ref(&v.channel_id)).ok().and_then(|mut l| l.pop());
            let com = svc.comments(&id, None);
            (v, ch, com, svc.related(&id))
        },
        move |ui, (fresh, ch, com, similar)| {
            busy(ui, false);
            with(|st| {
                for d in st.stack.iter_mut().rev() {
                    if let Detail::Video { v, channel, comments, next, note, related } = d {
                        if v.id == fresh.id {
                            *v = fresh;
                            *channel = ch;
                            *related = similar;
                            match com {
                                Ok(p) => {
                                    *comments = p.items;
                                    *next = p.next;
                                    *note = if comments.is_empty() { tr("No comments yet") } else { String::new() };
                                }
                                Err(e) => *note = say(&e),
                            }
                            break;
                        }
                    }
                }
            });
            show_detail(ui);
        },
    );
}

fn open_channel(ui: &Win, id: &str) {
    let Some(svc) = with(|st| {
        let known = st
            .found
            .iter()
            .find_map(|i| match i {
                Item::Channel(c) if c.id == id => Some(c.clone()),
                _ => None,
            })
            .or_else(|| st.stack.iter().find_map(|d| match d {
                Detail::Video { channel: Some(c), .. } if c.id == id => Some(c.clone()),
                _ => None,
            }))
            .or_else(|| st.lib.subs.iter().find(|s| s.id == id).map(|s| Channel { id: s.id.clone(), name: s.name.clone(), avatar: s.avatar.clone(), ..Channel::default() }))
            .unwrap_or(Channel { id: id.to_string(), ..Channel::default() });
        st.stack.push(Detail::Channel { c: known, videos: Vec::new(), lists: Vec::new(), vnext: None, lnext: None });
        st.svc.clone()
    }) else {
        return;
    };
    ui.global::<RsPipe>().set_channel_tab(0);
    show_detail(ui);
    if !net(ui) {
        return;
    }
    let id = id.to_string();
    let asked = id.clone();
    busy(ui, true);
    worker::run(
        ui,
        move || {
            let c = svc.channels(std::slice::from_ref(&asked)).ok().and_then(|mut l| l.pop());
            let vids = svc.channel_videos(&asked, None).map(|mut p| {
                svc.fill(&mut p.items);
                p
            });
            let lists = svc.channel_playlists(&asked, None);
            (c, vids, lists)
        },
        move |ui, (c, vids, lists)| {
            busy(ui, false);
            let mut err = None;
            with(|st| {
                for d in st.stack.iter_mut().rev() {
                    if let Detail::Channel { c: dc, videos, lists: dl, vnext, lnext } = d {
                        if dc.id != id {
                            continue;
                        }
                        if let Some(c) = c {
                            *dc = c;
                        }
                        match vids {
                            Ok(p) => {
                                *videos = p.items;
                                *vnext = p.next;
                            }
                            Err(e) => err = Some(e),
                        }
                        if let Ok(p) = lists {
                            *dl = p.items;
                            *lnext = p.next;
                        }
                        break;
                    }
                }
            });
            if let Some(e) = err {
                notice(ui, &say(&e));
            }
            show_detail(ui);
        },
    );
}

fn open_list(ui: &Win, id: &str, local: bool) {
    if local {
        with(|st| {
            let (which, name, saved) = if id == "later" {
                (Local::Later, tr("Watch later"), st.lib.later.clone())
            } else if id == "downloads" {
                (Local::Downloads, tr("Downloads"), st.lib.downloads.iter().map(|d| d.v.clone()).collect())
            } else {
                let Some(i) = id.parse::<usize>().ok().filter(|i| *i < st.lib.lists.len()) else { return };
                (Local::Index(i), st.lib.lists[i].name.clone(), st.lib.lists[i].videos.clone())
            };
            let p = Playlist { id: id.to_string(), title: name, thumb: saved.first().map(|s| s.thumb.clone()).unwrap_or_default(), ..Playlist::default() };
            st.stack.push(Detail::List { p, local: Some(which), videos: saved.iter().map(Saved::video).collect(), next: None });
        });
        show_detail(ui);
        return;
    }
    let Some(svc) = with(|st| {
        let known = st
            .found
            .iter()
            .find_map(|i| match i {
                Item::Playlist(p) if p.id == id => Some(p.clone()),
                _ => None,
            })
            .or_else(|| st.stack.iter().find_map(|d| match d {
                Detail::Channel { lists, .. } => lists.iter().find(|p| p.id == id).cloned(),
                _ => None,
            }))
            .unwrap_or(Playlist { id: id.to_string(), ..Playlist::default() });
        st.stack.push(Detail::List { p: known, local: None, videos: Vec::new(), next: None });
        st.svc.clone()
    }) else {
        return;
    };
    show_detail(ui);
    if !net(ui) {
        return;
    }
    let id = id.to_string();
    busy(ui, true);
    worker::run(
        ui,
        move || {
            svc.playlist(&id, None).map(|mut p| {
                svc.fill(&mut p.items);
                (id, p)
            })
        },
        move |ui, r| {
            busy(ui, false);
            match r {
                Ok((id, p)) => {
                    with(|st| {
                        for d in st.stack.iter_mut().rev() {
                            if let Detail::List { p: dp, local: None, videos, next } = d {
                                if dp.id == id {
                                    *videos = p.items;
                                    *next = p.next;
                                    break;
                                }
                            }
                        }
                    });
                }
                Err(e) => notice(ui, &say(&e)),
            }
            show_detail(ui);
        },
    );
}

/// The next page of a list: trending, found, comments, channel, list
fn more(ui: &Win, which: &str) {
    match which {
        "trending" => return load_trending(ui, true),
        "found" => {
            let q = with(|st| st.query.clone()).unwrap_or_default();
            return search(ui, &q, true);
        }
        _ => {}
    }
    let tab = ui.global::<RsPipe>().get_channel_tab();
    let Some(Some((svc, kind, id, page))) = with(|st| {
        let svc = st.svc.clone();
        match (which, st.stack.last()) {
            ("comments", Some(Detail::Video { v, next: Some(n), .. })) => Some((svc, 0, v.id.clone(), n.clone())),
            ("channel", Some(Detail::Channel { c, vnext: Some(n), .. })) if tab == 0 => Some((svc, 1, c.id.clone(), n.clone())),
            ("channel", Some(Detail::Channel { c, lnext: Some(n), .. })) if tab == 1 => Some((svc, 2, c.id.clone(), n.clone())),
            ("list", Some(Detail::List { p, local: None, next: Some(n), .. })) => Some((svc, 3, p.id.clone(), n.clone())),
            _ => None,
        }
    }) else {
        return;
    };
    if !net(ui) {
        return;
    }
    enum Got {
        Comments(super::service::Page<Comment>),
        Videos(super::service::Page<Video>),
        Lists(super::service::Page<Playlist>),
    }
    busy(ui, true);
    worker::run(
        ui,
        move || -> Result<Got, Error> {
            Ok(match kind {
                0 => Got::Comments(svc.comments(&id, Some(&page))?),
                1 | 3 => {
                    let mut p = if kind == 1 { svc.channel_videos(&id, Some(&page))? } else { svc.playlist(&id, Some(&page))? };
                    svc.fill(&mut p.items);
                    Got::Videos(p)
                }
                _ => Got::Lists(svc.channel_playlists(&id, Some(&page))?),
            })
        },
        move |ui, r| {
            busy(ui, false);
            match r {
                Ok(got) => {
                    with(|st| match (got, st.stack.last_mut()) {
                        (Got::Comments(p), Some(Detail::Video { comments, next, .. })) => {
                            comments.extend(p.items);
                            *next = p.next;
                        }
                        (Got::Videos(p), Some(Detail::Channel { videos, vnext, .. })) => {
                            videos.extend(p.items);
                            *vnext = p.next;
                        }
                        (Got::Videos(p), Some(Detail::List { videos, next, .. })) => {
                            videos.extend(p.items);
                            *next = p.next;
                        }
                        (Got::Lists(p), Some(Detail::Channel { lists, lnext, .. })) => {
                            lists.extend(p.items);
                            *lnext = p.next;
                        }
                        _ => {}
                    });
                }
                Err(e) => notice(ui, &say(&e)),
            }
            show_detail(ui);
        },
    );
}

/// Titles and pictures older than 30 days come again from the service, as
/// YouTube's terms ask
fn refresh_stale(ui: &Win) {
    // the API's terms ask for this; the web pages would cost a request per video
    if !with(|st| st.lib.settings.use_api).unwrap_or(false) {
        return;
    }
    let Some((svc, vids, chans)) = with(|st| {
        let (v, c) = st.lib.stale(now());
        (st.svc.clone(), v, c)
    }) else {
        return;
    };
    if (vids.is_empty() && chans.is_empty()) || !net(ui) {
        return;
    }
    worker::run(
        ui,
        move || (svc.videos(&vids), svc.channels(&chans), vids, chans),
        move |ui, (fresh, fresh_c, vids, chans)| {
            // only an answer from the service may empty a title
            let (Ok(fresh), Ok(fresh_c)) = (fresh, fresh_c) else { return };
            with(|st| {
                st.lib.refresh(&vids, &fresh, &chans, &fresh_c, now());
                save(st);
            });
            show_home(ui);
            show_history(ui);
        },
    );
}

// ---- taps ----

const HOME: [&str; 3] = ["trending", "feed", "library"];

fn go(ui: &Win, page: &str) {
    let g = ui.global::<RsPipe>();
    g.set_page(page.into());
    g.set_saving(false);
    match page {
        "trending" if with(|st| st.trending.is_empty()).unwrap_or(false) => load_trending(ui, false),
        "feed" if with(|st| st.feed.is_empty()).unwrap_or(false) => load_feed(ui),
        "search" => {
            g.set_searched(false);
            show_search(ui);
        }
        "history" => show_history(ui),
        "filters" | "settings" => show_settings(ui),
        _ => {}
    }
}

fn back(ui: &Win) {
    let g = ui.global::<RsPipe>();
    if g.get_saving() {
        return g.set_saving(false);
    }
    if g.get_options() {
        return g.set_options(false);
    }
    if g.get_cast_sheet() {
        return g.set_cast_sheet(false);
    }
    if g.get_full() || g.get_locked() {
        g.set_locked(false);
        return g.set_full(false);
    }
    let popped = with(|st| st.stack.pop().is_some()).unwrap_or(false);
    if popped {
        return show_detail(ui);
    }
    if g.get_page() == "search" && g.get_searched() {
        g.set_searched(false);
        return;
    }
    if !HOME.contains(&g.get_page().as_str()) {
        let start = with(|st| st.lib.settings.start_tab).unwrap_or(0);
        go(ui, HOME[usize::from(start.min(2))]);
    }
}

/// The video on screen
fn current_video(st: &State) -> Option<Video> {
    st.stack.iter().rev().find_map(|d| match d {
        Detail::Video { v, .. } => Some(v.clone()),
        _ => None,
    })
}

/// The channel on screen: the channel page, or the channel of the video page
fn current_channel(st: &State) -> Option<Channel> {
    match st.stack.last()? {
        Detail::Channel { c, .. } => Some(c.clone()),
        Detail::Video { v, channel, .. } => Some(channel.clone().unwrap_or_else(|| Channel { id: v.channel_id.clone(), name: v.channel.clone(), ..Channel::default() })),
        Detail::List { .. } => None,
    }
}

fn play(ui: &Win) {
    let Some((id, url)) = with(|st| {
        let v = current_video(st)?;
        let t = time(st);
        st.lib.watched(&v, t);
        save(st);
        Some((v.id.clone(), st.svc.watch_url(&v)))
    })
    .flatten() else {
        return;
    };
    show_history(ui);
    // FORK ONLY: in the shell the video plays in the page; on its own, in the browser
    if host().player {
        return start_video(ui, id);
    }
    (host().open_url)(ui, &url);
}

// ---- FORK ONLY: the player inside the video page ----

thread_local! {
    static TICK: slint::Timer = slint::Timer::default();
}

/// The video in the page's own player: yt-dlp finds its file on a thread of
/// its own (several seconds), then the shell's player plays it
fn start_video(ui: &Win, id: String) {
    stop_video(ui);
    with(|st| {
        st.skips.clear();
        st.rate = 1.0;
        st.resume = 0.0;
    });
    if with(|st| st.lib.settings.sponsorblock && !st.demo).unwrap_or(false) && (host().net_ok)() {
        let (vid, want) = (id.clone(), id.clone());
        worker::run(ui, move || super::extras::segments(&vid), move |ui, s| {
            // still the video on screen
            if ui.global::<RsPipe>().get_video().id == want.as_str() {
                with(|st| st.skips = s);
            }
        });
    }
    let g = ui.global::<RsPipe>();
    // a downloaded video plays from its file, with no network
    let file = with(|st| st.lib.downloads.iter().find(|d| d.v.id == id && std::path::Path::new(&d.path).exists()).map(|d| (d.path.clone(), d.audio))).flatten();
    if let Some((path, audio)) = file {
        g.set_video_on(true);
        g.set_video_audio(audio);
        with(|st| st.tracks = super::stream::saved_subs(&path));
        load_subs(ui);
        return if (host().video_open)(ui, &format!("file://{path}")) { tick(ui) } else { video_failed(ui, String::new()) };
    }
    if !net(ui) {
        return;
    }
    let (audio, lang) = with(|st| (st.lib.settings.audio_only, st.lib.settings.voice.clone())).unwrap_or_default();
    g.set_video_on(true);
    g.set_video_audio(audio);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let found = super::stream::find(&id, audio, &lang);
        let _ = w.upgrade_in_event_loop(move |ui| {
            let g = ui.global::<RsPipe>();
            // closed, or another video on screen, while yt-dlp looked
            if !g.get_video_on() || g.get_video().id != id.as_str() {
                return;
            }
            let mut src = match found {
                Ok(s) => s,
                Err(e) => return video_failed(&ui, e),
            };
            with(|st| {
                src.lang = st.lib.settings.voice.clone();
                src.height = if audio { 0 } else { height(&st.lib.settings, &src) };
                st.tracks = src.subs.clone();
                st.src = Some(src.clone());
            });
            load_subs(&ui);
            match super::stream::serve(&src) {
                Ok(url) if (host().video_open)(&ui, &url) => tick(&ui),
                Ok(_) => video_failed(&ui, String::new()),
                Err(e) => video_failed(&ui, e),
            }
        });
    });
}

/// A look at the player every quarter second while it is on screen: the bar,
/// the time, the end. Hidden or the screen off, the video pauses and the looks stop
fn tick(ui: &Win) {
    let w = ui.as_weak();
    TICK.with(|t| {
        t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(250), move || {
            let Some(ui) = w.upgrade() else { return };
            let (g, h) = (ui.global::<RsPipe>(), host());
            if !g.get_video_on() {
                return TICK.with(|t| t.stop());
            }
            let (pos, len, playing, ended, err) = (h.video_state)();
            if !err.is_empty() {
                // the quality chosen failed: the one file instead, from where it was
                let retry = with(|st| st.src.as_mut().filter(|s| s.hls()).map(|s| {
                    s.height = 0;
                    s.clone()
                }))
                .flatten();
                if let Some(Ok(url)) = retry.map(|s| super::stream::serve(&s)) {
                    if (h.video_open)(&ui, &url) {
                        with(|st| {
                            st.resume = st.at.0;
                            st.rate = 1.0;
                        });
                        return;
                    }
                }
                return video_failed(&ui, err);
            }
            if len > 0.0 {
                with(|st| st.at = (pos, len));
            }
            // the sleep timer: a pause at its time; at the video's end nothing plays next
            let sleep = with(|st| st.sleep).unwrap_or(0);
            if (sleep > 1 && now() >= sleep) || (sleep == 1 && ended) {
                with(|st| st.sleep = 0);
                g.set_sleep(0);
                if playing {
                    (h.video_toggle)();
                }
                return g.set_video_playing(false);
            }
            if ended && play_next(&ui) {
                return;
            }
            let shown = (h.shown)(&ui);
            // hidden: on in a small window, or only heard, when Settings say so
            let (float, keep) = with(|st| {
                let s = &st.lib.settings;
                let float = !shown && !(h.screen_off)() && s.floating && !g.get_video_audio();
                (float, float || s.background)
            })
            .unwrap_or((false, false));
            g.set_floating(float);
            if !shown && !keep {
                if playing {
                    (h.video_toggle)();
                }
                g.set_video_playing(false);
                return TICK.with(|t| t.stop());
            }
            if shown && playing {
                (h.awake)();
            }
            // SponsorBlock: jump over a marked part, once
            if playing && len > 0.0 {
                if let Some(end) = with(|st| st.skips.iter().position(|&(a, b)| pos >= a && pos < b).map(|i| st.skips.remove(i).1)).flatten() {
                    (h.video_seek)((end / len).min(1.0) as f32);
                }
            }
            // the speed chosen (each new player starts at 1), then back to
            // where a change of quality left
            if len > 0.0 {
                let (want, was, back) = with(|st| (st.lib.settings.speed, std::mem::replace(&mut st.rate, st.lib.settings.speed), std::mem::take(&mut st.resume))).unwrap_or((1.0, 1.0, 0.0));
                if want != was {
                    (h.video_rate)(f64::from(want));
                }
                if back > 0.0 {
                    (h.video_seek)((back / len).min(1.0) as f32);
                }
            }
            let line = with(|st| st.cues.iter().rev().find(|c| c.0 <= pos && pos < c.1).map(|c| c.2.clone())).flatten().unwrap_or_default();
            if g.get_video_sub() != line.as_str() {
                g.set_video_sub(line.into());
            }
            g.set_video_playing(playing);
            g.set_video_pos(if len > 0.0 { (pos / len).clamp(0.0, 1.0) as f32 } else { 0.0 });
            g.set_video_time(format!("{} / {}", clock(pos as u32), clock(len as u32)).into());
        })
    });
}

/// The end of a video: the queue's first plays, else the next one in the
/// list it was opened from
fn play_next(ui: &Win) -> bool {
    let next = with(|st| {
        let cur = current_video(st).map(|v| v.id).unwrap_or_default();
        st.queue.retain(|q| q.id != cur);
        let id = match st.queue.first() {
            Some(q) => q.id.clone(),
            None => {
                let n = st.stack.len();
                let Some(Detail::Video { v, .. }) = st.stack.last() else { return None };
                let Some(Detail::List { videos, .. }) = n.checked_sub(2).and_then(|i| st.stack.get(i)) else { return None };
                let i = videos.iter().position(|x| x.id == v.id)?;
                videos.get(i + 1)?.id.clone()
            }
        };
        if matches!(st.stack.last(), Some(Detail::Video { .. })) {
            st.stack.pop();
        }
        Some(id)
    })
    .flatten();
    let Some(id) = next else { return false };
    open_video(ui, &id);
    with(|st| st.queue.retain(|q| q.id != id));
    show_detail(ui);
    play(ui);
    true
}

// ---- FORK ONLY: the player's options, gestures, queue and TVs ----

/// The options sheet's choices, in its order
const QUALITIES: [u32; 7] = [0, 144, 240, 360, 480, 720, 1080];
const SPEEDS: [f32; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
/// Settings' double-tap jumps, in seconds (0 off)
const JUMPS: [u32; 5] = [0, 5, 10, 15, 30];

fn show_player_options(ui: &Win) {
    let g = ui.global::<RsPipe>();
    with(|st| {
        let s = &st.lib.settings;
        g.set_quality(QUALITIES.iter().position(|&q| q == s.quality).unwrap_or(0) as i32);
        g.set_speed(SPEEDS.iter().position(|&v| v == s.speed).unwrap_or(2) as i32);
        let names: Vec<SharedString> = std::iter::once(tr("Off")).chain(st.tracks.iter().map(|t| t.1.clone())).map(SharedString::from).collect();
        g.set_sub_names(ModelRc::new(VecModel::from(names)));
        g.set_sub_pick(super::stream::pick_code(st.tracks.iter().map(|t| t.0.as_str()), &s.subs).map_or(0, |i| i as i32 + 1));
        let langs = st.src.as_ref().map_or(&[][..], |s| &s.langs[..]);
        let voices: Vec<SharedString> = langs.iter().enumerate().map(|(i, l)| if i == 0 { trf("%1 (original)", &[&l.1]) } else { l.1.clone() }.into()).collect();
        g.set_voice_names(ModelRc::new(VecModel::from(voices)));
        g.set_voice_pick(super::stream::pick_code(langs.iter().map(|l| l.0.as_str()), &s.voice).unwrap_or(0) as i32);
    });
}

/// A row picked in the options sheet: quality, speed, subs, sleep
fn pick(ui: &Win, which: &str, i: i32) {
    let i = usize::try_from(i).unwrap_or(0);
    match which {
        "quality" => {
            with(|st| {
                st.lib.settings.quality = QUALITIES[i.min(QUALITIES.len() - 1)];
                save(st);
            });
            requality(ui);
        }
        "speed" => {
            with(|st| {
                st.lib.settings.speed = SPEEDS[i.min(SPEEDS.len() - 1)];
                save(st);
            });
        }
        "subs" => {
            with(|st| {
                st.lib.settings.subs = i.checked_sub(1).and_then(|k| st.tracks.get(k)).map(|t| t.0.clone()).unwrap_or_default();
                save(st);
            });
            load_subs(ui);
        }
        "voice" => {
            with(|st| {
                // the video's own: none named, so each video plays in its own
                let code = st.src.as_ref().and_then(|s| s.langs.get(i)).filter(|_| i > 0).map(|l| l.0.clone());
                st.lib.settings.voice = code.unwrap_or_default();
                save(st);
            });
            let g = ui.global::<RsPipe>();
            if g.get_video_audio() {
                // the sound alone is another file: yt-dlp looks again, from where it was
                let at = with(|st| st.at.0).unwrap_or(0.0);
                start_video(ui, g.get_video().id.to_string());
                with(|st| st.resume = at);
            } else {
                requality(ui);
            }
        }
        "left" | "right" | "jump" => {
            with(|st| {
                let s = &mut st.lib.settings;
                match which {
                    "left" => s.slide_left = i.min(2) as u8,
                    "right" => s.slide_right = i.min(2) as u8,
                    _ => s.jump = JUMPS[i.min(JUMPS.len() - 1)],
                }
                save(st);
            });
            show_settings(ui);
        }
        "sleep" => {
            // 15 to 60 minutes, or the video's end
            with(|st| st.sleep = if i == 0 { 0 } else if i >= 5 { 1 } else { now() + 900 * i as u64 });
            ui.global::<RsPipe>().set_sleep(i.min(5) as i32);
        }
        _ => {}
    }
    show_player_options(ui);
}

/// The picture height to stream: the quality chosen, else 360p when the
/// sound chosen is a dub (only the playlist has those), else 0: the one file
fn height(s: &Settings, src: &super::stream::Source) -> u32 {
    let dub = super::stream::pick_code(src.langs.iter().map(|l| l.0.as_str()), &s.voice).is_some_and(|i| i > 0);
    if s.quality > 0 {
        s.quality
    } else if dub {
        360
    } else {
        0
    }
}

/// The streamed video again at the quality and in the language chosen, from where it was
fn requality(ui: &Win) {
    let g = ui.global::<RsPipe>();
    if !g.get_video_on() || g.get_video_audio() {
        return;
    }
    let Some(Some((src, at))) = with(|st| {
        let s = st.src.as_mut()?;
        s.lang = st.lib.settings.voice.clone();
        s.height = height(&st.lib.settings, s);
        Some((s.clone(), st.at.0))
    }) else {
        return;
    };
    match super::stream::serve(&src) {
        Ok(url) if (host().video_open)(ui, &url) => {
            with(|st| {
                st.resume = at;
                st.rate = 1.0;
            });
            // the wheel turns until the first picture of the new quality
            g.set_video_frame(Image::default());
            tick(ui);
        }
        Ok(_) => video_failed(ui, String::new()),
        Err(e) => video_failed(ui, e),
    }
}

/// The subtitles in the language chosen, if the video has them (their file
/// comes off the interface thread)
fn load_subs(ui: &Win) {
    let url = with(|st| {
        st.cues.clear();
        let i = super::stream::pick_code(st.tracks.iter().map(|t| t.0.as_str()), &st.lib.settings.subs)?;
        Some(st.tracks[i].2.clone())
    })
    .flatten();
    ui.global::<RsPipe>().set_video_sub(SharedString::new());
    show_player_options(ui);
    let Some(url) = url else { return };
    let want = ui.global::<RsPipe>().get_video().id;
    worker::run(ui, move || super::stream::subtitles(&url), move |ui, cues| {
        if ui.global::<RsPipe>().get_video().id == want {
            with(|st| st.cues = cues);
        }
    });
}

/// A double tap on a side (-1 back, 1 on): the seconds Settings give
fn skip(dir: f32) {
    let jump = f64::from(with(|st| st.lib.settings.jump).unwrap_or(10));
    if let Some((pos, len)) = with(|st| st.at).filter(|a| a.1 > 0.0 && jump > 0.0) {
        (host().video_seek)(((pos + f64::from(dir.signum()) * jump) / len).clamp(0.0, 1.0) as f32);
    }
}

/// A slide on a side of the whole-screen player, from where the level was
/// at its start: what Settings give that side (the light, the sound or
/// nothing); the words shown
fn swipe(ui: &Win, right: bool, delta: f32, first: bool) -> SharedString {
    let what = with(|st| if right { st.lib.settings.slide_right } else { st.lib.settings.slide_left }).unwrap_or(2);
    if what > 1 {
        return SharedString::new();
    }
    let volume = what == 1;
    let h = host();
    if first {
        with(|st| st.swipe = (h.level)(ui, volume));
    }
    let v = (with(|st| st.swipe).unwrap_or(0.5) + delta).clamp(0.0, 1.0);
    if !first {
        (h.set_level)(ui, volume, v);
    }
    format!("{} {}%", if volume { tr("Volume") } else { tr("Brightness") }, (v * 100.0).round()).into()
}

/// The video on screen joins the queue, or leaves it
fn queue_add(ui: &Win) {
    with(|st| {
        let Some(v) = current_video(st) else { return };
        match st.queue.iter().position(|q| q.id == v.id) {
            Some(i) => {
                st.queue.remove(i);
            }
            None => st.queue.push(v),
        }
    });
    show_detail(ui);
}

/// One video out of the queue, or all of them (-1)
fn queue_remove(ui: &Win, i: i32) {
    with(|st| match usize::try_from(i) {
        Ok(i) if i < st.queue.len() => {
            st.queue.remove(i);
        }
        Ok(_) => {}
        Err(_) => st.queue.clear(),
    });
    show_detail(ui);
}

/// The TVs on this Wi-Fi, in the cast sheet (the search takes three seconds)
fn cast(ui: &Win) {
    if !net(ui) {
        return;
    }
    let g = ui.global::<RsPipe>();
    g.set_cast_sheet(true);
    g.set_tvs(ModelRc::default());
    g.set_tv_note(tr("Looking for TVs on this Wi-Fi…").into());
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let tvs = super::cast::find();
        let _ = w.upgrade_in_event_loop(move |ui| {
            let g = ui.global::<RsPipe>();
            g.set_tvs(ModelRc::new(VecModel::from(tvs.iter().map(|t| SharedString::from(t.name.as_str())).collect::<Vec<_>>())));
            g.set_tv_note(if tvs.is_empty() { tr("No TV found. It must be on, on the same Wi-Fi as the phone.") } else { String::new() }.into());
            with(|st| st.tvs = tvs);
        });
    });
}

/// The video on screen plays on that TV, which fetches it from YouTube
/// itself; the phone's player stops
fn cast_to(ui: &Win, i: i32) {
    let Some(Some((tv, v, src))) = with(|st| {
        let tv = st.tvs.get(usize::try_from(i).ok()?)?.clone();
        let v = current_video(st)?;
        let src = st.src.clone().filter(|s| s.id == v.id);
        Some((tv, v, src))
    }) else {
        return;
    };
    ui.global::<RsPipe>().set_tv_note(trf("Sending to %1…", &[&tv.name]).into());
    let w = ui.as_weak();
    std::thread::spawn(move || {
        // its HLS playlist of every quality, else its one file
        let sent = src.map_or_else(|| super::stream::find(&v.id, false, ""), Ok).and_then(|s| {
            let url = if s.master.is_empty() { s.url } else { s.master };
            super::cast::play(&tv, &url, &v.title)
        });
        let _ = w.upgrade_in_event_loop(move |ui| {
            let g = ui.global::<RsPipe>();
            match sent {
                Ok(()) => {
                    stop_video(&ui);
                    g.set_cast_sheet(false);
                    g.set_cast_on(tv.name.as_str().into());
                    with(|st| st.tv = Some(tv));
                }
                Err(e) => g.set_tv_note(format!("{}\n{e}", tr("The TV didn't take the video")).into()),
            }
        });
    });
}

fn cast_stop(ui: &Win) {
    ui.global::<RsPipe>().set_cast_on(SharedString::new());
    if let Some(tv) = with(|st| st.tv.take()).flatten() {
        std::thread::spawn(move || {
            let _ = super::cast::stop(&tv);
        });
    }
}

// ---- FORK ONLY: downloads ----

fn download_label(st: &State, id: &str) -> String {
    if st.lib.downloads.iter().any(|d| d.v.id == id) {
        "done".into()
    } else {
        st.downloading.get(id).map(|p| format!("{p}%")).unwrap_or_default()
    }
}

/// yt-dlp saves the video (or its sound, with "Audio only" on) in Videos
/// or Music; the button shows the percent, the Library's Downloads the file
fn download(ui: &Win) {
    if let Some(Some(v)) = with(|st| current_video(st)) {
        fetch(ui, vec![v], None);
    }
}

/// FORK ONLY: every video of the playlist on screen, its pages not read yet too
fn download_list(ui: &Win) {
    let Some(Some((videos, rest))) = with(|st| match st.stack.last()? {
        Detail::List { p, local: None, videos, next } => Some((videos.clone(), next.clone().map(|n| (st.svc.clone(), p.id.clone(), n)))),
        _ => None,
    }) else {
        return;
    };
    fetch(ui, videos, rest);
}

/// Saves these videos one after another on one thread (a phone has one
/// core to spare), after the playlist's pages still to read (service,
/// playlist, page); the ones saved already are left out
fn fetch(ui: &Win, list: Vec<Video>, rest: Option<(Arc<dyn Service>, String, String)>) {
    if !net(ui) {
        return;
    }
    let Some((svc, id, mut page)) = rest else { return start_downloads(ui, list) };
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let mut list = list;
        while let Ok(p) = svc.playlist(&id, Some(&page)) {
            list.extend(p.items);
            match p.next {
                Some(n) if list.len() < 5000 => page = n,
                _ => break,
            }
        }
        let _ = w.upgrade_in_event_loop(move |ui| start_downloads(&ui, list));
    });
}

/// Checked and marked on the thread that holds the state, so a video already
/// saved, already waiting or listed twice is fetched once
fn start_downloads(ui: &Win, mut list: Vec<Video>) {
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return };
    let Some((audio, lang, subs)) = with(|st| {
        list.retain(|v| {
            let new = !st.lib.downloads.iter().any(|d| d.v.id == v.id) && !st.downloading.contains_key(&v.id);
            if new {
                st.downloading.insert(v.id.clone(), 0);
            }
            new
        });
        let s = &st.lib.settings;
        (s.audio_only, s.voice.clone(), s.sub_files.then(|| s.subs.clone()))
    }) else {
        return;
    };
    if list.is_empty() {
        return;
    }
    if list.len() > 1 {
        notice(ui, &trf("Downloading: %1", &[&videos_count(list.len())]));
    }
    show_detail(ui);
    let dir = home.join(if audio { "Music/RSPipe" } else { "Videos/RSPipe" });
    let w = ui.as_weak();
    std::thread::spawn(move || list.into_iter().for_each(|v| save_one(&w, v, audio, &lang, subs.as_deref(), &dir)));
}

/// One video of `fetch`, on its thread: the percent on the button, the file
/// in the Library's Downloads
fn save_one(w: &slint::Weak<Win>, v: Video, audio: bool, lang: &str, subs: Option<&str>, dir: &std::path::Path) {
    let last = Cell::new(0u8);
    let r = super::stream::download(&v.id, audio, lang, subs, dir, |p| {
        if p != last.replace(p) {
            let id = v.id.clone();
            let _ = w.upgrade_in_event_loop(move |ui| {
                with(|st| st.downloading.insert(id.clone(), p));
                let g = ui.global::<RsPipe>();
                if g.get_video().id == id.as_str() {
                    g.set_video_download(format!("{p}%").into());
                }
            });
        }
    });
    let _ = w.upgrade_in_event_loop(move |ui| {
        let done = with(|st| {
            st.downloading.remove(&v.id);
            let path = r?;
            let t = time(st);
            st.lib.downloads.insert(0, Download { v: Saved::of(&v, t), path, audio });
            save(st);
            Ok::<(), String>(())
        });
        match done {
            Some(Ok(())) => notice(&ui, &trf("Downloaded: %1", &[&v.title])),
            Some(Err(e)) => notice(&ui, &format!("{}\n{e}", tr("The download didn't finish"))),
            None => {}
        }
        show_detail(&ui);
        show_home(&ui);
    });
}

/// The player goes, with its picture: its video left the screen
fn stop_video(ui: &Win) {
    let g = ui.global::<RsPipe>();
    if g.get_video_on() {
        (host().video_close)();
        TICK.with(|t| t.stop());
    }
    g.set_video_on(false);
    g.set_video_audio(false);
    g.set_floating(false);
    g.set_video_frame(Image::default());
    g.set_video_error(SharedString::new());
    g.set_video_playing(false);
    g.set_video_pos(0.0);
    g.set_video_time(SharedString::new());
    g.set_video_sub(SharedString::new());
    g.set_locked(false);
    g.set_options(false);
    with(|st| {
        st.src = None;
        st.tracks.clear();
        st.cues.clear();
        st.at = (0.0, 0.0);
    });
}

/// The player stops and says why; the browser is the way out
fn video_failed(ui: &Win, why: String) {
    (host().video_close)();
    TICK.with(|t| t.stop());
    ui.global::<RsPipe>().set_floating(false);
    let say = format!("{}\n{why}", tr("This video can't play here"));
    ui.global::<RsPipe>().set_video_error(say.trim_end().into());
}

fn play_in_browser(ui: &Win) {
    stop_video(ui);
    if let Some(Some(url)) = with(|st| current_video(st).map(|v| st.svc.watch_url(&v))) {
        (host().open_url)(ui, &url);
    }
}

fn share(ui: &Win) {
    if let Some(Some((title, url))) = with(|st| current_video(st).map(|v| (v.title.clone(), st.svc.share_url(&v)))) {
        (host().share)(ui, &title, &url);
    }
}

fn toggle_sub(ui: &Win) {
    with(|st| {
        if let Some(c) = current_channel(st).filter(|c| !c.id.is_empty()) {
            let t = time(st);
            st.lib.toggle_sub(&c, t);
            save(st);
        }
    });
    show_detail(ui);
    show_home(ui);
}

fn toggle_later(ui: &Win) {
    with(|st| {
        if let Some(v) = current_video(st) {
            let t = time(st);
            st.lib.toggle_later(&v, t);
            save(st);
        }
    });
    show_detail(ui);
    show_home(ui);
}

fn save_to(ui: &Win, i: i32) {
    with(|st| {
        let (Some(v), Some(l)) = (current_video(st), usize::try_from(i).ok().and_then(|i| st.lib.lists.get_mut(i))) else { return };
        if !l.videos.iter().any(|s| s.id == v.id) {
            let t = if st.demo { st.clock } else { now() };
            l.videos.insert(0, Saved::of(&v, t));
        }
        save(st);
    });
    ui.global::<RsPipe>().set_saving(false);
    show_home(ui);
}

fn new_list(ui: &Win, name: &str) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    let n = with(|st| {
        if !st.lib.lists.iter().any(|l| l.name.eq_ignore_ascii_case(name)) {
            st.lib.lists.push(List { name: name.to_string(), videos: Vec::new() });
        }
        st.lib.lists.iter().position(|l| l.name.eq_ignore_ascii_case(name)).unwrap_or(0)
    });
    if let Some(n) = n {
        save_to(ui, n as i32);
    }
}

fn delete_list(ui: &Win) {
    with(|st| {
        if let Some(Detail::List { local: Some(Local::Index(i)), .. }) = st.stack.last() {
            let i = *i;
            if i < st.lib.lists.len() {
                st.lib.lists.remove(i);
                st.stack.pop();
                save(st);
            }
        }
    });
    show_detail(ui);
    show_home(ui);
}

fn remove_from_list(ui: &Win, row: i32) {
    let Ok(row) = usize::try_from(row) else { return };
    with(|st| {
        let Some(Detail::List { local: Some(which), videos, .. }) = st.stack.last_mut() else { return };
        if row >= videos.len() {
            return;
        }
        let id = videos.remove(row).id;
        if *which == Local::Downloads {
            // the file goes with its row
            for d in st.lib.downloads.iter().filter(|d| d.v.id == id) {
                let path = d.path.clone();
                worker::later(move || {
                    // and the subtitles saved beside it
                    for t in super::stream::saved_subs(&path) {
                        let _ = std::fs::remove_file(t.2.trim_start_matches("file://"));
                    }
                    let _ = std::fs::remove_file(path);
                });
            }
            st.lib.downloads.retain(|d| d.v.id != id);
            save(st);
            return;
        }
        let saved = match *which {
            Local::Later => &mut st.lib.later,
            Local::Downloads => return,
            Local::Index(i) => match st.lib.lists.get_mut(i) {
                Some(l) => &mut l.videos,
                None => return,
            },
        };
        saved.retain(|s| s.id != id);
        save(st);
    });
    show_detail(ui);
    show_home(ui);
}

fn set_group(ui: &Win, group: &str) {
    with(|st| {
        if let Some(c) = current_channel(st) {
            if let Some(s) = st.lib.subs.iter_mut().find(|s| s.id == c.id) {
                s.group = group.trim().to_string();
                save(st);
            }
        }
    });
    show_detail(ui);
    show_home(ui);
}

fn edit_filters(ui: &Win, edit: impl FnOnce(&mut super::filter::Filters)) {
    with(|st| {
        edit(&mut st.lib.filters);
        st.active = st.lib.filters.active();
        save(st);
    });
    show_settings(ui);
    show_home(ui);
    show_search(ui);
    show_detail(ui);
}

fn remove_at<T>(l: &mut Vec<T>, i: i32) {
    if let Ok(i) = usize::try_from(i) {
        if i < l.len() {
            l.remove(i);
        }
    }
}

fn add_text(l: &mut Vec<String>, t: &str) {
    let t = t.trim();
    if !t.is_empty() && !l.iter().any(|x| x.eq_ignore_ascii_case(t)) {
        l.push(t.to_string());
    }
}

fn add_rule(l: &mut Vec<Rule>, t: &str, regex: bool) {
    let t = t.trim();
    if !t.is_empty() && !l.iter().any(|r| r.text == t && r.regex == regex) {
        l.push(Rule { text: t.to_string(), regex });
    }
}

fn set_switch(ui: &Win, which: &str, on: bool) {
    match which {
        "shorts" => edit_filters(ui, |f| f.hide_shorts = on),
        "paid" => edit_filters(ui, |f| f.hide_paid = on),
        _ => {
            with(|st| {
                match which {
                    "safe" => st.lib.settings.safe = on,
                    "thumbs" => st.lib.settings.thumbs = on,
                    "audio" => st.lib.settings.audio_only = on,
                    "background" => st.lib.settings.background = on,
                    "floating" => st.lib.settings.floating = on,
                    "dearrow" => st.lib.settings.dearrow = on,
                    "dislikes" => st.lib.settings.dislikes = on,
                    "sponsorblock" => st.lib.settings.sponsorblock = on,
                    "subfiles" => st.lib.settings.sub_files = on,
                    "api" => {
                        st.lib.settings.use_api = on;
                        st.svc = service(&st.lib.settings);
                    }
                    _ => return,
                }
                save(st);
            });
            show_settings(ui);
            show_all(ui);
            // Trending comes from the other place now
            if which == "api" {
                load_trending(ui, false);
            }
        }
    }
}

/// YouTube's API with the user's key when Settings say so, else its web
/// pages (FORK ONLY); and the other sites, the one chosen for search
fn service(s: &Settings) -> Arc<dyn Service> {
    let yt: Arc<dyn Service> = if s.use_api { Arc::new(YouTube::new(&s.key)) } else { Arc::new(InnerTube::default()) };
    let search = super::sites::plugins().into_iter().find(|p| p.name == s.site);
    Arc::new(super::sites::Mixed { yt, web: super::sites::Sites { search } })
}

/// FORK ONLY: the site the search page asks (0 YouTube, then the plugins'),
/// and the words searched again there
fn set_site(ui: &Win, i: i32) {
    let q = with(|st| {
        let name = usize::try_from(i).ok().and_then(|i| i.checked_sub(1)).and_then(|i| super::sites::plugins().get(i).map(|p| p.name.clone()));
        st.lib.settings.site = name.unwrap_or_default();
        st.svc = service(&st.lib.settings);
        save(st);
        st.query.clone()
    })
    .unwrap_or_default();
    show_search(ui);
    if ui.global::<RsPipe>().get_searched() {
        search(ui, &q, false);
    }
}

fn save_key(ui: &Win, key: &str) {
    let key = key.trim();
    // Google's keys are letters, digits, - and _; nothing else is sent
    if key.len() > 100 || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return notice(ui, &tr("That doesn't look like an API key: a key has only letters, digits, - and _"));
    }
    with(|st| {
        st.lib.settings.key = key.to_string();
        st.svc = service(&st.lib.settings);
        st.trending.clear();
        st.feed.clear();
        save(st);
    });
    notice(ui, "");
    show_settings(ui);
    show_home(ui);
    if !key.is_empty() {
        load_trending(ui, false);
    }
}

fn save_region(ui: &Win, region: &str) {
    let r = region.trim().to_ascii_uppercase();
    if r.len() != 2 || !r.chars().all(|c| c.is_ascii_uppercase()) {
        return notice(ui, &tr("Type the two letters of a country, like US or IT"));
    }
    with(|st| {
        st.lib.settings.region = r;
        st.trending.clear();
        save(st);
    });
    notice(ui, "");
    show_settings(ui);
    load_trending(ui, false);
}

/// Only these pages: the terms the API asks to show, and help for the key
fn open_link(ui: &Win, which: &str) {
    let url = match which {
        "key-help" => "https://developers.google.com/youtube/v3/getting-started",
        "console" => "https://console.cloud.google.com/apis/library/youtube.googleapis.com",
        "terms" => "https://www.youtube.com/t/terms",
        "privacy" => "https://policies.google.com/privacy",
        "api-terms" => "https://developers.google.com/youtube/terms/api-services-terms-of-service",
        _ => return,
    };
    (host().open_url)(ui, url);
}

macro_rules! on {
    ($ui:expr, $method:ident, |$u:ident $(, $a:ident)*| $body:expr) => {{
        let w = $ui.as_weak();
        $ui.global::<RsPipe>().$method(move |$($a),*| {
            if let Some($u) = w.upgrade() {
                $body;
            }
        });
    }};
}

fn callbacks(ui: &Win) {
    on!(ui, on_go, |u, p| go(&u, &p));
    on!(ui, on_back, |u| back(&u));
    on!(ui, on_search, |u, q| search(&u, &q, false));
    on!(ui, on_set_kind, |u, k| {
        u.global::<RsPipe>().set_kind(k);
        let q = u.global::<RsPipe>().get_query();
        search(&u, &q, false)
    });
    on!(ui, on_set_topic, |u, i| {
        with(|st| {
            st.lib.settings.topic = i.clamp(0, 4) as u8;
            save(st);
        });
        show_settings(&u);
        load_trending(&u, false);
    });
    on!(ui, on_set_order, |u, o| {
        u.global::<RsPipe>().set_order(o);
        let q = u.global::<RsPipe>().get_query();
        search(&u, &q, false)
    });
    on!(ui, on_forget_search, |u, i| {
        with(|st| {
            remove_at(&mut st.lib.searches, i);
            save(st)
        });
        show_search(&u);
        show_history(&u)
    });
    on!(ui, on_clear_searches, |u| {
        with(|st| {
            st.lib.searches.clear();
            save(st)
        });
        show_search(&u);
        show_history(&u)
    });
    on!(ui, on_open_video, |u, id| open_video(&u, &id));
    on!(ui, on_open_channel, |u, id| open_channel(&u, &id));
    on!(ui, on_open_list, |u, id, local| open_list(&u, &id, local));
    on!(ui, on_more, |u, which| more(&u, &which));
    on!(ui, on_refresh, |u| {
        if u.global::<RsPipe>().get_page() == "feed" {
            load_feed(&u)
        } else {
            load_trending(&u, false)
        }
    });
    on!(ui, on_play, |u| play(&u));
    on!(ui, on_video_toggle, |u| {
        (host().video_toggle)();
        tick(&u);
    });
    on!(ui, on_video_seek, |_u, f| (host().video_seek)(f));
    on!(ui, on_video_skip, |_u, s| skip(s));
    on!(ui, on_pick, |u, which, i| pick(&u, &which, i));
    on!(ui, on_queue_add, |u| queue_add(&u));
    on!(ui, on_queue_remove, |u, i| queue_remove(&u, i));
    on!(ui, on_cast, |u| cast(&u));
    on!(ui, on_cast_to, |u, i| cast_to(&u, i));
    on!(ui, on_cast_stop, |u| cast_stop(&u));
    let w = ui.as_weak();
    ui.global::<RsPipe>().on_video_swipe(move |volume, delta, first| w.upgrade().map(|u| swipe(&u, volume, delta, first)).unwrap_or_default());
    on!(ui, on_play_in_browser, |u| play_in_browser(&u));
    on!(ui, on_video_close, |u| stop_video(&u));
    on!(ui, on_download, |u| download(&u));
    on!(ui, on_download_list, |u| download_list(&u));
    on!(ui, on_set_site, |u, i| set_site(&u, i));
    on!(ui, on_share, |u| share(&u));
    on!(ui, on_toggle_sub, |u| toggle_sub(&u));
    on!(ui, on_toggle_later, |u| toggle_later(&u));
    on!(ui, on_save_to, |u, i| save_to(&u, i));
    on!(ui, on_new_list, |u, name| new_list(&u, &name));
    on!(ui, on_delete_list, |u| delete_list(&u));
    on!(ui, on_remove_from_list, |u, i| remove_from_list(&u, i));
    on!(ui, on_set_group, |u, name| set_group(&u, &name));
    on!(ui, on_pick_group, |u, i| {
        u.global::<RsPipe>().set_group(i);
        show_home(&u)
    });
    on!(ui, on_set_channel_tab, |u, i| {
        u.global::<RsPipe>().set_channel_tab(i);
        show_detail(&u)
    });
    on!(ui, on_remove_watched, |u, i| {
        with(|st| {
            if let Some(&n) = usize::try_from(i).ok().and_then(|i| st.hist_map.get(i)) {
                st.lib.history.remove(n);
                save(st);
            }
        });
        show_history(&u)
    });
    on!(ui, on_clear_history, |u| {
        with(|st| {
            st.lib.history.clear();
            save(st)
        });
        show_history(&u)
    });
    on!(ui, on_set_history_range, |u, i| {
        u.global::<RsPipe>().set_history_range(i);
        show_history(&u)
    });
    on!(ui, on_add_word, |u, t, re| edit_filters(&u, |f| add_rule(&mut f.words, &t, re)));
    on!(ui, on_remove_word, |u, i| edit_filters(&u, |f| remove_at(&mut f.words, i)));
    on!(ui, on_add_blocked, |u, t| edit_filters(&u, |f| add_text(&mut f.channels, &t)));
    on!(ui, on_remove_blocked, |u, i| edit_filters(&u, |f| remove_at(&mut f.channels, i)));
    on!(ui, on_block_channel, |u| {
        if let Some(Some(name)) = with(|st| current_channel(st).map(|c| if c.name.is_empty() { c.id } else { c.name })) {
            edit_filters(&u, |f| add_text(&mut f.channels, &name));
            back(&u)
        }
    });
    on!(ui, on_add_comment_word, |u, t, re| edit_filters(&u, |f| add_rule(&mut f.comment_words, &t, re)));
    on!(ui, on_remove_comment_word, |u, i| edit_filters(&u, |f| remove_at(&mut f.comment_words, i)));
    on!(ui, on_add_comment_user, |u, t| edit_filters(&u, |f| add_text(&mut f.comment_users, &t)));
    on!(ui, on_remove_comment_user, |u, i| edit_filters(&u, |f| remove_at(&mut f.comment_users, i)));
    on!(ui, on_set_min_likes, |u, n| edit_filters(&u, |f| f.comment_min_likes = u64::try_from(n.clamp(0, 1_000_000)).unwrap_or(0)));
    on!(ui, on_set_switch, |u, which, on| set_switch(&u, &which, on));
    on!(ui, on_set_start_tab, |u, i| {
        with(|st| {
            st.lib.settings.start_tab = i.clamp(0, 2) as u8;
            save(st)
        });
        show_settings(&u)
    });
    on!(ui, on_save_key, |u, k| save_key(&u, &k));
    on!(ui, on_save_region, |u, r| save_region(&u, &r));
    on!(ui, on_open_link, |u, which| open_link(&u, &which));
    on!(ui, on_opened, |u| opened(&u));
}

fn install(ui: &Win, lib: Library, demo: bool, clock: u64) {
    let svc = service(&lib.settings);
    let active = lib.filters.active();
    let m = Models::new(ui);
    ST.with(|s| {
        *s.borrow_mut() = Some(State {
            lib,
            svc,
            active,
            trending: Vec::new(),
            trending_next: None,
            feed: Vec::new(),
            found: Vec::new(),
            found_next: None,
            query: String::new(),
            stack: Vec::new(),
            hist_map: Vec::new(),
            calls: 0,
            downloading: HashMap::new(),
            skips: Vec::new(),
            src: None,
            tracks: Vec::new(),
            cues: Vec::new(),
            rate: 1.0,
            resume: 0.0,
            at: (0.0, 0.0),
            swipe: 0.0,
            queue: Vec::new(),
            sleep: 0,
            tvs: Vec::new(),
            tv: None,
            demo,
            clock,
            started: false,
            m,
        })
    });
    callbacks(ui);
}

/// The callbacks and empty lists: nothing is read or fetched until the app
/// is opened (the shell wires every app when the phone starts)
pub fn wire(ui: &Win) {
    install(ui, Library::default(), false, 0);
}

/// The app came on screen. The first time: the library (read off the
/// interface thread), the start tab's videos, stale titles refreshed
pub fn opened(ui: &Win) {
    let first = with(|st| !st.demo && !std::mem::replace(&mut st.started, true)).unwrap_or(false);
    if !first {
        return;
    }
    worker::run(ui, Library::load, |ui, lib| {
        let start = HOME[usize::from(lib.settings.start_tab.min(2))];
        with(|st| {
            st.svc = service(&lib.settings);
            st.active = lib.filters.active();
            st.lib = lib;
        });
        show_all(ui);
        go(ui, start);
        refresh_stale(ui);
    });
}

/// FORK ONLY: another player of the shell starts. The phone's sound goes to
/// one player at a time, and a paused video still holds it
#[allow(dead_code)] // the shell calls it (shell/src/ctl_rspipe.rs)
pub fn release_player(ui: &Win) {
    stop_video(ui);
}

/// FORK ONLY: a video plays or a download runs, the phone must not go to sleep
#[allow(dead_code)] // the shell calls it (shell/src/ctl_rspipe.rs)
pub fn at_work(ui: &Win) -> bool {
    ui.global::<RsPipe>().get_video_playing() || with(|st| !st.downloading.is_empty()) == Some(true)
}

/// Removed from the phone: the library goes, with the subscriptions, the
/// history and the API key
#[allow(dead_code)] // the shell calls it (shell/src/ctl_rspipe.rs)
pub fn forget() {
    let _ = std::fs::remove_dir_all(super::library::dir());
    with(|st| {
        st.lib = Library::default();
        st.svc = service(&st.lib.settings);
        st.active = st.lib.filters.active();
        st.trending.clear();
        st.trending_next = None;
        st.feed.clear();
        st.found.clear();
        st.found_next = None;
        st.stack.clear();
        st.started = false;
    });
}

// ---- the demo: sample data for the screenshots, no network ----

/// A picture to stand in for a thumbnail: a soft two-colour gradient
fn demo_picture(seed: usize, w: u32, h: u32) -> SharedPixelBuffer<Rgba8Pixel> {
    const PAIRS: [([u8; 3], [u8; 3]); 8] = [
        ([38, 70, 83], [42, 157, 143]),
        ([233, 196, 106], [231, 111, 81]),
        ([69, 123, 157], [168, 218, 220]),
        ([106, 76, 147], [255, 145, 164]),
        ([40, 54, 24], [96, 108, 56]),
        ([20, 33, 61], [252, 163, 17]),
        ([131, 56, 236], [58, 134, 255]),
        ([188, 71, 73], [242, 232, 207]),
    ];
    let (a, b) = PAIRS[seed % PAIRS.len()];
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % w) as f32 / w as f32, (i as u32 / w) as f32 / h as f32);
        let t = (x * 0.65 + y * 0.35).clamp(0.0, 1.0);
        let d = ((x - 0.66).powi(2) + (y - 0.45).powi(2) * 1.8).sqrt();
        let glow = if d < 0.25 { 46.0 * (1.0 - d / 0.25) } else { 0.0 };
        let c = |k: usize| (f32::from(a[k]) + (f32::from(b[k]) - f32::from(a[k])) * t + glow).min(255.0) as u8;
        *px = Rgba8Pixel { r: c(0), g: c(1), b: c(2), a: 255 };
    }
    buf
}

pub fn demo(ui: &Win, screen: &str) {
    if std::env::var_os("RSPIPE_LIGHT").is_some() {
        // the shell sets the user's colours; on its own the app shows Material 3's light baseline
        let t = ui.global::<Theme>();
        t.set_dark(false);
        macro_rules! paint {
            ($($set:ident = $rgb:expr),* $(,)?) => {
                $( {
                    let c: u32 = $rgb;
                    t.$set(slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8));
                } )*
            };
        }
        paint!(
            set_primary = 0x0b57d0, set_on_primary = 0xffffff, set_primary_container = 0xd3e3fd, set_on_primary_container = 0x041e49,
            set_secondary = 0x575e71, set_on_secondary = 0xffffff, set_secondary_container = 0xdbe2f9, set_on_secondary_container = 0x141b2c,
            set_tertiary = 0x715573, set_on_tertiary = 0xffffff, set_tertiary_container = 0xfbd7fc, set_on_tertiary_container = 0x29132d,
            set_error = 0xba1a1a, set_on_error = 0xffffff, set_error_container = 0xffdad6, set_on_error_container = 0x410002,
            set_surface = 0xf9f9ff, set_surface_dim = 0xd9d9e0, set_surface_bright = 0xf9f9ff,
            set_container_lowest = 0xffffff, set_container_low = 0xf3f3fa, set_container = 0xededf4, set_container_high = 0xe7e8ee, set_container_highest = 0xe2e2e9,
            set_on_surface = 0x1a1b20, set_on_surface_variant = 0x44474f, set_outline = 0x74777f, set_outline_variant = 0xc4c6d0,
        );
    }
    let clock = unix("2026-12-18T09:00:00Z").unwrap_or(0);
    let at = |hours_ago: u64| rfc3339(clock - hours_ago * 3600);
    let chans = [
        ("UCdemoLumenLabs00000001", "Lumen Labs"),
        ("UCdemoKitchenAtlas00002", "Kitchen Atlas"),
        ("UCdemoNightSkyWeekly003", "Night Sky Weekly"),
        ("UCdemoTrailAndTread0004", "Trail & Tread"),
        ("UCdemoPocketSynth000005", "Pocket Synth"),
        ("UCdemoBitByBit000000006", "Bit by Bit"),
    ];
    let titles = [
        ("Building a solar phone charger from scrap parts", 0, 1_240_000, 1_120, 5),
        ("One-pan lemon pasta in 15 minutes", 1, 486_000, 624, 20),
        ("The Geminid meteor shower: where to look tonight", 2, 92_300, 438, 30),
        ("Three days on the ridge trail, with no signal", 3, 31_800, 2_315, 50),
        ("Making a full song on a tiny synth", 4, 205_000, 893, 80),
        ("Rust in 100 seconds", 5, 1_900_000, 100, 120),
        ("Why your bread does not rise (and the fix)", 1, 77_000, 512, 200),
        ("Saturn's rings are leaving: what that means", 2, 640_000, 731, 300),
        ("E-ink phone, one month later", 0, 18_900, 1_402, 400),
        ("Beginner's guide to map and compass", 3, 9_700, 1_844, 700),
    ];
    let thumb = |i: usize| format!("demo://thumb/{i}");
    let videos: Vec<Video> = titles
        .iter()
        .enumerate()
        .map(|(i, (title, c, views, dur, hours))| Video {
            id: format!("demoVideo{i:02}"),
            title: (*title).into(),
            channel: chans[*c].1.into(),
            channel_id: chans[*c].0.into(),
            published: at(*hours),
            views: Some(*views),
            likes: Some(views / 31),
            duration: *dur,
            live: i == 2,
            thumb: thumb(i),
            description: "A walk through the whole build: the parts, the mistakes and what worked in the end. Links to the plans are in the pinned comment.".into(),
            ..Video::default()
        })
        .collect();
    for i in 0..titles.len() {
        worker::keep(&thumb(i), demo_picture(i, 320, 180));
    }
    let mut lib = Library::default();
    lib.settings.key = "AIzaSyDemoKeyForScreenshots0123456789".into();
    lib.settings.region = "IT".into();
    for (n, (id, name)) in chans.iter().enumerate() {
        let avatar = format!("demo://avatar/{n}");
        worker::keep(&avatar, demo_picture(n + 3, 88, 88));
        let group = match n {
            1 | 3 => "Outdoors & food",
            0 | 5 => "Tech",
            _ => "",
        };
        lib.subs.push(Sub { id: (*id).into(), name: (*name).into(), avatar, group: group.into(), saved: clock });
    }
    lib.later = videos.iter().skip(6).take(3).map(|v| Saved::of(v, clock)).collect();
    lib.lists = vec![
        List { name: "Weekend projects".into(), videos: videos.iter().step_by(3).map(|v| Saved::of(v, clock)).collect() },
        List { name: "Music".into(), videos: vec![Saved::of(&videos[4], clock)] },
    ];
    lib.history = [(0, 1), (5, 3), (1, 26), (3, 50), (8, 170), (2, 400)]
        .iter()
        .map(|(i, hours)| Watched { video: Saved::of(&videos[*i], clock), at: clock - hours * 3600 })
        .collect();
    lib.searches = vec!["solar charger".into(), "meteor shower 2026".into(), "sourdough".into(), "rust tutorial".into()];
    lib.filters.words = vec![Rule { text: "reaction".into(), regex: false }, Rule { text: r"^\d+ (best|worst)".into(), regex: true }, Rule { text: "(unclosed".into(), regex: true }];
    lib.filters.channels = vec!["Clickbait Central".into()];
    lib.filters.hide_shorts = true;
    lib.filters.comment_users = vec!["spam_bot_99".into()];
    lib.filters.comment_min_likes = 1;
    // FORK ONLY: a downloaded video, and DeArrow's and the dislikes' answers
    lib.downloads = vec![Download { v: Saved::of(&videos[4], clock), path: "/demo/demoVideo04.m4a".into(), audio: true }];
    EXTRA.with(|e| {
        let mut e = e.borrow_mut();
        e.brand.insert(videos[0].id.clone(), (Some("A solar phone charger from an old bike light".into()), None));
        for v in videos.iter().skip(1) {
            e.brand.insert(v.id.clone(), (None, None));
        }
        e.dislikes.insert(videos[0].id.clone(), Some(1_830));
    });
    install(ui, lib, true, clock);
    let comments = vec![
        Comment { author: "Marta R.".into(), text: "Built this over the weekend with an old bike light panel. Works great on cloudy days too!".into(), likes: 1_204, published: at(30), ..Comment::default() },
        Comment { author: "spam_bot_99".into(), text: "Check my channel!!!".into(), likes: 3, published: at(4), ..Comment::default() },
        Comment { author: "Tomás".into(), text: "What gauge is the wire at 4:12? It looks thinner than in the list.".into(), likes: 88, published: at(12), ..Comment::default() },
        Comment { author: "Ines".into(), text: "The bit about the diode saved my project.".into(), likes: 41, published: at(40), ..Comment::default() },
    ];
    with(|st| {
        st.trending = videos.clone();
        st.feed = videos.iter().filter(|v| v.channel_id != chans[2].0).cloned().collect();
        st.found = vec![
            Item::Channel(Channel { id: chans[0].0.into(), name: chans[0].1.into(), avatar: "demo://avatar/0".into(), subscribers: Some(412_000), ..Channel::default() }),
            Item::Video(videos[0].clone()),
            Item::Playlist(Playlist { id: "PLdemo1".into(), title: "Solar projects".into(), channel: chans[0].1.into(), thumb: thumb(8), count: Some(14) }),
            Item::Video(videos[8].clone()),
            Item::Video(videos[5].clone()),
        ];
        st.query = "solar charger".into();
        let channel = Channel {
            id: chans[0].0.into(),
            name: chans[0].1.into(),
            avatar: "demo://avatar/0".into(),
            subscribers: Some(412_000),
            videos: Some(286),
            description: "Small hardware projects you can build at home: phones, solar, e-ink.".into(),
        };
        match screen {
            "video" | "save" | "player" | "audio" | "full" | "options" | "queue" | "cast" | "casting" | "related" => {
                st.stack.push(Detail::Video { v: videos[0].clone(), channel: Some(channel), comments, next: Some("p2".into()), note: String::new(), related: videos[5..9].to_vec() })
            }
            "channel" => st.stack.push(Detail::Channel {
                c: channel,
                videos: videos.iter().filter(|v| v.channel_id == chans[0].0).cloned().collect(),
                lists: vec![Playlist { id: "PLdemo1".into(), title: "Solar projects".into(), channel: chans[0].1.into(), thumb: thumb(8), count: Some(14) }],
                vnext: Some("p2".into()),
                lnext: None,
            }),
            "downloads" => st.stack.push(Detail::List {
                p: Playlist { id: "downloads".into(), title: tr("Downloads"), thumb: thumb(4), ..Playlist::default() },
                local: Some(Local::Downloads),
                videos: st.lib.downloads.iter().map(|d| d.v.video()).collect(),
                next: None,
            }),
            "playlist" => st.stack.push(Detail::List {
                p: Playlist { id: "0".into(), title: "Weekend projects".into(), thumb: thumb(0), ..Playlist::default() },
                local: Some(Local::Index(0)),
                videos: st.lib.lists[0].videos.iter().map(Saved::video).collect(),
                next: None,
            }),
            "ytlist" => st.stack.push(Detail::List {
                p: Playlist { id: "PLdemo".into(), title: "Solar projects".into(), channel: "Lumen Labs".into(), thumb: thumb(0), count: Some(14) },
                local: None,
                videos: videos[..5].to_vec(),
                next: None,
            }),
            _ => {}
        }
        if screen == "queue" {
            st.queue = videos[3..5].to_vec();
        }
        if screen == "sites" {
            st.lib.settings.site = "SoundCloud".into();
        }
    });
    let g = ui.global::<RsPipe>();
    show_all(ui);
    let page = match screen {
        "feed" => "feed",
        "library" | "lists" => "library",
        "search" | "searches" | "sites" => "search",
        "history" => "history",
        "filters" => "filters",
        "settings" | "nokey" => "settings",
        "video" | "save" | "player" | "audio" | "channel" | "playlist" | "ytlist" | "downloads" | "full" | "options" | "queue" | "cast" | "casting" | "related" => "trending",
        _ => "trending",
    };
    g.set_page(page.into());
    g.set_library_tab(if screen == "lists" { 1 } else { 0 });
    g.set_searched(matches!(screen, "search" | "sites"));
    g.set_query(match screen {
        "search" => "solar charger".into(),
        "sites" => "jazz piano".into(),
        _ => SharedString::new(),
    });
    g.set_saving(screen == "save");
    if screen == "floating" {
        g.set_video_on(true);
        g.set_floating(true);
        g.set_video_frame(Image::from_rgba8(demo_picture(0, 640, 360)));
        g.set_video_playing(true);
    }
    if screen == "audio" {
        g.set_video_on(true);
        g.set_video_audio(true);
        g.set_video_playing(true);
        g.set_video_pos(0.6);
        g.set_video_time("2:31 / 4:02".into());
    }
    if matches!(screen, "player" | "full" | "options") {
        g.set_video_on(true);
        g.set_video_frame(Image::from_rgba8(demo_picture(0, 640, 360)));
        g.set_video_playing(true);
        g.set_video_pos(0.35);
        g.set_video_time("1:24 / 4:02".into());
        g.set_video_sub("The panel gives about six watts\nin full sun".into());
    }
    if screen == "full" {
        g.set_full(true);
    }
    if screen == "options" {
        g.set_options(true);
        g.set_sub_names(ModelRc::new(VecModel::from(vec![SharedString::from(tr("Off")), "English".into(), "English (Original)".into()])));
        g.set_sub_pick(1);
        let voices = ["American English (original)", "Español", "Français", "Deutsch", "Italiano"];
        g.set_voice_names(ModelRc::new(VecModel::from(voices.map(SharedString::from).to_vec())));
        g.set_voice_pick(1);
        g.set_quality(4);
        g.set_speed(4);
        g.set_sleep(2);
    }
    if screen == "cast" {
        g.set_cast_sheet(true);
        g.set_tvs(ModelRc::new(VecModel::from(vec![SharedString::from("Living room TV"), "Living room speaker".into()])));
    }
    g.set_video_tab(i32::from(screen == "related"));
    if screen == "casting" {
        g.set_cast_on("Living room TV".into());
    }
    if screen == "nokey" {
        g.set_has_key(false);
        g.set_page("trending".into());
        g.set_key_shown(SharedString::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix("2024-03-05T12:34:56Z"), Some(1_709_642_096));
        assert_eq!(unix("2024-03-05T12:34:56.789Z"), Some(1_709_642_096));
        assert_eq!(unix("2024-03-05T14:34:56+02:00"), Some(1_709_642_096));
        assert_eq!(unix("bad"), None);
        assert_eq!(rfc3339(1_709_642_096), "2024-03-05T12:34:56Z");
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        for t in [951_782_400u64, 1_767_225_599, 4_107_542_400] {
            assert_eq!(unix(&rfc3339(t)), Some(t));
        }
        let now = 1_709_642_096;
        assert_eq!(ago("2024-03-05T12:34:56Z", now + 30), "just now");
        assert_eq!(ago("2024-03-05T12:34:56Z", now + 3 * 86400), "3 days ago");
        assert_eq!(ago("2024-03-05T12:34:56Z", now + 3600), "1 hour ago");
    }

    #[test]
    fn numbers() {
        assert_eq!(short_count(950), "950");
        assert_eq!(short_count(1_000), "1K");
        assert_eq!(short_count(1_250), "1.2K");
        assert_eq!(short_count(34_900), "34K");
        assert_eq!(short_count(1_500_000), "1.5M");
        assert_eq!(short_count(2_000_000_000), "2B");
        assert_eq!(clock(245), "4:05");
        assert_eq!(clock(3723), "1:02:03");
    }

    #[test]
    fn a_video_or_a_download_keeps_the_phone_awake() {
        use slint::platform::{software_renderer::MinimalSoftwareWindow, Platform, PlatformError, WindowAdapter};
        struct NoScreen;
        impl Platform for NoScreen {
            fn create_window_adapter(&self) -> Result<std::rc::Rc<dyn WindowAdapter>, PlatformError> {
                Ok(MinimalSoftwareWindow::new(Default::default()))
            }
        }
        slint::platform::set_platform(Box::new(NoScreen)).unwrap();
        let ui = Win::new().unwrap();
        assert!(!at_work(&ui), "RSPipe was never opened");
        install(&ui, Library::default(), true, 0);
        assert!(!at_work(&ui));
        ui.global::<RsPipe>().set_video_playing(true);
        assert!(at_work(&ui), "a video plays");
        ui.global::<RsPipe>().set_video_playing(false);
        with(|st| st.downloading.insert("a".into(), 5));
        assert!(at_work(&ui), "a download runs");
    }
}
