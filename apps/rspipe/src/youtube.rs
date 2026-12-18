//! YouTube through its official Data API v3, with the key the user typed in
//! Settings. Terms: https://developers.google.com/youtube/terms/api-services-terms-of-service
//! Videos play in YouTube's own embedded player (watch_url), never in the app.

use super::service::{Channel, Comment, Error, Item, Kind, Order, Page, Playlist, Service, Video};
use serde_json::Value;
use std::time::Duration;

const API: &str = "https://www.googleapis.com/youtube/v3/";
const VIDEO_PARTS: &str = "snippet,contentDetails,statistics,status,paidProductPlacementDetails";

pub struct YouTube {
    key: String,
    agent: ureq::Agent,
}

impl YouTube {
    pub fn new(key: &str) -> Self {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).user_agent("RSPipe (Cheip OS)").build();
        YouTube { key: key.trim().to_string(), agent }
    }

    fn get(&self, what: &str, params: &[(&str, &str)]) -> Result<Value, Error> {
        if self.key.is_empty() {
            return Err(Error::NoKey);
        }
        let mut req = self.agent.get(&format!("{API}{what}")).query("key", &self.key);
        for (k, v) in params {
            if !v.is_empty() {
                req = req.query(k, v);
            }
        }
        match req.call() {
            Ok(r) => r.into_json().map_err(|e| Error::Other(e.to_string())),
            Err(ureq::Error::Status(code, r)) => Err(api_error(code, &r.into_string().unwrap_or_default())),
            Err(e) => Err(Error::Network(e.to_string())),
        }
    }

    /// Several calls of up to 50 ids each (the API's limit)
    fn by_ids<T>(&self, what: &str, part: &str, ids: &[String], one: fn(&Value) -> T) -> Result<Vec<T>, Error> {
        let mut out = Vec::new();
        for chunk in ids.chunks(50) {
            let v = self.get(what, &[("part", part), ("id", &chunk.join(",")), ("maxResults", "50")])?;
            out.extend(items(&v).iter().map(one));
        }
        Ok(out)
    }
}

impl Service for YouTube {
    fn name(&self) -> &'static str {
        "YouTube"
    }

    fn trending(&self, region: &str, page: Option<&str>) -> Result<Page<Video>, Error> {
        let v = self.get(
            "videos",
            &[("part", VIDEO_PARTS), ("chart", "mostPopular"), ("regionCode", region), ("maxResults", "25"), ("pageToken", page.unwrap_or(""))],
        )?;
        Ok(Page { items: items(&v).iter().map(video).collect(), next: next(&v) })
    }

    fn search(&self, q: &str, kind: Kind, order: Order, safe: bool, page: Option<&str>) -> Result<Page<Item>, Error> {
        let typ = match kind {
            Kind::All => "video,channel,playlist",
            Kind::Videos => "video",
            Kind::Channels => "channel",
            Kind::Playlists => "playlist",
        };
        let ord = match order {
            Order::Relevance => "relevance",
            Order::Date => "date",
            Order::Views => "viewCount",
        };
        let mut p = vec![
            ("part", "snippet"),
            ("q", q),
            ("type", typ),
            ("order", ord),
            ("safeSearch", if safe { "strict" } else { "none" }),
            ("maxResults", "25"),
            ("pageToken", page.unwrap_or("")),
        ];
        // only videos YouTube's player may show outside YouTube (the API allows it for videos alone)
        if kind == Kind::Videos {
            p.push(("videoEmbeddable", "true"));
        }
        let v = self.get("search", &p)?;
        Ok(Page { items: items(&v).iter().filter_map(item).collect(), next: next(&v) })
    }

    fn videos(&self, ids: &[String]) -> Result<Vec<Video>, Error> {
        self.by_ids("videos", VIDEO_PARTS, ids, video)
    }

    fn comments(&self, video: &str, page: Option<&str>) -> Result<Page<Comment>, Error> {
        let v = self.get(
            "commentThreads",
            &[("part", "snippet"), ("videoId", video), ("maxResults", "30"), ("order", "relevance"), ("textFormat", "plainText"), ("pageToken", page.unwrap_or(""))],
        )?;
        Ok(Page { items: items(&v).iter().map(comment).collect(), next: next(&v) })
    }

    fn channels(&self, ids: &[String]) -> Result<Vec<Channel>, Error> {
        self.by_ids("channels", "snippet,statistics", ids, channel)
    }

    fn channel_videos(&self, channel: &str, page: Option<&str>) -> Result<Page<Video>, Error> {
        // a channel's uploads are a playlist: UC… becomes UU…; other ids are asked for
        let uploads = match channel.strip_prefix("UC") {
            Some(rest) => format!("UU{rest}"),
            None => {
                let v = self.get("channels", &[("part", "contentDetails"), ("id", channel)])?;
                items(&v).first().and_then(|c| c["contentDetails"]["relatedPlaylists"]["uploads"].as_str()).ok_or(Error::NotFound)?.to_string()
            }
        };
        self.playlist(&uploads, page)
    }

    fn channel_playlists(&self, channel: &str, page: Option<&str>) -> Result<Page<Playlist>, Error> {
        let v = self.get(
            "playlists",
            &[("part", "snippet,contentDetails"), ("channelId", channel), ("maxResults", "25"), ("pageToken", page.unwrap_or(""))],
        )?;
        Ok(Page { items: items(&v).iter().map(playlist).collect(), next: next(&v) })
    }

    fn playlist(&self, id: &str, page: Option<&str>) -> Result<Page<Video>, Error> {
        let v = self.get(
            "playlistItems",
            &[("part", "snippet,contentDetails"), ("playlistId", id), ("maxResults", "25"), ("pageToken", page.unwrap_or(""))],
        )?;
        Ok(Page { items: items(&v).iter().filter_map(list_item).collect(), next: next(&v) })
    }

    fn watch_url(&self, v: &Video) -> String {
        if v.embeddable {
            // YouTube's embedded player, in its privacy-enhanced mode
            format!("https://www.youtube-nocookie.com/embed/{}?autoplay=1", v.id)
        } else {
            // the owner allows no embedding: YouTube's own page (#cheip-full: Cheip Web shows the real page)
            format!("https://www.youtube.com/watch?v={}#cheip-full", v.id)
        }
    }

    fn share_url(&self, v: &Video) -> String {
        format!("https://www.youtube.com/watch?v={}", v.id)
    }
}

