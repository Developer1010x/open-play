//! A whole session against a scripted renderer on loopback: the SOAP calls go
//! out in the right order with the right arguments, the "TV" fetches the file
//! from our server with a Range request, and the session ends when the TV
//! reports it has stopped. A fake agrees with whatever we do, so this proves the
//! plumbing, not that a real TV accepts it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use openplay_dlna::{MediaSession, Phase, Renderer, Service};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

#[derive(Default)]
struct Seen {
    actions: Vec<String>,
    bodies: Vec<String>,
    fetched: Vec<u8>,
    polls: u32,
}

async fn read_request(s: &mut TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = s.read(&mut chunk).await.unwrap();
        assert!(n > 0, "client closed early");
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).into_owned();
        if let Some(end) = text.find("\r\n\r\n") {
            let len: usize = text[..end]
                .lines()
                .find_map(|l| l.strip_prefix("Content-Length: "))
                .map(|v| v.trim().parse().unwrap())
                .unwrap_or(0);
            if buf.len() >= end + 4 + len {
                return (text[..end].to_string(), text[end + 4..].to_string());
            }
        }
    }
}

fn between<'a>(s: &'a str, a: &str, b: &str) -> &'a str {
    let start = s.find(a).unwrap() + a.len();
    &s[start..start + s[start..].find(b).unwrap()]
}

async fn fetch_media(url: String, seen: Arc<Mutex<Seen>>) {
    let url = Url::parse(&url).unwrap();
    let mut s = TcpStream::connect((url.host_str().unwrap(), url.port().unwrap()))
        .await
        .unwrap();
    let req = format!("GET {} HTTP/1.1\r\nRange: bytes=2-\r\n\r\n", url.path());
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).await.unwrap();
    let text = String::from_utf8_lossy(&out).into_owned();
    assert!(text.starts_with("HTTP/1.1 206 "), "{text}");
    seen.lock().unwrap().fetched = text.split("\r\n\r\n").nth(1).unwrap().into();
}

async fn fake_tv(listener: TcpListener, seen: Arc<Mutex<Seen>>) {
    loop {
        let (mut s, _) = listener.accept().await.unwrap();
        let (head, body) = read_request(&mut s).await;
        let action = between(
            &head,
            "SOAPACTION: \"urn:schemas-upnp-org:service:AVTransport:1#",
            "\"",
        )
        .to_string();
        let mut reply = String::new();
        let for_fetch = Arc::clone(&seen);
        {
            let mut seen = seen.lock().unwrap();
            if action == "SetAVTransportURI" {
                let uri = between(&body, "<CurrentURI>", "</CurrentURI>").to_string();
                tokio::spawn(fetch_media(uri, for_fetch));
            }
            if action == "GetTransportInfo" {
                seen.polls += 1;
                let state = if seen.polls == 1 {
                    "PLAYING"
                } else {
                    "STOPPED"
                };
                reply = format!(
                    "<CurrentTransportState>{state}</CurrentTransportState>\
<CurrentTransportStatus>OK</CurrentTransportStatus><CurrentSpeed>1</CurrentSpeed>"
                );
            }
            seen.actions.push(action.clone());
            seen.bodies.push(body);
        }
        let xml = format!(
            "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body>\
<u:{action}Response xmlns:u=\"urn:schemas-upnp-org:service:AVTransport:1\">{reply}</u:{action}Response>\
</s:Body></s:Envelope>"
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n{xml}",
            xml.len()
        );
        s.write_all(resp.as_bytes()).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plays_a_file_until_the_tv_stops() {
    let dir = tempfile::tempdir().unwrap();
    // Windows allows no `<` or `>` in a file name. The `&` still shows the
    // double escaping there.
    let (file_name, escaped_title) = if cfg!(windows) {
        ("Holiday & friends.mp4", "Holiday &amp;amp; friends")
    } else {
        (
            "Holiday & <friends>.mp4",
            "Holiday &amp;amp; &amp;lt;friends&amp;gt;",
        )
    };
    let file = dir.path().join(file_name);
    std::fs::write(&file, b"0123456789").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    tokio::spawn(fake_tv(listener, Arc::clone(&seen)));

    let base = format!("http://127.0.0.1:{port}");
    let renderer = Renderer {
        name: "Fake TV".into(),
        udn: "uuid:fake".into(),
        location: Url::parse(&format!("{base}/desc.xml")).unwrap(),
        av_transport: Service {
            service_type: "urn:schemas-upnp-org:service:AVTransport:1".into(),
            control_url: Url::parse(&format!("{base}/avt")).unwrap(),
        },
        rendering_control: None,
    };
    let session = MediaSession::spawn(&tokio::runtime::Handle::current(), renderer, file);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !session.phase().is_over() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "session never ended"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(session.phase(), Phase::Ended("Finished".into()));

    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.actions[..3],
        ["Stop", "SetAVTransportURI", "Play"],
        "{:?}",
        seen.actions
    );
    assert!(seen.actions[3..].iter().all(|a| a == "GetTransportInfo"));
    // InstanceID 0, Speed 1, and the title escaped inside escaped DIDL-Lite.
    assert!(seen.bodies[1].contains("<InstanceID>0</InstanceID>"));
    assert!(seen.bodies[1].contains(&format!("&lt;dc:title&gt;{escaped_title}&lt;/dc:title&gt;")));
    assert!(seen.bodies[2].contains("<Speed>1</Speed>"));
    assert_eq!(seen.fetched, b"23456789");
}
