//! FORK ONLY: a video's file for the player inside the video page. yt-dlp
//! finds it and a server on this phone hands it to the player. This goes
//! outside YouTube's Data API and its terms (as Cheip Web's own video player
//! does), so it stays out of the version of RSPipe sent to Cheip OS.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Cheip Web's choice: one file with picture and sound, H.264 up to 480p
const FORMAT: &str = "18/best[height<=480][vcodec^=avc1][acodec!=none]/best[height<=480][acodec!=none][vcodec!=none]/best";
/// The sound alone (AAC in an m4a file): less data and no picture to decode
const AUDIO: &str = "140/bestaudio[ext=m4a]/bestaudio";

/// The sound alone comes in the language chosen first, when the video has it
fn format(audio: bool, lang: &str) -> String {
    let lang: String = lang.split('-').next().unwrap_or_default().chars().filter(char::is_ascii_alphanumeric).collect();
    match (audio, lang.is_empty()) {
        (true, false) => format!("bestaudio[ext=m4a][language^={lang}]/{AUDIO}"),
        (true, true) => AUDIO.into(),
        (false, _) => FORMAT.into(),
    }
}

/// googlevideo answers 403 to a request for more than a few MB at once, and
/// to GStreamer's open "Range: bytes=0-" (Cheip Web's notes, 12/2026): the
/// server below asks for the file 1 MB at a time
const PIECE: u64 = 1 << 20;

/// Where a video's file is, and the headers yt-dlp would send for it; its
/// HLS playlist of every quality ("" none), its subtitles (code, name,
/// WebVTT address), the languages of its sound (code, name, the video's own
/// first), the picture height wanted from that playlist (0: the file) and
/// the sound's language; direct: url is another site's own playlist, which
/// the player opens itself
#[derive(Clone, Default)]
pub struct Source {
    pub id: String,
    pub url: String,
    headers: Vec<(String, String)>,
    pub master: String,
    pub subs: Vec<(String, String, String)>,
    pub langs: Vec<(String, String)>,
    pub height: u32,
    pub lang: String,
    pub direct: bool,
}

impl Source {
    /// the player opens the playlist cut to one quality
    pub fn hls(&self) -> bool {
        self.height > 0 && !self.master.is_empty()
    }
}

/// The video the player is playing: the only one the server hands out
static SOURCE: Mutex<Option<Source>> = Mutex::new(None);

