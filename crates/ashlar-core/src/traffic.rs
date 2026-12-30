//! The requests of Ashlar, and what Are.na says about them: the plan of the
//! user, how many requests are left, and the last error. All of it comes with
//! the normal answers, so it needs no request. It is only in memory, because
//! the addresses can have the names of private channels.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ureq::http::HeaderMap;

/// The requests that the user has in some time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Limit {
    left: u32,
    pub all: u32,
    /// The Unix time at which all of them are there again.
    reset: u64,
}

impl Limit {
    pub fn left(&self, now: u64) -> u32 {
        if now < self.reset {
            self.left.min(self.all)
        } else {
            self.all
        }
    }

    /// The seconds until all requests are there again.
    pub fn wait(&self, now: u64) -> Option<u64> {
        let waits = self.left(now) < self.all;
        waits.then(|| self.reset - now)
    }
}

/// A request that did not work.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// The Unix time.
    pub at: u64,
    /// Nothing when there was no answer.
    pub status: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limits {
    /// The name that the server gives to the plan, such as "free".
    pub plan: Option<Arc<str>>,
    /// For one minute.
    pub reads: Option<Limit>,
    /// The changes have two limits, and an answer tells only one of them.
    pub changes: Option<Limit>,
    pub changes_in_hour: Option<Limit>,
    pub problem: Option<Problem>,
}

/// What a request does. Each type has its own limits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Way {
    Read,
    Change,
    /// An image or a file, from or to the storage: this has no limit.
    File,
}

/// The list has this number of requests to the API, and of files.
const MOST: usize = 200;

/// One request.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub number: u64,
    /// The Unix time.
    pub at: u64,
    pub method: &'static str,
    /// The path in the API, or the place of a file. It never has a permission
    /// in it.
    pub what: Arc<str>,
    pub outcome: Outcome,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Waits,
    /// The status, and the time until it came.
    Answer(u16, Duration),
    /// There was no answer.
    Lost(Duration),
}

impl Outcome {
    pub fn is_problem(self) -> bool {
        match self {
            Self::Waits => false,
            Self::Answer(status, _) => status >= 400,
            Self::Lost(_) => true,
        }
    }
}

impl Limits {
    fn read(&mut self, way: Way, headers: &HeaderMap) {
        let text = |name: &str| headers.get(name)?.to_str().ok();
        let number = |name: &str| text(name)?.parse::<u64>().ok();
        if let Some(plan) = text("x-ratelimit-tier")
            && self.plan.as_deref() != Some(plan)
        {
            self.plan = Some(plan.into());
        }
        let (Some(all), Some(left), Some(reset)) = (
            number("x-ratelimit-limit"),
            number("x-ratelimit-remaining"),
            number("x-ratelimit-reset"),
        ) else {
            return;
        };
        let new = Limit {
            left: left as u32,
            all: all as u32,
            reset,
        };
        let is_hour = text("x-ratelimit-bucket") == Some("write-hour")
            || number("x-ratelimit-window").is_some_and(|window| window > 60);
        let old = match (way, is_hour) {
            (Way::File, _) => return,
            (Way::Read, _) => &mut self.reads,
            (Way::Change, false) => &mut self.changes,
            (Way::Change, true) => &mut self.changes_in_hour,
        };
        *old = Some(match *old {
            // The answers can come in another order than the requests.
            Some(old) if old.reset > new.reset => old,
            Some(old) if old.reset == new.reset => Limit {
                left: old.left.min(new.left),
                ..new
            },
            _ => new,
        });
    }
}

#[derive(Default)]
struct State {
    limits: Limits,
    /// Changes when another person signs in: a late answer is not for them.
    turn: u64,
    /// The number of the last request.
    last: u64,
    /// The last requests, the newest one at the end. Many images must not
    /// push the others out.
    calls: VecDeque<Call>,
    files: VecDeque<Call>,
}

pub(crate) struct Traffic {
    state: Mutex<State>,
    /// The list is on the screen.
    is_watched: AtomicBool,
    /// The UI did not read the last change.
    is_told: AtomicBool,
    tell: Box<dyn Fn() + Send + Sync>,
}

/// A request that has no answer now.
#[must_use]
pub(crate) struct Sent {
    turn: u64,
    number: u64,
    way: Way,
    start: Instant,
}

