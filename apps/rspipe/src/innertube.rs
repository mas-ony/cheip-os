//! FORK ONLY: YouTube read the way its own web pages read it (InnerTube),
//! with no API key. This is not YouTube's public API: it can change without
//! notice. Pages are asked for in English, so "7 hours ago" can be read back.

use super::service::{Channel, Comment, Error, Item, Kind, Order, Page, Playlist, Service, Video};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const API: &str = "https://www.youtube.com/youtubei/v1/";
/// the web pages' version when today's can't be looked up
const VERSION: &str = "2.20261221.00.00";
/// YouTube's own pages for the Trending topics: Music, Gaming, News, Sports, Live
/// (it closed its Trending page in 2025)
const TOPICS: [(&str, &str); 5] = [
    ("UC-9-kyTW8ZkZNDHQJ6FgpwQ", ""),
    ("UCOpNcN46UbXVtpKMrmU4Abg", "Egh0cmVuZGluZw=="),
    ("UCYfdidRxbB8Qhf0Nx7ioOYw", ""),
    ("UCEgdi0XIXXZ-qJOFPf4JSKw", ""),
    ("UC4R8DWoMoI7CAwX8_LjQHig", "EgdsaXZldGFikgEDCKEK"),
];
/// the search filters, by kind (all, videos, channels, playlists) and order (relevance, newest, most viewed)
const FILTERS: [[&str; 3]; 4] = [
    ["", "CAI=", "CAM="],
    ["EgIQAQ==", "CAISAhAB", "CAMSAhAB"],
    ["EgIQAg==", "CAISAhAC", "CAMSAhAC"],
    ["EgIQAw==", "CAISAhAD", "CAMSAhAD"],
];
const VIDEOS_TAB: &str = "EgZ2aWRlb3PyBgQKAjoA";
const PLAYLISTS_TAB: &str = "EglwbGF5bGlzdHPyBgQKAkIA";

pub struct InnerTube {
    agent: ureq::Agent,
    version: OnceLock<String>,
    /// channel names, for a channel's later pages, which leave them out
    names: Mutex<HashMap<String, String>>,
    /// where the comments of the video read last start, found on its page
    comments: Mutex<(String, Option<String>)>,
    /// the videos beside the one read last
    related: Mutex<(String, Vec<Video>)>,
}

impl Default for InnerTube {
    fn default() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            .user_agent("Mozilla/5.0 (X11; Linux aarch64; rv:128.0) Gecko/20100101 Firefox/128.0")
            .build();
        InnerTube { agent, version: OnceLock::new(), names: Mutex::default(), comments: Mutex::default(), related: Mutex::default() }
    }
}

impl InnerTube {
    fn call(&self, what: &str, mut body: Value) -> Result<Value, Error> {
        let version = self.version.get_or_init(|| self.today());
        let client = &mut body["context"]["client"];
        client["clientName"] = "WEB".into();
        client["clientVersion"] = version.as_str().into();
        client["hl"] = "en".into();
        match self.agent.post(&format!("{API}{what}?prettyPrint=false")).send_json(body) {
            Ok(r) => r.into_json().map_err(|e| Error::Other(e.to_string())),
            Err(ureq::Error::Status(404, _)) => Err(Error::NotFound),
            Err(ureq::Error::Status(code, _)) => Err(Error::Other(code.to_string())),
            Err(e) => Err(Error::Network(e.to_string())),
        }
    }

    /// today's version of the web pages, from a small file they load
    fn today(&self) -> String {
        let page = self.agent.get("https://www.youtube.com/sw.js_data").call().ok().and_then(|r| r.into_string().ok()).unwrap_or_default();
        let re = regex::Regex::new(r"2\.20\d{6}\.\d{2}\.\d{2}").expect("pattern");
        re.find(&page).map_or(VERSION, |m| m.as_str()).to_string()
    }