/// The error the API sent back, as a kind the screen can explain
pub fn api_error(code: u16, body: &str) -> Error {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let reason = v["error"]["errors"][0]["reason"].as_str().unwrap_or("");
    let detail = v["error"]["details"][0]["reason"].as_str().unwrap_or("");
    let message = v["error"]["message"].as_str().unwrap_or("");
    match reason {
        "quotaExceeded" | "dailyLimitExceeded" | "rateLimitExceeded" => return Error::Quota,
        "keyInvalid" | "accessNotConfigured" | "keyExpired" | "ipRefererBlocked" => return Error::BadKey,
        "commentsDisabled" => return Error::CommentsOff,
        "videoNotFound" | "channelNotFound" | "playlistNotFound" => return Error::NotFound,
        _ => {}
    }
    if detail == "API_KEY_INVALID" || detail == "SERVICE_DISABLED" || message.contains("API key") {
        return Error::BadKey;
    }
    if code == 404 {
        return Error::NotFound;
    }
    Error::Other(if message.is_empty() { format!("HTTP {code}") } else { message.to_string() })
}

fn items(v: &Value) -> &[Value] {
    v["items"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn next(v: &Value) -> Option<String> {
    v["nextPageToken"].as_str().map(str::to_string)
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// Counts come as strings ("12345")
fn n(v: &Value) -> Option<u64> {
    v.as_str().and_then(|x| x.parse().ok()).or_else(|| v.as_u64())
}

fn thumb(t: &Value) -> String {
    ["medium", "high", "default"].iter().find_map(|k| t[*k]["url"].as_str()).unwrap_or("").to_string()
}

/// Search results escape titles as HTML
pub fn unescape(t: &str) -> String {
    if !t.contains('&') {
        return t.to_string();
    }
    t.replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// ISO 8601 durations as YouTube writes them: PT15M33S, P1DT2H, P0D
pub fn iso_duration(d: &str) -> u32 {
    let (mut total, mut num, mut time) = (0u64, 0u64, false);
    for c in d.chars() {
        match c {
            'T' => time = true,
            '0'..='9' => num = num * 10 + u64::from(c as u8 - b'0'),
            'W' => total += num * 7 * 86400,
            'D' => total += num * 86400,
            'H' => total += num * 3600,
            'M' if time => total += num * 60,
            'S' => total += num,
            _ => {}
        }
        if !c.is_ascii_digit() {
            num = 0;
        }
    }
    total.min(u64::from(u32::MAX)) as u32
}

fn video(it: &Value) -> Video {
    let sn = &it["snippet"];
    let id = it["id"].as_str().or_else(|| it["id"]["videoId"].as_str()).unwrap_or("").to_string();
    Video {
        id,
        title: unescape(&s(&sn["title"])),
        channel: unescape(&s(&sn["channelTitle"])),
        channel_id: s(&sn["channelId"]),
        published: s(&sn["publishedAt"]),
        views: n(&it["statistics"]["viewCount"]),
        likes: n(&it["statistics"]["likeCount"]),
        duration: iso_duration(it["contentDetails"]["duration"].as_str().unwrap_or("")),
        live: matches!(sn["liveBroadcastContent"].as_str(), Some("live" | "upcoming")),
        paid: it["paidProductPlacementDetails"]["hasPaidProductPlacement"].as_bool().unwrap_or(false),
        embeddable: it["status"]["embeddable"].as_bool().unwrap_or(true),
        thumb: thumb(&sn["thumbnails"]),
        description: unescape(&s(&sn["description"])),
    }
}

fn item(it: &Value) -> Option<Item> {
    let sn = &it["snippet"];
    match it["id"]["kind"].as_str()? {
        "youtube#video" => Some(Item::Video(video(it))),
        "youtube#channel" => Some(Item::Channel(Channel {
            id: s(&it["id"]["channelId"]),
            name: unescape(&s(&sn["title"])),
            avatar: thumb(&sn["thumbnails"]),
            description: unescape(&s(&sn["description"])),
            ..Channel::default()
        })),
        "youtube#playlist" => Some(Item::Playlist(Playlist {
            id: s(&it["id"]["playlistId"]),
            title: unescape(&s(&sn["title"])),
            channel: unescape(&s(&sn["channelTitle"])),
            thumb: thumb(&sn["thumbnails"]),
            count: None,
        })),
        _ => None,
    }
}

fn channel(it: &Value) -> Channel {
    let (sn, st) = (&it["snippet"], &it["statistics"]);
    Channel {
        id: s(&it["id"]),
        name: s(&sn["title"]),
        avatar: thumb(&sn["thumbnails"]),
        subscribers: if st["hiddenSubscriberCount"].as_bool() == Some(true) { None } else { n(&st["subscriberCount"]) },
        videos: n(&st["videoCount"]),
        description: s(&sn["description"]),
    }
}

fn playlist(it: &Value) -> Playlist {
    let sn = &it["snippet"];
    Playlist {
        id: s(&it["id"]),
        title: s(&sn["title"]),
        channel: s(&sn["channelTitle"]),
        thumb: thumb(&sn["thumbnails"]),
        count: it["contentDetails"]["itemCount"].as_u64().map(|c| c.min(u64::from(u32::MAX)) as u32),
    }
}

fn list_item(it: &Value) -> Option<Video> {
    let (sn, cd) = (&it["snippet"], &it["contentDetails"]);
    // deleted and private videos stay in playlists, with no pictures
    if sn["thumbnails"].as_object().map_or(true, |m| m.is_empty()) {
        return None;
    }
    let id = cd["videoId"].as_str().or_else(|| sn["resourceId"]["videoId"].as_str())?.to_string();
    Some(Video {
        id,
        title: s(&sn["title"]),
        channel: s(&sn["videoOwnerChannelTitle"]),
        channel_id: s(&sn["videoOwnerChannelId"]),
        published: cd["videoPublishedAt"].as_str().map(str::to_string).unwrap_or_else(|| s(&sn["publishedAt"])),
        thumb: thumb(&sn["thumbnails"]),
        description: s(&sn["description"]),
        ..Video::default()
    })
}

fn comment(it: &Value) -> Comment {
    let c = &it["snippet"]["topLevelComment"]["snippet"];
    Comment {
        author: s(&c["authorDisplayName"]),
        author_id: s(&c["authorChannelId"]["value"]),
        avatar: s(&c["authorProfileImageUrl"]),
        text: s(&c["textDisplay"]),
        likes: c["likeCount"].as_u64().unwrap_or(0),
        published: s(&c["publishedAt"]),
        replies: it["snippet"]["totalReplyCount"].as_u64().unwrap_or(0).min(u64::from(u32::MAX)) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(iso_duration("PT15M33S"), 933);
        assert_eq!(iso_duration("PT1H2M3S"), 3723);
        assert_eq!(iso_duration("P1DT1S"), 86401);
        assert_eq!(iso_duration("PT45S"), 45);
        assert_eq!(iso_duration("P0D"), 0);
        assert_eq!(iso_duration(""), 0);
    }

    #[test]
    fn titles_unescaped() {
        assert_eq!(unescape("Tom &amp; Jerry &#39;24 &quot;live&quot;"), "Tom & Jerry '24 \"live\"");
        assert_eq!(unescape("&amp;lt;"), "&lt;");
    }

    #[test]
    fn errors_in_words() {
        let quota = r#"{"error":{"code":403,"message":"quota","errors":[{"reason":"quotaExceeded"}]}}"#;
        assert_eq!(api_error(403, quota), Error::Quota);
        let bad = r#"{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","errors":[{"reason":"badRequest"}],"details":[{"reason":"API_KEY_INVALID"}]}}"#;
        assert_eq!(api_error(400, bad), Error::BadKey);
        let off = r#"{"error":{"code":403,"errors":[{"reason":"commentsDisabled"}]}}"#;
        assert_eq!(api_error(403, off), Error::CommentsOff);
        assert_eq!(api_error(404, ""), Error::NotFound);
        assert_eq!(api_error(500, "not json"), Error::Other("HTTP 500".into()));
    }

    #[test]
    fn video_from_videos_list() {
        let j: Value = serde_json::from_str(
            r#"{"id":"abcdefghijk","snippet":{"title":"A &amp; B","channelTitle":"Chan","channelId":"UC123",
            "publishedAt":"2024-03-05T12:34:56Z","liveBroadcastContent":"none","description":"d",
            "thumbnails":{"default":{"url":"https://i.ytimg.com/d.jpg"},"medium":{"url":"https://i.ytimg.com/m.jpg"}}},
            "contentDetails":{"duration":"PT4M2S"},"statistics":{"viewCount":"1200","likeCount":"34"},
            "status":{"embeddable":false},"paidProductPlacementDetails":{"hasPaidProductPlacement":true}}"#,
        )
        .unwrap();
        let v = video(&j);
        assert_eq!(v.id, "abcdefghijk");
        assert_eq!(v.title, "A & B");
        assert_eq!((v.duration, v.views, v.likes), (242, Some(1200), Some(34)));
        assert!(v.paid && !v.embeddable && !v.live);
        assert_eq!(v.thumb, "https://i.ytimg.com/m.jpg");
    }

    #[test]
    fn search_items_and_playlist_items() {
        let j: Value = serde_json::from_str(
            r#"{"items":[
            {"id":{"kind":"youtube#video","videoId":"v1"},"snippet":{"title":"t","channelId":"UC1","channelTitle":"c","thumbnails":{}}},
            {"id":{"kind":"youtube#channel","channelId":"UC2"},"snippet":{"title":"Chan &amp; Co","thumbnails":{"default":{"url":"u"}}}},
            {"id":{"kind":"youtube#playlist","playlistId":"PL3"},"snippet":{"title":"p","channelTitle":"c","thumbnails":{}}},
            {"id":{"kind":"youtube#unknown"},"snippet":{}}],"nextPageToken":"N"}"#,
        )
        .unwrap();
        let found: Vec<Item> = items(&j).iter().filter_map(item).collect();
        assert_eq!(found.len(), 3);
        assert!(matches!(&found[1], Item::Channel(c) if c.name == "Chan & Co" && c.avatar == "u"));
        assert_eq!(next(&j).as_deref(), Some("N"));
        let deleted: Value = serde_json::from_str(r#"{"snippet":{"title":"Deleted video","thumbnails":{}},"contentDetails":{"videoId":"x"}}"#).unwrap();
        assert!(list_item(&deleted).is_none());
        let kept: Value = serde_json::from_str(
            r#"{"snippet":{"title":"ok","videoOwnerChannelTitle":"o","thumbnails":{"medium":{"url":"m"}}},"contentDetails":{"videoId":"y","videoPublishedAt":"2024-01-01T00:00:00Z"}}"#,
        )
        .unwrap();
        let v = list_item(&kept).unwrap();
        assert_eq!((v.id.as_str(), v.channel.as_str(), v.published.as_str()), ("y", "o", "2024-01-01T00:00:00Z"));
    }

    #[test]
    fn hidden_subscribers_stay_hidden() {
        let j: Value = serde_json::from_str(r#"{"id":"UC1","snippet":{"title":"c"},"statistics":{"hiddenSubscriberCount":true,"subscriberCount":"5"}}"#).unwrap();
        assert_eq!(channel(&j).subscribers, None);
    }

    #[test]
    fn players() {
        let yt = YouTube::new(" key ");
        let mut v = Video { id: "abcdefghijk".into(), ..Video::default() };
        assert_eq!(yt.watch_url(&v), "https://www.youtube-nocookie.com/embed/abcdefghijk?autoplay=1");
        v.embeddable = false;
        assert!(yt.watch_url(&v).starts_with("https://www.youtube.com/watch?v=abcdefghijk"));
        assert_eq!(yt.key, "key");
        assert_eq!(YouTube::new("").get("videos", &[]).unwrap_err(), Error::NoKey);
    }
}
