//! What Are.na says about the requests of Ashlar: the plan of the user, how
//! many requests are left, and the last error. All of it comes with the normal
//! answers, so it needs no request. It is only in memory, because the
//! addresses can have the names of private channels.

use std::sync::{Arc, Mutex, MutexGuard};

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
}

#[derive(Default)]
pub(crate) struct Traffic(Mutex<State>);

/// A request that has no answer now.
#[must_use]
pub(crate) struct Sent {
    turn: u64,
    way: Way,
}

impl Traffic {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn limits(&self) -> Limits {
        self.lock().limits.clone()
    }

    pub fn clear(&self) {
        let mut state = self.lock();
        *state = State {
            turn: state.turn + 1,
            ..State::default()
        };
    }

    pub fn send(&self, way: Way) -> Sent {
        let turn = self.lock().turn;
        Sent { turn, way }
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
        if status.is_none_or(|status| status >= 400) {
            state.limits.problem = Some(Problem { at: now, status });
        }
    }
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

    #[test]
    fn each_type_of_request_has_its_limit() {
        let traffic = Traffic::default();
        let answer = |way, status, headers: &HeaderMap| {
            traffic.end(traffic.send(way), Some((status, headers)), 100);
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
        let traffic = Traffic::default();
        let none = HeaderMap::new();
        traffic.end(traffic.send(Way::Read), Some((502, &none)), 7);
        traffic.end(traffic.send(Way::Read), Some((200, &none)), 8);
        let problem = |status, at| Some(Problem { at, status });
        assert_eq!(traffic.limits().problem, problem(Some(502), 7));
        traffic.end(traffic.send(Way::Read), None, 9);
        assert_eq!(traffic.limits().problem, problem(None, 9));
        let late = traffic.send(Way::Read);
        traffic.clear();
        traffic.end(late, None, 10);
        assert_eq!(traffic.limits(), Limits::default());
    }
}