    /// a video's own page: all but its length, and where its comments start
    fn watch(&self, id: &str) -> Result<Video, Error> {
        let d = self.call("next", json!({ "videoId": id }))?;
        let c = &d["contents"];
        let p = first(c, "videoPrimaryInfoRenderer");
        if p.is_null() {
            return Err(Error::NotFound);
        }
        let more = first(c, "videoSecondaryInfoRenderer");
        let owner = &more["owner"]["videoOwnerRenderer"];
        let counter = first(p, "videoViewCountRenderer");
        let mut buttons = Vec::new();
        all(p, "buttonViewModel", &mut buttons);
        let likes = buttons.iter().find(|b| s(&b["accessibilityText"]).starts_with("like this video")).and_then(|b| count(&s(&b["title"])));
        let mut sections = Vec::new();
        all(c, "itemSectionRenderer", &mut sections);
        let mut next = None;
        if let Some(x) = sections.iter().find(|x| x["sectionIdentifier"] == "comment-item-section") {
            collect(x, &mut Vec::new(), &mut next);
        }
        *self.comments.lock().unwrap_or_else(|e| e.into_inner()) = (id.to_string(), next);
        let side = &first(c, "secondaryResults")["secondaryResults"];
        *self.related.lock().unwrap_or_else(|e| e.into_inner()) = (id.to_string(), only_videos(page_of(side).0));
        Ok(Video {
            id: id.to_string(),
            title: text(&p["title"]),
            channel: text(&owner["title"]),
            channel_id: link(&owner["title"]),
            published: when(&text(&p["relativeDateText"])),
            views: counter["originalViewCount"].as_str().and_then(|v| v.parse().ok()),
            likes,
            live: counter["isLive"].as_bool().unwrap_or(false),
            thumb: format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"),
            description: s(&more["attributedDescription"]["content"]),
            ..Video::default()
        })
    }

    /// a tab of a channel's page, or its next page, with the channel's name
    fn tab(&self, channel: &str, params: &str, page: Option<&str>) -> Result<(Vec<Item>, Option<String>, String), Error> {
        let body = match page {
            Some(t) => json!({ "continuation": t }),
            None => json!({ "browseId": channel, "params": params }),
        };
        let d = self.call("browse", body)?;
        let mut names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = d["metadata"]["channelMetadataRenderer"]["title"].as_str() {
            names.insert(channel.to_string(), n.to_string());
        }
        let name = names.get(channel).cloned().unwrap_or_default();
        drop(names);
        let (items, next) = page_of(&d);
        Ok((items, next, name))
    }
}

