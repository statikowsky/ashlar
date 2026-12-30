//! The engine with a small local server in place of Are.na.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ashlar_core::api::Error;
use ashlar_core::page::{self, Look, Sort};
use ashlar_core::store::Store;
use ashlar_core::{
    Addition, Block, BlockJob, BlockOrder, Call, Checkup, Config, ConnectionOrder, Deletion,
    Describer, Engine, Event, Eyes, Fields, FileState, Groups, Item, Key, Kind, Limits, Link,
    Linking, Missing, Model, ModelFile, NewChannel, Outcome, Part, PictureJob, Piece, Progress,
    Query, Refusal, Remark, Removal, Report, Revision, Shift, Sight, Sights, Step, SyncState,
    Target, ThumbJob, ThumbKey, Visibility, Where,
};

const TOKEN: &str = "good-token";
const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
struct Request {
    method: String,
    path: String,
    body: serde_json::Value,
    /// The body of an upload, and its type.
    file: Vec<u8>,
    kind: Option<String>,
    host: String,
    token: Option<String>,
    etag: Option<String>,
    range: Option<String>,
}

/// What changes on the server.
#[derive(Default)]
struct World {
    /// The block and the channel of each connection. The number of the first
    /// one is 1.
    links: Vec<Option<(u64, u64)>>,
    /// The titles of the new channels. The number of the first one is 1000.
    channels: Vec<String>,
    /// The newest channel is not in this number of the next lists.
    late: usize,
    /// The channel 30, from the top: the connection and the item. The number
    /// of a channel is less than 1000.
    shelf: Vec<(u64, u64)>,
    /// The blocks that the user made. The number of the first one is 9000.
    blocks: Vec<New>,
    /// The next request for the channel 30 gets no answer.
    deaf: bool,
    /// The channel 30 does not exist now.
    deleted: bool,
    /// The comments on the block 60. The number of the first one is 1.
    comments: Vec<Option<serde_json::Value>>,
}

struct New {
    value: String,
    title: Option<String>,
    /// The server needs this number of requests to complete the block.
    waits: usize,
}

impl New {
    fn json(&self, host: &str) -> String {
        let is_address = self.value.starts_with("http");
        let mut json = match (self.waits, is_address) {
            (0, false) => serde_json::json!({
                "type": "Text", "content": { "plain": self.value, "markdown": self.value },
            }),
            (0, true) if self.value.contains("arena_images-temp") => {
                serde_json::json!({ "type": "Image", "image": {
                    "src": format!("http://{host}/original/190"), "filename": "new.png",
                    "small": { "src": format!("http://{host}/image/190"), "width": 4, "height": 4 },
                } })
            }
            (0, true) => serde_json::json!({ "type": "Link", "source": { "url": self.value } }),
            _ => serde_json::json!({ "type": "PendingBlock", "state": "processing" }),
        };
        json["title"] = self.title.clone().into();
        json.to_string()[1..].into()
    }
}

/// The number of the channel of [`World::shelf`].
const SHELF: u64 = 30;

impl World {
    /// Gives the position of a connection. The top one has the highest number.
    fn position(&self, connection: u64) -> Option<usize> {
        let place = self.shelf.iter().position(|(id, _)| *id == connection)?;
        Some(self.shelf.len() - place)
    }

    fn insert(&mut self, item: u64, position: Option<usize>) -> u64 {
        let connection = 1 + self.shelf.iter().map(|(id, _)| *id).max().unwrap_or(500);
        let place = position.map_or(0, |position| self.shelf.len() + 1 - position);
        self.shelf.insert(place, (connection, item));
        connection
    }

    /// The items of the channel 30, from the top.
    fn items(&self) -> Vec<u64> {
        self.shelf.iter().map(|(_, item)| *item).collect()
    }

    fn shelf_page(&mut self, query: &str, host: &str) -> String {
        for block in &mut self.blocks {
            block.waits = block.waits.saturating_sub(1);
        }
        let page = query.rsplit('=').next().unwrap().parse::<usize>().unwrap();
        let start = (page - 1) * 50;
        let items = self.shelf.iter().enumerate().skip(start).take(50);
        let items = items.map(|(index, (connection, item))| {
            let kind = if *item < 1000 { "Channel" } else { "Text" };
            let position = self.shelf.len() - index;
            if let Some(new) = item.checked_sub(9000) {
                let new = self.blocks[new as usize].json(host);
                return format!(
                    r#"{{"id":{item},"connection":{{"id":{connection},"position":{position},
                    "connected_by":{{"id":7}}}},{new}"#
                );
            }
            format!(
                r#"{{"id":{item},"type":"{kind}","slug":"x{item}","content":{{"plain":"text {item}"}},
                "connection":{{"id":{connection},"position":{position}}}}}"#
            )
        });
        let items = items.collect::<Vec<_>>().join(",");
        let total = self.shelf.len();
        format!(r#"{{"data":[{items}],"meta":{{"total_count":{total}}}}}"#)
    }
}

struct Server {
    address: String,
    requests: Arc<Mutex<Vec<Request>>>,
    world: Arc<Mutex<World>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let world = Arc::new(Mutex::new(World::default()));
        let state = world.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (log, state) = (log.clone(), state.clone());
                thread::spawn(move || answer(stream, &log, &state));
            }
        });
        Self {
            address,
            requests,
            world,
        }
    }

    /// The requests that change something.
    fn changes(&self) -> Vec<Request> {
        let mut requests = self.requests("/v3/");
        requests.retain(|request| request.method != "GET");
        requests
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
        self.slow_engine(cache, Duration::ZERO)
    }

    fn slow_engine(&self, cache: &Path, pace: Duration) -> (Engine, Receiver<Event>) {
        self.engine_with(cache, pace, None)
    }

    fn engine_with(
        &self,
        cache: &Path,
        pace: Duration,
        eyes: Option<Box<dyn Eyes>>,
    ) -> (Engine, Receiver<Event>) {
        self.start_engine(Config {
            pace,
            eyes,
            ..Config::new(cache.into())
        })
    }

    fn start_engine(&self, mut config: Config) -> (Engine, Receiver<Event>) {
        let (sender, events) = channel();
        let sender = Mutex::new(sender);
        config.api = format!("{}/v3", self.address);
        let engine = Engine::start(config, move |event| {
            let _ = sender.lock().unwrap().send(event);
        });
        (engine.unwrap(), events)
    }
}