/// YouTube's video ids: 11 letters, digits, - and _ (nothing else reaches the command)
pub fn valid_id(id: &str) -> bool {
    id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A YouTube video (its id) or another site's (its page's address, from
/// yt-dlp's own lists): nothing else reaches the command
pub fn playable(id: &str) -> bool {
    valid_id(id) || (super::sites::is_site(id) && id.len() < 1000 && !id.chars().any(|c| c.is_whitespace() || c.is_control()))
}

fn page(id: &str) -> String {
    if valid_id(id) { format!("https://www.youtube.com/watch?v={id}") } else { id.to_string() }
}

/// yt-dlp looks the video up: several seconds and a core on a phone, so
/// only off the interface thread
pub fn find(id: &str, audio: bool, lang: &str) -> Result<Source, String> {
    if !playable(id) {
        return Err("not a video".into());
    }
    let out = std::process::Command::new("timeout")
        .args(["120", "nice", "-n", "12", "yt-dlp", "--no-playlist", "--no-warnings", "-f", &format(audio, lang)])
        .args(["--print", "%(url)s", "--print", "%(protocol)s", "--print", "%(http_headers)j", "--print", "%(formats.:.manifest_url)j"])
        .args(["--print", "%(subtitles)j", "--print", "%(automatic_captions)j"])
        .args(["--print", "%(formats.:.{language,format_note,protocol,vcodec})j", &page(id)])
        .output()
        .map_err(|e| format!("yt-dlp: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    match lines.next().filter(|u| u.starts_with("https://") || u.starts_with("http://")) {
        Some(url) if out.status.success() => {
            let protocol = lines.next().unwrap_or_default();
            // another site's own playlist; YouTube's (live videos) goes through
            // the server below, which can cut it to one quality
            let direct = !valid_id(id) && protocol.starts_with("m3u8");
            // "NA" when yt-dlp has none
            let mut json = || lines.next().and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok()).unwrap_or_default();
            let (headers, manifests, manual, auto, formats) = (json(), json(), json(), json(), json());
            Ok(Source {
                id: id.to_string(),
                url: url.to_string(),
                headers: headers.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect(),
                // a playlist already plays as it is: no quality to choose from it
                master: if direct { String::new() } else { manifests.as_array().into_iter().flatten().filter_map(|m| m.as_str()).find(|m| m.starts_with("https://")).unwrap_or_default().to_string() },
                subs: tracks(&manual, &auto),
                langs: langs(&formats),
                direct,
                ..Source::default()
            })
        }
        _ => Err(last_error(&out.stderr)),
    }
}

/// The languages of the sound in the HLS playlist (code, name), the video's
/// own first; none unless YouTube says which one is the video's own
fn langs(formats: &serde_json::Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut own = false;
    for f in formats.as_array().into_iter().flatten() {
        let (Some(code), Some(note)) = (f["language"].as_str(), f["format_note"].as_str()) else { continue };
        if f["vcodec"] != "none" || !f["protocol"].as_str().is_some_and(|p| p.starts_with("m3u8")) || out.iter().any(|l| l.0 == code) {
            continue;
        }
        // "Español - dubbed", "American English - original (original)"
        let (name, kind) = note.split_once(" - ").unwrap_or((note, ""));
        if kind.starts_with("original") && !own {
            own = true;
            out.insert(0, (code.to_string(), name.to_string()));
        } else {
            out.push((code.to_string(), name.to_string()));
        }
    }
    if own { out } else { Vec::new() }
}

/// The subtitles: every language people wrote, then the one YouTube writes
/// itself in the video's own language ("-orig"): code, name, WebVTT address
fn tracks(manual: &serde_json::Value, auto: &serde_json::Value) -> Vec<(String, String, String)> {
    let pick = |all: &serde_json::Value, keep: fn(&str) -> bool| -> Vec<(String, String, String)> {
        all.as_object()
            .into_iter()
            .flatten()
            .filter(|(code, _)| keep(code))
            .filter_map(|(code, list)| {
                let f = list.as_array()?.iter().find(|f| f["ext"] == "vtt")?;
                let url = f["url"].as_str().filter(|u| u.starts_with("https://"))?;
                Some((code.clone(), f["name"].as_str().unwrap_or(code).to_string(), url.to_string()))
            })
            .collect()
    };
    let mut all = pick(manual, |c| c != "live_chat");
    all.extend(pick(auto, |c| c.ends_with("-orig")));
    all
}

/// The one chosen last among these language codes (subtitles, sound): the
/// same code, else the same language (people's subtitles before YouTube's own)
pub fn pick_code<'a>(codes: impl Iterator<Item = &'a str> + Clone, want: &str) -> Option<usize> {
    let lang = |c: &str| c.split('-').next().unwrap_or_default().to_string();
    if want.is_empty() {
        return None;
    }
    codes.clone().position(|c| c == want).or_else(|| codes.clone().position(|c| lang(c) == lang(want)))
}

/// A subtitles file's lines, from the network or beside a download (file://),
/// off the interface thread (none when it fails)
pub fn subtitles(url: &str) -> Vec<(f64, f64, String)> {
    let text = match url.strip_prefix("file://") {
        Some(path) => std::fs::read_to_string(path).ok(),
        None => ureq::get(url).timeout(Duration::from_secs(20)).call().ok().and_then(|r| r.into_string().ok()),
    };
    text.map(|t| cues(&t)).unwrap_or_default()
}

/// The subtitles saved beside a downloaded file, as <id>.<code>.vtt: code,
/// code (as its name), file:// address
pub fn saved_subs(path: &str) -> Vec<(String, String, String)> {
    let p = std::path::Path::new(path);
    let (Some(dir), Some(stem)) = (p.parent(), p.file_stem().and_then(|s| s.to_str())) else { return Vec::new() };
    let mut out: Vec<(String, String, String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let code = name.strip_prefix(stem)?.strip_prefix('.')?.strip_suffix(".vtt")?.to_string();
            Some((code.clone(), code, format!("file://{}", e.path().display())))
        })
        .collect();
    out.sort();
    out
}