impl Service for InnerTube {
    fn name(&self) -> &'static str {
        "YouTube"
    }

    fn trending(&self, region: &str, topic: usize, page: Option<&str>) -> Result<Page<Video>, Error> {
        let (id, params) = TOPICS[topic.min(TOPICS.len() - 1)];
        let mut body = match page {
            Some(t) => json!({ "continuation": t }),
            None => json!({ "browseId": id, "params": params }),
        };
        body["context"]["client"]["gl"] = region.into();
        let (items, next) = page_of(&self.call("browse", body)?);
        // the same video can be on several shelves
        let mut seen = HashSet::new();
        Ok(Page { items: only_videos(items).into_iter().filter(|v| seen.insert(v.id.clone())).collect(), next })
    }

    fn search(&self, q: &str, kind: Kind, order: Order, safe: bool, page: Option<&str>) -> Result<Page<Item>, Error> {
        let mut body = match page {
            Some(t) => json!({ "continuation": t }),
            None => json!({ "query": q, "params": FILTERS[kind as usize][order as usize] }),
        };
        body["context"]["user"]["enableSafetyMode"] = safe.into();
        let (items, next) = page_of(&self.call("search", body)?);
        Ok(Page { items, next })
    }

    fn videos(&self, ids: &[String]) -> Result<Vec<Video>, Error> {
        // one page each; as with the API, a video that is gone is left out
        let mut out = Vec::new();
        for id in ids {
            match self.watch(id) {
                Ok(v) => out.push(v),
                Err(Error::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }

    fn comments(&self, video: &str, page: Option<&str>) -> Result<Page<Comment>, Error> {
        let token = match page {
            Some(t) => Some(t.to_string()),
            None => {
                let known = { self.comments.lock().unwrap_or_else(|e| e.into_inner()).clone() };
                if known.0 == video {
                    known.1
                } else {
                    self.watch(video)?;
                    self.comments.lock().unwrap_or_else(|e| e.into_inner()).1.clone()
                }
            }
        };
        let d = self.call("next", json!({ "continuation": token.ok_or(Error::CommentsOff)? }))?;
        Ok(comment_page(&d))
    }

    fn channels(&self, ids: &[String]) -> Result<Vec<Channel>, Error> {
        ids.iter()
            .filter(|id| !id.is_empty())
            .map(|id| {
                let c = channel_page(&self.call("browse", json!({ "browseId": id }))?, id);
                self.names.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), c.name.clone());
                Ok(c)
            })
            .collect()
    }

    fn channel_videos(&self, channel: &str, page: Option<&str>) -> Result<Page<Video>, Error> {
        let (items, next, name) = self.tab(channel, VIDEOS_TAB, page)?;
        let mine = |mut v: Video| {
            if v.channel_id.is_empty() {
                v.channel = name.clone();
                v.channel_id = channel.to_string();
            }
            v
        };
        Ok(Page { items: only_videos(items).into_iter().map(mine).collect(), next })
    }

    fn channel_playlists(&self, channel: &str, page: Option<&str>) -> Result<Page<Playlist>, Error> {
        let (items, next, name) = self.tab(channel, PLAYLISTS_TAB, page)?;
        let items = items
            .into_iter()
            .filter_map(|i| match i {
                // on its own tab a playlist's byline says just "Playlist"
                Item::Playlist(mut p) => {
                    p.channel = name.clone();
                    Some(p)
                }
                _ => None,
            })
            .collect();
        Ok(Page { items, next })
    }

    fn playlist(&self, id: &str, page: Option<&str>) -> Result<Page<Video>, Error> {
        let body = match page {
            Some(t) => json!({ "continuation": t }),
            None => json!({ "browseId": format!("VL{id}") }),
        };
        let (items, next) = page_of(&self.call("browse", body)?);
        Ok(Page { items: only_videos(items), next })
    }

    fn watch_url(&self, v: &Video) -> String {
        format!("https://www.youtube.com/watch?v={}", v.id)
    }

    fn share_url(&self, v: &Video) -> String {
        self.watch_url(v)
    }

    fn related(&self, video: &str) -> Vec<Video> {
        let r = self.related.lock().unwrap_or_else(|e| e.into_inner());
        if r.0 == video { r.1.clone() } else { Vec::new() }
    }

    // the lists already give lengths and views; a video's page costs a request each
    fn fill(&self, _: &mut [Video]) {}
}

/// every video, channel and playlist on a page, in order, and its next page
fn page_of(d: &Value) -> (Vec<Item>, Option<String>) {
    let (mut items, mut next) = (Vec::new(), None);
    collect(d, &mut items, &mut next);
    (items, next)
}

/// walks a page; side panels, replies, suggestions and headers are left out
fn collect(v: &Value, items: &mut Vec<Item>, next: &mut Option<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                match k.as_str() {
                    "engagementPanels" | "engagementPanel" | "replies" | "secondaryResults" | "header" | "frameworkUpdates" => {}
                    "videoRenderer" | "gridVideoRenderer" => items.extend(video(x).map(Item::Video)),
                    "shortsLockupViewModel" => items.extend(short(x).map(Item::Video)),
                    "lockupViewModel" => items.extend(lockup(x)),
                    "channelRenderer" => items.push(Item::Channel(channel(x))),
                    "continuationItemRenderer" => {
                        if let Some(t) = x["continuationEndpoint"]["continuationCommand"]["token"].as_str() {
                            *next = Some(t.to_string());
                        }
                    }
                    _ => collect(x, items, next),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect(x, items, next)),
        _ => {}
    }
}

fn only_videos(items: Vec<Item>) -> Vec<Video> {
    items.into_iter().filter_map(|i| if let Item::Video(v) = i { Some(v) } else { None }).collect()
}

/// every value under `key`, anywhere inside v (not inside each other)
fn all<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if k == key {
                    out.push(x);
                } else {
                    all(x, key, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| all(x, key, out)),
        _ => {}
    }
}