fn answer(mut stream: TcpStream, log: &Mutex<Vec<Request>>, world: &Mutex<World>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut lines = reader.by_ref().lines().map_while(Result::ok);
    let Some(first) = lines.next() else { return };
    let mut words = first.split(' ').map(str::to_owned);
    let mut length = 0;
    let mut request = Request {
        method: words.next().unwrap_or_default(),
        path: words.next().unwrap_or_default(),
        body: serde_json::Value::Null,
        file: Vec::new(),
        kind: None,
        host: String::new(),
        token: None,
        etag: None,
        range: None,
    };
    for line in lines.take_while(|line| !line.is_empty()) {
        let Some((name, value)) = line.split_once(": ") else {
            continue;
        };
        match name.to_ascii_lowercase().as_str() {
            "host" => request.host = value.into(),
            "authorization" => request.token = Some(value.replace("Bearer ", "")),
            "if-none-match" => request.etag = Some(value.into()),
            "range" => request.range = Some(value.into()),
            "content-type" => request.kind = Some(value.into()),
            "content-length" => length = value.parse().unwrap(),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    request.body = serde_json::from_slice(&body).unwrap_or_default();
    if request.path.starts_with("/upload") {
        request.file = body;
    }
    log.lock().unwrap().push(request.clone());
    // Time for an undo.
    if request.path.starts_with("/upload/slow") {
        thread::sleep(Duration::from_millis(300));
    }
    let changed = change(&request, &mut world.lock().unwrap());
    let (mut status, mut body) = changed.unwrap_or_else(|| route(&request));
    // The connection breaks before the answer.
    if status == 0 {
        return;
    }
    let range = request.range.as_deref();
    if let Some(start) = range.and_then(|range| range[6..].strip_suffix('-')) {
        body.drain(..start.parse::<usize>().unwrap());
        status = 206;
    }
    let head = format!(
        "HTTP/1.1 {status} X\r\nETag: \"1\"\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
        body.len(),
        limits(&request),
    );
    let _ = stream.write_all(head.as_bytes());
    if request.path.starts_with("/slow") {
        for byte in body {
            thread::sleep(Duration::from_millis(20));
            if stream.write_all(&[byte]).is_err() {
                return;
            }
        }
        return;
    }
    // A connection that breaks in the middle of the file.
    if request.path.starts_with("/cut") {
        body.truncate(WEIGHT.len() / 2 * usize::from(range.is_none()));
    }
    let _ = stream.write_all(&body);
}

/// The limits of the API are so high that no test reaches them.
fn limits(request: &Request) -> String {
    let bucket = match request.method.as_str() {
        _ if !request.path.starts_with("/v3/") => return String::new(),
        "GET" => "read-minute",
        _ => "write-hour",
    };
    let limits = [
        ("Tier", "free"),
        ("Bucket", bucket),
        ("Limit", "9000"),
        ("Remaining", "8000"),
        // This time is over, so the budget is always full.
        ("Reset", "1000"),
    ];
    let lines = limits.map(|(name, value)| format!("X-RateLimit-{name}: {value}\r\n"));
    lines.concat()
}

/// The changes, and the requests that show them. The number of the block says
/// what goes wrong.
fn change(request: &Request, world: &mut World) -> Option<(u16, Vec<u8>)> {
    let (path, body) = (request.path.as_str(), &request.body);
    if path.starts_with("/upload/") {
        return Some((200, Vec::new()));
    }
    if request.token.as_deref() != Some(TOKEN) {
        return None;
    }
    let channel = |index: usize, title: &str| {
        let id = 1000 + index;
        serde_json::json!({
            "id": id, "type": "Channel", "slug": format!("n{id}"),
            "title": title, "visibility": "private",
        })
        .to_string()
    };
    match (request.method.as_str(), path) {
        ("POST", "/v3/channels") => {
            let title = body["title"].as_str().unwrap();
            world.channels.push(title.into());
            let answer = channel(world.channels.len() - 1, title);
            let status = if title == "Lost" { 0 } else { 201 };
            Some((status, answer.into()))
        }
        ("POST", "/v3/connections") => {
            let block = body["connectable_id"].as_u64().unwrap();
            let error = |message| format!(r#"{{"details":{{"message":"{message}"}}}}"#).into();
            match block {
                403 => return Some((403, b"{}".into())),
                422 => return Some((422, error("No more blocks."))),
                429 => return Some((429, b"{}".into())),
                500 => return Some((0, Vec::new())),
                _ => {}
            }
            let to = body["channels"][0]["id"].as_u64().unwrap();
            if to == SHELF {
                let position = body["channels"][0]["position"].as_u64();
                let id = world.insert(block, position.map(|position| position as usize));
                let answer = format!(r#"{{"data":[{{"id":{id}}}]}}"#);
                return Some((if block == 1408 { 0 } else { 201 }, answer.into()));
            }
            world.links.push(Some((block, to)));
            let answer = format!(r#"{{"data":[{{"id":{}}}]}}"#, world.links.len());
            Some((if block == 408 { 0 } else { 201 }, answer.into()))
        }
        ("POST", _) if path.ends_with("/move") => {
            let id: u64 = path.split('/').nth(3)?.parse().ok()?;
            let place = world.shelf.iter().position(|(it, _)| *it == id)?;
            let item = world.shelf.remove(place);
            if item.1 == 1403 {
                world.shelf.insert(place, item);
                return Some((403, b"{}".into()));
            }
            let count = world.shelf.len();
            let place = match body["movement"].as_str().unwrap() {
                "move_to_top" => 0,
                "move_to_bottom" => count,
                _ => count + 1 - body["position"].as_u64().unwrap() as usize,
            };
            world.shelf.insert(place, item);
            // The answer is lost.
            let status = if item.1 == 1408 { 0 } else { 200 };
            Some((
                status,
                format!(r#"{{"id":{id},"position":{}}}"#, count + 1 - place).into(),
            ))
        }
        ("GET", _) if path.contains("/comments?") => {
            let list: Vec<_> = world.comments.iter().flatten().collect();
            let answer = serde_json::json!({ "data": list, "meta": { "total_count": list.len() } });
            Some((200, answer.to_string().into()))
        }
        ("POST", _) if path.ends_with("/comments") => {
            let text = body["body"].as_str().unwrap();
            if text == "refused" {
                return Some((403, b"{}".into()));
            }
            let id = 1 + world.comments.len();
            let comment = serde_json::json!({
                "id": id, "type": "Comment", "body": { "markdown": text },
                "created_at": format!("2026-01-01T00:00:{id:02}Z"),
                "user": { "id": 7, "type": "User", "name": "Ana" },
            });
            world.comments.push(Some(comment.clone()));
            let status = if text == "lost" { 0 } else { 201 };
            Some((status, comment.to_string().into()))
        }
        ("DELETE", _) if path.starts_with("/v3/comments/") => {
            let id: usize = path.rsplit('/').next()?.parse().ok()?;
            let there = world.comments[id - 1].take().is_some();
            Some((if there { 204 } else { 404 }, Vec::new()))
        }
        ("POST", "/v3/uploads/presign") => {
            let file = &body["files"][0];
            let name = file["filename"].as_str().unwrap();
            let answer = serde_json::json!({ "files": [{
                "upload_url": format!("http://{}/upload/{name}", request.host),
                "key": format!("uploads/{name}"),
                "content_type": file["content_type"],
            }]});
            Some((201, answer.to_string().into()))
        }
        ("POST", "/v3/blocks") => {
            assert_eq!(body["channels"][0]["id"], SHELF);
            let value = body["value"].as_str().unwrap().to_owned();
            if value == "refused" {
                return Some((403, b"{}".into()));
            }
            let id = 9000 + world.blocks.len() as u64;
            let new = New {
                waits: if value.starts_with("http") { 3 } else { 0 },
                title: body["title"].as_str().map(str::to_owned),
                value,
            };
            let answer = format!(r#"{{"id":{id},{}"#, new.json(&request.host));
            let is_lost = new.value.contains("lost");
            world.deaf = new.value.contains("deaf");
            world.blocks.push(new);
            world.insert(id, None);
            Some((if is_lost { 0 } else { 201 }, answer.into()))
        }
        ("PUT", _) => {
            if body["title"] == "refused" {
                return Some((403, b"{}".into()));
            }
            let (kind, id) = path.strip_prefix("/v3/")?.split_once('/')?;
            let kind = if kind == "channels" {
                "Channel"
            } else {
                "Text"
            };
            let id: u64 = id.parse().ok()?;
            let mut item = serde_json::json!({
                "id": id, "type": kind, "slug": format!("c{id}"), "title": "old",
                "content": { "plain": body["content"], "markdown": body["content"] },
                "visibility": body["visibility"],
            });
            if let Some(title) = body.get("title") {
                item["title"] = title.clone();
            }
            Some((200, item.to_string().into()))
        }
        ("GET", "/v3/channels/77") => {
            let texts = r#"{"id":77,"title":"A","description":{"markdown":"**b**","plain":"b"},"can":{"update":false}}"#;
            Some((200, texts.into()))
        }
        ("GET", "/v3/blocks/77") => {
            let texts = r#"{"id":77,"type":"Text","title":null,"content":{"markdown":"a\n\n_b_","plain":"a b"},"can":{"manage":true}}"#;
            Some((200, texts.into()))
        }
        ("DELETE", "/v3/channels/30") => {
            let status = if world.deleted { 404 } else { 204 };
            world.deleted = true;
            Some((status, Vec::new()))
        }
        ("DELETE", "/v3/channels/31") => Some((403, b"{}".into())),
        ("DELETE", _) => {
            let id = path.strip_prefix("/v3/connections/")?;
            let shelf = &mut world.shelf;
            let number = id.parse::<u64>().ok()?;
            if let Some(place) = shelf.iter().position(|(id, _)| *id == number) {
                // A block that nobody can remove.
                if shelf[place].1 == 1403 {
                    return Some((403, b"{}".into()));
                }
                shelf.remove(place);
                return Some((204, Vec::new()));
            }
            let link = world.links.get_mut(id.parse::<usize>().ok()? - 1)?;
            Some((if link.take().is_some() { 204 } else { 404 }, Vec::new()))
        }
        ("GET", _) if path.starts_with("/v3/connections/") => {
            let id = path.rsplit('/').next()?.parse().ok()?;
            let position = world.position(id);
            let answer = position.map(|it| format!(r#"{{"id":{id},"position":{it}}}"#));
            let status = if answer.is_some() { 200 } else { 404 };
            Some((status, answer.unwrap_or_default().into()))
        }
        // The other tests have the usual channel 30.
        (_, "/v3/channels/c30") if !world.shelf.is_empty() => {
            let total = world.shelf.len();
            let counts = format!(r#""counts":{{"contents":{total}}}"#);
            let answer = format!(r#"{{"id":30,"slug":"c30","title":"C 30",{counts}}}"#);
            Some((200, answer.into()))
        }
        (_, _)
            if !world.shelf.is_empty()
                && ["c30", "30"]
                    .iter()
                    .any(|slug| path.starts_with(&format!("/v3/channels/{slug}/contents?"))) =>
        {
            let status = if std::mem::take(&mut world.deaf) {
                0
            } else {
                200
            };
            Some((status, world.shelf_page(path, &request.host).into()))
        }
        (_, _) if path.contains("type=Channel&sort=created_at_desc") => {
            let is_late = world.late > 0;
            world.late = world.late.saturating_sub(1);
            let known = world.channels.len() - usize::from(is_late);
            let channels = world.channels[..known].iter().enumerate();
            let channels = channels.map(|(index, title)| channel(index, title));
            let list = channels.collect::<Vec<_>>().join(",");
            Some((
                200,
                format!(r#"{{"data":[{list}],"meta":{{"total_count":1}}}}"#).into(),
            ))
        }
        (_, _) if path.contains("/connections?filter=OWN") => {
            let block = path.split('/').nth(3)?.parse::<u64>().ok()?;
            let links = world.links.iter().enumerate();
            let links = links.filter_map(|(index, link)| {
                let channel = link.filter(|link| link.0 == block)?.1;
                let id = index + 1;
                Some(format!(r#"{{"id":{channel},"connection":{{"id":{id}}}}}"#))
            });
            let list = links.collect::<Vec<_>>().join(",");
            Some((200, format!(r#"{{"data":[{list}]}}"#).into()))
        }
        _ => None,
    }
}

/// A user with 120 private channels. Channel 1 has a text, channel 9 gives an
/// error, and each other one has an image. The small image 7 and the original
/// image 8 do not exist. The channels 2 and 3 have the same original.
fn route(request: &Request) -> (u16, Vec<u8>) {
    let signed_in = request.token.as_deref() == Some(TOKEN);
    let path = request.path.as_str();
    match path.split_once("/model/") {
        Some((_, "words.txt")) => return (200, LIST.into()),
        Some(("/damaged", _)) => return (200, vec![7; WEIGHT.len()]),
        Some((_, "image-weight.bin")) => return (200, WEIGHT.to_vec()),
        Some(_) => return (404, Vec::new()),
        None => {}
    }
    if let Some(id) = path.strip_prefix("/original/") {
        return match id {
            "8" => (404, Vec::new()),
            _ => (200, format!("file {id}").into()),
        };
    }
    if path == "/slow" {
        return (200, vec![0; 2000]);
    }
    if path == "/image/7" {
        return (404, Vec::new());
    }
    if path.starts_with("/image") {
        let id = path.rsplit('/').next().and_then(|id| id.parse().ok());
        return (200, png(id.unwrap_or(0)));
    }
    if path == "/v3/me" {
        return match signed_in {
            true => (
                200,
                br#"{"id":7,"name":"Ana","slug":"ana","email":"ana@example.com","counts":{"channels":1,"notifications":2}}"#.into(),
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
            .map(|id| format!(r#"{{"id":{id},"type":"Channel","slug":"c{id}","title":"C {}","visibility":"private","updated_at":"1","counts":{{"contents":1}}}}"#, if id == 11 { 10 } else { id }))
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
    if let Some(query) = path.strip_prefix("/v3/search?query=") {
        if query.starts_with("expensive") {
            return (403, b"{}".into());
        }
        let page: usize = path.rsplit('=').next().unwrap().parse().unwrap();
        let items: Vec<_> = ((page - 1) * 50..(page * 50).min(70))
            .map(|id| match id % 3 {
                0 => {
                    format!(r#"{{"id":{id},"type":"Channel","slug":"c{id}","updated_at":"{id}"}}"#)
                }
                1 => format!(r#"{{"id":{id},"type":"User","name":"P{id}"}}"#),
                _ => format!(r#"{{"id":{id},"type":"Text","content":{{"plain":"x"}}}}"#),
            })
            .collect();
        let items = items.join(",");
        let answer = format!(r#"{{"data":[{items}],"meta":{{"total_count":70}}}}"#);
        return (200, answer.into());
    }
    if let Some(query) = path.strip_prefix("/v3/me/feed?limit=50") {
        return (200, feed_part(query).into());
    }
    if path.starts_with("/v3/me/notifications?") {
        let who = r#"{"id":8,"type":"User","name":"Eva"}"#;
        let news = [1, 2, 3].map(|id| {
            format!(
                r#"{{"id":{id},"type":"Notification","kind":"followed_user","actor":{who},
                "item":{who},"target":null,"parent":null,"is_read":{}}}"#,
                id == 3
            )
        });
        let news = news.join(",");
        let answer =
            format!(r#"{{"data":[{news}],"meta":{{"next_cursor":null,"has_more":false}}}}"#);
        return (200, answer.into());
    }
    if path == "/v3/me/notifications/2/read" {
        return (200, br#"{"meta":{"notifications":1},"data":{}}"#.into());
    }
    if path == "/v3/me/notifications/read" {
        return (200, br#"{"meta":{"notifications":0}}"#.into());
    }
    // A person and a group with 60 channels. The rows of a page have the
    // opposite order.
    if let Some(query) = path.split_once("/contents?type=Channel&sort=updated_at_desc&per=50&page=")
        && ["/v3/users/eva", "/v3/groups/3"].contains(&query.0)
    {
        let page: usize = query.1.parse().unwrap();
        let ids = (page - 1) * 50..(page * 50).min(60);
        let items: Vec<String> = ids
            .rev()
            .map(|id| {
                format!(
                    r#"{{"id":{id},"type":"Channel","slug":"p{id}","updated_at":"{}"}}"#,
                    900 - id
                )
            })
            .collect();
        let items = items.join(",");
        let answer = format!(r#"{{"data":[{items}],"meta":{{"total_count":60}}}}"#);
        return (200, answer.into());
    }
    if path == "/v3/users/eva" {
        let person = r#"{"id":8,"type":"User","name":"Eva\nN","bio":{"plain":"Signs\n\nand stairs"},"counts":{"channels":64}}"#;
        return (200, person.into());
    }
    if path == "/v3/groups/3" {
        let group =
            r#"{"id":3,"type":"Group","name":"Team","description":null,"counts":{"channels":60}}"#;
        return (200, group.into());
    }
    if let Some(query) = path.strip_prefix("/v3/users/7/following?type=Channel&per=50&page=") {
        let page: usize = query.parse().unwrap();
        let items: Vec<String> = ((page - 1) * 50..(page * 50).min(60))
            .map(|id| format!(r#"{{"id":{id},"type":"Channel","slug":"f{id}","title":"F {id}"}}"#))
            .collect();
        let items = items.join(",");
        let answer = format!(r#"{{"data":[{items}],"meta":{{"total_count":60}}}}"#);
        return (200, answer.into());
    }
    if let Some(query) = path.strip_prefix("/v3/channels/dates/contents?") {
        return (200, dated_page(query).into());
    }
    if path == "/v3/channels/dates" {
        return (
            200,
            br#"{"id":5,"slug":"dates","title":"Dates","counts":{"contents":60}}"#.into(),
        );
    }
    if path.starts_with("/v3/channels/view/contents") {
        let size = png(0).len().to_string();
        let view = VIEW.replace("HOST", &request.host).replace("SIZE", &size);
        return (200, view.into());
    }
    if path == "/v3/blocks/777" {
        return (
            200,
            br#"{"id":777,"type":"Text","content":{"markdown":"**new**"}}"#.into(),
        );
    }
    if path.starts_with("/v3/blocks/1/connections?") {
        // 150 channels, and the one with the highest number is the newest.
        let mut ids: Vec<u32> = (1..=150).collect();
        if path.contains("sort=created_at_desc") {
            ids.reverse();
        }
        let start = if path.ends_with("&page=2") { 100 } else { 0 };
        let rows = ids.iter().skip(start).take(100);
        let rows: Vec<_> = rows
            .map(|id| format!(r#"{{"id":{id},"type":"Channel","slug":"c{id}","title":"C {id}"}}"#))
            .collect();
        let rows = rows.join(",");
        let json = format!(r#"{{"data":[{rows}],"meta":{{"total_count":150}}}}"#);
        return (200, json.into());
    }
    if path.starts_with("/v3/channels/c1/contents") {
        return (200, br#"{"data":[{"id":1,"type":"Text","content":{"plain":"private words"}}],"meta":{"total_count":1}}"#.into());
    }
    let contents = path.strip_prefix("/v3/channels/c");
    if let Some((id, _)) = contents.and_then(|rest| rest.split_once("/contents"))
        && id != "9"
    {
        let host = &request.host;
        let file = if id == "3" { "2" } else { id };
        let size = format!("file {file}").len();
        return (200, format!(r#"{{"data":[{{"id":{id},"type":"Image","description":{{"plain":"all words"}},"image":{{"src":"http://{host}/original/{file}","filename":"p{id}.png","file_size":{size},"small":{{"src":"http://{host}/image/{id}","width":4,"height":4}}}}}}],"meta":{{"total_count":1}}}}"#).into());
    }
    if path == "/v3/channels/c1" {
        return (
            200,
            br#"{"id":1,"slug":"c1","title":"C 1","counts":{"contents":1}}"#.into(),
        );
    }
    (404, b"{}".into())
}

/// The feed has 130 connections in parts of 40, and each part also has news
/// that Ashlar does not know. The cursor is the number of the next one.
fn feed_part(query: &str) -> String {
    let start = query
        .strip_prefix("&next=c%2F")
        .map_or(0, |next| next.parse().unwrap());
    let end = 130.min(start + 40);
    let news = (start..end).map(|id| {
        format!(
            r#"{{"id":{id},"type":"Activity","kind":"added_block_to_channel","created_at":"1970-01-01T00:00:09Z",
            "actor":{{"id":8,"type":"User","name":"Eva"}},"target":{{"id":4,"type":"Channel","slug":"s","title":"S"}},
            "item":{{"id":{},"type":"Text","content":{{"plain":"text","markdown":"**text** {id}"}}}},"parent":null}}"#,
            id + 1000
        )
    });
    let news = news.collect::<Vec<_>>().join(",");
    let next = if end < 130 {
        format!(r#""c/{end}""#)
    } else {
        "null".into()
    };
    let more = end < 130;
    format!(
        r#"{{"data":[{{"id":0,"kind":"danced","actor":null}},{news}],
        "meta":{{"limit":50,"next_cursor":{next},"prev_cursor":null,"has_more":{more}}}}}"#
    )
}

/// A channel with 60 blocks: the block 60 is at the top, and the block 7 came
/// last.
fn dated_page(query: &str) -> String {
    let mut ids: Vec<usize> = (1..=60).rev().collect();
    let day = |id: &usize| id * 17 % 60;
    if query.contains("sort=created_at_desc") {
        ids.sort_by_key(|id| std::cmp::Reverse(day(id)));
    }
    let start = if query.ends_with("page=2") { 50 } else { 0 };
    let blocks = ids[start..].iter().take(50).map(|id| {
        let day = day(id);
        format!(
            r#"{{"id":{id},"type":"Text","content":{{"plain":"text {id}"}},"created_at":"1999",
            "connection":{{"connected_at":"2026-01-01T00:{day:02}:00Z"}}}}"#
        )
    });
    let blocks: Vec<_> = blocks.collect();
    let blocks = blocks.join(",");
    format!(r#"{{"data":[{blocks}],"meta":{{"total_count":60}}}}"#)
}

/// One block of each type. The original of 2 has an unknown format, and the
/// original of 3 does not exist.
/// An image with this number as its red part.
fn png(red: u8) -> Vec<u8> {
    let mut file = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(4, 4, image::Rgb([red, 0, 0]))
        .write_to(&mut file, image::ImageFormat::Png)
        .unwrap();
    file.into_inner()
}

const VIEW: &str = r#"{"meta":{"total_count":6},"data":[
    {"id":1,"type":"Image","title":"One","image":{"src":"http://HOST/image/original","width":4,"height":4,"file_size":SIZE}},
    {"id":2,"type":"Image","image":{"src":"http://HOST/original/2","large":{"src":"http://HOST/image/large"}}},
    {"id":3,"type":"Image","image":{"src":"http://HOST/original/8"}},
    {"id":4,"type":"Attachment","title":"A report","attachment":{"url":"http://HOST/original/4","file_extension":"pdf"}},
    {"id":5,"type":"Attachment","title":"Slow","attachment":{"url":"http://HOST/slow","file_extension":"pdf"}},
    {"id":6,"type":"Channel","slug":"x"}
]}"#;

/// The next event that `pick` accepts.
fn wait<T>(events: &Receiver<Event>, mut pick: impl FnMut(Event) -> Option<T>) -> T {
    loop {
        if let Some(found) = pick(events.recv_timeout(WAIT).expect("no such event")) {
            return found;
        }
    }
}

/// The channels with blocks that have this text.
fn find(engine: &Engine, events: &Receiver<Event>, text: &str) -> Vec<String> {
    let text = text.into();
    let query = Query {
        text,
        ..Query::default()
    };
    slugs(engine, events, query)
}

fn slugs(engine: &Engine, events: &Receiver<Event>, query: Query) -> Vec<String> {
    let last = engine.search(query);
    wait(events, |event| match event {
        Event::Results { number, results } if number == last => {
            let slugs = results.places.iter().map(|place| place.slug.to_string());
            Some(slugs.collect())
        }
        _ => None,
    })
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
fn a_comment_is_never_there_two_times() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let mut number = 0;
    let mut write = |text: &str, known: Option<&[u64]>| {
        number += 1;
        engine.comment(Remark {
            number,
            block: 60,
            text: text.into(),
            known: known.map(|known| known.iter().copied().collect()),
        });
        wait(&events, |event| match event {
            Event::Commented {
                number: it,
                block: 60,
                result,
            } if it == number => Some(result.map(|comment| (comment.id, comment.is_own))),
            _ => None,
        })
    };
    let read = || {
        engine.find_comments(60, 1);
        wait(&events, |event| match event {
            Event::Comments {
                block: 60,
                page: 1,
                comments,
                total,
            } => {
                assert_eq!(total, comments.len());
                Some(comments.iter().map(|it| it.id).collect::<Vec<_>>())
            }
            _ => None,
        })
    };
    // Nothing asks for the comments before the user opens them.
    assert!(server.requests("/comments").is_empty());
    assert!(read().is_empty());
    assert_eq!(write("lost", None), Err(Refusal::NoConnection));
    assert_eq!(write("lost", Some(&[])), Ok((1, true)));
    // The same words again, because the user wants it.
    assert_eq!(write("good", None), Ok((2, true)));
    assert_eq!(write("good", None), Ok((3, true)));
    assert_eq!(write("refused", None), Err(Refusal::NoAccess));
    assert_eq!(read(), [1, 2, 3]);
    // The second time, the comment is not there: that is no error.
    for _ in 0..2 {
        engine.erase(60, 2);
        let result = wait(&events, |event| match event {
            Event::Erased {
                block: 60,
                comment: 2,
                result,
            } => Some(result),
            _ => None,
        });
        assert_eq!(result, Ok(()));
    }
    assert_eq!(read(), [1, 3]);
}

#[test]
fn the_followed_channels_come_only_page_by_page() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let page = |events: &Receiver<Event>| {
        wait(events, |event| match event {
            Event::Following {
                page,
                channels,
                total,
            } => Some((page, channels.len(), channels[0].id, total)),
            _ => None,
        })
    };
    // The app did not ask for them, so there is no request.
    assert_eq!(server.requests("/following").len(), 0);
    engine.find_following(1);
    assert_eq!(page(&events), (1, 50, 0, 60));
    engine.find_following(2);
    assert_eq!(page(&events), (2, 10, 50, 60));
    // The next time, the local page is here at once, and it is still correct.
    engine.find_following(1);
    assert_eq!(page(&events), (1, 50, 0, 60));
    assert!(engine.shows_following());
    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    engine.find_following(1);
    let failed = |event| matches!(event, Event::FollowingFailed(1)).then_some(());
    wait(&events, failed);
    assert_eq!(server.requests("/following").len(), 3);
}

fn next_page(events: &Receiver<Event>) -> (u32, Vec<Item>, usize, bool) {
    wait(events, |event| match event {
        Event::Page {
            page,
            items,
            total,
            fresh,
            ..
        } => Some((page, items, total, fresh)),
        _ => None,
    })
}

#[test]
fn the_results_of_are_na_keep_their_order() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let order = BlockOrder::Channel;
    let open = |text: &str, page: u32| {
        let address = page::search(Look::default(), text);
        let open = engine.open(address.clone(), order);
        engine.want_pages(open, &address, order, &[page, 0]);
    };
    for page in [1, 2] {
        open("a gate", page);
        let fresh = |events: &Receiver<Event>| loop {
            let answer = next_page(events);
            // The first page is on the disk when the second one comes.
            if answer.3 {
                return answer;
            }
            assert_eq!((answer.0, answer.2), (1, 70));
        };
        let (number, items, total, _) = fresh(&events);
        assert_eq!((number, total), (page, 70));
        let first = u64::from(page - 1) * 50;
        assert!(
            items
                .iter()
                .map(|item| item.id)
                .eq(first..(first + 50).min(70))
        );
    }
    let requests = server.requests("/search");
    assert_eq!(requests.len(), 2);
    let path = "/v3/search?query=a%20gate&type=All&sort=score_desc&per=50&page=1";
    assert_eq!(requests[0].path, path);
    open("expensive", 1);
    let error = wait(&events, |event| match event {
        Event::PageFailed { error, .. } => Some(error),
        _ => None,
    });
    assert_eq!(error, Error::NoPlan);
}

#[test]
fn explore_starts_again_with_its_first_page() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let order = BlockOrder::Channel;
    let home = page::search(Look::default(), "");
    let get = |address: &Arc<str>, page: u32| {
        let open = engine.open(address.clone(), order);
        engine.want_pages(open, address, order, &[page, 0]);
        // The local pages, and then the one of the server.
        let mut local = Vec::new();
        loop {
            let (page, _, total, fresh) = next_page(&events);
            assert_eq!(total, 70);
            if fresh {
                return local;
            }
            local.push(page);
        }
    };
    assert!(get(&home, 1).is_empty());
    assert_eq!(get(&home, 2), [1]);
    let path = "/v3/search?query=*&type=Block,Channel&sort=created_at_desc&per=50&page=2";
    assert_eq!(server.requests("/search")[1].path, path);
    // "Back" shows all that was there.
    assert_eq!(get(&home, 1), [1, 2]);
    // A new start does not show the old second page.
    engine.renew_results(&home);
    assert_eq!(get(&home, 1), [1]);
    let random = Look {
        sort: Sort::Random(5),
        ..Look::default()
    };
    let random = page::search(random, "");
    assert!(get(&random, 1).is_empty());
    let last = server.requests("/search").pop().unwrap();
    assert!(last.path.contains("sort=random&seed=5&"), "{}", last.path);
}

#[test]
fn the_feed_has_pages_as_a_channel() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let (feed, order): (Arc<str>, _) = ("@feed".into(), BlockOrder::Channel);
    let open = engine.open(feed.clone(), order);
    engine.want_pages(open, &feed, order, &[1]);
    let get = |events: &Receiver<Event>| {
        let (page, items, total, fresh) = next_page(events);
        let ids: Vec<_> = items.iter().map(|item| item.id - 1000).collect();
        let is_row = ids.iter().zip(ids[0]..).all(|(a, b)| *a == b);
        assert!(is_row, "{ids:?}");
        (page, ids[0], ids.len(), total, fresh)
    };
    // The parts of the server have another size than the pages. There is one
    // page more, until the end is known.
    assert_eq!(get(&events), (1, 0, 50, 100, true));
    assert_eq!(server.requests("/me/feed").len(), 2);
    engine.want_pages(open, &feed, order, &[2]);
    assert_eq!(get(&events), (2, 50, 50, 150, true));
    engine.want_pages(open, &feed, order, &[3]);
    assert_eq!(get(&events), (3, 100, 30, 130, true));
    assert_eq!(server.requests("/me/feed").len(), 4);
    // The full data of a block is in the local page.
    engine.want_blocks(vec![BlockJob {
        slug: feed.clone(),
        order,
        page: 2,
        id: 1060,
    }]);
    let block = wait(&events, |event| match event {
        Event::Block(block) => Some(block),
        _ => None,
    });
    assert_eq!(block.text[0].text, "text 60");
    assert!(server.requests("/v3/blocks/").is_empty());
    // The user goes back to the list: it is as before, without a request.
    let open = engine.open(feed.clone(), order);
    engine.want_pages(open, &feed, order, &[2]);
    assert_eq!(get(&events), (2, 50, 50, 130, true));
    assert_eq!(server.requests("/me/feed").len(), 4);
    // The user opens it again: the old start shows until the new one comes.
    engine.renew_news("@feed");
    let open = engine.open(feed.clone(), order);
    assert_eq!(get(&events), (1, 0, 50, 50, false));
    engine.want_pages(open, &feed, order, &[1]);
    assert_eq!(get(&events), (1, 0, 50, 100, true));
    assert_eq!(engine.last_opened(), None);
}

#[test]
fn a_notification_is_read_only_after_the_user_opened_it() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = server.engine(dir.path());
    engine.sign_in(TOKEN.into());
    let left = |events: &Receiver<Event>| {
        wait(events, |event| match event {
            Event::Unread(left) => Some(left),
            _ => None,
        })
    };
    assert_eq!(left(&events), 2);
    let (list, order): (Arc<str>, _) = ("@notifications".into(), BlockOrder::Channel);
    let unread = |events: &Receiver<Event>| {
        let open = engine.open(list.clone(), order);
        engine.want_pages(open, &list, order, &[1]);
        let (_, items, total, _) = next_page(events);
        assert_eq!((items.len(), total), (3, 3));
        let news = items.iter().filter_map(|item| item.news.as_ref());
        let unread = news.filter(|news| news.unread).map(|news| news.id);
        unread.collect::<Vec<_>>()
    };
    assert_eq!(unread(&events), [1, 2]);
    assert!(server.changes().is_empty());
    engine.read_news(Some(2));
    assert_eq!(left(&events), 1);
    assert_eq!(unread(&events), [1]);
    engine.read_news(None);
    assert_eq!(left(&events), 0);
    assert!(unread(&events).is_empty());
    let paths = server.changes().into_iter().map(|request| request.path);
    let paths: Vec<_> = paths.collect();
    assert_eq!(
        paths,
        ["/v3/me/notifications/2/read", "/v3/me/notifications/read"]
    );
}

#[test]
fn a_person_and_a_group_have_a_page_like_a_channel() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let info = |events: &Receiver<Event>| {
        wait(events, |event| match event {
            Event::Info { info, .. } => Some(info),
            _ => None,
        })
    };
    let page = |events: &Receiver<Event>| {
        wait(events, |event| match event {
            Event::Page { items, total, .. } => {
                let ids: Vec<_> = items.iter().map(|item| item.id).collect();
                Some((ids, total))
            }
            _ => None,
        })
    };
    let (eva, order): (Arc<str>, _) = ("@user/eva".into(), BlockOrder::Channel);
    let open = engine.open(eva.clone(), order);
    engine.want_pages(open, &eva, order, &[0]);
    let person = info(&events);
    assert_eq!(
        (&*person.title, person.about.as_deref()),
        ("Eva N", Some("Signs and stairs"))
    );
    assert_eq!(person.slug, eva);
    // The last changed channel is first.
    engine.want_pages(open, &eva, order, &[2]);
    assert_eq!(page(&events), ((50..60).collect(), 60));
    let team: Arc<str> = "@group/3".into();
    let open = engine.open(team.clone(), order);
    engine.want_pages(open, &team, order, &[0]);
    assert_eq!(&*info(&events).title, "Team");
    engine.want_pages(open, &team, order, &[1]);
    assert_eq!(page(&events), ((0..50).collect(), 60));
    // The local data is here at once, also when the page did not change.
    engine.open(eva.clone(), order);
    assert_eq!(info(&events), person);
    assert_eq!(page(&events).0, (50..60).collect::<Vec<_>>());
    // The app does not start with the page of a person.
    assert_eq!(engine.last_opened(), None);
    let nobody: Arc<str> = "@user/nobody".into();
    let open = engine.open(nobody.clone(), order);
    engine.want_pages(open, &nobody, order, &[1]);
    let error = wait(&events, |event| match event {
        Event::PageFailed { error, .. } => Some(error),
        _ => None,
    });
    assert_eq!(error, Error::NoPage);
}

#[test]
fn the_answers_tell_the_limits() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let limits = engine.limits();
    assert_eq!(limits.plan.as_deref(), Some("free"));
    assert_eq!(
        limits.reads.map(|it| (it.all, it.left(0))),
        Some((9000, 8000))
    );
    assert_eq!((limits.changes, limits.changes_in_hour), (None, None));
    assert_eq!(limits.problem, None);

    engine.connect(link(1, 403, Target::Channel(1)));
    linked(&events, 1);
    let limits = engine.limits();
    assert!(limits.changes.is_none() && limits.changes_in_hour.is_some());
    assert_eq!(limits.problem.and_then(|it| it.status), Some(403));

    let calls = engine.calls(false);
    let has = |method, what: &str, status| {
        let is = |call: &&Call| call.method == method && call.what.starts_with(what);
        let call = calls.iter().find(is);
        let call = call.unwrap_or_else(|| panic!("no {what} in {calls:?}"));
        assert!(matches!(call.outcome, Outcome::Answer(it, _) if it == status));
    };
    // The list starts again with each sign-in, thus after "/me".
    has("GET", "/users/7/contents?type=Channel", 200);
    has("POST", "/connections", 403);
    assert!(!format!("{calls:?}").contains(TOKEN));

    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    assert_eq!(engine.limits(), Limits::default());
    assert!(engine.calls(true).is_empty());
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
    let open = engine.open(slug.clone(), BlockOrder::Channel);
    engine.want_pages(open, &slug, BlockOrder::Channel, &[1, 0]);
    let mut left = 2;
    wait(&events, |event| {
        left -= u32::from(matches!(event, Event::Page { .. } | Event::Info { .. }));
        (left == 0).then_some(())
    });
    assert_eq!(engine.last_opened().as_deref(), Some("c1"));
    assert_eq!(find(&engine, &events, "priv"), ["c1"]);
    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    assert!(find(&engine, &events, "").is_empty());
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
    let open = engine.open(slug.clone(), BlockOrder::Channel);
    engine.want_pages(open, &slug, BlockOrder::Channel, &[1]);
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
    let open = engine.open(slug.clone(), BlockOrder::Channel);
    engine.want_pages(open, &slug, BlockOrder::Channel, &[1]);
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

#[test]
fn a_local_channel_gets_another_order_without_the_server() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = server.engine(dir.path());
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    let slug: Arc<str> = "dates".into();
    // Two pages, from the server or from the disk.
    let pages = |open: u64, is_fresh: bool| -> Vec<u64> {
        let mut pages = std::collections::BTreeMap::new();
        wait(&events, |event| {
            match event {
                Event::Page {
                    open: number,
                    page,
                    items,
                    fresh,
                    ..
                } if number == open && fresh == is_fresh => {
                    let ids: Vec<_> = items.iter().map(|item| item.id).collect();
                    pages.insert(page, ids);
                }
                _ => {}
            }
            (pages.len() == 2).then_some(())
        });
        pages.into_values().flatten().collect()
    };
    let open = engine.open(slug.clone(), BlockOrder::Channel);
    engine.want_pages(open, &slug, BlockOrder::Channel, &[0, 1, 2]);
    assert_eq!(pages(open, true)[..3], [60, 59, 58]);
    wait_until(|| server.requests("/channels/dates").len() == 3);

    let open = engine.open(slug.clone(), BlockOrder::Newest);
    let local = pages(open, false);
    assert_eq!((local.len(), local[0], local[59]), (60, 7, 60));
    // The full data of a block is there too.
    engine.want_blocks(vec![BlockJob {
        slug: slug.clone(),
        order: BlockOrder::Newest,
        page: 2,
        id: 60,
    }]);
    wait(&events, |event| {
        matches!(event, Event::Block(block) if block.id == 60).then_some(())
    });
    assert_eq!(server.requests("/v3/").len(), 1 + 3 + 3);

    // The server has the same order.
    engine.want_pages(open, &slug, BlockOrder::Newest, &[1, 2]);
    assert_eq!(pages(open, true), local);
    assert_eq!(server.requests("sort=created_at_desc").len(), 2);
    // The normal order did not change.
    let open = engine.open(slug, BlockOrder::Channel);
    assert_eq!(pages(open, false)[..3], [60, 59, 58]);
}

fn wait_for_sync(events: &Receiver<Event>, mut pick: impl FnMut(&SyncState) -> bool) {
    wait(events, |event| match event {
        Event::Sync(state) => pick(&state).then_some(()),
        _ => None,
    });
}

/// The images in the data folder.
fn images(dir: &Path) -> usize {
    let shards = std::fs::read_dir(dir.join("images")).unwrap().flatten();
    shards
        .map(|shard| std::fs::read_dir(shard.path()).unwrap().count())
        .sum()
}

#[test]
fn the_offline_copy_works_without_a_server() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let done = |state: &SyncState| {
        let missing = Missing {
            channels: 1,
            images: 1,
            files: 0,
        };
        *state == SyncState::Done(missing)
    };
    {
        let (engine, events) = server.engine(dir.path());
        engine.sign_in(TOKEN.into());
        wait_for_channels(&events, 120);
        assert!(server.requests("/channels/").is_empty());
        engine.set_sync(true);
        let mut last = 0;
        wait_for_sync(&events, |state| {
            if let SyncState::Copies {
                done, total, slug, ..
            } = state
            {
                let (done, total) = (*done, *total);
                assert!(done >= last && done <= total && total == 120);
                // Each channel has one block, and the list is in order.
                assert!(
                    [format!("c{done}"), format!("c{}", done - done.min(1))]
                        .contains(&slug.to_string())
                );
                last = done;
            }
            done(state)
        });
        assert_eq!(last, 120);
        assert_eq!(server.requests("/contents?per").len(), 120);
        assert_eq!(images(dir.path()), 117);
        // Nothing changed: only the channel with the error is asked for again.
        engine.refresh_channels();
        wait_for_sync(&events, |state| matches!(state, SyncState::Done(_)));
        assert_eq!(server.requests("/contents?per").len(), 121);
    }
    let offline = Server {
        address: "http://127.0.0.1:1".into(),
        requests: Arc::default(),
        world: Arc::default(),
    };
    let (engine, events) = offline.engine(dir.path());
    engine.set_token(Some(TOKEN.into()));
    wait_for_channels(&events, 120);
    engine.open("c119".into(), BlockOrder::Channel);
    let thumb = wait(&events, |event| match event {
        Event::Page { items, .. } => items[0].thumb.clone(),
        _ => None,
    });
    engine.want_thumbs(vec![ThumbJob {
        key: ThumbKey::new(&thumb.url),
        url: thumb.url,
        px: 128,
    }]);
    wait(&events, |event| {
        matches!(event, Event::Thumb { .. }).then_some(())
    });
    let store = ashlar_core::store::Store::open(&dir.path().join("cache.db")).unwrap();
    let raw = String::from_utf8(store.raw_page("c119", 1).unwrap().unwrap()).unwrap();
    assert!(raw.contains("all words"));
    // The search needs no server.
    assert_eq!(find(&engine, &events, "words").len(), 119);
    assert_eq!(find(&engine, &events, "words p77.png"), ["c77"]);
    assert_eq!(find(&engine, &events, "words in:\"c 118\""), ["c118"]);
}

#[test]
fn the_offline_copy_stops_when_it_is_off() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = server.slow_engine(dir.path(), Duration::from_millis(5));
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    engine.set_sync(true);
    wait_for_sync(&events, |state| {
        matches!(state, SyncState::Copies { done: 5.., .. })
    });
    engine.set_sync(false);
    wait_for_sync(&events, |state| *state == SyncState::Off);
    thread::sleep(Duration::from_millis(50));
    let count = server.requests("/contents?per").len();
    assert!(count < 100, "{count}");
    thread::sleep(Duration::from_millis(100));
    assert_eq!(server.requests("/contents?per").len(), count);
    assert!(
        !events
            .try_iter()
            .any(|event| matches!(event, Event::Sync(_)))
    );
}

#[test]
fn a_sign_out_deletes_the_offline_copy_in_the_middle_of_its_work() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = server.engine(dir.path());
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    engine.set_sync(true);
    wait_for_sync(&events, |state| {
        matches!(state, SyncState::Copies { done: 5.., .. })
    });
    assert!(images(dir.path()) > 0);
    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    thread::sleep(Duration::from_millis(100));
    assert_eq!(images(dir.path()), 0);
    let count = server.requests("").len();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(server.requests("").len(), count);
}

#[test]
fn the_original_images_are_normal_files() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = server.engine(dir.path());
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    engine.set_originals(true);
    engine.set_sync(true);
    let mut files = 0;
    let missing = Missing {
        channels: 1,
        images: 1,
        files: 1,
    };
    wait_for_sync(&events, |state| {
        if let SyncState::Copies {
            part: Part::Files,
            done,
            total,
            ..
        } = state
        {
            assert_eq!((*done, *total), (files, 118));
            files += 1;
        }
        *state == SyncState::Done(missing)
    });
    let originals = dir.path().join("Originals");
    let read = |path: &str| std::fs::read_to_string(originals.join(path)).unwrap_or_default();
    assert_eq!(read("C 5/p5.png"), "file 5");
    assert_eq!(
        (read("C 2/p2.png"), read("C 3/p3.png")),
        ("file 2".into(), "file 2".into())
    );
    // The channels 10 and 11 have the same title.
    assert_eq!(
        (read("C 10/p10.png"), read("C 10 2/p11.png")),
        ("file 10".into(), "file 11".into())
    );
    // One folder for each channel with a file.
    assert_eq!(std::fs::read_dir(&originals).unwrap().count(), 117);
    let requests = server.requests("/original/");
    // The two channels with the same image need one download.
    assert_eq!(requests.len(), 117);
    assert!(requests.iter().all(|request| request.token.is_none()));

    engine.measure_originals();
    let count = wait(&events, |event| match event {
        Event::Originals(originals) => Some(originals),
        _ => None,
    });
    assert_eq!((count.on, count.files), (true, 118));

    // The image of a block changed: the new file takes the place of the old.
    let database = rusqlite::Connection::open(dir.path().join("cache.db")).unwrap();
    database
        .execute_batch(
            "UPDATE originals SET url = 'old' WHERE block = 5;
             UPDATE copied SET originals = 0 WHERE slug = 'c5';",
        )
        .unwrap();
    std::fs::write(originals.join("C 5/p5.png"), "old").unwrap();
    std::fs::write(originals.join("C 5/mine.txt"), "mine").unwrap();
    engine.refresh_channels();
    wait_for_sync(&events, |state| matches!(state, SyncState::Done(_)));
    assert_eq!(read("C 5/p5.png"), "file 5");
    assert_eq!(server.requests("/original/").len(), 118);

    // A sign-out deletes only the files that Ashlar made.
    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    assert_eq!(read("C 5/mine.txt"), "mine");
    assert_eq!(read("C 5/p5.png"), "");
    assert_eq!(std::fs::read_dir(&originals).unwrap().count(), 1);
}

/// An engine that has the page [`VIEW`].
fn checkup(engine: &Engine, events: &Receiver<Event>) -> Report {
    engine.check_data();
    wait(events, |event| match event {
        Event::Checkup(Checkup::Done(report)) => Some(report),
        _ => None,
    })
}

#[test]
fn a_repair_gets_what_is_missing() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let eyes = MadeUpEyes {
        version: 1,
        looks: Arc::default(),
    };
    let (engine, events) = server.engine_with(dir.path(), Duration::ZERO, Some(Box::new(eyes)));
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    engine.set_sight(Sight::Words, true);
    engine.set_originals(true);
    engine.set_sync(true);
    wait_for_sync(&events, |state| matches!(state, SyncState::Done(_)));
    wait_for_sights(&events, |sights| {
        sights.words.is_some_and(|words| words.done == 117)
    });
    let part = |done, total| Progress { done, total };
    // The server does not have the channel 9, the image 7 and the file 8.
    let good = Report {
        channels: part(119, 120),
        blocks: part(119, 120),
        images: part(117, 118),
        files: Some(part(117, 118)),
        words: Some(part(117, 118)),
        ..Report::default()
    };
    assert_eq!(checkup(&engine, &events), good);

    let image = |id: u64| {
        let name = ThumbKey::new(&format!("{}/image/{id}", server.address)).to_string();
        dir.path().join("images").join(&name[..2]).join(&name)
    };
    let file = |id: u64| dir.path().join(format!("Originals/C {id}/p{id}.png"));
    std::fs::remove_file(image(5)).unwrap();
    let half = std::fs::read(image(6)).unwrap();
    std::fs::write(image(6), &half[..half.len() / 2]).unwrap();
    std::fs::remove_file(file(12)).unwrap();
    std::fs::write(file(13), "").unwrap();
    std::fs::write(file(14), "The user wrote this.").unwrap();
    let damaged = Report {
        images: part(115, 118),
        files: Some(part(115, 118)),
        changed: 1,
        ..good.clone()
    };
    // The check itself sends nothing.
    let count = || server.requests("").len();
    let before = count();
    assert_eq!(checkup(&engine, &events), damaged);
    assert_eq!(count(), before);

    engine.repair_data();
    wait_for_sync(&events, |state| matches!(state, SyncState::Done(_)));
    let repaired = Report { changed: 1, ..good };
    assert_eq!(checkup(&engine, &events), repaired);
    assert_eq!(std::fs::read_to_string(file(12)).unwrap(), "file 12");
    assert_eq!(std::fs::read_to_string(file(13)).unwrap(), "file 13");
    let mine = std::fs::read_to_string(file(14)).unwrap();
    assert_eq!(mine, "The user wrote this.");
    // Only the missing images and files came again.
    assert_eq!(server.requests("/image/20").len(), 1);
    assert_eq!(server.requests("/original/20").len(), 1);

    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    assert_eq!(checkup(&engine, &events), Report::default());
}

fn open_view(server: &Server, dir: &Path) -> (Engine, Receiver<Event>) {
    let (engine, events) = server.engine(dir);
    engine.set_token(Some(TOKEN.into()));
    wait_for_channels(&events, 120);
    let slug = "view".into();
    let open = engine.open(Arc::clone(&slug), BlockOrder::Channel);
    engine.want_pages(open, &slug, BlockOrder::Channel, &[1]);
    wait(&events, |event| {
        matches!(event, Event::Page { fresh: true, .. }).then_some(())
    });
    (engine, events)
}

fn block(engine: &Engine, events: &Receiver<Event>, id: u64) -> Block {
    engine.want_blocks(vec![BlockJob {
        slug: "view".into(),
        order: BlockOrder::Channel,
        page: 1,
        id,
    }]);
    wait(events, |event| match event {
        Event::Block(block) => Some(*block),
        Event::BlockFailed { error, .. } => panic!("{error}"),
        _ => None,
    })
}

fn view_job(id: u64) -> BlockJob {
    BlockJob {
        slug: "view".into(),
        order: BlockOrder::Channel,
        page: 1,
        id,
    }
}

/// The width of the original image, or nothing if it does not arrive.
fn picture(engine: &Engine, events: &Receiver<Event>, id: u64) -> Option<u32> {
    let picture = block(engine, events, id).picture.unwrap();
    engine.want_pictures(vec![PictureJob {
        key: ThumbKey::new(&picture.url),
        url: picture.url,
        backup: picture.backup,
        px: 100,
    }]);
    wait(events, |event| match event {
        Event::Picture { image, .. } => Some(Some(image.pixels.width)),
        Event::PictureFailed { .. } => Some(None),
        _ => None,
    })
}

#[test]
fn a_block_opens_from_the_local_page() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = open_view(&server, dir.path());
    assert_eq!(block(&engine, &events, 1).title.as_deref(), Some("One"));
    assert!(server.requests("/blocks/").is_empty());
    // A block that is not on the local page comes from the server.
    assert_eq!(block(&engine, &events, 777).text[0].text, "new");
    assert_eq!(server.requests("/blocks/777").len(), 1);
}

#[test]
fn the_channels_of_a_block_come_in_pages() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = open_view(&server, dir.path());
    let get = |order, page| {
        engine.find_channels(1, order, page);
        wait(&events, |event| match event {
            Event::AlsoIn {
                block: 1,
                order: its_order,
                page: its_page,
                channels,
                total,
            } if (its_order, its_page) == (order, page) => {
                Some((channels[0].id, channels.len(), total))
            }
            _ => None,
        })
    };
    assert_eq!(get(ConnectionOrder::Newest, 1), (150, 100, 150));
    assert_eq!(get(ConnectionOrder::Newest, 2), (50, 50, 150));
    assert_eq!(get(ConnectionOrder::Oldest, 1), (1, 100, 150));
    assert_eq!(server.requests("/blocks/1/connections").len(), 3);

    engine.find_channels(9, ConnectionOrder::Newest, 1);
    let error = wait(&events, |event| match event {
        Event::AlsoFailed {
            block: 9, error, ..
        } => Some(error),
        _ => None,
    });
    assert!(matches!(error, Error::NotFound));
}

#[test]
fn the_original_image_replaces_the_small_one() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = open_view(&server, dir.path());
    assert_eq!(picture(&engine, &events, 1), Some(4));
    // The image hosts do not get the token.
    assert!(server.requests("/image/original")[0].token.is_none());
    // The second time, the file is on the disk.
    assert_eq!(picture(&engine, &events, 1), Some(4));
    assert_eq!(server.requests("/image/original").len(), 1);
    assert_eq!(picture(&engine, &events, 2), Some(4));
    assert_eq!(server.requests("/image/large").len(), 1);
    assert_eq!(picture(&engine, &events, 3), None);
}

#[test]
fn an_image_is_ready_for_another_app() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = open_view(&server, dir.path());
    let copy = |id| {
        engine.copy_image(BlockJob {
            slug: "view".into(),
            order: BlockOrder::Channel,
            page: 1,
            id,
        });
        wait(&events, |event| match event {
            Event::Copied(image) => Some(image),
            _ => None,
        })
    };
    assert!(copy(1).unwrap().starts_with(b"\x89PNG"));
    assert!(copy(1).is_ok());
    assert_eq!(server.requests("/image/original").len(), 1);
    // The original of 2 has an unknown format, and 4 has no image.
    assert!(copy(2).is_ok());
    assert_eq!(copy(3).unwrap_err(), "This image is not on Are.na now");
    assert!(copy(4).is_err());
}

#[test]
fn a_file_opens_from_a_local_copy() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = open_view(&server, dir.path());
    let opened = dir.path().join("Opened");
    let file = |id| block(&engine, &events, id).file.unwrap();
    let ready = || {
        wait(&events, |event| match event {
            Event::File {
                state: FileState::Ready(path),
                ..
            } => Some(path),
            _ => None,
        })
    };
    let find = |file| {
        engine.find_file(file);
        wait(&events, |event| match event {
            Event::Found { block: 4, path } => Some(path),
            _ => None,
        })
    };
    let report = file(4);
    // The player asks for a local copy, and that is not a download.
    assert_eq!(find(report.clone()), None);
    assert!(server.requests("/original/4").is_empty());
    engine.fetch_file(report.clone());
    let path = ready();
    assert_eq!(find(report.clone()), Some(path.clone()));
    assert_eq!(path.file_name().unwrap(), "A report.pdf");
    assert_eq!(std::fs::read(&path).unwrap(), b"file 4");
    engine.fetch_file(report);
    assert_eq!(ready(), path);
    assert_eq!(server.requests("/original/4").len(), 1);

    // The user leaves the block before the end of the download.
    engine.fetch_file(file(5));
    wait(&events, |event| match event {
        Event::File { state, .. } => {
            matches!(state, FileState::Loading(bytes) if bytes > 0).then_some(())
        }
        _ => None,
    });
    engine.forget_file();
    let start = Instant::now();
    while std::fs::read_dir(&opened).unwrap().count() > 1 {
        assert!(start.elapsed() < WAIT);
        thread::sleep(Duration::from_millis(5));
    }
    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    assert!(!opened.exists());
}

#[test]
fn a_file_goes_to_the_place_of_the_user() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = open_view(&server, dir.path());
    let find = |id| {
        engine.find_original(view_job(id));
        wait(&events, |event| match event {
            Event::Original { block, file } if block == id => Some(file),
            _ => None,
        })
    };
    let save = |file, to: &Path| {
        engine.save_file(file, to.into());
        wait(&events, |event| match event {
            Event::Saved(result) => Some(result),
            _ => None,
        })
    };
    // The name comes from the local page, without a request.
    let report = find(4).unwrap();
    assert_eq!(report.file_name(), "A report.pdf");
    assert!(server.requests("/original/4").is_empty());
    assert!(find(6).is_err());

    // It replaces an old file, also one that nobody can write.
    let to = dir.path().join("Mine.pdf");
    std::fs::write(&to, "a longer old file").unwrap();
    let mut mode = std::fs::metadata(&to).unwrap().permissions();
    mode.set_readonly(true);
    std::fs::set_permissions(&to, mode).unwrap();
    assert_eq!(save(report.clone(), &to), Ok(to.clone()));
    assert_eq!(std::fs::read(&to).unwrap(), b"file 4");
    assert!(!std::fs::metadata(&to).unwrap().permissions().readonly());
    #[cfg(target_os = "macos")]
    assert!(xattr::get(&to, "com.apple.quarantine").unwrap().is_some());
    // The second time, it comes from this computer. The image hosts do not
    // get the token.
    save(report.clone(), &dir.path().join("Again.pdf")).unwrap();
    assert_eq!(server.requests("/original/4").len(), 1);
    assert!(server.requests("/original/4")[0].token.is_none());

    // A copy of a file to itself changes nothing.
    engine.fetch_file(report.clone());
    let opened = wait(&events, |event| match event {
        Event::File {
            state: FileState::Ready(path),
            ..
        } => Some(path),
        _ => None,
    });
    assert_eq!(save(report.clone(), &opened), Ok(opened.clone()));
    assert_eq!(std::fs::read(&opened).unwrap(), b"file 4");

    // Without a file, there is no place for it.
    let error = save(find(3).unwrap(), &dir.path().join("3.png")).unwrap_err();
    assert_eq!(error, "This file is not on Are.na now");
    assert!(!dir.path().join("3.png").exists());
    let nowhere = dir.path().join("no folder").join("a.pdf");
    assert!(
        save(report, &nowhere)
            .unwrap_err()
            .starts_with("The file is not saved")
    );

    // The block view has this image already.
    assert_eq!(picture(&engine, &events, 1), Some(4));
    let to = dir.path().join("One.png");
    save(find(1).unwrap(), &to).unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), png(0));
    assert_eq!(server.requests("/image/original").len(), 1);
}

#[test]
fn another_app_gets_a_file_with_its_name() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = open_view(&server, dir.path());
    let lend = |id, downloads| {
        engine.lend_file(view_job(id), downloads);
        wait(&events, |event| match event {
            Event::Lent { block, file } if block == id => Some(file),
            _ => None,
        })
    };
    // At first, it only looks here.
    assert_eq!(lend(4, false), Ok(None));
    assert!(server.requests("/original/4").is_empty());
    let path = lend(4, true).unwrap().unwrap();
    assert_eq!(path.file_name().unwrap(), "A report.pdf");
    assert_eq!(std::fs::read(&path).unwrap(), b"file 4");
    assert!(!std::fs::metadata(&path).unwrap().permissions().readonly());
    assert_eq!(lend(4, false), Ok(Some(path.clone())));
    assert_eq!(server.requests("/original/4").len(), 1);
    // Another app took it away, or changed it.
    std::fs::remove_file(&path).unwrap();
    assert_eq!(lend(4, false), Ok(Some(path.clone())));
    std::fs::write(&path, "changed").unwrap();
    assert_eq!(lend(4, false), Ok(Some(path.clone())));
    assert_eq!(std::fs::read(&path).unwrap(), b"file 4");
    assert!(lend(3, true).is_err());

    // The next file stops the slow one before it.
    engine.lend_file(view_job(5), true);
    assert_eq!(lend(4, true), Ok(Some(path.clone())));
    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    assert!(!path.exists());
}

/// The images of the server have the number of their block as their red part.
/// Blocks with near numbers look alike, and the image 20 has words.
struct MadeUpEyes {
    version: u32,
    looks: Arc<AtomicU64>,
}

impl MadeUpEyes {
    fn number(&self, file: &[u8]) -> u8 {
        self.looks.fetch_add(1, Ordering::Relaxed);
        let image = image::load_from_memory(file).unwrap().to_rgb8();
        image.get_pixel(0, 0)[0]
    }
}

impl Eyes for MadeUpEyes {
    fn version(&self) -> u32 {
        self.version
    }

    fn print(&self, file: &[u8]) -> Result<Vec<f32>, String> {
        let angle = f32::from(self.number(file)) * 0.05;
        Ok(vec![angle.cos(), angle.sin()])
    }

    fn words(&self, file: &[u8]) -> Result<String, String> {
        match self.number(file) {
            20 => Ok("A HIDDEN\nPoster".into()),
            21 => Err("damaged".into()),
            _ => Ok(String::new()),
        }
    }
}

fn wait_for_sights(events: &Receiver<Event>, mut pick: impl FnMut(&Sights) -> bool) -> Sights {
    wait(events, |event| match event {
        Event::Sights(sights) => pick(&sights).then_some(sights),
        _ => None,
    })
}

#[test]
fn the_search_in_images_is_an_option() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let looks = Arc::new(AtomicU64::new(0));
    let start = |version| {
        let looks = looks.clone();
        let eyes = Box::new(MadeUpEyes { version, looks });
        server.engine_with(dir.path(), Duration::ZERO, Some(eyes))
    };
    let seen = || looks.swap(0, Ordering::Relaxed);
    // The channels 1 and 9 have no image, and the image 7 does not exist.
    let all = Some(Progress {
        done: 117,
        total: 117,
    });
    let near = |engine: &Engine, events: &Receiver<Event>, text: &str| {
        let results = {
            let text = "in:\"c 20\"".into();
            let last = engine.search(Query {
                text,
                ..Query::default()
            });
            wait(events, |event| match event {
                Event::Results { number, results } if number == last => Some(results),
                _ => None,
            })
        };
        let like: Arc<Item> = results.list.item(0).unwrap().clone();
        let query = Query {
            text: text.into(),
            like: Some(like),
            ..Query::default()
        };
        slugs(engine, events, query)
    };
    {
        let (engine, events) = start(1);
        engine.sign_in(TOKEN.into());
        wait_for_channels(&events, 120);
        engine.set_sync(true);
        wait_for_sync(&events, |state| matches!(state, SyncState::Done(_)));
        assert_eq!((seen(), engine.has_eyes()), (0, true));

        engine.set_sight(Sight::Alike, true);
        let sights = wait_for_sights(&events, |sights| sights.alike == all);
        assert_eq!((sights.words, seen()), (None, 117));
        // The most similar one first, and not the image itself.
        let found = near(&engine, &events, "");
        let pair = |start: usize| {
            let mut pair = found[start..start + 2].to_vec();
            pair.sort();
            pair
        };
        assert_eq!(pair(0), ["c19", "c21"]);
        assert_eq!(pair(2), ["c18", "c22"]);
        // The images 1 to 39 are near, but four of them do not count.
        assert_eq!(found.len(), 35);
        assert_eq!(near(&engine, &events, "p31.png"), ["c31"]);
        assert!(near(&engine, &events, "p80.png").is_empty());

        assert!(find(&engine, &events, "hidden").is_empty());
        engine.set_sight(Sight::Words, true);
        wait_for_sights(&events, |sights| sights.words == all);
        assert_eq!(seen(), 117);
        assert_eq!(find(&engine, &events, "\"hidden poster\""), ["c20"]);
    }
    {
        // The results are on the disk.
        let (engine, events) = start(1);
        engine.set_token(Some(TOKEN.into()));
        wait_for_sights(&events, |sights| (sights.alike, sights.words) == (all, all));
        assert_eq!(near(&engine, &events, "").len(), 35);
        assert_eq!(find(&engine, &events, "hidden"), ["c20"]);
        assert_eq!(seen(), 0);
        // Off deletes them.
        engine.set_sight(Sight::Words, false);
        wait_for_sights(&events, |sights| sights.words.is_none());
        assert!(find(&engine, &events, "hidden").is_empty());
        let store = ashlar_core::store::Store::open(&dir.path().join("cache.db")).unwrap();
        assert!(store.words().unwrap().is_empty());
        assert_eq!(store.prints(Sight::Alike, 1).unwrap().len(), 117);
    }
    // Another version of the system: the old prints are not correct.
    let (engine, events) = start(2);
    engine.set_token(Some(TOKEN.into()));
    wait_for_sights(&events, |sights| sights.alike == all);
    assert_eq!(seen(), 117);
    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    let store = ashlar_core::store::Store::open(&dir.path().join("cache.db")).unwrap();
    assert!(store.prints(Sight::Alike, 2).unwrap().is_empty());
    assert!(!store.sight_is_on(Sight::Alike).unwrap());
}

/// The files of the made-up model.
const WEIGHT: &[u8] = &{
    let (mut bytes, mut index) = ([0; 3000], 0);
    while index < bytes.len() {
        bytes[index] = (index % 251) as u8;
        index += 1;
    }
    bytes
};
/// The numbers before 260 are for the bytes of other letters.
const RED: i32 = 260;
const LIST: &str = "\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\u{2581}red\n\u{2581}r\n\u{2581}re";
const FILES: &[ModelFile] = &[
    ModelFile {
        path: "words.txt",
        bytes: LIST.len() as u64,
        sha256: "2320849ae601cadef961ad733e7ad73c626ce2fa3973324ef2de753b589e0b0a",
    },
    ModelFile {
        path: "image/weight.bin",
        bytes: WEIGHT.len() as u64,
        sha256: "e8ca4bf83f56152c01649f88bd7c91b15ae8137d9a709572e04fae55894ea75e",
    },
];

/// It knows only "red": the image 20 shows it, the image 21 too, and the
/// image 22 could show it.
struct MadeUpDescriber {
    version: u32,
    looks: Arc<AtomicU64>,
}

impl Describer for MadeUpDescriber {
    fn version(&self) -> u32 {
        self.version
    }

    fn files(&self) -> &'static [ModelFile] {
        FILES
    }

    fn image(&self, folder: &Path, pixels: &[u8]) -> Result<Vec<f32>, String> {
        let weight = std::fs::read(folder.join("image/weight.bin"));
        if weight.map_err(|error| error.to_string())? != WEIGHT {
            return Err("damaged".into());
        }
        self.looks.fetch_add(1, Ordering::Relaxed);
        assert_eq!(pixels.len(), 448 * 448 * 3);
        let mut numbers = vec![0.0; 256];
        numbers[usize::from(pixels[0])] = 1.0;
        Ok(numbers)
    }

    fn text(&self, _: &Path, words: &[i32; 64]) -> Result<Vec<f32>, String> {
        let mut numbers = vec![0.0; 256];
        let red = words.contains(&RED);
        (numbers[20], numbers[21], numbers[22], numbers[255]) = match red {
            true => (0.5, 0.49, 0.13, 0.7),
            false => (0.0, 0.0, 0.0, 1.0),
        };
        Ok(numbers)
    }
}

/// The engine with an offline copy, and the model at this address.
fn with_model(
    server: &Server,
    dir: &Path,
    (version, folder): (u32, &str),
    looks: &Arc<AtomicU64>,
) -> (Engine, Receiver<Event>) {
    let looks = looks.clone();
    let (engine, events) = server.start_engine(Config {
        pace: Duration::ZERO,
        describer: Some(Box::new(MadeUpDescriber { version, looks })),
        models: format!("{}/{folder}/model", server.address),
        ..Config::new(dir.into())
    });
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    engine.set_sync(true);
    wait_for_sync(&events, |state| matches!(state, SyncState::Done(_)));
    (engine, events)
}

fn describe(engine: &Engine, events: &Receiver<Event>, query: Query) -> (Vec<String>, Groups) {
    let last = engine.search(query);
    let results = wait(events, |event| match event {
        // The first one can have only the words.
        Event::Results { number, results } if number == last && results.groups.is_some() => {
            Some(results)
        }
        _ => None,
    });
    let slugs = results.places.iter().map(|place| place.slug.to_string());
    (slugs.collect(), results.groups.unwrap())
}

#[test]
fn a_description_finds_images_with_a_model_from_the_network() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let looks = Arc::new(AtomicU64::new(0));
    let seen = || looks.swap(0, Ordering::Relaxed);
    let models = dir.path().join("model");
    let all = Some(Progress {
        done: 117,
        total: 117,
    });
    let red = |unsure| Query {
        text: "red".into(),
        unsure,
        ..Query::default()
    };
    let total = (WEIGHT.len() + LIST.len()) as u64;
    {
        // The connection breaks, and the first half stays.
        let (engine, events) = with_model(&server, dir.path(), (1, "cut"), &looks);
        assert!(engine.has_describer() && !engine.has_eyes());
        assert_eq!((engine.model_bytes(), models.exists()), (total, false));
        assert!(find(&engine, &events, "red").is_empty());
        engine.set_sight(Sight::Scenes, true);
        let stopped = |sights: &Sights| sights.model.step == Step::NoConnection;
        let sights = wait_for_sights(&events, stopped);
        assert_eq!(sights.scenes, Some(Progress::default()));
        assert_eq!(sights.model.total, total);
        assert_eq!(sights.model.done, total - WEIGHT.len() as u64 / 2);
        assert!(find(&engine, &events, "red").is_empty());
        engine.fetch_model();
        wait_for_sights(&events, |sights| sights.model.step == Step::Loads);
        wait_for_sights(&events, stopped);
        assert_eq!(seen(), 0);
    }
    {
        // The next start goes on where it stopped.
        let (engine, events) = with_model(&server, dir.path(), (1, "good"), &looks);
        wait_for_sights(&events, |sights| sights.scenes == all);
        let requests = server.requests("/good/model/");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].range.as_deref(), Some("bytes=1500-"));
        assert_eq!((requests[0].token.as_deref(), seen()), (None, 117));

        let (slugs, groups) = describe(&engine, &events, red(false));
        assert_eq!(slugs, ["c20", "c21"]);
        let sure = Groups {
            shows: 2,
            hidden: 1,
            ..Groups::default()
        };
        assert_eq!(groups, sure);
        let (slugs, groups) = describe(&engine, &events, red(true));
        assert_eq!(slugs, ["c20", "c21", "c22"]);
        assert_eq!((groups.unsure, groups.hidden), (1, 0));
        // A filter is for both groups, and the weak ones are better than none.
        let query = Query {
            text: "red in:\"c 22\"".into(),
            ..Query::default()
        };
        assert_eq!(describe(&engine, &events, query).0, ["c22"]);
        // "p20" is the name of an image.
        engine.cool_search();
        let query = Query {
            text: "p20.png".into(),
            ..Query::default()
        };
        let (slugs, groups) = describe(&engine, &events, query);
        assert_eq!((slugs.len(), groups.words, groups.shows), (1, 1, 0));
    }
    {
        // Another version has other files and other numbers.
        let (engine, events) = with_model(&server, dir.path(), (2, "good"), &looks);
        wait_for_sights(&events, |sights| sights.scenes == all);
        assert_eq!((seen(), server.requests("/good/model/").len()), (117, 3));
        assert!(!models.join("1").exists());
        // Off deletes the model and the numbers.
        engine.set_sight(Sight::Scenes, false);
        let sights = wait_for_sights(&events, |sights| sights.scenes.is_none());
        assert_eq!(sights.model, Model::default());
        wait_until(|| !models.exists());
        assert!(find(&engine, &events, "red").is_empty());
        let store = ashlar_core::store::Store::open(&dir.path().join("cache.db")).unwrap();
        assert!(store.prints(Sight::Scenes, 2).unwrap().is_empty());
        assert!(!store.sight_is_on(Sight::Scenes).unwrap());
        // On again, and then a sign-out.
        engine.set_sight(Sight::Scenes, true);
        wait_for_sights(&events, |sights| sights.scenes == all);
        engine.sign_out();
        wait_until(|| !models.exists());
        assert!(store.prints(Sight::Scenes, 2).unwrap().is_empty());
    }
}

fn wait_until(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < WAIT);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_damaged_model_does_not_start() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let looks = Arc::new(AtomicU64::new(0));
    let (engine, events) = with_model(&server, dir.path(), (1, "damaged"), &looks);
    engine.set_sight(Sight::Scenes, true);
    let sights = wait_for_sights(&events, |sights| sights.model.step == Step::Broken);
    // Only the good file stays.
    assert_eq!(sights.model.done, LIST.len() as u64);
    assert_eq!(looks.load(Ordering::Relaxed), 0);
    engine.set_sight(Sight::Scenes, false);
    wait_until(|| !dir.path().join("model").exists());
}

#[test]
fn a_pause_stops_the_work_on_images() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let looks = Arc::new(AtomicU64::new(0));
    let eyes = MadeUpEyes {
        version: 1,
        looks: looks.clone(),
    };
    let (engine, events) = server.engine_with(dir.path(), Duration::ZERO, Some(Box::new(eyes)));
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    engine.set_sync(true);
    wait_for_sync(&events, |state| matches!(state, SyncState::Done(_)));
    engine.pause_sights(true);
    wait_for_sights(&events, |sights| sights.paused);
    engine.pause_sights(false);
    wait_for_sights(&events, |sights| !sights.paused);
    engine.set_sight(Sight::Alike, true);
    wait_for_sights(&events, |sights| sights.alike.is_some());
    engine.pause_sights(true);
    wait_for_sights(&events, |sights| sights.paused);
    let before = looks.load(Ordering::Relaxed);
    thread::sleep(Duration::from_millis(50));
    // Only the image that the worker had at that time.
    assert!(looks.load(Ordering::Relaxed) <= before + 1);
    engine.pause_sights(false);
    let done = |progress: Progress| progress.done == 117;
    wait_for_sights(&events, |sights| sights.alike.is_some_and(done));
    // The result of the image from the time of the pause was not saved, so the
    // worker possibly looked at this one two times.
    assert!((117..=118).contains(&looks.load(Ordering::Relaxed)));
}

/// An engine with a signed-in user, and a function that connects a block.
fn signed_in(server: &Server, dir: &Path) -> (Engine, Receiver<Event>) {
    let (engine, events) = server.start_engine(Config {
        settle: Duration::from_millis(50),
        ..Config::new(dir.into())
    });
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    (engine, events)
}

fn link(number: u64, block: u64, to: Target) -> Link {
    Link {
        number,
        item: Key::block(block),
        to,
        check: false,
        silent: false,
    }
}

fn linked(events: &Receiver<Event>, wanted: u64) -> (Option<Item>, Linking) {
    wait(events, |event| match event {
        Event::Linked {
            number,
            channel,
            result,
        } if number == wanted => Some((channel, result)),
        _ => None,
    })
}

fn unlinked(events: &Receiver<Event>, wanted: u64) -> Result<(), Refusal> {
    wait(events, |event| match event {
        Event::Unlinked { number, result } if number == wanted => Some(result),
        _ => None,
    })
}

#[test]
fn a_block_goes_into_a_channel_and_out_of_it() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let lists = server.requests("/users/7/").len();
    engine.connect(Link {
        silent: true,
        ..link(1, 50, Target::Channel(4))
    });
    // The user takes it back before the answer.
    engine.disconnect(1);
    assert_eq!(linked(&events, 1), (None, Linking::Done));
    assert_eq!(unlinked(&events, 1), Ok(()));
    let changes = server.changes();
    let sent = serde_json::json!({
        "connectable_id": 50, "connectable_type": "Block",
        "channels": [{ "id": 4 }], "silent": true,
    });
    assert_eq!(changes[0].body, sent);
    assert_eq!(
        (&*changes[1].method, &*changes[1].path),
        ("DELETE", "/v3/connections/1")
    );
    assert_eq!(server.world.lock().unwrap().links, [None]);
    // Then the list of the channels comes again, one time.
    wait_for_channels(&events, 120);
    assert_eq!(server.requests("/users/7/").len(), lists + 3);
}

#[test]
fn a_new_channel_gets_the_block() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let new = |title: &str| Target::New {
        title: title.into(),
        visibility: Visibility::Private,
    };
    engine.connect(link(1, 50, new("Seat \"9\"")));
    let (channel, result) = linked(&events, 1);
    assert_eq!(result, Linking::Done);
    assert_eq!(channel.unwrap().title.as_deref(), Some("Seat \"9\""));
    let sent = serde_json::json!({ "title": "Seat \"9\"", "visibility": "private" });
    let changes = server.changes();
    assert_eq!(changes[0].body, sent);
    assert_eq!(changes[1].body["channels"][0]["id"], 1000);

    // The answer is lost, but the channel is there: no second one. The list
    // of the server does not have it immediately.
    server.world.lock().unwrap().late = 2;
    engine.connect(link(2, 50, new("Lost")));
    let (channel, result) = linked(&events, 2);
    assert_eq!((channel.unwrap().id, result), (1001, Linking::Done));
    assert_eq!(server.world.lock().unwrap().channels.len(), 2);

    // The channel is there, and the connection is not.
    engine.connect(link(3, 422, new("Rooms")));
    let (channel, result) = linked(&events, 3);
    assert_eq!(channel.unwrap().id, 1002);
    let reason = Refusal::Other("No more blocks".into());
    assert_eq!(result, Linking::Failed(reason));
}

#[test]
fn a_block_is_never_two_times_in_a_channel() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    // The server has the change, but its answer is lost.
    engine.connect(link(1, 408, Target::Channel(4)));
    assert_eq!(linked(&events, 1).1, Linking::Done);
    let again = Link {
        check: true,
        ..link(2, 408, Target::Channel(4))
    };
    engine.connect(again);
    assert_eq!(linked(&events, 2).1, Linking::WasThere);
    assert_eq!(server.changes().len(), 1);
    engine.find_my_channels(408);
    let channels = wait(&events, |event| match event {
        Event::MyChannelsWith { block, channels } => Some((block, channels)),
        _ => None,
    });
    assert_eq!(channels, (408, vec![4]));
    // The number of the connection is known, so the user can take it back.
    engine.disconnect(1);
    assert_eq!(unlinked(&events, 1), Ok(()));
    assert_eq!(server.world.lock().unwrap().links, [None]);
}