/// A WebVTT file's lines on screen: from, to (seconds) and the text without
/// its tags (YouTube's own subtitles time every word)
pub fn cues(vtt: &str) -> Vec<(f64, f64, String)> {
    let secs = |t: &str| t.trim().split(':').try_fold(0.0, |s, p| p.parse::<f64>().ok().map(|n| s * 60.0 + n));
    vtt.replace("\r\n", "\n")
        .split("\n\n")
        .filter_map(|block| {
            let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
            let (a, b) = lines.next()?.split_once("-->")?;
            let text = lines.map(untag).filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n");
            Some((secs(a)?, secs(b.split_whitespace().next()?)?, text)).filter(|c| !c.2.is_empty())
        })
        .collect()
}

fn untag(line: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in line.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// The HLS playlist cut to one H.264 picture, the tallest up to `height`
/// (else the smallest), and one of the sounds it names: the language chosen,
/// else the video's own (else the first). Left to itself GStreamer picks
/// one, VP9 too, which this phone cannot decode in hardware, and the first
/// sound, a dub
fn one_quality(master: &str, height: u32, lang: &str) -> Option<String> {
    let lines: Vec<&str> = master.lines().collect();
    let tall = |l: &str| attr(l, "RESOLUTION")?.split('x').nth(1)?.parse::<u32>().ok();
    let (i, _) = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("#EXT-X-STREAM-INF:") && attr(l, "CODECS").is_some_and(|c| c.contains("avc1")))
        .filter_map(|(i, l)| Some((i, tall(l)?)))
        .max_by_key(|&(_, h)| if h <= height { (1, i64::from(h)) } else { (0, -i64::from(h)) })?;
    let uri = lines[i + 1..].iter().find(|l| !l.is_empty() && !l.starts_with('#'))?;
    let group = attr(lines[i], "AUDIO");
    let sounds: Vec<&str> = lines.iter().copied().filter(|l| l.starts_with("#EXT-X-MEDIA:") && group.is_some() && attr(l, "GROUP-ID") == group).collect();
    let pick = pick_code(sounds.iter().map(|l| attr(l, "LANGUAGE").unwrap_or_default()), lang)
        .or_else(|| sounds.iter().position(|l| attr(l, "NAME").is_some_and(|n| n.contains("original"))))
        .unwrap_or(0);
    let mut out = vec!["#EXTM3U", "#EXT-X-INDEPENDENT-SEGMENTS"];
    out.extend(sounds.get(pick));
    out.extend([lines[i], uri]);
    Some(out.join("\n") + "\n")
}

/// One attribute of an HLS tag: NAME=value or NAME="value"
fn attr<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let at = [':', ','].iter().find_map(|c| line.find(&format!("{c}{name}=")))? + name.len() + 2;
    let rest = &line[at..];
    match rest.strip_prefix('"') {
        Some(q) => q.split('"').next(),
        None => rest.split(',').next(),
    }
}

pub fn last_error(err: &[u8]) -> String {
    let err = String::from_utf8_lossy(err);
    let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no answer");
    last.trim_start_matches("ERROR: ").chars().take(160).collect()
}

/// The percent in one of yt-dlp's progress lines (" 42.1%")
fn percent(line: &str) -> Option<u8> {
    let n = line.trim().strip_prefix("rspipe")?.trim().strip_suffix('%')?;
    n.trim().parse::<f32>().ok().map(|f| f.clamp(0.0, 100.0) as u8)
}