fn first<'a>(v: &'a Value, key: &str) -> &'a Value {
    let mut out = Vec::new();
    all(v, key, &mut out);
    out.first().copied().unwrap_or(&Value::Null)
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// a text the way YouTube writes it: plain, in runs, or in a view model
fn text(v: &Value) -> String {
    match v["simpleText"].as_str().or(v["content"].as_str()) {
        Some(t) => t.to_string(),
        None => v["runs"].as_array().map(|r| r.iter().filter_map(|x| x["text"].as_str()).collect()).unwrap_or_default(),
    }
}

/// the channel a text in runs links to
fn link(v: &Value) -> String {
    s(&v["runs"][0]["navigationEndpoint"]["browseEndpoint"]["browseId"])
}

/// the first picture at least 320 pixels wide, or the largest
fn pic(list: &Value) -> String {
    let l = list.as_array().map(Vec::as_slice).unwrap_or_default();
    let p = l.iter().find(|t| t["width"].as_u64().unwrap_or(0) >= 320).or(l.last());
    let u = p.and_then(|t| t["url"].as_str()).unwrap_or("");
    if u.starts_with("//") { format!("https:{u}") } else { u.to_string() }
}

/// "9,619 views", "4.2M views", "No views", "1.5K"
fn count(t: &str) -> Option<u64> {
    let t = t.trim();
    if t.starts_with("No ") {
        return Some(0);
    }
    let end = t.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',')).unwrap_or(t.len());
    let n: f64 = t[..end].replace(',', "").parse().ok()?;
    let times = match t[end..].chars().next() {
        Some('K') => 1e3,
        Some('M') => 1e6,
        Some('B') => 1e9,
        _ => 1.0,
    };
    Some((n * times).round() as u64)
}

/// "2:06", "1:02:03" as seconds; 0 for anything else ("LIVE")
fn clock(t: &str) -> u32 {
    t.trim().split(':').try_fold(0u32, |acc, p| p.parse::<u32>().ok().map(|n| acc * 60 + n)).unwrap_or(0)
}

