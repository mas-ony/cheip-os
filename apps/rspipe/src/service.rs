//! The plugin point. Every streaming service RSPipe shows is one file that
//! implements `Service`; youtube.rs is the first. Services are built into the
//! app (a Cheip OS app changes only with a system update), never downloaded.

#[derive(Clone, Debug, PartialEq)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub channel_id: String,
    /// RFC 3339 time, as the service gives it
    pub published: String,
    pub views: Option<u64>,
    pub likes: Option<u64>,
    /// seconds; 0 while only a list's summary is known
    pub duration: u32,
    pub live: bool,
    /// the video says it contains a paid promotion
    pub paid: bool,
    /// FORK ONLY: listed by YouTube as a Short (its web pages say so)
    pub short: bool,
    pub thumb: String,
    pub description: String,
}

impl Default for Video {
    fn default() -> Self {
        Video {
            id: String::new(),
            title: String::new(),
            channel: String::new(),
            channel_id: String::new(),
            published: String::new(),
            views: None,
            likes: None,
            duration: 0,
            live: false,
            paid: false,
            short: false,
            thumb: String::new(),
            description: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub avatar: String,
    pub subscribers: Option<u64>,
    pub videos: Option<u64>,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playlist {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub thumb: String,
    pub count: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comment {
    pub author: String,
    pub author_id: String,
    pub avatar: String,
    pub text: String,
    pub likes: u64,
    pub published: String,
    pub replies: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Video(Video),
    Channel(Channel),
    Playlist(Playlist),
}

#[derive(Clone, Debug)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// what to ask for the next page; None at the end
    pub next: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    All,
    Videos,
    Channels,
    Playlists,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Relevance,
    Date,
    Views,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// no key typed yet
    NoKey,
    /// the service refused the key (wrong, or its API not turned on)
    BadKey,
    /// the day's allowance is used up
    Quota,
    CommentsOff,
    NotFound,
    Network(String),
    Other(String),
    /// FORK ONLY: what yt-dlp said a site answered
    Site(String),
    /// FORK ONLY: comments come only from YouTube
    OnlyYouTube,
}

pub trait Service: Send + Sync {
    /// The service's name, as the user reads it
    fn name(&self) -> &'static str;
    /// Popular videos in a region (two capital letters), with their details
    /// topic (FORK ONLY, the web pages): 0 Music, 1 Gaming, 2 News, 3 Sports, 4 Live
    fn trending(&self, region: &str, topic: usize, page: Option<&str>) -> Result<Page<Video>, Error>;
    /// Videos may come without duration and counts: `fill` adds them
    fn search(&self, q: &str, kind: Kind, order: Order, safe: bool, page: Option<&str>) -> Result<Page<Item>, Error>;
    /// Full details of these videos (in any order, missing ones left out)
    fn videos(&self, ids: &[String]) -> Result<Vec<Video>, Error>;
    fn comments(&self, video: &str, page: Option<&str>) -> Result<Page<Comment>, Error>;
    fn channels(&self, ids: &[String]) -> Result<Vec<Channel>, Error>;
    /// A channel's videos, newest first, without details
    fn channel_videos(&self, channel: &str, page: Option<&str>) -> Result<Page<Video>, Error>;
    fn channel_playlists(&self, channel: &str, page: Option<&str>) -> Result<Page<Playlist>, Error>;
    /// A playlist's videos, without details
    fn playlist(&self, id: &str, page: Option<&str>) -> Result<Page<Video>, Error>;
    /// Where Play goes: the browser plays it (the app itself plays nothing)
    fn watch_url(&self, v: &Video) -> String;
    /// The link people open on any device
    fn share_url(&self, v: &Video) -> String;

    /// FORK ONLY: videos like this one, from its own page (the API has none)
    fn related(&self, _video: &str) -> Vec<Video> {
        Vec::new()
    }

    /// Durations, counts and paid promotions for videos a list gave in short
    fn fill(&self, list: &mut [Video]) {
        let ids: Vec<String> = list.iter().filter(|v| v.duration == 0 && v.views.is_none()).map(|v| v.id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        let Ok(full) = self.videos(&ids) else { return };
        for v in list.iter_mut() {
            if let Some(d) = full.iter().find(|d| d.id == v.id) {
                v.duration = d.duration;
                v.views = d.views;
                v.likes = d.likes;
                v.live = d.live;
                v.paid = d.paid;
                if v.channel.is_empty() {
                    v.channel = d.channel.clone();
                    v.channel_id = d.channel_id.clone();
                }
            }
        }
    }
}