/// Saves the video (or its sound, in the language `lang`) in `dir` as
/// <id>.<ext>, 1 MB a request like the player, with its subtitles beside it
/// as <id>.<code>.vtt when `subs` names a language ("" YouTube's own in the
/// video's); `progress` hears the percent. Off the interface thread: minutes
/// on a phone. The file's path when it is done
pub fn download(id: &str, audio: bool, lang: &str, subs: Option<&str>, dir: &std::path::Path, progress: impl Fn(u8)) -> Result<String, String> {
    use std::process::{Command, Stdio};
    if !playable(id) {
        return Err("not a video".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let out = dir.join("%(id)s.%(ext)s");
    let mut cmd = Command::new("nice");
    cmd.args(["-n", "12", "yt-dlp", "--no-playlist", "--no-warnings", "--no-part", "-f", &format(audio, lang)])
        .args(["--http-chunk-size", "1M", "--newline", "--progress"])
        .args(["--progress-template", "download:rspipe %(progress._percent_str)s"]);
    if let Some(code) = subs {
        let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let base = code.split('-').next().unwrap_or_default();
        let want = if code.is_empty() { ".*-orig".to_string() } else { format!("{code},{base}-orig") };
        // subtitles that fail (too many requests) leave the video saved
        cmd.args(["--write-subs", "--write-auto-subs", "--sub-format", "vtt", "--sub-langs", &want, "--ignore-errors"]);
    }
    let mut child = cmd
        .args(["--print", "after_move:filepath", "-o"])
        .arg(&out)
        .arg(page(id))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("yt-dlp: {e}"))?;
    let err = child.stderr.take().map(|e| std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = std::io::Read::read_to_end(&mut BufReader::new(e), &mut all);
        all
    }));
    let mut path = String::new();
    if let Some(o) = child.stdout.take() {
        for line in BufReader::new(o).lines().map_while(Result::ok) {
            if let Some(p) = percent(&line) {
                progress(p);
            } else if line.starts_with('/') {
                path = line;
            }
        }
    }
    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
    let err = err.and_then(|h| h.join().ok()).unwrap_or_default();
    // the progress may go to stderr too
    for p in String::from_utf8_lossy(&err).lines().filter_map(percent) {
        progress(p);
    }
    if ok && !path.is_empty() && std::path::Path::new(&path).exists() {
        Ok(path)
    } else {
        Err(last_error(&err))
    }
}

/// The address the player opens for this video: its playlist cut to the
/// height wanted, or its file (on the interface thread: it only starts the
/// server, once)
pub fn serve(src: &Source) -> Result<String, String> {
    // another site's playlist: the player fetches it itself
    if src.direct {
        return Ok(src.url.clone());
    }
    let port = port()?;
    let path = if src.hls() { format!("{}.m3u8", key(&src.id)) } else { key(&src.id) };
    *SOURCE.lock().unwrap_or_else(|e| e.into_inner()) = Some(src.clone());
    Ok(format!("http://127.0.0.1:{port}/{path}"))
}