#[test]
fn a_refused_change_has_its_reason() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let refusal = |number, block| {
        engine.connect(link(number, block, Target::Channel(4)));
        match linked(&events, number).1 {
            Linking::Failed(refusal) => refusal,
            result => panic!("{result:?}"),
        }
    };
    assert_eq!(refusal(1, 403), Refusal::NoAccess);
    assert_eq!(refusal(2, 422), Refusal::Other("No more blocks".into()));
    assert_eq!(refusal(3, 500), Refusal::NoConnection);
    let is_limit = |refusal| matches!(refusal, Refusal::Limit(wait) if !wait.is_zero());
    assert!(is_limit(refusal(4, 429)));
    // During the limit, Ashlar asks the server for nothing.
    let count = server.changes().len();
    assert!(is_limit(refusal(5, 50)));
    assert_eq!(server.changes().len(), count);
}

#[test]
fn a_sign_out_stops_the_changes() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    engine.save_recent_channels(vec![9, 4]);
    let end = Instant::now() + WAIT;
    while engine.recent_channels() != [9, 4] {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(5));
    }
    engine.sign_out();
    wait(&events, |event| {
        matches!(event, Event::SignedOut).then_some(())
    });
    assert!(engine.recent_channels().is_empty());
    engine.connect(link(1, 50, Target::Channel(4)));
    let refusal = Linking::Failed(Refusal::NoConnection);
    assert_eq!(linked(&events, 1).1, refusal);
    assert!(server.changes().is_empty());
}

