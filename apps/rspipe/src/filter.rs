//! What the user chose not to see: videos by words (plain or regular
//! expressions) or channel, Shorts, paid promotions, and comments by words,
//! users or likes. Applied on the phone to what the service sent.

use super::service::{Comment, Video};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rule {
    pub text: String,
    /// a regular expression instead of plain words
    pub regex: bool,
}

impl Rule {
    /// A regular expression that does not compile hides nothing (the screen marks it)
    pub fn valid(&self) -> bool {
        !self.regex || regex::RegexBuilder::new(&self.text).case_insensitive(true).build().is_ok()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Filters {
    pub words: Vec<Rule>,
    /// channel names or ids
    pub channels: Vec<String>,
    pub hide_shorts: bool,
    pub hide_paid: bool,
    pub comment_words: Vec<Rule>,
    pub comment_users: Vec<String>,
    pub comment_min_likes: u64,
}

enum Matcher {
    Plain(String),
    Re(regex::Regex),
}

impl Matcher {
    fn of(r: &Rule) -> Option<Matcher> {
        let t = r.text.trim();
        if t.is_empty() {
            return None;
        }
        if r.regex {
            regex::RegexBuilder::new(t).case_insensitive(true).build().ok().map(Matcher::Re)
        } else {
            Some(Matcher::Plain(t.to_lowercase()))
        }
    }

    fn hits(&self, text: &str) -> bool {
        match self {
            Matcher::Plain(w) => text.to_lowercase().contains(w.as_str()),
            Matcher::Re(re) => re.is_match(text),
        }
    }
}

/// The filters ready to apply: lower case and regular expressions made once
pub struct Active {
    words: Vec<Matcher>,
    channels: Vec<String>,
    hide_shorts: bool,
    hide_paid: bool,
    comment_words: Vec<Matcher>,
    comment_users: Vec<String>,
    min_likes: u64,
}

impl Filters {
    pub fn active(&self) -> Active {
        let low = |l: &[String]| l.iter().map(|c| c.trim().to_lowercase()).filter(|c| !c.is_empty()).collect();
        Active {
            words: self.words.iter().filter_map(Matcher::of).collect(),
            channels: low(&self.channels),
            hide_shorts: self.hide_shorts,
            hide_paid: self.hide_paid,
            comment_words: self.comment_words.iter().filter_map(Matcher::of).collect(),
            comment_users: low(&self.comment_users),
            min_likes: self.comment_min_likes,
        }
    }
}

impl Active {
    pub fn hides(&self, v: &Video) -> bool {
        (self.hide_shorts && is_short(v))
            || (self.hide_paid && v.paid)
            || self.channels.iter().any(|c| *c == v.channel.to_lowercase() || *c == v.channel_id.to_lowercase())
            || self.words.iter().any(|m| m.hits(&v.title))
    }

    pub fn hides_comment(&self, c: &Comment) -> bool {
        c.likes < self.min_likes
            || self.comment_users.iter().any(|u| *u == c.author.to_lowercase() || *u == c.author_id.to_lowercase())
            || self.comment_words.iter().any(|m| m.hits(&c.text))
    }
}

/// The API does not mark Shorts: a video of a minute at most, or of up to three
/// minutes that calls itself one.
// shortcut: duration and tag only, misses longer Shorts without "#shorts"; upgrade if the API ever marks them
pub fn is_short(v: &Video) -> bool {
    let tagged = || {
        let t = format!("{} {}", v.title, v.description).to_lowercase();
        t.contains("#shorts") || t.contains("#short ")
    };
    v.short || (v.duration > 0 && !v.live && (v.duration <= 60 || (v.duration <= 180 && tagged())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vid(title: &str, channel: &str, duration: u32) -> Video {
        Video { id: "id".into(), title: title.into(), channel: channel.into(), channel_id: "UCxyz".into(), duration, ..Video::default() }
    }

    #[test]
    fn words_plain_and_regex() {
        let f = Filters {
            words: vec![Rule { text: "Spoiler".into(), regex: false }, Rule { text: r"^\d+ (best|worst)".into(), regex: true }],
            ..Filters::default()
        };
        let a = f.active();
        assert!(a.hides(&vid("Big SPOILERS inside", "c", 300)));
        assert!(a.hides(&vid("10 best phones", "c", 300)));
        assert!(!a.hides(&vid("The best 10 phones", "c", 300)));
    }

    #[test]
    fn broken_regex_hides_nothing() {
        let r = Rule { text: "(unclosed".into(), regex: true };
        assert!(!r.valid());
        let f = Filters { words: vec![r], ..Filters::default() };
        assert!(!f.active().hides(&vid("(unclosed", "c", 300)));
    }

    #[test]
    fn channels_by_name_or_id() {
        let f = Filters { channels: vec![" Some Channel ".into(), "ucabc".into()], ..Filters::default() };
        let a = f.active();
        assert!(a.hides(&vid("t", "some channel", 300)));
        let mut v = vid("t", "other", 300);
        assert!(!a.hides(&v));
        v.channel_id = "UCabc".into();
        assert!(a.hides(&v));
    }

    #[test]
    fn shorts_and_paid() {
        let f = Filters { hide_shorts: true, hide_paid: true, ..Filters::default() };
        let a = f.active();
        assert!(a.hides(&vid("clip", "c", 45)));
        assert!(a.hides(&vid("clip #shorts", "c", 150)));
        assert!(!a.hides(&vid("clip", "c", 150)));
        // duration not known yet: kept
        assert!(!a.hides(&vid("clip", "c", 0)));
        let mut p = vid("review", "c", 600);
        p.paid = true;
        assert!(a.hides(&p));
    }

    #[test]
    fn comments() {
        let f = Filters {
            comment_words: vec![Rule { text: "first".into(), regex: false }],
            comment_users: vec!["Spammer".into()],
            comment_min_likes: 2,
            ..Filters::default()
        };
        let a = f.active();
        let c = |author: &str, text: &str, likes: u64| Comment { author: author.into(), text: text.into(), likes, ..Comment::default() };
        assert!(a.hides_comment(&c("x", "First!", 9)));
        assert!(a.hides_comment(&c("spammer", "hello", 9)));
        assert!(a.hides_comment(&c("x", "hello", 1)));
        assert!(!a.hides_comment(&c("x", "hello", 2)));
    }
}
