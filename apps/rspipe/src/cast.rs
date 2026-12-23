//! FORK ONLY: a video sent to a TV on the same Wi-Fi by DLNA (UPnP's
//! MediaRenderer): an SSDP search finds the TVs, SOAP calls to their
//! AVTransport tell them what to play, and the TV fetches the video from
//! YouTube itself (the address yt-dlp found, which works from the same network)

use std::net::UdpSocket;
use std::time::{Duration, Instant};

/// A TV: its name and the address that takes its orders
#[derive(Clone, Debug, PartialEq)]
pub struct Tv {
    pub name: String,
    pub control: String,
}

const AVT: &str = "urn:schemas-upnp-org:service:AVTransport:1";

/// The TVs that answer within three seconds (off the interface thread)
pub fn find() -> Vec<Tv> {
    let Ok(s) = UdpSocket::bind(("0.0.0.0", 0)) else { return Vec::new() };
    let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
    let ask = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n";
    // UDP may lose one
    for _ in 0..2 {
        let _ = s.send_to(ask.as_bytes(), ("239.255.255.250", 1900));
    }
    let (mut places, mut buf) = (Vec::new(), [0u8; 4096]);
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        let Ok(n) = s.recv(&mut buf) else { continue };
        if let Some(l) = location(&String::from_utf8_lossy(&buf[..n])).filter(|l| !places.contains(l)) {
            places.push(l);
        }
    }
    places.iter().filter_map(|p| describe(p)).collect()
}

/// The description's address in an SSDP answer (plain http, on this network)
fn location(answer: &str) -> Option<String> {
    answer
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("location").then(|| v.trim().to_string())
        })
        .filter(|u| u.starts_with("http://"))
}

/// A renderer's name and AVTransport control address, from its description
fn describe(place: &str) -> Option<Tv> {
    let xml = ureq::get(place).timeout(Duration::from_secs(5)).call().ok()?.into_string().ok()?;
    let service = xml.split("<service>").find(|s| s.contains(AVT))?;
    let name = tag(&xml, "friendlyName")?.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">");
    Some(Tv { name, control: join(place, tag(service, "controlURL")?)? })
}

/// The text of the first <name> element
fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let a = xml.find(&format!("<{name}>"))? + name.len() + 2;
    let b = xml[a..].find(&format!("</{name}>"))? + a;
    Some(xml[a..b].trim())
}

/// An address in a description, made whole against the description's own;
/// only on the same device (a device naming another one is ignored)
fn join(base: &str, path: &str) -> Option<String> {
    let host_end = base.get(7..)?.find('/').map_or(base.len(), |i| i + 7);
    let host = &base[..host_end];
    if path.starts_with("http://") {
        return path.strip_prefix(host).filter(|rest| rest.starts_with('/')).map(|_| path.to_string());
    }
    if path.starts_with('/') {
        return Some(format!("{host}{path}"));
    }
    let dir = base.rfind('/').filter(|&i| i >= host_end).unwrap_or(host_end);
    Some(format!("{}/{path}", &base[..dir]))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn soap(tv: &Tv, action: &str, args: &str) -> Result<(), String> {
    let body = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{action} xmlns:u="{AVT}"><InstanceID>0</InstanceID>{args}</u:{action}></s:Body></s:Envelope>"#
    );
    ureq::post(&tv.control)
        .timeout(Duration::from_secs(10))
        .set("Content-Type", "text/xml; charset=\"utf-8\"")
        .set("SOAPAction", &format!("\"{AVT}#{action}\""))
        .send_string(&body)
        .map(|_| ())
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("{action}: {code}"),
            e => e.to_string(),
        })
}

/// The TV plays this address: YouTube's HLS playlist, else the one file
pub fn play(tv: &Tv, url: &str, title: &str) -> Result<(), String> {
    let kind = if url.contains("/manifest/hls") {
        "application/vnd.apple.mpegURL"
    } else if url.contains("mime=audio") {
        "audio/mp4"
    } else {
        "video/mp4"
    };
    let meta = format!(
        r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/"><item id="0" parentID="-1" restricted="1"><dc:title>{}</dc:title><upnp:class>object.item.videoItem</upnp:class><res protocolInfo="http-get:*:{kind}:*">{}</res></item></DIDL-Lite>"#,
        esc(title),
        esc(url)
    );
    soap(tv, "SetAVTransportURI", &format!("<CurrentURI>{}</CurrentURI><CurrentURIMetaData>{}</CurrentURIMetaData>", esc(url), esc(&meta)))?;
    soap(tv, "Play", "<Speed>1</Speed>")
}

pub fn stop(tv: &Tv) -> Result<(), String> {
    soap(tv, "Stop", "")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn answers_and_addresses() {
        let a = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nLOCATION: http://192.0.2.10:52323/MediaRenderer.xml\r\nST: x\r\n\r\n";
        assert_eq!(location(a).as_deref(), Some("http://192.0.2.10:52323/MediaRenderer.xml"));
        assert_eq!(location("Location: https://tv/x.xml\r\n"), None);
        let base = "http://10.0.0.5:8080/dev/desc.xml";
        assert_eq!(join(base, "/upnp/control/AVTransport").as_deref(), Some("http://10.0.0.5:8080/upnp/control/AVTransport"));
        assert_eq!(join(base, "ctl/avt").as_deref(), Some("http://10.0.0.5:8080/dev/ctl/avt"));
        assert_eq!(join("http://10.0.0.5:8080", "avt").as_deref(), Some("http://10.0.0.5:8080/avt"));
        assert_eq!(join(base, "http://10.0.0.5:8080/avt").as_deref(), Some("http://10.0.0.5:8080/avt"));
        assert_eq!(join(base, "http://10.0.0.5:80801/avt"), None, "another port");
        assert_eq!(join(base, "http://example.com/avt"), None, "another device");
        assert_eq!(tag("<root><friendlyName> TV </friendlyName></root>", "friendlyName"), Some("TV"));
    }

    #[test]
    fn tells_the_tv_what_to_play() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let tv = Tv { name: "TV".into(), control: format!("http://{}/avt", l.local_addr().unwrap()) };
        let calls = std::thread::spawn(move || {
            let mut got = Vec::new();
            for c in l.incoming().take(2).flatten() {
                let mut r = BufReader::new(&c);
                let (mut action, mut len) = (String::new(), 0);
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    let (k, v) = h.split_once(':').unwrap_or_default();
                    match k.to_ascii_lowercase().as_str() {
                        "soapaction" => action = v.trim().to_string(),
                        "content-length" => len = v.trim().parse().unwrap(),
                        _ => {}
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                got.push((action, String::from_utf8(body).unwrap()));
                (&c).write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }
            got
        });
        play(&tv, "https://manifest.googlevideo.com/api/manifest/hls_variant/a?x=1&y=<2>", "Rock & roll").unwrap();
        let got = calls.join().unwrap();
        assert_eq!(got[0].0, format!("\"{AVT}#SetAVTransportURI\""));
        assert!(got[0].1.contains("<CurrentURI>https://manifest.googlevideo.com/api/manifest/hls_variant/a?x=1&amp;y=&lt;2&gt;</CurrentURI>"), "{}", got[0].1);
        assert!(got[0].1.contains("application/vnd.apple.mpegURL") && got[0].1.contains("Rock &amp;amp; roll"));
        assert_eq!(got[1].0, format!("\"{AVT}#Play\""));
    }
}