/// The channel 30 with these items, and all its pages on the disk.
fn with_shelf(server: &Server, dir: &Path, items: &[u64]) -> (Engine, Receiver<Event>) {
    let (engine, events) = signed_in(server, dir);
    for item in items.iter().rev() {
        server.world.lock().unwrap().insert(*item, None);
    }
    let pages = 1..=items.len().div_ceil(50) as u32;
    let slug: Arc<str> = "c30".into();
    for (page, count) in pages.clone().zip(1..) {
        let open = engine.open(slug.clone(), BlockOrder::Channel);
        engine.want_pages(open, &slug, BlockOrder::Channel, &[0, page]);
        wait(&events, |event| match event {
            Event::Page {
                page: it, fresh, ..
            } => (it == page && fresh).then_some(()),
            _ => None,
        });
        assert_eq!(count, page);
    }
    wait_until(|| server.requests("c30/contents").len() == pages.clone().count());
    (engine, events)
}

fn revised(events: &Receiver<Event>, wanted: u64) -> Result<Item, Refusal> {
    wait(events, |event| match event {
        Event::Revised { number, result } if number == wanted => Some(result),
        _ => None,
    })
}

#[test]
fn an_item_gets_new_texts() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = with_shelf(&server, dir.path(), &[1500, 500, 1501]);
    let revision = |number, id, fields| Revision {
        number,
        item: Key {
            id,
            is_channel: id < 1000,
        },
        fields,
    };
    let fields = Fields {
        title: Some("New".into()),
        text: Some("other\nwords".into()),
        ..Fields::default()
    };
    engine.revise(revision(1, 1500, fields));
    let item = revised(&events, 1).unwrap();
    assert_eq!(item.title.as_deref(), Some("New"));
    // Only the changed fields go to the server.
    let sent = serde_json::json!({ "title": "New", "content": "other\nwords" });
    let changes = server.changes();
    assert_eq!((&*changes[0].method, &changes[0].body), ("PUT", &sent));
    assert_eq!(changes[0].path, "/v3/blocks/1500");

    // The local pages and the search have it without the server.
    let open = engine.open("c30".into(), BlockOrder::Channel);
    let items = wait(&events, |event| match event {
        Event::Page {
            open: it, items, ..
        } if it == open => Some(items),
        _ => None,
    });
    assert_eq!(items[0], item);
    assert_eq!(items[2].title, None);

    // An empty description of a channel is none, and its name is in the list.
    let fields = Fields {
        title: Some("Rooms".into()),
        description: Some(String::new()),
        visibility: Some(Visibility::Closed),
        ..Fields::default()
    };
    engine.revise(revision(2, 30, fields));
    let item = revised(&events, 2).unwrap();
    assert_eq!(item.visibility, Visibility::Closed);
    let body = &server.changes()[1].body;
    assert!(body["description"].is_null() && body.get("description").is_some());
    let open = engine.open("c30".into(), BlockOrder::Channel);
    let title = wait(&events, |event| match event {
        Event::Info { open: it, info, .. } if it == open => Some(info.title),
        _ => None,
    });
    assert_eq!(&*title, "Rooms");

    let fields = Fields {
        title: Some("refused".into()),
        ..Fields::default()
    };
    engine.revise(revision(3, 1500, fields));
    assert_eq!(revised(&events, 3), Err(Refusal::NoAccess));
}

