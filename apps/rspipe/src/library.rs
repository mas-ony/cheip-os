//! What RSPipe keeps on the phone: subscriptions, playlists, "Watch later",
//! history, filters and settings (with the API key), in one JSON file that
//! only the user can read. Nothing of it leaves the phone.

use super::filter::Filters;
use super::service::{Channel, Video};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// YouTube's terms: titles and pictures from the API are refreshed (or
/// dropped) after 30 days; ids may stay
pub const KEEP_SECS: u64 = 30 * 86400;
const MAX_HISTORY: usize = 2000;
const MAX_SEARCHES: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub key: String,
    /// FORK ONLY: off reads YouTube's web pages, with no key
    pub use_api: bool,
    /// FORK ONLY: the web pages' Trending topic (Music, Gaming, News, Sports, Live)
    pub topic: u8,
    /// two capital letters, for Trending
    pub region: String,
    pub safe: bool,
    /// 0 Trending, 1 Feed, 2 Library
    pub start_tab: u8,
    /// pictures in the lists (off saves data)
    pub thumbs: bool,
    /// FORK ONLY: the player's ways (sound only, on when hidden, in a small window)
    pub audio_only: bool,
    pub background: bool,
    pub floating: bool,
    /// FORK ONLY: DeArrow's titles and pictures, Return YouTube Dislike's counts
    pub dearrow: bool,
    pub dislikes: bool,
    /// FORK ONLY: SponsorBlock skips sponsors and reminders to subscribe
    pub sponsorblock: bool,
    /// FORK ONLY: the player's picture height (0: the one 360p file), its
    /// speed, and the subtitles' language code ("" off)
    pub quality: u32,
    pub speed: f32,
    pub subs: String,
    /// FORK ONLY: the sound's language ("" the video's own); what a slide on
    /// the left and on the right of the whole-screen player moves (0 the
    /// light, 1 the sound, 2 nothing) and how far a double tap jumps (seconds,
    /// 0 off); subtitles saved with each download; the site searched ("" YouTube)
    pub voice: String,
    pub slide_left: u8,
    pub slide_right: u8,
    pub jump: u32,
    pub sub_files: bool,
    pub site: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            key: String::new(),
            use_api: false,
            topic: 0,
            region: "US".into(),
            safe: true,
            start_tab: 0,
            thumbs: true,
            audio_only: false,
            background: false,
            floating: true,
            dearrow: true,
            dislikes: true,
            sponsorblock: true,
            quality: 0,
            speed: 1.0,
            subs: String::new(),
            voice: String::new(),
            slide_left: 0,
            slide_right: 1,
            jump: 10,
            sub_files: false,
            site: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Saved {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub channel_id: String,
    pub thumb: String,
    pub duration: u32,
    /// when the title and picture came from the service (unix seconds)
    pub saved: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Sub {
    pub id: String,
    pub name: String,
    pub avatar: String,
    pub group: String,
    pub saved: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct List {
    pub name: String,
    pub videos: Vec<Saved>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Watched {
    pub video: Saved,
    pub at: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Library {
    pub settings: Settings,
    pub subs: Vec<Sub>,
    pub later: Vec<Saved>,
    pub lists: Vec<List>,
    pub history: Vec<Watched>,
    pub searches: Vec<String>,
    pub filters: Filters,
    /// FORK ONLY: videos saved on the phone by yt-dlp
    pub downloads: Vec<Download>,
}

/// FORK ONLY: a video (or its sound) in a file on the phone
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Download {
    #[serde(flatten)]
    pub v: Saved,
    pub path: String,
    pub audio: bool,
}

impl Saved {
    pub fn of(v: &Video, now: u64) -> Saved {
        Saved {
            id: v.id.clone(),
            title: v.title.clone(),
            channel: v.channel.clone(),
            channel_id: v.channel_id.clone(),
            thumb: v.thumb.clone(),
            duration: v.duration,
            saved: now,
        }
    }

    pub fn video(&self) -> Video {
        Video {
            id: self.id.clone(),
            title: self.title.clone(),
            channel: self.channel.clone(),
            channel_id: self.channel_id.clone(),
            thumb: self.thumb.clone(),
            duration: self.duration,
            ..Video::default()
        }
    }
}

/// $XDG_DATA_HOME/cheip-rspipe, or ~/.local/share/cheip-rspipe (named like Cheip OS' other
/// apps: the shell keeps apps from the Store out of it)
pub fn dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("cheip-rspipe")
}

impl Library {
    /// A file that cannot be read is kept aside (library.json.broken), not lost
    pub fn load() -> Library {
        let path = dir().join("library.json");
        match std::fs::read_to_string(&path) {
            Ok(t) => serde_json::from_str(&t).unwrap_or_else(|_| {
                let _ = std::fs::rename(&path, path.with_extension("json.broken"));
                Library::default()
            }),
            Err(_) => Library::default(),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Written next to the old file, then moved over it: a crash leaves the old
    /// file or the new one, never half of one. Only the user can read it (the key)
    pub fn write(json: &str) -> std::io::Result<()> {
        Self::write_in(&dir(), json)
    }

    fn write_in(d: &std::path::Path, json: &str) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::create_dir_all(d)?;
        let tmp = d.join("library.json.new");
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, d.join("library.json"))
    }

    pub fn watched(&mut self, v: &Video, now: u64) {
        self.history.retain(|w| w.video.id != v.id);
        self.history.insert(0, Watched { video: Saved::of(v, now), at: now });
        self.history.truncate(MAX_HISTORY);
    }

    pub fn searched(&mut self, q: &str) {
        let q = q.trim();
        if q.is_empty() {
            return;
        }
        self.searches.retain(|s| !s.eq_ignore_ascii_case(q));
        self.searches.insert(0, q.to_string());
        self.searches.truncate(MAX_SEARCHES);
    }

    /// true: now subscribed
    pub fn toggle_sub(&mut self, c: &Channel, now: u64) -> bool {
        if let Some(i) = self.subs.iter().position(|s| s.id == c.id) {
            self.subs.remove(i);
            return false;
        }
        self.subs.push(Sub { id: c.id.clone(), name: c.name.clone(), avatar: c.avatar.clone(), group: String::new(), saved: now });
        self.subs.sort_by_key(|s| s.name.to_lowercase());
        true
    }

    pub fn groups(&self) -> Vec<String> {
        let mut g: Vec<String> = self.subs.iter().map(|s| s.group.clone()).filter(|g| !g.is_empty()).collect();
        g.sort_by_key(|x| x.to_lowercase());
        g.dedup();
        g
    }

    pub fn in_later(&self, id: &str) -> bool {
        self.later.iter().any(|s| s.id == id)
    }

    /// true: now in "Watch later"
    pub fn toggle_later(&mut self, v: &Video, now: u64) -> bool {
        if let Some(i) = self.later.iter().position(|s| s.id == v.id) {
            self.later.remove(i);
            return false;
        }
        self.later.insert(0, Saved::of(v, now));
        true
    }

    /// Video and channel ids whose titles and pictures are older than YouTube allows
    pub fn stale(&self, now: u64) -> (Vec<String>, Vec<String>) {
        let old = |t: u64| now.saturating_sub(t) > KEEP_SECS;
        let mut vids: Vec<String> = self
            .later
            .iter()
            .chain(self.lists.iter().flat_map(|l| &l.videos))
            .chain(self.history.iter().map(|w| &w.video))
            .filter(|s| old(s.saved))
            .map(|s| s.id.clone())
            .collect();
        vids.sort();
        vids.dedup();
        let chans = self.subs.iter().filter(|s| old(s.saved)).map(|s| s.id.clone()).collect();
        (vids, chans)
    }

    /// Fresh titles and pictures for the ids `stale` gave; a video the service
    /// no longer has keeps only its id
    pub fn refresh(&mut self, vids: &[String], fresh: &[Video], chans: &[String], fresh_chans: &[Channel], now: u64) {
        let update = |s: &mut Saved| {
            if !vids.contains(&s.id) {
                return;
            }
            match fresh.iter().find(|v| v.id == s.id) {
                Some(v) => *s = Saved::of(v, now),
                None => {
                    s.title.clear();
                    s.channel.clear();
                    s.thumb.clear();
                    s.saved = now;
                }
            }
        };
        self.later.iter_mut().for_each(update);
        self.lists.iter_mut().flat_map(|l| l.videos.iter_mut()).for_each(update);
        self.history.iter_mut().map(|w| &mut w.video).for_each(update);
        for s in self.subs.iter_mut().filter(|s| chans.contains(&s.id)) {
            if let Some(c) = fresh_chans.iter().find(|c| c.id == s.id) {
                s.name = c.name.clone();
                s.avatar = c.avatar.clone();
            }
            s.saved = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(id: &str) -> Video {
        Video { id: id.into(), title: format!("title {id}"), channel: "c".into(), ..Video::default() }
    }

    #[test]
    fn round_trip_and_defaults() {
        let mut lib = Library::default();
        lib.settings.key = "k".into();
        lib.toggle_later(&v("a"), 10);
        lib.lists.push(List { name: "Music".into(), videos: vec![Saved::of(&v("b"), 10)] });
        let back: Library = serde_json::from_str(&lib.to_json()).unwrap();
        assert_eq!(back, lib);
        // an old or partial file still loads, missing parts take their defaults
        let partial: Library = serde_json::from_str(r#"{"settings":{"key":"x"}}"#).unwrap();
        assert_eq!(partial.settings.region, "US");
        assert!(partial.settings.thumbs);
    }

    #[test]
    fn history_and_searches_stay_short_and_unique() {
        let mut lib = Library::default();
        lib.watched(&v("a"), 1);
        lib.watched(&v("b"), 2);
        lib.watched(&v("a"), 3);
        assert_eq!(lib.history.iter().map(|w| w.video.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(lib.history[0].at, 3);
        for i in 0..60 {
            lib.searched(&format!("q{i}"));
        }
        lib.searched("Q59");
        assert_eq!(lib.searches.len(), MAX_SEARCHES);
        assert_eq!(lib.searches[0], "Q59");
        assert_eq!(lib.searches.iter().filter(|s| s.eq_ignore_ascii_case("q59")).count(), 1);
    }

    #[test]
    fn subscriptions_toggle_and_group() {
        let mut lib = Library::default();
        let c = Channel { id: "UC1".into(), name: "Zed".into(), ..Channel::default() };
        assert!(lib.toggle_sub(&c, 1));
        assert!(lib.toggle_sub(&Channel { id: "UC2".into(), name: "alpha".into(), ..Channel::default() }, 1));
        assert_eq!(lib.subs[0].name, "alpha");
        lib.subs[1].group = "Music".into();
        assert_eq!(lib.groups(), ["Music"]);
        assert!(!lib.toggle_sub(&c, 2));
        assert!(!lib.subs.iter().any(|s| s.id == "UC1"));
    }

    #[test]
    fn stale_entries_are_refreshed_or_emptied() {
        let mut lib = Library::default();
        lib.toggle_later(&v("old"), 0);
        lib.toggle_later(&v("gone"), 0);
        lib.toggle_later(&v("new"), KEEP_SECS);
        lib.subs.push(Sub { id: "UC1".into(), name: "n".into(), saved: 0, ..Sub::default() });
        let now = KEEP_SECS + 10;
        let (vids, chans) = lib.stale(now);
        assert_eq!(vids, ["gone", "old"]);
        assert_eq!(chans, ["UC1"]);
        let mut fresh = v("old");
        fresh.title = "renamed".into();
        lib.refresh(&vids, &[fresh], &chans, &[Channel { id: "UC1".into(), name: "N2".into(), ..Channel::default() }], now);
        let t = |id: &str| lib.later.iter().find(|s| s.id == id).unwrap().title.clone();
        assert_eq!(t("old"), "renamed");
        assert_eq!(t("gone"), "");
        assert_eq!(t("new"), "title new");
        assert_eq!(lib.subs[0].name, "N2");
        assert!(lib.stale(now).0.is_empty());
    }

    #[test]
    fn write_is_private() {
        use std::os::unix::fs::PermissionsExt;
        // its own folder: no environment changed under the other tests
        let d = std::env::temp_dir().join(format!("rspipe-test-{}", std::process::id()));
        Library::write_in(&d, "{}").unwrap();
        let meta = std::fs::metadata(d.join("library.json")).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&d);
    }
}