/// "7 hours ago", "Streamed 2 days ago", "9mo ago" as an RFC 3339 time
/// shortcut: a month is 30 days and a year 365, close enough to sort and say "x ago"
fn when(t: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(\d+)\s*(mo|mi|[smhdwy])").expect("pattern"));
    let Some(c) = re.captures(t) else { return String::new() };
    let n: u64 = c[1].parse().unwrap_or(0);
    let unit = match &c[2] {
        "s" => 1,
        "m" | "mi" => 60,
        "h" => 3600,
        "d" => 86400,
        "w" => 7 * 86400,
        "mo" => 30 * 86400,
        _ => 365 * 86400,
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    super::ui::rfc3339(now.saturating_sub(n * unit))
}

/// a video in a list (search, Trending, the older pages)
fn video(r: &Value) -> Option<Video> {
    let id = r["videoId"].as_str()?;
    let by = [&r["ownerText"], &r["longBylineText"], &r["shortBylineText"]].into_iter().find(|b| b.is_object()).unwrap_or(&Value::Null);
    let overlay = first(&r["thumbnailOverlays"], "thumbnailOverlayTimeStatusRenderer");
    let length = if r["lengthText"].is_object() { text(&r["lengthText"]) } else { text(&overlay["text"]) };
    let views = text(&r["viewCountText"]);
    Some(Video {
        id: id.to_string(),
        title: text(&r["title"]),
        channel: text(by),
        channel_id: link(by),
        published: when(&text(&r["publishedTimeText"])),
        // a live video counts who is watching instead
        views: if views.contains("view") { count(&views) } else { None },
        duration: clock(&length),
        live: overlay["style"] == "LIVE",
        thumb: pic(&r["thumbnail"]["thumbnails"]),
        description: text(first(&r["detailedMetadataSnippets"], "snippetText")),
        ..Video::default()
    })
}

/// a Short in a list
fn short(r: &Value) -> Option<Video> {
    let id = r["onTap"]["innertubeCommand"]["reelWatchEndpoint"]["videoId"].as_str()?;
    let m = &r["overlayMetadata"];
    // "4.2M views · 9mo ago"
    let line = text(&m["secondRow"]["metadataParts"][0]["text"]);
    Some(Video {
        id: id.to_string(),
        title: text(&m["primaryText"]),
        published: when(&line),
        views: count(&line),
        thumb: pic(first(&r["thumbnail"], "sources")),
        short: true,
        ..Video::default()
    })
}

/// a video or a playlist in the newer kind of list
fn lockup(l: &Value) -> Option<Item> {
    let id = s(&l["contentId"]);
    let meta = &l["metadata"]["lockupMetadataViewModel"];
    let mut rows = Vec::new();
    all(&meta["metadata"], "metadataParts", &mut rows);
    let parts: Vec<&Value> = rows.iter().flat_map(|r| r.as_array().into_iter().flatten()).map(|p| &p["text"]).collect();
    let words: Vec<String> = parts.iter().map(|p| text(p)).collect();
    // the part that links to the channel; a video by several channels links only its picture
    let face = first(&meta["image"], "browseId").as_str().filter(|id| id.starts_with("UC"));
    let (channel, channel_id) = parts
        .iter()
        .find_map(|p| {
            let id = p["commandRuns"][0]["onTap"]["innertubeCommand"]["browseEndpoint"]["browseId"].as_str().filter(|id| id.starts_with("UC"))?;
            Some((text(p), id.to_string()))
        })
        .or_else(|| Some((words.first()?.clone(), face?.to_string())))
        .unwrap_or_default();
    let mut found = Vec::new();
    all(&l["contentImage"], "thumbnailBadgeViewModel", &mut found);
    let badges: Vec<String> = found.iter().map(|b| s(&b["text"])).collect();
    let thumb = pic(first(&l["contentImage"], "sources"));
    match l["contentType"].as_str()? {
        "LOCKUP_CONTENT_TYPE_VIDEO" => Some(Item::Video(Video {
            id,
            title: text(&meta["title"]),
            channel,
            channel_id,
            published: words.iter().find(|w| w.ends_with("ago")).map(|w| when(w)).unwrap_or_default(),
            // the related column writes "249M" alone
            views: words.iter().find(|w| w.contains("view") || (!w.is_empty() && w.chars().all(|c| c.is_ascii_digit() || ".KMB".contains(c)))).and_then(|w| count(w)),
            duration: badges.iter().map(|b| clock(b)).find(|d| *d > 0).unwrap_or(0),
            live: badges.iter().any(|b| b == "LIVE"),
            thumb,
            ..Video::default()
        })),
        // a mix is made for each viewer and can't be opened as a list
        "LOCKUP_CONTENT_TYPE_PLAYLIST" if !id.starts_with("RD") => Some(Item::Playlist(Playlist {
            id,
            title: text(&meta["title"]),
            channel,
            thumb,
            count: badges.iter().find(|b| b.contains("video")).and_then(|b| count(b)).map(|n| n as u32),
        })),
        _ => None,
    }
}

/// a channel in search results
fn channel(r: &Value) -> Channel {
    // the subscribers are on either line; the other has the @handle
    let subs = [text(&r["videoCountText"]), text(&r["subscriberCountText"])].into_iter().find(|t| t.contains("subscriber"));
    Channel {
        id: s(&r["channelId"]),
        name: text(&r["title"]),
        avatar: pic(&r["thumbnail"]["thumbnails"]),
        subscribers: subs.and_then(|t| count(&t)),
        videos: None,
        description: text(&r["descriptionSnippet"]),
    }
}

/// a channel's own page: its name, picture and counts
fn channel_page(d: &Value, id: &str) -> Channel {
    let m = &d["metadata"]["channelMetadataRenderer"];
    let mut rows = Vec::new();
    all(&d["header"], "metadataParts", &mut rows);
    let words: Vec<String> = rows.iter().flat_map(|r| r.as_array().into_iter().flatten()).map(|p| text(&p["text"])).collect();
    let find = |w: &str| words.iter().find(|t| t.contains(w)).and_then(|t| count(t));
    let small = pic(first(first(&d["header"], "decoratedAvatarViewModel"), "sources"));
    Channel {
        id: id.to_string(),
        name: s(&m["title"]),
        avatar: if small.is_empty() { pic(&m["avatar"]["thumbnails"]) } else { small },
        subscribers: find("subscriber"),
        videos: find("video"),
        description: s(&m["description"]),
    }
}

/// a page of comments: the list gives their order, the words are kept apart
fn comment_page(d: &Value) -> Page<Comment> {
    let mut found = Vec::new();
    all(&d["frameworkUpdates"], "commentEntityPayload", &mut found);
    let words: HashMap<&str, &Value> = found.iter().filter_map(|e| Some((e["key"].as_str()?, *e))).collect();
    let mut threads = Vec::new();
    all(&d["onResponseReceivedEndpoints"], "commentThreadRenderer", &mut threads);
    let items = threads
        .iter()
        .filter_map(|t| words.get(t["commentViewModel"]["commentViewModel"]["commentKey"].as_str()?))
        .map(|e| {
            let (p, a, t) = (&e["properties"], &e["author"], &e["toolbar"]);
            Comment {
                author: s(&a["displayName"]),
                author_id: s(&a["channelId"]),
                avatar: s(&a["avatarThumbnailUrl"]),
                text: s(&p["content"]["content"]),
                likes: count(&s(&t["likeCountNotliked"])).unwrap_or(0),
                published: when(&s(&p["publishedTime"])),
                replies: count(&s(&t["replyCount"])).unwrap_or(0) as u32,
            }
        })
        .collect();
    let mut next = None;
    collect(&d["onResponseReceivedEndpoints"], &mut Vec::new(), &mut next);
    Page { items, next }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_times() {
        assert_eq!(count("9,619 views"), Some(9619));
        assert_eq!(count("4.2M views"), Some(4_200_000));
        assert_eq!(count("1.5K"), Some(1500));
        assert_eq!(count("No views"), Some(0));
        assert_eq!(count(""), None);
        assert_eq!(clock("2:06"), 126);
        assert_eq!(clock("1:02:03"), 3723);
        assert_eq!(clock("LIVE"), 0);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let ago = |t: &str| now - super::super::ui::unix(&when(t)).unwrap();
        assert!(ago("7 hours ago").abs_diff(7 * 3600) < 5);
        assert!(ago("Streamed 2 days ago").abs_diff(2 * 86400) < 5);
        assert!(ago("4.2M views · 9mo ago").abs_diff(9 * 30 * 86400) < 5);
        assert!(ago("3 minutes ago").abs_diff(180) < 5);
        assert_eq!(when("Dec 22, 2026"), "");
    }

    #[test]
    fn lists() {
        let d = json!({"contents": [
            {"videoRenderer": {"videoId": "aaaaaaaaaaa", "title": {"runs": [{"text": "A video"}]},
                "ownerText": {"runs": [{"text": "Chan", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCa"}}}]},
                "publishedTimeText": {"simpleText": "7 hours ago"}, "lengthText": {"simpleText": "2:06"},
                "viewCountText": {"simpleText": "9,619 views"},
                "thumbnail": {"thumbnails": [{"url": "https://i/s.jpg", "width": 168}, {"url": "https://i/m.jpg", "width": 360}]}}},
            {"shortsLockupViewModel": {"onTap": {"innertubeCommand": {"reelWatchEndpoint": {"videoId": "bbbbbbbbbbb"}}},
                "overlayMetadata": {"primaryText": {"content": "A short"}, "secondRow": {"metadataParts": [{"text": {"content": "4.2M views · 9mo ago"}}]}}}},
            {"channelRenderer": {"channelId": "UCc", "title": {"simpleText": "Chan C"}, "subscriberCountText": {"simpleText": "@c"},
                "videoCountText": {"simpleText": "4.81K subscribers"}, "thumbnail": {"thumbnails": [{"url": "//yt3/c.jpg", "width": 88}]}}},
            {"lockupViewModel": {"contentId": "PLx", "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST",
                "metadata": {"lockupMetadataViewModel": {"title": {"content": "A list"}, "metadata": {"contentMetadataViewModel": {"metadataRows": [
                    {"metadataParts": [{"text": {"content": "Chan", "commandRuns": [{"onTap": {"innertubeCommand": {"browseEndpoint": {"browseId": "UCa"}}}}]}}]}]}}}},
                "contentImage": {"collectionThumbnailViewModel": {"primaryThumbnail": {"thumbnailViewModel": {
                    "image": {"sources": [{"url": "https://i/p.jpg", "width": 480}]},
                    "overlays": [{"thumbnailOverlayBadgeViewModel": {"thumbnailBadges": [{"thumbnailBadgeViewModel": {"text": "12 videos"}}]}}]}}}}}},
            {"lockupViewModel": {"contentId": "RDmix", "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST"}},
            {"lockupViewModel": {"contentId": "ddddddddddd", "contentType": "LOCKUP_CONTENT_TYPE_VIDEO",
                "metadata": {"lockupMetadataViewModel": {"title": {"content": "Two of us"},
                    "image": {"decoratedAvatarViewModel": {"rendererContext": {"commandContext": {"onTap": {"innertubeCommand": {"browseEndpoint": {"browseId": "UCd"}}}}}}},
                    "metadata": {"contentMetadataViewModel": {"metadataRows": [
                        {"metadataParts": [{"text": {"content": "Dee and Eve"}}]},
                        {"metadataParts": [{"text": {"content": "20M views"}}, {"text": {"content": "2 months ago"}}]}]}}}},
                "contentImage": {"thumbnailViewModel": {"image": {"sources": [{"url": "https://i/d.jpg", "width": 320}]},
                    "overlays": [{"thumbnailBottomOverlayViewModel": {"badges": [{"thumbnailBadgeViewModel": {"text": "2:28"}}]}}]}}}},
            {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "NEXT"}}}}
        ], "engagementPanels": [{"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "PANEL"}}}}]});
        let (items, next) = page_of(&d);
        assert_eq!(next.as_deref(), Some("NEXT"));
        assert_eq!(items.len(), 5);
        let Item::Video(v) = &items[0] else { panic!() };
        assert_eq!((v.title.as_str(), v.channel.as_str(), v.channel_id.as_str(), v.duration, v.views), ("A video", "Chan", "UCa", 126, Some(9619)));
        assert_eq!(v.thumb, "https://i/m.jpg");
        assert!(!v.short && !v.published.is_empty());
        let Item::Video(v) = &items[1] else { panic!() };
        assert!(v.short && v.views == Some(4_200_000) && v.title == "A short");
        let Item::Channel(c) = &items[2] else { panic!() };
        assert_eq!((c.name.as_str(), c.subscribers, c.avatar.as_str()), ("Chan C", Some(4810), "https://yt3/c.jpg"));
        let Item::Playlist(p) = &items[3] else { panic!() };
        assert_eq!((p.title.as_str(), p.channel.as_str(), p.count, p.thumb.as_str()), ("A list", "Chan", Some(12), "https://i/p.jpg"));
        let Item::Video(v) = &items[4] else { panic!() };
        assert_eq!((v.channel.as_str(), v.channel_id.as_str(), v.views, v.duration, v.thumb.as_str()), ("Dee and Eve", "UCd", Some(20_000_000), 148, "https://i/d.jpg"));
    }

    #[test]
    fn comments_in_order() {
        let d = json!({
            "onResponseReceivedEndpoints": [{"reloadContinuationItemsCommand": {"continuationItems": [
                {"commentThreadRenderer": {"commentViewModel": {"commentViewModel": {"commentKey": "k2"}},
                    "replies": {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "REPLIES"}}}}}},
                {"commentThreadRenderer": {"commentViewModel": {"commentViewModel": {"commentKey": "k1"}}}},
                {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "MORE"}}}}
            ]}}],
            "frameworkUpdates": {"entityBatchUpdate": {"mutations": [
                {"payload": {"commentEntityPayload": {"key": "k1", "properties": {"content": {"content": "first"}, "publishedTime": "5 hours ago"},
                    "author": {"displayName": "@one", "channelId": "UC1"}, "toolbar": {"likeCountNotliked": "", "replyCount": ""}}}},
                {"payload": {"commentEntityPayload": {"key": "k2", "properties": {"content": {"content": "second"}, "publishedTime": "1 day ago"},
                    "author": {"displayName": "@two", "channelId": "UC2"}, "toolbar": {"likeCountNotliked": "1.2K", "replyCount": "3"}}}}
            ]}}
        });
        let p = comment_page(&d);
        assert_eq!(p.next.as_deref(), Some("MORE"));
        assert_eq!(p.items.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["second", "first"]);
        assert_eq!((p.items[0].likes, p.items[0].replies, p.items[1].likes), (1200, 3, 0));
    }
}