#[test]
fn the_texts_come_as_the_owner_wrote_them() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let texts = |id, is_channel| {
        let key = Key { id, is_channel };
        engine.find_texts(key);
        wait(&events, |event| match event {
            Event::Texts { item, texts } if item == key => Some(texts.unwrap()),
            _ => None,
        })
    };
    let channel = texts(77, true);
    assert_eq!((&*channel.title, &*channel.description), ("A", "**b**"));
    assert_eq!((channel.text, channel.is_own), (None, false));
    let block = texts(77, false);
    assert_eq!(block.text.as_deref(), Some("a\n\n_b_"));
    assert!(block.is_own && block.title.is_empty());
}

#[test]
fn an_item_moves_in_its_channel() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let items = [1500, 1501, 500, 1503, 1403, 1408];
    let (engine, events) = with_shelf(&server, dir.path(), &items);
    let key = |id| Key {
        id,
        is_channel: id < 1000,
    };
    let below = |above: &[u64], all| Where::Below {
        above: above.iter().map(|id| key(*id)).collect(),
        all,
    };
    let shift = |id, to: Where| {
        engine.shift(Shift {
            number: 1,
            item: key(id),
            channel: SHELF,
            slug: "c30".into(),
            to,
            back: false,
        });
        wait(&events, |event| match event {
            Event::Shifted { result, .. } => Some(result),
            _ => None,
        })
    };
    let now = || server.world.lock().unwrap().items();
    // Down, up, and to the ends.
    assert_eq!(shift(1500, below(&[500, 1501], false)), Ok(()));
    assert_eq!(now(), [1501, 500, 1500, 1503, 1403, 1408]);
    assert_eq!(shift(1503, below(&[1501], true)), Ok(()));
    assert_eq!(now(), [1501, 1503, 500, 1500, 1403, 1408]);
    assert_eq!(shift(500, Where::Top), Ok(()));
    assert_eq!(shift(1501, Where::Bottom), Ok(()));
    assert_eq!(now(), [500, 1503, 1500, 1403, 1408, 1501]);
    assert_eq!(shift(1501, below(&[], true)), Ok(()));
    assert_eq!(now(), [1501, 500, 1503, 1500, 1403, 1408]);
    // The nearest neighbor is not in the channel now.
    assert_eq!(shift(1501, below(&[1999, 1503], false)), Ok(()));
    assert_eq!(now(), [500, 1503, 1501, 1500, 1403, 1408]);
    // Two times is the same as one time.
    for _ in 0..2 {
        let result = shift(1408, below(&[500], true));
        assert_eq!(result, Err(Refusal::NoConnection));
        assert_eq!(now(), [500, 1408, 1503, 1501, 1500, 1403]);
    }
    assert_eq!(shift(1403, Where::Top), Err(Refusal::NoAccess));
    let gone = shift(1500, below(&[1999], false));
    assert!(matches!(gone, Err(Refusal::Other(_))), "{gone:?}");
    assert!(matches!(shift(1998, Where::Top), Err(Refusal::Other(_))));
    assert_eq!(now(), [500, 1408, 1503, 1501, 1500, 1403]);
}

