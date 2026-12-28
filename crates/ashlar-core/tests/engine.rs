//! The engine with a small local server in place of Are.na.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ashlar_core::api::Error;
use ashlar_core::{Config, Engine, Event, ThumbJob, ThumbKey};

const TOKEN: &str = "good-token";
const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
struct Request {
    path: String,
    token: Option<String>,
    etag: Option<String>,
}

struct Server {
    address: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = log.clone();
                thread::spawn(move || answer(stream, &log));
            }
        });
        Self { address, requests }
    }

    fn requests(&self, part: &str) -> Vec<Request> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .filter(|request| request.path.contains(part))
            .cloned()
            .collect()
    }

    fn engine(&self, cache: &Path) -> (Engine, Receiver<Event>) {
        let (sender, events) = channel();
        let sender = Mutex::new(sender);
        let config = Config {
            cache: cache.into(),
            api: format!("{}/v3", self.address),
        };
        let engine = Engine::start(config, move |event| {
            let _ = sender.lock().unwrap().send(event);
        });
        (engine.unwrap(), events)
    }
}

fn answer(mut stream: TcpStream, log: &Mutex<Vec<Request>>) {
    let mut lines = BufReader::new(stream.try_clone().unwrap())
        .lines()
        .map_while(Result::ok);
    let Some(first) = lines.next() else { return };
    let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
    let mut request = Request {
        path,
        token: None,
        etag: None,
    };
    for line in lines.take_while(|line| !line.is_empty()) {
        let Some((name, value)) = line.split_once(": ") else {
            continue;
        };
        match name.to_ascii_lowercase().as_str() {
            "authorization" => request.token = Some(value.replace("Bearer ", "")),
            "if-none-match" => request.etag = Some(value.into()),
            _ => {}
        }
    }
    log.lock().unwrap().push(request.clone());
    let (status, body) = route(&request);
    let head = format!(
        "HTTP/1.1 {status} X\r\nETag: \"1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
}

/// A user with 120 private channels.
fn route(request: &Request) -> (u16, Vec<u8>) {
    let signed_in = request.token.as_deref() == Some(TOKEN);
    let path = request.path.as_str();
    if path.starts_with("/image") {
        let mut file = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(4, 4)
            .write_to(&mut file, image::ImageFormat::Png)
            .unwrap();
        return (200, file.into_inner());
    }
    if path == "/v3/me" {
        return match signed_in {
            true => (
                200,
                br#"{"id":7,"name":"Ana","slug":"ana","email":"ana@example.com"}"#.into(),
            ),
            false => (401, b"{}".into()),
        };
    }
    if !signed_in {
        return (404, b"{}".into());
    }
    if request.etag.is_some() {
        return (304, Vec::new());
    }
    if path.starts_with("/v3/users/7/contents?type=Channel") {
        let page: usize = path.rsplit('=').next().unwrap().parse().unwrap();
        let items: Vec<String> = ((page - 1) * 50..(page * 50).min(120))
            .map(|id| format!(r#"{{"id":{id},"type":"Channel","slug":"c{id}","title":"C {id}","visibility":"private","counts":{{"contents":1}}}}"#))
            .collect();
        return (
            200,
            format!(
                r#"{{"data":[{}],"meta":{{"total_count":120}}}}"#,
                items.join(",")
            )
            .into(),
        );
    }
    if path.starts_with("/v3/channels/c1/contents") {
        return (200, br#"{"data":[{"id":1,"type":"Text","content":{"plain":"private words"}}],"meta":{"total_count":1}}"#.into());
    }
    if path == "/v3/channels/c1" {
        return (
            200,
            br#"{"id":1,"slug":"c1","title":"C 1","counts":{"contents":1}}"#.into(),
        );
    }
    (404, b"{}".into())
}

/// The next event that `pick` accepts.
fn wait<T>(events: &Receiver<Event>, mut pick: impl FnMut(Event) -> Option<T>) -> T {
    loop {
        if let Some(found) = pick(events.recv_timeout(WAIT).expect("no such event")) {
            return found;
        }
    }
}

fn wait_for_channels(events: &Receiver<Event>, count: usize) {
    wait(events, |event| match event {
        Event::Channels(list) => (list.len() == count).then_some(()),
        _ => None,
    });
}

#[test]
fn a_sign_in_gives_the_account_and_all_channels() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = server.engine(dir.path());
    engine.set_token(None);
    engine.sign_in(TOKEN.into());
    let (name, token) = wait(&events, |event| match event {
        Event::SignedIn { account, new_token } => Some((account.name, new_token)),
        _ => None,
    });
    assert_eq!((&*name, token.as_deref()), ("Ana", Some(TOKEN)));
    wait_for_channels(&events, 120);
    assert_eq!(server.requests("/users/7/").len(), 3);
}

#[test]
fn a_refused_token_changes_nothing() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = server.engine(dir.path());
    engine.set_token(None);
    engine.sign_in("wrong".into());
    let error = wait(&events, |event| match event {
        Event::SignInFailed(error) => Some(error),
        Event::SignedIn { .. } => panic!("signed in"),
        _ => None,
    });
    assert_eq!(error, Error::BadToken);
    assert!(server.requests("/users/").is_empty());
}

#[test]
fn a_restart_shows_the_cache_and_then_checks_it() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    {
        let (engine, events) = server.engine(dir.path());
        engine.sign_in(TOKEN.into());
        wait_for_channels(&events, 120);
    }
    let (engine, events) = server.engine(dir.path());
    engine.set_token(Some(TOKEN.into()));
    // The first two events are from the cache.
    assert!(matches!(
        events.recv_timeout(WAIT),
        Ok(Event::SignedIn {
            new_token: None,
            ..
        })
    ));
    assert!(matches!(events.recv_timeout(WAIT), Ok(Event::Channels(list)) if list.len() == 120));
    wait_for_channels(&events, 120);
    let requests = server.requests("/users/7/");
    assert_eq!(requests.len(), 6);
    assert!(requests[3..].iter().all(|request| request.etag.is_some()));
}

#[test]
fn a_sign_out_deletes_the_private_data() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = server.engine(dir.path());
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    let slug: Arc<str> = "c1".into();
    let open = engine.open(slug.clone());
    engine.want_pages(open, &slug, &[1, 0]);
    let mut left = 2;
    wait(&events, |event| {
        left -= u32::from(matches!(event, Event::Page { .. } | Event::Info { .. }));
        (left == 0).then_some(())
    });
    assert_eq!(engine.last_opened().as_deref(), Some("c1"));
    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    assert_eq!(engine.last_opened(), None);
    for file in std::fs::read_dir(dir.path()).unwrap().flatten() {
        if let Ok(bytes) = std::fs::read(file.path()) {
            assert!(
                !bytes.windows(13).any(|part| part == b"private words"),
                "{file:?}"
            );
        }
    }
    // The next request has no token.
    let open = engine.open(slug.clone());
    engine.want_pages(open, &slug, &[1]);
    wait(&events, |event| {
        matches!(event, Event::PageFailed { .. }).then_some(())
    });
    assert_eq!(server.requests("/c1/contents").last().unwrap().token, None);
}

#[test]
fn requests_wait_until_the_token_is_known() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = server.engine(dir.path());
    let slug: Arc<str> = "c1".into();
    let open = engine.open(slug.clone());
    engine.want_pages(open, &slug, &[1]);
    thread::sleep(Duration::from_millis(100));
    assert!(server.requests("/channels/").is_empty());
    engine.set_token(Some(TOKEN.into()));
    wait(&events, |event| {
        matches!(event, Event::Page { .. }).then_some(())
    });
}

#[test]
fn the_token_does_not_go_to_the_image_server() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = server.engine(dir.path());
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    let url: Arc<str> = format!("{}/image.png", server.address).into();
    engine.want_thumbs(vec![ThumbJob {
        key: ThumbKey::new(&url),
        url,
        px: 128,
    }]);
    wait(&events, |event| {
        matches!(event, Event::Thumb { .. }).then_some(())
    });
    assert_eq!(server.requests("/image")[0].token, None);
}
