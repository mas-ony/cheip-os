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

fn format(audio: bool) -> &'static str {
    if audio { AUDIO } else { FORMAT }
}

/// googlevideo answers 403 to a request for more than a few MB at once, and
/// to GStreamer's open "Range: bytes=0-" (Cheip Web's notes, 12/2026): the
/// server below asks for the file 1 MB at a time
const PIECE: u64 = 1 << 20;

/// Where a video's file is, and the headers yt-dlp would send for it
#[derive(Clone)]
pub struct Source {
    id: String,
    url: String,
    headers: Vec<(String, String)>,
}

/// The video the player is playing: the only one the server hands out
static SOURCE: Mutex<Option<Source>> = Mutex::new(None);

/// YouTube's video ids: 11 letters, digits, - and _ (nothing else reaches the command)
pub fn valid_id(id: &str) -> bool {
    id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// yt-dlp looks the video up: several seconds and a core on a phone, so
/// only off the interface thread
pub fn find(id: &str, audio: bool) -> Result<Source, String> {
    if !valid_id(id) {
        return Err("not a YouTube video".into());
    }
    let page = format!("https://www.youtube.com/watch?v={id}");
    let out = std::process::Command::new("timeout")
        .args(["120", "nice", "-n", "12", "yt-dlp", "--no-playlist", "--no-warnings", "-f", format(audio)])
        .args(["--print", "%(url)s", "--print", "%(http_headers)j", &page])
        .output()
        .map_err(|e| format!("yt-dlp: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    match lines.next().filter(|u| u.starts_with("https://")) {
        Some(url) if out.status.success() => Ok(Source {
            id: id.to_string(),
            url: url.to_string(),
            headers: lines
                .next()
                .and_then(|j| serde_json::from_str::<std::collections::BTreeMap<String, String>>(j).ok())
                .map(|m| m.into_iter().collect())
                .unwrap_or_default(),
        }),
        _ => Err(last_error(&out.stderr)),
    }
}

fn last_error(err: &[u8]) -> String {
    let err = String::from_utf8_lossy(err);
    let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no answer");
    last.trim_start_matches("ERROR: ").chars().take(160).collect()
}

/// The percent in one of yt-dlp's progress lines (" 42.1%")
fn percent(line: &str) -> Option<u8> {
    let n = line.trim().strip_prefix("rspipe")?.trim().strip_suffix('%')?;
    n.trim().parse::<f32>().ok().map(|f| f.clamp(0.0, 100.0) as u8)
}

/// Saves the video (or its sound) in `dir` as <id>.<ext>, 1 MB a request
/// like the player; `progress` hears the percent. Off the interface thread:
/// minutes on a phone. The file's path when it is done
pub fn download(id: &str, audio: bool, dir: &std::path::Path, progress: impl Fn(u8)) -> Result<String, String> {
    use std::process::{Command, Stdio};
    if !valid_id(id) {
        return Err("not a YouTube video".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let page = format!("https://www.youtube.com/watch?v={id}");
    let out = dir.join("%(id)s.%(ext)s");
    let mut child = Command::new("nice")
        .args(["-n", "12", "yt-dlp", "--no-playlist", "--no-warnings", "--no-part", "-f", format(audio)])
        .args(["--http-chunk-size", "1M", "--newline", "--progress"])
        .args(["--progress-template", "download:rspipe %(progress._percent_str)s"])
        .args(["--print", "after_move:filepath", "-o"])
        .arg(&out)
        .arg(&page)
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

/// The address the player opens for this video (on the interface thread: it
/// only starts the server, once)
pub fn serve(src: Source) -> Result<String, String> {
    let port = port()?;
    let id = src.id.clone();
    *SOURCE.lock().unwrap_or_else(|e| e.into_inner()) = Some(src);
    Ok(format!("http://127.0.0.1:{port}/{id}"))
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
    let Some(src) = src.filter(|s| first.starts_with(&format!("GET /{} ", s.id))) else {
        return out.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    };
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout_read(Duration::from_secs(30)).build();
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
        assert!(find("bad id", false).is_err());
        assert!(download("../x", false, std::path::Path::new("/nonexistent"), |_| {}).is_err());
        assert_eq!(percent("rspipe  42.7%"), Some(42));
        assert_eq!(percent("rspipe 100.0%"), Some(100));
        assert_eq!(percent("/home/u/Videos/RSPipe/abc.mp4"), None);
        assert_eq!(percent("rspipe  N/A%"), None);
        assert_eq!(wanted("Range: bytes=10-"), Some((10, None)));
        assert_eq!(wanted("range: bytes=10-20"), Some((10, Some(20))));
        assert_eq!(wanted("Host: 127.0.0.1"), None);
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
        let base = serve(Source { id: "abcdefghijk".into(), url, headers: vec![] }).unwrap();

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
}