#[test]
fn an_empty_channel_is_made_one_time() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = signed_in(&server, dir.path());
    let create = |number, title: &str, check| {
        engine.create(NewChannel {
            number,
            title: title.into(),
            description: "Why".into(),
            visibility: Visibility::Closed,
            check,
        });
        wait(&events, |event| match event {
            Event::Created { number: it, result } if it == number => Some(result.unwrap()),
            _ => None,
        })
    };
    assert_eq!(create(1, "Rooms", false).id, 1000);
    let sent = serde_json::json!({
        "title": "Rooms", "visibility": "closed", "description": "Why"
    });
    assert_eq!(server.changes()[0].body, sent);
    // The answer is lost, and the channel is there.
    assert_eq!(create(2, "Lost", false).id, 1001);
    assert_eq!(create(3, "Lost", true).id, 1001);
    assert_eq!(server.world.lock().unwrap().channels.len(), 2);
}

#[test]
fn a_deleted_channel_goes_out_of_the_local_data() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = with_shelf(&server, dir.path(), &[1500, 1501]);
    engine.save_block_order("c30".into(), BlockOrder::Newest);
    wait_until(|| engine.block_orders().len() == 1);
    let delete = |number, channel| {
        engine.delete(Deletion {
            number,
            channel,
            slug: format!("c{channel}").into(),
        });
        wait(&events, |event| match event {
            Event::Deleted { number: it, result } if it == number => Some(result),
            _ => None,
        })
    };
    assert_eq!(delete(1, 31), Err(Refusal::NoAccess));
    assert_eq!(delete(2, 30), Ok(()));
    assert_eq!(engine.block_orders().len(), 0);
    // A second try after a lost answer finds nothing, which is correct.
    assert_eq!(delete(3, 30), Ok(()));
    let paths: Vec<_> = server.changes().into_iter().map(|it| it.path).collect();
    assert_eq!(paths[1], "/v3/channels/30");
    let store = Store::open(&dir.path().join("cache.db")).unwrap();
    assert!(store.pages("c30").unwrap().is_empty());
    assert!(store.info("c30").unwrap().is_none());
    let mut mine = store.my_channels().unwrap().into_iter();
    assert!(mine.all(|channel| channel.id != 30));
}