/// The video's name in the server's addresses: its id, or a site's address
/// in short
fn key(id: &str) -> String {
    use std::hash::{Hash, Hasher};
    if valid_id(id) {
        return id.to_string();
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// The server: on this phone only, one thread for as long as the app runs
fn port() -> Result<u16, String> {
    static PORT: OnceLock<Result<u16, String>> = OnceLock::new();
    PORT.get_or_init(|| {
        let l = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        let port = l.local_addr().map_err(|e| e.to_string())?.port();
        std::thread::Builder::new()
            .name("rspipe-video".into())
            .spawn(move || {
                for c in l.incoming().flatten() {
                    std::thread::spawn(move || answer(c));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(port)
    })
    .clone()
}

/// "Range: bytes=START-" or "bytes=START-END", from one header line
fn wanted(line: &str) -> Option<(u64, Option<u64>)> {
    let (k, v) = line.split_once(':')?;
    if !k.trim().eq_ignore_ascii_case("range") {
        return None;
    }
    let (s, e) = v.trim().strip_prefix("bytes=")?.split_once('-')?;
    Some((s.trim().parse().ok()?, e.trim().parse().ok()))
}

/// A request's first line and the range it asks for, if any
fn request(c: &TcpStream) -> std::io::Result<(String, Option<(u64, Option<u64>)>)> {
    let mut lines = BufReader::new(c).lines();
    let first = lines.next().transpose()?.unwrap_or_default();
    let mut range = None;
    for l in lines {
        let l = l?;
        if l.is_empty() {
            break;
        }
        range = range.or(wanted(&l));
    }
    Ok((first, range))
}

/// One request of the player (a seek opens a new one): the file from where
/// it asks, fetched a piece at a time. It ends when the player hangs up
fn answer(c: TcpStream) -> std::io::Result<()> {
    let (first, range) = request(&c)?;
    let src = SOURCE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut out = &c;
    let list = |s: &Source| first.starts_with(&format!("GET /{}.m3u8 ", key(&s.id)));
    let Some(src) = src.filter(|s| first.starts_with(&format!("GET /{} ", key(&s.id))) || list(s)) else {
        return out.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    };
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout_read(Duration::from_secs(30)).build();
    // the playlist: GStreamer fetches its parts from googlevideo itself
    if list(&src) {
        let mut req = agent.get(&src.master);
        for (k, v) in &src.headers {
            req = req.set(k, v);
        }
        let all = req.call().map_err(|e| std::io::Error::other(e.to_string()))?.into_string()?;
        let body = one_quality(&all, src.height, &src.lang).ok_or_else(|| std::io::Error::other("no H.264 picture"))?;
        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        out.write_all(head.as_bytes())?;
        return out.write_all(body.as_bytes());
    }
    let (start, mut end) = range.unwrap_or((0, None));
    let (mut pos, mut told) = (start, false);
    loop {
        // any program on the phone may ask: no overflow, no backwards range
        let last = end.map_or(pos.saturating_add(PIECE - 1), |e| e.min(pos.saturating_add(PIECE - 1)));
        let mut req = agent.get(&src.url).set("Range", &format!("bytes={pos}-{last}"));
        for (k, v) in &src.headers {
            req = req.set(k, v);
        }
        let r = req.call().map_err(|e| std::io::Error::other(e.to_string()))?;
        if !told {
            // the whole file's size comes with the first piece
            let size = r
                .header("Content-Range")
                .and_then(|h| h.rsplit('/').next()?.parse::<u64>().ok())
                .filter(|&s| s > start)
                .ok_or_else(|| std::io::Error::other("no size"))?;
            let e = end.unwrap_or(u64::MAX).min(size - 1);
            if e < start {
                return Err(std::io::Error::other("a range that ends before it starts"));
            }
            end = Some(e);
            let status = match range {
                Some(_) => format!("206 Partial Content\r\nContent-Range: bytes {start}-{e}/{size}"),
                None => "200 OK".to_string(),
            };
            let head = format!("HTTP/1.1 {status}\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", e + 1 - start);
            out.write_all(head.as_bytes())?;
            told = true;
        }
        let n = std::io::copy(&mut r.into_reader(), &mut out)?;
        pos += n;
        if n == 0 || end.is_some_and(|e| pos > e) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn only_real_ids_reach_the_command() {
        assert!(valid_id("dQw4w9WgXcQ"));
        assert!(valid_id("a-b_c123XYZ"));
        assert!(!valid_id("dQw4w9WgXc"));
        assert!(!valid_id("--version -x"));
        assert!(!valid_id("abc;rm -rf/"));
        assert!(find("bad id", false, "").is_err());
        assert!(download("../x", false, "", None, std::path::Path::new("/nonexistent"), |_| {}).is_err());
        assert_eq!(percent("rspipe  42.7%"), Some(42));
        assert_eq!(percent("rspipe 100.0%"), Some(100));
        assert_eq!(percent("/home/u/Videos/RSPipe/abc.mp4"), None);
        assert_eq!(percent("rspipe  N/A%"), None);
        assert_eq!(wanted("Range: bytes=10-"), Some((10, None)));
        assert_eq!(wanted("range: bytes=10-20"), Some((10, Some(20))));
        assert_eq!(wanted("Host: 127.0.0.1"), None);
    }

    #[test]
    fn one_quality_and_its_sound() {
        let master = "#EXTM3U\n#EXT-X-INDEPENDENT-SEGMENTS\n\
#EXT-X-MEDIA:URI=\"https://a/233\",TYPE=AUDIO,GROUP-ID=\"233\",NAME=\"Default\"\n\
#EXT-X-MEDIA:URI=\"https://a/234\",TYPE=AUDIO,GROUP-ID=\"234\",NAME=\"Default\"\n\
#EXT-X-STREAM-INF:BANDWIDTH=77338,CODECS=\"avc1.4D400C,mp4a.40.5\",RESOLUTION=256x144,AUDIO=\"233\"\nhttps://v/144\n\
#EXT-X-STREAM-INF:BANDWIDTH=239046,CODECS=\"avc1.4D401F,mp4a.40.2\",RESOLUTION=854x480,AUDIO=\"234\"\nhttps://v/480\n\
#EXT-X-STREAM-INF:BANDWIDTH=264453,CODECS=\"avc1.4D401F,mp4a.40.2\",RESOLUTION=1280x720,AUDIO=\"234\"\nhttps://v/720\n\
#EXT-X-STREAM-INF:BANDWIDTH=218490,CODECS=\"vp09.00.20.08,mp4a.40.2\",RESOLUTION=1920x1080,AUDIO=\"234\"\nhttps://v/vp9\n";
        let cut = one_quality(master, 480, "").unwrap();
        assert!(cut.contains("https://v/480") && cut.contains("https://a/234"), "{cut}");
        assert!(!cut.contains("https://v/720") && !cut.contains("https://a/233"));
        assert!(one_quality(master, 1080, "").unwrap().contains("https://v/720"), "never VP9");
        assert!(one_quality(master, 100, "").unwrap().contains("https://v/144"), "the smallest when none fits");
        assert!(one_quality("#EXTM3U\n", 480, "").is_none());
        // a dubbed video: one sound only, the one chosen, else the video's own
        let dubbed = "#EXTM3U\n\
#EXT-X-MEDIA:URI=\"https://a/ar\",TYPE=AUDIO,GROUP-ID=\"234\",LANGUAGE=\"ar\",NAME=\"Arabic - dubbed\"\n\
#EXT-X-MEDIA:URI=\"https://a/es\",TYPE=AUDIO,GROUP-ID=\"234\",LANGUAGE=\"es\",NAME=\"Español - dubbed\"\n\
#EXT-X-MEDIA:URI=\"https://a/en\",TYPE=AUDIO,GROUP-ID=\"234\",LANGUAGE=\"en-US\",NAME=\"American English - original\"\n\
#EXT-X-STREAM-INF:BANDWIDTH=239046,CODECS=\"avc1.4D401F,mp4a.40.2\",RESOLUTION=640x360,AUDIO=\"234\"\nhttps://v/360\n";
        let sound = |lang: &str| {
            let cut = one_quality(dubbed, 360, lang).unwrap();
            assert_eq!(cut.matches("#EXT-X-MEDIA").count(), 1, "{cut}");
            ["ar", "es", "en"].into_iter().find(|l| cut.contains(&format!("https://a/{l}\""))).unwrap()
        };
        assert_eq!(sound(""), "en", "the video's own, not the first dub");
        assert_eq!(sound("es"), "es");
        assert_eq!(sound("es-419"), "es", "the same language");
        assert_eq!(sound("fr"), "en");
        assert_eq!(format(true, "es-419"), "bestaudio[ext=m4a][language^=es]/140/bestaudio[ext=m4a]/bestaudio");
        assert_eq!(format(true, "]/x"), "bestaudio[ext=m4a][language^=x]/140/bestaudio[ext=m4a]/bestaudio", "nothing but letters reaches the format");
        assert_eq!(format(false, "es"), FORMAT);
        assert_eq!(attr("#X:CODECS=\"avc1,mp4a\",RESOLUTION=1x2", "RESOLUTION"), Some("1x2"));
        assert_eq!(attr("#X:CODECS=\"avc1,mp4a\",RESOLUTION=1x2", "CODECS"), Some("avc1,mp4a"));
    }

    #[test]
    fn subtitles_tracks_and_lines() {
        let manual = serde_json::json!({"live_chat": [{"ext": "json", "url": "https://c"}], "de": [{"ext": "vtt", "url": "https://de", "name": "German"}]});
        let auto = serde_json::json!({"en": [{"ext": "vtt", "url": "https://en"}], "en-orig": [{"ext": "srt", "url": "https://x"}, {"ext": "vtt", "url": "https://o", "name": "English (Original)"}]});
        let t = tracks(&manual, &auto);
        assert_eq!(t.iter().map(|t| t.1.as_str()).collect::<Vec<_>>(), ["German", "English (Original)"]);
        let pick = |want| pick_code(t.iter().map(|t| t.0.as_str()), want);
        assert_eq!(pick("en-orig"), Some(1));
        assert_eq!(pick("en"), Some(1), "the same language");
        assert_eq!(pick("de-DE"), Some(0));
        assert_eq!(pick(""), None);
        assert_eq!(pick("fr"), None);
        let vtt = "WEBVTT\nKind: captions\nLanguage: en\n\n00:00:00.000 --> 00:00:02.869 align:start position:0%\nPicture<00:00:00.560><c> the</c> meme &amp; more\n\n01:02.5 --> 01:04.0\n<i>two</i>\nlines\n\n00:00:05.000 --> 00:00:06.000\n \n";
        assert_eq!(cues(vtt), vec![(0.0, 2.869, "Picture the meme & more".to_string()), (62.5, 64.0, "two\nlines".to_string())]);
    }

    #[test]
    fn hands_out_the_file_in_pieces() {
        // a stand-in for googlevideo: closed ranges of one piece at most, or 403
        let data: Vec<u8> = (0..PIECE * 5 / 2).map(|i| (i % 251) as u8).collect();
        let up = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/file", up.local_addr().unwrap());
        let file = data.clone();
        std::thread::spawn(move || {
            for mut c in up.incoming().flatten() {
                let len = file.len() as u64;
                let Ok((_, Some((a, Some(b))))) = request(&c) else {
                    let _ = c.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                };
                let b = b.min(len - 1);
                if b - a >= PIECE {
                    let _ = c.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                let head = format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{len}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b - a + 1);
                let _ = c.write_all(head.as_bytes());
                let _ = c.write_all(&file[a as usize..=b as usize]);
            }
        });
        let base = serve(&Source { id: "abcdefghijk".into(), url, ..Source::default() }).unwrap();

        let whole = ureq::get(&base).call().unwrap();
        assert_eq!(whole.status(), 200);
        let mut got = Vec::new();
        whole.into_reader().read_to_end(&mut got).unwrap();
        assert!(got == data, "the whole file, in three pieces");

        let part = ureq::get(&base).set("Range", "bytes=1048570-").call().unwrap();
        assert_eq!(part.status(), 206);
        assert_eq!(part.header("Content-Range"), Some(format!("bytes 1048570-{}/{}", data.len() - 1, data.len()).as_str()));
        let mut got = Vec::new();
        part.into_reader().read_to_end(&mut got).unwrap();
        assert!(got == data[1048570..], "from the middle, across a piece's end");

        let other = base.replace("abcdefghijk", "zzzzzzzzzzz");
        assert!(matches!(ureq::get(&other).call(), Err(ureq::Error::Status(404, _))));
    }

    #[test]
    fn sound_languages_and_sites() {
        // yt-dlp's formats of a dubbed video: the playlist's sounds, the video's own first
        let formats = serde_json::json!([
            {"language": "ar", "format_note": "العربية - dubbed", "protocol": "m3u8_native", "vcodec": "none"},
            {"language": "en-US", "format_note": "American English - original (original)", "protocol": "m3u8_native", "vcodec": "none"},
            {"language": "es", "format_note": "Español - dubbed", "protocol": "m3u8_native", "vcodec": "none"},
            {"language": "es", "format_note": "Spanish, medium", "protocol": "https", "vcodec": "none"},
            {"language": "en-US", "format_note": "360p", "protocol": "https", "vcodec": "avc1"}
        ]);
        let l = langs(&formats);
        assert_eq!(l, [("en-US".to_string(), "American English".to_string()), ("ar".into(), "العربية".into()), ("es".into(), "Español".into())]);
        assert!(langs(&serde_json::json!([{"language": "en", "format_note": "x", "protocol": "m3u8_native", "vcodec": "none"}])).is_empty(), "none marked the video's own");
        assert!(playable("dQw4w9WgXcQ") && playable("https://soundcloud.com/a/b"));
        assert!(!playable("--exec rm") && !playable("https://a b") && !playable("ftp://x"));
        assert_eq!(key("dQw4w9WgXcQ"), "dQw4w9WgXcQ");
        assert!(key("https://soundcloud.com/a/b").chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(page("https://soundcloud.com/a/b"), "https://soundcloud.com/a/b");
        // subtitles saved beside a download
        let dir = std::env::temp_dir().join(format!("rspipe-subs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["abc.mp4", "abc.en-orig.vtt", "abc.de.vtt", "abcd.fr.vtt", "abc.en.srt"] {
            std::fs::write(dir.join(f), "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nhi\n").unwrap();
        }
        let saved = saved_subs(&dir.join("abc.mp4").display().to_string());
        assert_eq!(saved.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["de", "en-orig"]);
        assert_eq!(subtitles(&saved[0].2), vec![(1.0, 2.0, "hi".to_string())]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
