//! FORK ONLY: sites other than YouTube, through yt-dlp: the plugins. A
//! plugin is a small file in RSPipe's folder, sites/<any name>.json:
//!   {"name": "NicoNico", "search": "nicosearch", "full": false}
//! "search" is yt-dlp's search keyword for the site; "full" looks each
//! result up (slower) for sites whose lists leave out the titles. SoundCloud
//! is built in. A site's videos, channels and playlists are known by their
//! pages' addresses, which is how they keep apart from YouTube's.

use super::service::{Channel, Comment, Error, Item, Kind, Order, Page, Playlist, Service, Video};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Plugin {
    pub name: String,
    pub search: String,
    #[serde(default)]
    pub full: bool,
}

/// The built-in sites, then the plugins' files in name order (a file that
/// doesn't read as one is left out)
pub fn plugins() -> Vec<Plugin> {
    let mut all = vec![Plugin { name: "SoundCloud".into(), search: "scsearch".into(), full: false }];
    let mut files: Vec<_> = std::fs::read_dir(super::library::dir().join("sites"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    for f in files {
        let Some(p) = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str::<Plugin>(&t).ok()) else { continue };
        if valid(&p) && !all.iter().any(|a| a.name == p.name) {
            all.push(p);
        }
    }
    all
}

/// The keyword reaches yt-dlp's command line: letters and digits only
fn valid(p: &Plugin) -> bool {
    !p.name.trim().is_empty() && p.name.chars().count() <= 30 && !p.search.is_empty() && p.search.len() <= 30 && p.search.chars().all(|c| c.is_ascii_alphanumeric())
}

/// A site's address, not one of YouTube's ids
pub fn is_site(id: &str) -> bool {
    id.starts_with("https://") || id.starts_with("http://")
}

/// yt-dlp's JSON for an address or a search: seconds on a phone, so only
/// off the interface thread
fn ytdlp(args: &[&str]) -> Result<Value, Error> {
    let out = std::process::Command::new("timeout")
        .args(["90", "nice", "-n", "12", "yt-dlp", "--no-warnings", "-J"])
        .args(args)
        .output()
        .map_err(|e| Error::Site(e.to_string()))?;
    if !out.status.success() {
        return Err(Error::Site(super::stream::last_error(&out.stderr)));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| Error::Site(e.to_string()))
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// One video in yt-dlp's words (a list's short entry or a page's whole)
fn video(e: &Value) -> Option<Video> {
    let id = [&e["webpage_url"], &e["url"]].into_iter().filter_map(Value::as_str).find(|u| is_site(u))?;
    let day = s(&e["upload_date"]);
    let published = match e["timestamp"].as_f64() {
        Some(t) => super::ui::rfc3339(t as u64),
        None if day.len() == 8 && day.chars().all(|c| c.is_ascii_digit()) => format!("{}-{}-{}T00:00:00Z", &day[..4], &day[4..6], &day[6..]),
        None => String::new(),
    };
    let by = [&e["uploader"], &e["channel"], &e["creator"]].into_iter().map(s).find(|n| !n.is_empty()).unwrap_or_default();
    Some(Video {
        id: id.to_string(),
        title: Some(s(&e["title"])).filter(|t| !t.is_empty()).unwrap_or_else(|| id.to_string()),
        channel: by,
        channel_id: [&e["uploader_url"], &e["channel_url"]].into_iter().filter_map(Value::as_str).find(|u| is_site(u)).unwrap_or_default().to_string(),
        published,
        views: e["view_count"].as_u64(),
        likes: e["like_count"].as_u64(),
        duration: e["duration"].as_f64().unwrap_or(0.0) as u32,
        live: e["live_status"] == "is_live" || e["is_live"] == true,
        thumb: thumb(e),
        description: s(&e["description"]),
        ..Video::default()
    })
}

/// A picture up to 480 wide (some sites give the original, megabytes),
/// else the one yt-dlp names
fn thumb(e: &Value) -> String {
    let list = e["thumbnails"].as_array();
    list.into_iter()
        .flatten()
        .filter_map(|t| Some((t["width"].as_u64()?, t["url"].as_str()?)))
        .filter(|(w, _)| *w <= 480)
        .max_by_key(|(w, _)| *w)
        .map(|(_, u)| u.to_string())
        .or_else(|| e["thumbnail"].as_str().map(String::from))
        .or_else(|| list.and_then(|l| l.last())?["url"].as_str().map(String::from))
        .filter(|u| u.starts_with("https://"))
        .unwrap_or_default()
}

const PAGE: usize = 20;

/// Every site, through yt-dlp; `search` is the one the search page asks
pub struct Sites {
    pub search: Option<Plugin>,
}

impl Sites {
    /// A list's videos (a search, a channel's page, a playlist) from the
    /// place `page` names (yt-dlp has no pages: 1, 21, 41...), and its title
    fn list(&self, what: &str, page: Option<&str>, full: bool) -> Result<(Page<Video>, String), Error> {
        let from = page.and_then(|p| p.parse::<usize>().ok()).unwrap_or(1);
        let items = format!("{from}:{}", from + PAGE - 1);
        let mut args = vec!["-I", &items];
        if !full {
            args.push("--flat-playlist");
        }
        args.push(what);
        let d = ytdlp(&args)?;
        let videos: Vec<Video> = d["entries"].as_array().into_iter().flatten().filter_map(video).collect();
        let next = (videos.len() == PAGE).then(|| (from + PAGE).to_string());
        Ok((Page { items: videos, next }, s(&d["title"])))
    }
}

/// What reaches yt-dlp as an address
fn ok(id: &str) -> Result<(), Error> {
    if super::stream::playable(id) && is_site(id) { Ok(()) } else { Err(Error::NotFound) }
}

impl Service for Sites {
    fn name(&self) -> &'static str {
        "yt-dlp"
    }

    fn trending(&self, _: &str, _: usize, _: Option<&str>) -> Result<Page<Video>, Error> {
        Ok(Page { items: Vec::new(), next: None })
    }

    /// Videos only, in the site's order
    fn search(&self, q: &str, kind: Kind, _: Order, _: bool, page: Option<&str>) -> Result<Page<Item>, Error> {
        let Some(p) = &self.search else { return Err(Error::NotFound) };
        if matches!(kind, Kind::Channels | Kind::Playlists) {
            return Ok(Page { items: Vec::new(), next: None });
        }
        let last = page.and_then(|p| p.parse::<usize>().ok()).unwrap_or(1) + PAGE - 1;
        let (r, _) = self.list(&format!("{}{last}:{}", p.search, q.trim()), page, p.full)?;
        Ok(Page { items: r.items.into_iter().map(Item::Video).collect(), next: r.next })
    }

    /// One look-up each (seconds); one that fails is left out
    fn videos(&self, ids: &[String]) -> Result<Vec<Video>, Error> {
        Ok(ids.iter().filter(|id| ok(id).is_ok()).filter_map(|id| video(&ytdlp(&["--no-playlist", id]).ok()?)).collect())
    }

    fn comments(&self, _: &str, _: Option<&str>) -> Result<Page<Comment>, Error> {
        Err(Error::OnlyYouTube)
    }

    /// Nothing more than the video already says (its name): one look-up less
    fn channels(&self, _: &[String]) -> Result<Vec<Channel>, Error> {
        Ok(Vec::new())
    }

    fn channel_videos(&self, channel: &str, page: Option<&str>) -> Result<Page<Video>, Error> {
        ok(channel)?;
        let (mut p, title) = self.list(channel, page, false)?;
        // SoundCloud names an artist's list "Name (All)"
        let name = title.trim_end_matches(" (All)").to_string();
        for v in p.items.iter_mut().filter(|v| v.channel.is_empty()) {
            v.channel = name.clone();
            v.channel_id = channel.to_string();
        }
        Ok(p)
    }

    fn channel_playlists(&self, _: &str, _: Option<&str>) -> Result<Page<Playlist>, Error> {
        Ok(Page { items: Vec::new(), next: None })
    }

    fn playlist(&self, id: &str, page: Option<&str>) -> Result<Page<Video>, Error> {
        ok(id)?;
        Ok(self.list(id, page, false)?.0)
    }

    fn watch_url(&self, v: &Video) -> String {
        v.id.clone()
    }

    fn share_url(&self, v: &Video) -> String {
        v.id.clone()
    }

    fn fill(&self, _: &mut [Video]) {}
}

/// YouTube (the API or its web pages) and the sites together: each video,
/// channel and playlist goes to the one it comes from; a search to the site
/// chosen, else to YouTube
pub struct Mixed {
    pub yt: Arc<dyn Service>,
    pub web: Sites,
}

impl Mixed {
    fn by(&self, id: &str) -> &dyn Service {
        if is_site(id) { &self.web } else { &*self.yt }
    }

    /// YouTube's ids to YouTube, the sites' addresses to yt-dlp, the answers together
    fn split<T>(&self, ids: &[String], ask: impl Fn(&dyn Service, &[String]) -> Result<Vec<T>, Error>) -> Result<Vec<T>, Error> {
        let (web, yt): (Vec<String>, Vec<String>) = ids.iter().cloned().partition(|id| is_site(id));
        let mut out = if yt.is_empty() { Vec::new() } else { ask(&*self.yt, &yt)? };
        if !web.is_empty() {
            out.extend(ask(&self.web, &web)?);
        }
        Ok(out)
    }
}

impl Service for Mixed {
    fn name(&self) -> &'static str {
        self.yt.name()
    }
    fn trending(&self, region: &str, topic: usize, page: Option<&str>) -> Result<Page<Video>, Error> {
        self.yt.trending(region, topic, page)
    }
    fn search(&self, q: &str, kind: Kind, order: Order, safe: bool, page: Option<&str>) -> Result<Page<Item>, Error> {
        if self.web.search.is_some() { self.web.search(q, kind, order, safe, page) } else { self.yt.search(q, kind, order, safe, page) }
    }
    fn videos(&self, ids: &[String]) -> Result<Vec<Video>, Error> {
        self.split(ids, |s, ids| s.videos(ids))
    }
    fn comments(&self, video: &str, page: Option<&str>) -> Result<Page<Comment>, Error> {
        self.by(video).comments(video, page)
    }
    fn channels(&self, ids: &[String]) -> Result<Vec<Channel>, Error> {
        self.split(ids, |s, ids| s.channels(ids))
    }
    fn channel_videos(&self, channel: &str, page: Option<&str>) -> Result<Page<Video>, Error> {
        self.by(channel).channel_videos(channel, page)
    }
    fn channel_playlists(&self, channel: &str, page: Option<&str>) -> Result<Page<Playlist>, Error> {
        self.by(channel).channel_playlists(channel, page)
    }
    fn playlist(&self, id: &str, page: Option<&str>) -> Result<Page<Video>, Error> {
        self.by(id).playlist(id, page)
    }
    fn watch_url(&self, v: &Video) -> String {
        self.by(&v.id).watch_url(v)
    }
    fn share_url(&self, v: &Video) -> String {
        self.by(&v.id).share_url(v)
    }
    fn related(&self, video: &str) -> Vec<Video> {
        self.by(video).related(video)
    }
    /// YouTube's videos only: the sites' lists already give what they have
    fn fill(&self, list: &mut [Video]) {
        let mut yt: Vec<Video> = list.iter().filter(|v| !is_site(&v.id)).cloned().collect();
        self.yt.fill(&mut yt);
        for v in list.iter_mut() {
            if let Some(f) = yt.iter().find(|f| f.id == v.id) {
                *v = f.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_and_entries() {
        let ok = |j: &str| serde_json::from_str::<Plugin>(j).ok().filter(valid);
        assert_eq!(ok(r#"{"name": "NicoNico", "search": "nicosearch"}"#), Some(Plugin { name: "NicoNico".into(), search: "nicosearch".into(), full: false }));
        assert!(ok(r#"{"name": "x", "search": "--exec rm"}"#).is_none(), "no option reaches yt-dlp");
        assert!(ok(r#"{"name": " ", "search": "scsearch"}"#).is_none());
        assert!(ok(r#"{"search": "scsearch"}"#).is_none());
        assert_eq!(plugins()[0].name, "SoundCloud");
        // a SoundCloud search's entry, as yt-dlp lists it
        let e = serde_json::json!({
            "url": "https://api.soundcloud.com/tracks/1", "webpage_url": "https://soundcloud.com/a/song",
            "title": "Song", "uploader": "Artist", "uploader_url": "https://soundcloud.com/a",
            "duration": 258.6, "view_count": 223674, "timestamp": 1592058908,
            "thumbnails": [{"url": "https://i/mini.jpg", "width": 16}, {"url": "https://i/t300.jpg", "width": 300}, {"url": "https://i/orig.jpg"}]
        });
        let v = video(&e).unwrap();
        assert_eq!((v.id.as_str(), v.title.as_str(), v.channel.as_str(), v.channel_id.as_str()), ("https://soundcloud.com/a/song", "Song", "Artist", "https://soundcloud.com/a"));
        assert_eq!((v.duration, v.views, v.thumb.as_str()), (258, Some(223674), "https://i/t300.jpg"));
        assert!(v.published.starts_with("2020-06-1"), "{}", v.published);
        let bare = video(&serde_json::json!({"url": "http://www.bilibili.com/video/av1", "upload_date": "20240102"})).unwrap();
        assert_eq!((bare.title.as_str(), bare.published.as_str()), ("http://www.bilibili.com/video/av1", "2024-01-02T00:00:00Z"));
        assert!(video(&serde_json::json!({"id": "x", "title": "no address"})).is_none());
        assert!(is_site("https://soundcloud.com/a") && !is_site("dQw4w9WgXcQ") && !is_site("UCabc"));
    }
}