fn removal(number: u64, id: u64) -> Removal {
    Removal {
        number,
        item: Key {
            id,
            is_channel: id < 1000,
        },
        channel: SHELF,
        slug: "c30".into(),
    }
}

/// The items that a new start of the channel shows without the server.
fn local(engine: &Engine, events: &Receiver<Event>, pages: usize) -> Vec<u64> {
    let open = engine.open("c30".into(), BlockOrder::Channel);
    let mut items = Vec::new();
    for _ in 0..pages {
        items.extend(wait(events, |event| match event {
            Event::Page {
                open: it, items, ..
            } if it == open => Some(items),
            _ => None,
        }));
    }
    items.iter().map(|item| item.id).collect()
}

fn addition(number: u64, piece: Piece) -> Addition {
    Addition {
        number,
        piece,
        channel: SHELF,
        slug: "c30".into(),
        check: false,
        silent: false,
        then: Vec::new(),
    }
}

fn added(events: &Receiver<Event>) -> (u64, Result<Item, Refusal>) {
    wait(events, |event| match event {
        Event::Added { number, result } => Some((number, result)),
        _ => None,
    })
}

fn posts(server: &Server) -> usize {
    let requests = server.requests("/v3/blocks");
    let posts = requests.iter().filter(|request| request.method == "POST");
    posts.count()
}

