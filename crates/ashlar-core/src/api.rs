//! The Are.na API, version 3. Blocking calls, for the engine's threads.

use std::io;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ureq::Agent;
use ureq::http::HeaderMap;

use crate::PER_PAGE;
use crate::model::{self, ChannelInfo, Item};

const BASE: &str = "https://api.are.na/v3";
const USER_AGENT: &str = concat!("Ashlar/", env!("CARGO_PKG_VERSION"));
const TIMEOUT: Duration = Duration::from_secs(20);
/// The shortest time to wait after the answer 429, in seconds.
const REFUSED_WAIT: u64 = 10;
const MAX_IMAGE_BYTES: u64 = 32 << 20;

#[derive(Debug, PartialEq)]
pub enum Error {
    NotFound,
    /// The channel is private, or the token is not valid.
    NoAccess,
    RateLimited,
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotFound => f.write_str("This channel does not exist, or it is private."),
            Error::NoAccess => f.write_str("You do not have access to this channel."),
            Error::RateLimited => f.write_str("Are.na received too many requests. Ashlar waits."),
            Error::Other(text) => f.write_str(text),
        }
    }
}

impl From<ureq::Error> for Error {
    fn from(error: ureq::Error) -> Self {
        Error::Other(format!("No connection to Are.na: {error}"))
    }
}

/// One page of contents, or nothing when the cached page is still correct.
pub enum Contents {
    New {
        items: Vec<Item>,
        total: usize,
        etag: Option<String>,
    },
    NotModified,
}

/// The request budget that the server reports in each answer.
#[derive(Debug, Default, PartialEq)]
struct Budget {
    remaining: Option<u32>,
    /// The Unix time at which the budget is full again.
    reset: u64,
}

impl Budget {
    fn update(&mut self, remaining: Option<u32>, reset: Option<u64>) {
        if let (Some(remaining), Some(reset)) = (remaining, reset) {
            // Answers can arrive in a different order than the requests:
            // inside one window, the lowest number is the correct one.
            self.remaining = match self.remaining {
                Some(old) if reset == self.reset => Some(old.min(remaining)),
                _ if reset < self.reset => self.remaining,
                _ => Some(remaining),
            };
            self.reset = self.reset.max(reset);
        }
    }

    /// The server refused a request. Without this, an answer that has no
    /// budget headers would cause a fast loop of requests.
    fn refused(&mut self, now: u64) {
        self.remaining = Some(0);
        self.reset = self.reset.max(now + REFUSED_WAIT);
    }

    /// Takes one request, or gives the time to wait.
    fn take(&mut self, now: u64) -> Result<(), Duration> {
        match self.remaining {
            Some(0) if now < self.reset => Err(Duration::from_secs(self.reset - now)),
            Some(0) => {
                self.remaining = None;
                Ok(())
            }
            Some(left) => {
                self.remaining = Some(left - 1);
                Ok(())
            }
            None => Ok(()),
        }
    }
}

pub struct Client {
    agent: Agent,
    /// Images come from other hosts, and the token must not go there.
    images: Agent,
    token: Option<String>,
    budget: Mutex<Budget>,
}

impl Client {
    pub fn new(token: Option<String>) -> Self {
        let agent = |connections| {
            Agent::config_builder()
                .timeout_global(Some(TIMEOUT))
                .http_status_as_error(false)
                .user_agent(USER_AGENT)
                .max_idle_connections_per_host(connections)
                .build()
                .new_agent()
        };
        Self {
            agent: agent(4),
            images: agent(16),
            token,
            budget: Mutex::default(),
        }
    }

    /// The time to wait before the next API request, if the budget is empty.
    pub fn wait_time(&self) -> Option<Duration> {
        let budget = self.budget.lock().unwrap_or_else(|p| p.into_inner());
        (budget.remaining == Some(0) && now() < budget.reset)
            .then(|| Duration::from_secs(budget.reset - now()))
    }

    pub fn channel(&self, slug: &str) -> Result<ChannelInfo, Error> {
        let (_, body, _) = self.get(&format!("{BASE}/channels/{slug}"), None)?;
        model::parse_channel(&body).map_err(bad_json)
    }

    /// `page` starts at 1.
    pub fn contents(&self, slug: &str, page: u32, etag: Option<&str>) -> Result<Contents, Error> {
        let url = format!("{BASE}/channels/{slug}/contents?per={PER_PAGE}&page={page}");
        let (status, body, etag) = self.get(&url, etag)?;
        if status == 304 {
            return Ok(Contents::NotModified);
        }
        let (items, total) = model::parse_page(&body).map_err(bad_json)?;
        Ok(Contents::New { items, total, etag })
    }

    fn get(&self, url: &str, etag: Option<&str>) -> Result<(u16, Vec<u8>, Option<String>), Error> {
        self.budget
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take(now())
            .map_err(|_| Error::RateLimited)?;
        let mut request = self.agent.get(url);
        if let Some(token) = &self.token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let mut response = request.call()?;
        let headers = response.headers();
        let remaining = number(headers, "x-ratelimit-remaining").map(|n| n as u32);
        self.budget
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .update(remaining, number(headers, "x-ratelimit-reset"));
        let etag = headers
            .get("etag")
            .and_then(|tag| tag.to_str().ok())
            .map(str::to_owned);
        match response.status().as_u16() {
            status @ (200 | 304) => Ok((status, response.body_mut().read_to_vec()?, etag)),
            401 | 403 => Err(Error::NoAccess),
            404 => Err(Error::NotFound),
            429 => {
                self.budget
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .refused(now());
                Err(Error::RateLimited)
            }
            status => Err(Error::Other(format!("Are.na gave the error {status}."))),
        }
    }

    /// Downloads an image. WebP is much smaller than JPEG here.
    pub fn image(&self, url: &str) -> io::Result<Vec<u8>> {
        let mut response = self
            .images
            .get(url)
            .header("Accept", "image/webp,image/*")
            .call()
            .map_err(io::Error::other)?;
        if response.status() != 200 {
            return Err(io::Error::other(format!("status {}", response.status())));
        }
        let body = response.body_mut().with_config().limit(MAX_IMAGE_BYTES);
        body.read_to_vec().map_err(io::Error::other)
    }
}

fn number(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

fn bad_json(error: serde_json::Error) -> Error {
    Error::Other(format!("Are.na sent data that Ashlar cannot read: {error}"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_stops_at_zero_until_the_reset() {
        let mut budget = Budget::default();
        assert_eq!(budget.take(100), Ok(()));
        budget.update(Some(1), Some(160));
        assert_eq!(budget.take(100), Ok(()));
        assert_eq!(budget.take(100), Err(Duration::from_secs(60)));
        assert_eq!(budget.take(160), Ok(()));
        assert_eq!(budget.take(160), Ok(()));
    }

    #[test]
    fn a_refused_request_always_causes_a_wait() {
        let mut budget = Budget::default();
        budget.refused(100);
        assert_eq!(budget.take(100), Err(Duration::from_secs(REFUSED_WAIT)));
    }

    #[test]
    fn a_late_answer_does_not_increase_the_budget() {
        let mut budget = Budget::default();
        budget.update(Some(5), Some(160));
        budget.update(Some(9), Some(160));
        budget.update(Some(30), Some(100));
        assert_eq!(
            budget,
            Budget {
                remaining: Some(5),
                reset: 160
            }
        );
        budget.update(Some(29), Some(220));
        assert_eq!(budget.remaining, Some(29));
    }
}