impl State {
    fn list(&mut self, way: Way) -> &mut VecDeque<Call> {
        match way {
            Way::File => &mut self.files,
            Way::Read | Way::Change => &mut self.calls,
        }
    }
}

impl Traffic {
    /// `tell` runs after a change, but only while somebody watches.
    pub fn new(tell: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            state: Mutex::default(),
            is_watched: AtomicBool::new(false),
            is_told: AtomicBool::new(false),
            tell: Box::new(tell),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// One message is sufficient until the UI reads the list.
    fn tell(&self) {
        if self.is_watched.load(Ordering::Acquire) && !self.is_told.swap(true, Ordering::AcqRel) {
            (self.tell)();
        }
    }

    pub fn watch(&self, on: bool) {
        self.is_watched.store(on, Ordering::Release);
    }

    /// The last requests, the newest one first.
    pub fn calls(&self, with_files: bool) -> Vec<Call> {
        // First this: a change from now on is a new message.
        self.is_told.store(false, Ordering::Release);
        let state = self.lock();
        let files = state.files.iter().filter(|_| with_files);
        let mut calls: Vec<Call> = state.calls.iter().chain(files).cloned().collect();
        calls.sort_unstable_by_key(|call| std::cmp::Reverse(call.number));
        calls
    }

    pub fn limits(&self) -> Limits {
        self.lock().limits.clone()
    }

    pub fn clear(&self) {
        let mut state = self.lock();
        *state = State {
            turn: state.turn + 1,
            last: state.last,
            ..State::default()
        };
        drop(state);
        self.tell();
    }

    pub fn send(&self, way: Way, method: &'static str, what: &str, now: u64) -> Sent {
        let mut state = self.lock();
        state.last += 1;
        let number = state.last;
        let list = state.list(way);
        if list.len() == MOST {
            list.pop_front();
        }
        list.push_back(Call {
            number,
            at: now,
            method,
            what: what.into(),
            outcome: Outcome::Waits,
        });
        let turn = state.turn;
        drop(state);
        self.tell();
        Sent {
            turn,
            number,
            way,
            start: Instant::now(),
        }
    }

    /// The status and the headers of the answer, or nothing if none came.
    pub fn end(&self, sent: Sent, answer: Option<(u16, &HeaderMap)>, now: u64) {
        let mut state = self.lock();
        if state.turn != sent.turn {
            return;
        }
        if let Some((_, headers)) = answer {
            state.limits.read(sent.way, headers);
        }
        let status = answer.map(|(status, _)| status);
        let time = sent.start.elapsed();
        let outcome = match status {
            Some(status) => Outcome::Answer(status, time),
            None => Outcome::Lost(time),
        };
        // A missing image is no problem of the API.
        if outcome.is_problem() && sent.way != Way::File {
            state.limits.problem = Some(Problem { at: now, status });
        }
        let list = state.list(sent.way);
        if let Some(call) = list.iter_mut().rev().find(|it| it.number == sent.number) {
            call.outcome = outcome;
        }
        drop(state);
        self.tell();
    }
}

/// The host and the end of the path. The rest of an address can be long, and
/// the part after "?" can be a permission.
pub(crate) fn place(url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or_default();
    let url = url.split_once("://").map_or(url, |(_, rest)| rest);
    let Some((host, path)) = url.split_once('/') else {
        return url.into();
    };
    let name = path.rsplit('/').next().unwrap_or_default();
    let start = name.chars().count().saturating_sub(24);
    let end: String = name.chars().skip(start).collect();
    let dots = if start > 0 || path != name { "…" } else { "" };
    format!("{host}/{dots}{end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(bucket: &str, left: u32, all: u32, reset: u64) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let mut put = |name: &'static str, value: String| {
            headers.insert(name, value.parse().unwrap());
        };
        put("x-ratelimit-tier", "free".into());
        put("x-ratelimit-bucket", bucket.into());
        put("x-ratelimit-remaining", left.to_string());
        put("x-ratelimit-limit", all.to_string());
        put("x-ratelimit-reset", reset.to_string());
        headers
    }

    fn send(traffic: &Traffic, way: Way) -> Sent {
        traffic.send(way, "GET", "/a", 1)
    }