#[test]
fn a_text_becomes_a_block() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = with_shelf(&server, dir.path(), &[1001, 1002]);
    let on_server = || server.world.lock().unwrap().items();
    let piece = Piece::Text("Some *words*".into());
    engine.add(addition(1, piece.clone()));
    let (number, item) = added(&events);
    let item = item.unwrap();
    assert_eq!((number, item.id, item.kind), (1, 9000, Kind::Text));
    assert_eq!(on_server(), [9000, 1001, 1002]);
    let post = &server.requests("/v3/blocks")[0];
    let wanted = serde_json::json!({
        "value": "Some *words*", "channels": [{ "id": SHELF }], "silent": false,
    });
    assert_eq!(post.body, wanted);
    // The local page has it too, for the search.
    wait(&events, |event| {
        matches!(event, Event::Refreshed(slug) if &*slug == "c30").then_some(())
    });
    assert_eq!(local(&engine, &events, 1), [9000, 1001, 1002]);

    // The user takes it back before the UI has its number.
    let mut undo = removal(1, 0);
    undo.item = piece.draft(1).key();
    engine.remove(undo.clone());
    unlinked(&events, 1).unwrap();
    assert_eq!(on_server(), [1001, 1002]);

    // An addition that the server refused has nothing to take back.
    engine.add(addition(2, Piece::Text("refused".into())));
    assert_eq!(added(&events), (2, Err(Refusal::NoAccess)));
    (undo.number, undo.item) = (2, piece.draft(2).key());
    engine.remove(undo);
    engine.add(addition(3, piece));
    assert!(added(&events).1.is_ok());
    assert_eq!(on_server(), [9001, 1001, 1002]);
}

#[test]
fn a_new_block_goes_into_many_channels() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = with_shelf(&server, dir.path(), &[1001]);
    // The number of the item is not known until the server made it.
    let then = || {
        vec![
            link(2, 0, Target::Channel(1)),
            link(3, 0, Target::Channel(4)),
        ]
    };
    let path = dir.path().join("a.png");
    std::fs::write(&path, WEIGHT).unwrap();
    engine.add(Addition {
        then: then(),
        ..addition(1, Piece::File(path.into()))
    });
    let block = added(&events).1.unwrap().id;
    assert_eq!(linked(&events, 2).1, Linking::Done);
    assert_eq!(linked(&events, 3).1, Linking::Done);
    let sent = || {
        let mut sent = server.requests("/v3/connections");
        sent.retain(|request| request.method == "POST");
        sent
    };
    let blocks: Vec<_> = sent()
        .iter()
        .map(|it| it.body["connectable_id"].clone())
        .collect();
    assert_eq!(blocks, [block, block]);
    // Each connection has its own undo.
    engine.disconnect(3);
    assert_eq!(unlinked(&events, 3), Ok(()));

    // Without the block, there is nothing to connect.
    engine.add(Addition {
        then: then(),
        ..addition(4, Piece::Text("refused".into()))
    });
    assert_eq!(added(&events), (4, Err(Refusal::NoAccess)));
    engine.add(addition(5, Piece::Text("words".into())));
    assert_eq!(added(&events).0, 5);
    assert_eq!(sent().len(), 2);
}

#[test]
fn a_file_becomes_a_block() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = with_shelf(&server, dir.path(), &[1001]);
    let path = dir.path().join("Žuta kuća.PNG");
    std::fs::write(&path, WEIGHT).unwrap();
    engine.add(addition(1, Piece::File(path.clone().into())));
    engine.add(addition(2, Piece::Image(WEIGHT.into(), "image/webp")));
    let kinds = [1, 2].map(|number| {
        let (it, item) = added(&events);
        assert_eq!(it, number);
        item.unwrap().kind
    });
    assert_eq!(kinds, [Kind::Pending; 2]);
    let uploads = server.requests("/upload/");
    let names: Vec<_> = uploads.iter().map(|upload| &*upload.path).collect();
    assert_eq!(names, ["/upload/uta-ku-a.png", "/upload/image.webp"]);
    for (upload, kind) in uploads.iter().zip(["image/png", "image/webp"]) {
        assert_eq!((upload.method.as_str(), &*upload.file), ("PUT", WEIGHT));
        assert_eq!(upload.kind.as_deref(), Some(kind));
        // The storage is not Are.na.
        assert_eq!(upload.token, None);
    }
    let blocks = server.requests("/v3/blocks");
    let storage = "https://s3.amazonaws.com/arena_images-temp/uploads/uta-ku-a.png";
    assert_eq!(blocks[0].body["value"], storage);
    assert_eq!(blocks[0].body["title"], "Žuta kuća.PNG");
    assert_eq!(blocks[1].body["title"], serde_json::Value::Null);

    let files = engine.calls(true);
    let upload = files.iter().find(|call| call.method == "PUT").unwrap();
    assert!(upload.what.ends_with("/…image.webp"), "{}", upload.what);

    // The page comes again until the server completed the blocks.
    let kinds = || {
        let open = engine.open("c30".into(), BlockOrder::Channel);
        let items = wait(&events, |event| match event {
            Event::Page {
                open: it, items, ..
            } if it == open => Some(items),
            _ => None,
        });
        items.iter().map(|item| item.kind).collect::<Vec<_>>()
    };
    wait_until(|| kinds() == [Kind::Image, Kind::Image, Kind::Text]);

    // These cannot be blocks.
    let empty = dir.path().join("empty.txt");
    std::fs::write(&empty, "").unwrap();
    let bad = [dir.path().to_owned(), empty, dir.path().join("nothing.png")];
    for (path, reason) in bad.into_iter().zip(["folder", "empty", "read"]) {
        engine.add(addition(3, Piece::File(path.into())));
        let (_, result) = added(&events);
        let is =
            |refusal: &Refusal| matches!(refusal, Refusal::Other(text) if text.contains(reason));
        assert!(result.as_ref().is_err_and(is), "{result:?}");
    }
    assert_eq!(posts(&server), 2);
}

#[test]
fn the_offline_copy_waits_for_a_block_in_process() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let eyes = MadeUpEyes {
        version: 1,
        looks: Arc::default(),
    };
    let (engine, events) = server.start_engine(Config {
        settle: Duration::from_millis(50),
        pace: Duration::ZERO,
        eyes: Some(Box::new(eyes)),
        ..Config::new(dir.path().into())
    });
    engine.sign_in(TOKEN.into());
    wait_for_channels(&events, 120);
    {
        // Another app added it, and the server is not ready.
        let mut world = server.world.lock().unwrap();
        world.blocks.push(New {
            value: "https://s3.amazonaws.com/arena_images-temp/uploads/new.png".into(),
            title: None,
            waits: 3,
        });
        world.insert(9000, None);
    }
    engine.set_sight(Sight::Words, true);
    engine.set_originals(true);
    engine.set_sync(true);
    // The image of the grid, the original file and the words in the image.
    let original = dir.path().join("Originals/C 30/new.png");
    wait_until(|| std::fs::read_to_string(&original).is_ok_and(|text| text == "file 190"));
    assert_eq!(server.requests("/image/190").len(), 1);
    let sights = wait_for_sights(&events, |sights| {
        let words = sights.words.unwrap_or_default();
        words.total == 117 && words.done == 117
    });
    assert!(sights.words.is_some());
    assert_eq!(find(&engine, &events, "new.png"), ["c30"]);
}

#[test]
fn a_new_block_is_not_there_two_times() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = with_shelf(&server, dir.path(), &[1001]);
    let on_server = || server.world.lock().unwrap().items();
    // The answer is lost, and the block is there.
    engine.add(addition(1, Piece::Text("lost words".into())));
    assert_eq!(added(&events).1.unwrap().id, 9000);
    // The same text again is another block.
    engine.add(addition(2, Piece::Text("lost words".into())));
    assert_eq!(added(&events).1.unwrap().id, 9001);
    engine.add(addition(3, Piece::Text("https://example.com/lost".into())));
    assert_eq!(added(&events).1.unwrap().id, 9002);
    assert_eq!(on_server(), [9002, 9001, 9000, 1001]);

    // The first try worked, but no answer came. The second try finds it.
    let mut again = addition(4, Piece::Text("lost and deaf".into()));
    engine.add(again.clone());
    assert_eq!(added(&events).1, Err(Refusal::NoConnection));
    let count = posts(&server);
    again.check = true;
    engine.add(again.clone());
    assert_eq!(added(&events).1.unwrap().id, 9003);
    assert_eq!(posts(&server), count);
    // This one is from another addition, so it does not count.
    again.number = 5;
    engine.add(again);
    assert_eq!(added(&events).1, Err(Refusal::NoConnection));
    assert_eq!(posts(&server), count + 1);
}

#[test]
fn the_end_of_the_app_waits_for_the_changes() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, _events) = with_shelf(&server, dir.path(), &[1500, 1501]);
    let wait = |limit| {
        let start = Instant::now();
        engine.finish_changes(limit);
        start.elapsed()
    };
    assert!(wait(WAIT) < Duration::from_millis(5));
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "words").unwrap();
    engine.add(addition(1, Piece::File(path.as_path().into())));
    engine.remove(removal(2, 1501));
    assert!(wait(WAIT) < WAIT);
    assert_eq!(server.world.lock().unwrap().items(), [9000, 1500]);
    // An undo of an upload, and a refused change, are complete too.
    engine.add(addition(3, Piece::File(path.as_path().into())));
    engine.remove(removal(3, 9001));
    engine.connect(link(4, 403, Target::Channel(1)));
    assert!(wait(WAIT) < WAIT);
}

#[test]
fn an_undo_stops_an_upload() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = with_shelf(&server, dir.path(), &[1001]);
    let path = dir.path().join("slow.png");
    std::fs::write(&path, WEIGHT).unwrap();
    let piece = Piece::File(path.into());
    for number in [1, 2] {
        engine.add(addition(number, piece.clone()));
    }
    wait_until(|| !server.requests("/upload/").is_empty());
    for number in [1, 2] {
        let mut undo = removal(number, 0);
        undo.item = piece.draft(number).key();
        engine.remove(undo);
        unlinked(&events, number).unwrap();
    }
    engine.add(addition(3, Piece::Image(WEIGHT.into(), "image/png")));
    assert_eq!(added(&events).0, 3);
    assert_eq!(posts(&server), 1);
    assert_eq!(server.requests("/upload/").len(), 2);
}

#[test]
fn an_old_block_goes_out_of_its_channel_and_back() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let items: Vec<u64> = (1001..=1052).collect();
    let (engine, events) = with_shelf(&server, dir.path(), &items);
    let on_server = || server.world.lock().unwrap().items();
    let is_found = || {
        !slugs(
            &engine,
            &events,
            Query {
                text: "\"text 1003\"".into(),
                ..Query::default()
            },
        )
        .is_empty()
    };
    assert!(is_found());
    let lists = server.requests("c30/contents").len();
    engine.remove(removal(1, 1003));
    // The search does not show it from now on.
    assert!(!is_found());
    assert_eq!(unlinked(&events, 1), Ok(()));
    assert!(!is_found());
    assert_eq!(on_server().len(), 51);
    // The numbers of the connections are on the disk.
    assert_eq!(server.requests("c30/contents").len(), lists);
    // A start without the server has no hole.
    let rest: Vec<u64> = items.iter().copied().filter(|id| *id != 1003).collect();
    assert_eq!(local(&engine, &events, 2), rest);

    // It goes back to its place, and not to the top.
    engine.connect(link(1, 1003, Target::Channel(SHELF)));
    assert_eq!(linked(&events, 1).1, Linking::Done);
    assert_eq!(on_server(), items);
    assert_eq!(server.changes()[1].body["channels"][0]["position"], 50);
    let end = Instant::now() + WAIT;
    while !is_found() {
        assert!(Instant::now() < end);
    }
    // It has another connection now.
    engine.remove(removal(2, 1003));
    assert_eq!(unlinked(&events, 2), Ok(()));
    assert_eq!(on_server(), rest);
}

#[test]
fn a_channel_goes_out_of_a_channel() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = with_shelf(&server, dir.path(), &[1005, 5, 1006]);
    let on_server = || server.world.lock().unwrap().items();
    engine.remove(removal(1, 5));
    assert_eq!(unlinked(&events, 1), Ok(()));
    assert_eq!(on_server(), [1005, 1006]);
    let back = Link {
        item: removal(1, 5).item,
        ..link(1, 0, Target::Channel(SHELF))
    };
    engine.connect(back.clone());
    assert_eq!(linked(&events, 1).1, Linking::Done);
    assert_eq!(on_server(), [1005, 5, 1006]);
    assert_eq!(server.changes()[1].body["connectable_type"], "Channel");
    // A second try must not make a second connection.
    engine.connect(Link {
        check: true,
        ..back
    });
    assert_eq!(linked(&events, 1).1, Linking::WasThere);
    assert_eq!(on_server(), [1005, 5, 1006]);
}

#[test]
fn a_removal_can_fail() {
    let (server, dir) = (Server::start(), tempfile::tempdir().unwrap());
    let (engine, events) = with_shelf(&server, dir.path(), &[1403, 1001, 1408]);
    engine.remove(removal(1, 1403));
    assert_eq!(unlinked(&events, 1), Err(Refusal::NoAccess));
    assert_eq!(local(&engine, &events, 1), [1403, 1001, 1408]);
    // Another app removed it.
    server.world.lock().unwrap().shelf.remove(1);
    engine.remove(removal(2, 1001));
    assert_eq!(unlinked(&events, 2), Ok(()));
    // A new block is not in the local pages, so the server must tell its
    // connection.
    let first = server.world.lock().unwrap().insert(1009, None);
    engine.remove(removal(3, 1009));
    assert_eq!(unlinked(&events, 3), Ok(()));
    let path = format!("/v3/connections/{first}");
    assert_eq!(server.changes().last().unwrap().path, path);
    // A block that is not there at all.
    engine.remove(removal(4, 1010));
    assert_eq!(unlinked(&events, 4), Ok(()));
    assert_eq!(server.world.lock().unwrap().items(), [1403, 1408]);
}
