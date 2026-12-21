//! FORK ONLY: what other people's services add to a video. DeArrow's titles
//! and pictures written by its users instead of clickbait, and Return
//! YouTube Dislike's estimated dislikes. Each asks with the video's id only.

use serde_json::Value;
use std::time::Duration;

fn get(url: &str) -> Result<Option<Value>, String> {
    match ureq::get(url).timeout(Duration::from_secs(15)).call() {
        Ok(r) => r.into_json::<Value>().map(Some).map_err(|e| e.to_string()),
        // nothing known about this video
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// DeArrow's title and the address of its picture, when its users gave them
pub fn branding(id: &str) -> Result<(Option<String>, Option<String>), String> {
    if !super::stream::valid_id(id) {
        return Err("not a YouTube video".into());
    }
    let v = get(&format!("https://sponsor.ajay.app/api/branding?videoID={id}"))?;
    Ok(v.map(|v| pick(&v, id)).unwrap_or((None, None)))
}

/// The first title and picture that are not the original and that the votes
/// did not turn down (or that someone trusted locked)
fn pick(v: &Value, id: &str) -> (Option<String>, Option<String>) {
    let good = |x: &&Value| {
        !x["original"].as_bool().unwrap_or(true) && (x["locked"].as_bool().unwrap_or(false) || x["votes"].as_i64().unwrap_or(-1) >= 0)
    };
    let title = v["titles"].as_array().and_then(|a| a.iter().find(good)).and_then(|x| x["title"].as_str()).map(|t| t.replace('>', "").trim().to_string()).filter(|t| !t.is_empty());
    let thumb = v["thumbnails"].as_array().and_then(|a| a.iter().find(good)).and_then(|x| x["timestamp"].as_f64()).map(|t| format!("https://dearrow-thumb.ajay.app/api/v1/getThumbnail?videoID={id}&time={t}"));
    (title, thumb)
}

/// Return YouTube Dislike's estimate of the video's dislikes
pub fn dislikes(id: &str) -> Result<Option<u64>, String> {
    if !super::stream::valid_id(id) {
        return Err("not a YouTube video".into());
    }
    Ok(get(&format!("https://returnyoutubedislikeapi.com/votes?videoId={id}"))?.and_then(|v| v["dislikes"].as_u64()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_titles_people_agreed_on() {
        let v: Value = serde_json::from_str(
            r#"{"titles":[{"title":"Original","original":true,"votes":5,"locked":false},
                          {"title":"Bad one","original":false,"votes":-2,"locked":false},
                          {"title":">How I fixed my >iPhone","original":false,"votes":0,"locked":false}],
                "thumbnails":[{"timestamp":null,"original":true,"votes":0,"locked":false},
                              {"timestamp":12.5,"original":false,"votes":1,"locked":false}]}"#,
        )
        .unwrap();
        let (t, p) = pick(&v, "abcdefghijk");
        assert_eq!(t.as_deref(), Some("How I fixed my iPhone"));
        assert_eq!(p.as_deref(), Some("https://dearrow-thumb.ajay.app/api/v1/getThumbnail?videoID=abcdefghijk&time=12.5"));
        let none: Value = serde_json::from_str(r#"{"titles":[],"thumbnails":[]}"#).unwrap();
        assert_eq!(pick(&none, "abcdefghijk"), (None, None));
        assert!(branding("bad id").is_err());
        assert!(dislikes("x").is_err());
    }
}