    #[test]
    fn each_type_of_request_has_its_limit() {
        let traffic = Traffic::new(|| {});
        let answer = |way, status, headers: &HeaderMap| {
            traffic.end(send(&traffic, way), Some((status, headers)), 100);
        };
        answer(Way::Read, 200, &headers("read-minute", 90, 120, 160));
        answer(Way::Change, 201, &headers("write-hour", 7, 300, 3000));
        answer(Way::Change, 201, &headers("write-minute", 29, 30, 150));
        // A late answer has an old number.
        answer(Way::Read, 304, &headers("read-minute", 95, 120, 160));
        answer(Way::Read, 200, &headers("read-minute", 3, 120, 99));
        // Without the headers, nothing changes.
        answer(Way::Read, 200, &HeaderMap::new());
        let limits = traffic.limits();
        assert_eq!(limits.plan.as_deref(), Some("free"));
        let reads = limits.reads.unwrap();
        assert_eq!((reads.left(100), reads.wait(100)), (90, Some(60)));
        assert_eq!((reads.left(160), reads.wait(160)), (120, None));
        assert_eq!(limits.changes.unwrap().left(100), 29);
        assert_eq!(limits.changes_in_hour.unwrap().left(100), 7);
        assert_eq!(limits.problem, None);
    }

    #[test]
    fn the_last_error_stays_until_another_person_signs_in() {
        let traffic = Traffic::new(|| {});
        let none = HeaderMap::new();
        traffic.end(send(&traffic, Way::Read), Some((502, &none)), 7);
        traffic.end(send(&traffic, Way::Read), Some((200, &none)), 8);
        let problem = |status, at| Some(Problem { at, status });
        assert_eq!(traffic.limits().problem, problem(Some(502), 7));
        traffic.end(send(&traffic, Way::Read), None, 9);
        assert_eq!(traffic.limits().problem, problem(None, 9));
        let late = send(&traffic, Way::Read);
        traffic.clear();
        traffic.end(late, None, 10);
        assert_eq!(traffic.limits(), Limits::default());
    }

    #[test]
    fn the_list_has_the_last_requests() {
        let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counts = told.clone();
        let traffic = Traffic::new(move || {
            counts.fetch_add(1, Ordering::Relaxed);
        });
        let none = HeaderMap::new();
        let first = send(&traffic, Way::Read);
        for _ in 0..MOST + 5 {
            let file = traffic.send(Way::File, "GET", "images/b", 2);
            traffic.end(file, Some((404, &none)), 2);
        }
        // Nobody looks, and a missing image is no problem of the API.
        assert_eq!(told.load(Ordering::Relaxed), 0);
        assert_eq!(traffic.limits().problem, None);
        let calls = traffic.calls(true);
        assert_eq!(calls.len(), MOST + 1);
        assert_eq!((calls[0].number, calls[MOST].number), (MOST as u64 + 6, 1));
        assert!(calls[0].outcome.is_problem());
        assert_eq!(traffic.calls(false)[0].outcome, Outcome::Waits);

        traffic.watch(true);
        traffic.end(first, Some((200, &none)), 3);
        let second = send(&traffic, Way::Change);
        assert_eq!(told.load(Ordering::Relaxed), 1);
        let calls = traffic.calls(false);
        assert!(matches!(calls[1].outcome, Outcome::Answer(200, _)));
        traffic.end(second, None, 4);
        assert_eq!(told.load(Ordering::Relaxed), 2);
        assert!(matches!(traffic.calls(false)[0].outcome, Outcome::Lost(_)));
        // A sign-out deletes the list, and it can be on the screen.
        traffic.clear();
        assert_eq!(told.load(Ordering::Relaxed), 3);
        assert!(traffic.calls(true).is_empty());
    }

    #[test]
    fn a_place_has_no_permission_in_it() {
        assert_eq!(
            place("https://a.com/b.png?X-Signature=secret"),
            "a.com/b.png"
        );
        assert_eq!(place("https://a.com/x/y/b.png#c"), "a.com/…b.png");
        let long = place(&format!("https://a.com/{}.png", "é".repeat(99)));
        assert_eq!(long, format!("a.com/…{}.png", "é".repeat(20)));
        assert_eq!(place("a.com"), "a.com");
    }
}
