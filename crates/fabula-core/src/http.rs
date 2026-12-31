//! The one HTTP client of the built-in adapters. It waits when told to, tries again when that helps, and says what went wrong
//! in the contract's own terms.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use fabula_protocol::{AdapterError, ErrorClass};
use serde_json::Value;
use ureq::RequestBuilder;
use url::Url;

const TRIES: u32 = 4;
/// A longer wait than this is the next run's, not this one's.
const LONGEST_WAIT: Duration = Duration::from_secs(90);
const MOST_BYTES: u64 = 64 * 1024 * 1024;
/// Redirects one request follows.
const MOST_HOPS: usize = 10;

#[derive(Clone)]
pub struct Http {
    agent: ureq::Agent,
    /// For one request, with all its redirects.
    timeout: Duration,
    headers: Vec<(String, String)>,
    pause: Duration,
    last: Arc<Mutex<Option<Instant>>>,
}

#[derive(Clone, Debug, Default)]
pub struct Request {
    pub url: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    /// Sent as JSON, with POST.
    pub body: Option<Value>,
    /// Sent as a web form, with POST.
    pub form: Vec<(String, String)>,
    /// PATCH instead of POST.
    pub patch: bool,
    /// The answer is a file: its bytes are wanted, not its text.
    pub file: bool,
}

impl Request {
    pub fn get(url: impl Into<String>) -> Self {
        Self { url: url.into(), ..Self::default() }
    }

    pub fn post(url: impl Into<String>, body: Value) -> Self {
        Self { url: url.into(), body: Some(body), ..Self::default() }
    }

    /// Asks for a file, which comes as [`Response::bytes`].
    pub fn file(url: impl Into<String>) -> Self {
        Self { file: true, ..Self::get(url) }
    }

    pub fn patch(url: impl Into<String>, body: Value) -> Self {
        Self { patch: true, ..Self::post(url, body) }
    }

    pub fn form(url: impl Into<String>, form: &[(&str, &str)]) -> Self {
        let form = form.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
        Self { url: url.into(), form, ..Self::default() }
    }

    #[must_use]
    pub fn query(mut self, name: &str, value: impl ToString) -> Self {
        self.query.push((name.to_owned(), value.to_string()));
        self
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    /// The same request at an address that an answer gave, such as that of the next page. The key goes along, so an address at
    /// another place than this one is an error: else whoever writes the answers could have the key sent to them.
    pub fn at(&self, address: &str) -> Result<Self, AdapterError> {
        let unreadable = || AdapterError::permanent("the source gave a next address that cannot be read");
        let (here, there) = self.toward(address).ok_or_else(unreadable)?;
        if here.origin() != there.origin() {
            return Err(AdapterError::permanent(format!(
                "the source gives a next address at {}, but its key goes to {} only",
                there.origin().ascii_serialization(),
                here.origin().ascii_serialization()
            )));
        }
        Ok(Self { url: there.into(), query: Vec::new(), ..self.clone() })
    }

    /// Where a redirect leads. The headers, which hold the key, go along to the same place only. As in browsers and curl, what was
    /// posted is not posted again; None when the answer asks for that, or is no redirect.
    fn led_on(&self, answer: &Response) -> Option<Self> {
        let posts = self.body.is_some() || !self.form.is_empty();
        if !(matches!(answer.status, 301..=303) || matches!(answer.status, 307 | 308) && !posts) {
            return None;
        }
        let (here, there) = self.toward(answer.header("location")?)?;
        let headers = if here.origin() == there.origin() { self.headers.clone() } else { Vec::new() };
        Some(Self { headers, file: self.file, ..Self::get(there) })
    }

    /// This address, and the one that `address` means when it is read here.
    fn toward(&self, address: &str) -> Option<(Url, Url)> {
        let here = Url::parse(&self.url).ok()?;
        let there = here.join(address).ok()?;
        matches!(there.scheme(), "http" | "https").then_some((here, there))
    }

    /// What every kind of request carries.
    fn dress<Body>(&self, mut call: RequestBuilder<Body>, timeout: Duration) -> RequestBuilder<Body> {
        for (name, value) in &self.headers {
            call = call.header(name, value);
        }
        let query = self.query.iter().map(|(name, value)| (name.as_str(), value.as_str()));
        call.query_pairs(query).config().timeout_global(Some(timeout)).build()
    }
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    headers: Vec<(String, String)>,
    pub text: String,
    /// Of a file that was asked for. Then there is no text, but for an error's.
    pub bytes: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(held, _)| held.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> Result<Value, AdapterError> {
        serde_json::from_str(&self.text)
            .map_err(|error| AdapterError::transient(format!("the answer is not JSON: {error}")))
    }

    pub const fn is_missing(&self) -> bool {
        matches!(self.status, 404 | 410)
    }
}

impl Default for Http {
    fn default() -> Self {
        Self::new()
    }
}

impl Http {
    pub fn new() -> Self {
        Self::with_timeout(Duration::from_secs(120))
    }

    /// One whose requests may take this long, for an answer that is worked out while we wait.
    pub fn with_timeout(timeout: Duration) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            // We follow them ourselves: the client would take every header but one along to anywhere.
            .max_redirects(0)
            .user_agent(concat!("fabula/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        Self { agent, timeout, headers: Vec::new(), pause: Duration::ZERO, last: Arc::default() }
    }

    /// Headers every request carries: the key, the version of an API.
    #[must_use]
    pub fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    /// The least time between two requests.
    #[must_use]
    pub const fn with_pause(mut self, pause: Duration) -> Self {
        self.pause = pause;
        self
    }

    /// Sends a request. A 2xx, 304, 404 or 410 is an answer; anything else is an error of a class the host understands.
    pub fn send(&self, request: &Request) -> Result<Response, AdapterError> {
        let mut tries = 0;
        loop {
            tries += 1;
            self.keep_pace();
            let error = match self.once(request) {
                Ok(response) => match judge(&response) {
                    None => return Ok(response),
                    Some(error) => error,
                },
                Err(error) => error,
            };
            let wait = error.retry_after_seconds.map_or(Duration::from_secs(1 << tries), Duration::from_secs);
            let again = matches!(error.class, ErrorClass::Transient | ErrorClass::RateLimited);
            if !again || tries == TRIES || wait > LONGEST_WAIT {
                return Err(error);
            }
            thread::sleep(wait);
        }
    }

    fn keep_pace(&self) {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(rest) = last.and_then(|last| self.pause.checked_sub(last.elapsed())) {
            thread::sleep(rest);
        }
        *last = Some(Instant::now());
    }

    /// Sends a request once: for what must not happen twice. Its answer is judged like that of [`Http::send`].
    pub fn send_once(&self, request: &Request) -> Result<Response, AdapterError> {
        let response = self.once(request)?;
        judge(&response).map_or(Ok(response), Err)
    }

    /// Sends a request once and gives back whatever was answered, an error's own words too. A redirect is followed.
    pub fn once(&self, request: &Request) -> Result<Response, AdapterError> {
        let headers = self.headers.iter().chain(&request.headers).cloned().collect();
        let mut request = Request { headers, ..request.clone() };
        let begun = Instant::now();
        for _ in 0..=MOST_HOPS {
            let answer = self.ask(&request, self.timeout.saturating_sub(begun.elapsed()))?;
            let Some(next) = request.led_on(&answer) else { return Ok(answer) };
            request = next;
        }
        Err(AdapterError::transient("no answer: it is sent on from one address to the next"))
    }

    fn ask(&self, request: &Request, timeout: Duration) -> Result<Response, AdapterError> {
        let url = &request.url;
        let sent = match &request.body {
            None if !request.form.is_empty() => {
                let form = request.form.iter().map(|(name, value)| (name.as_str(), value.as_str()));
                request.dress(self.agent.post(url), timeout).send_form(form)
            }
            None => request.dress(self.agent.get(url), timeout).call(),
            Some(body) if request.patch => request.dress(self.agent.patch(url), timeout).send_json(body),
            Some(body) => request.dress(self.agent.post(url), timeout).send_json(body),
        };
        // The address may carry a key in its query: only what went wrong is said.
        let mut response = sent.map_err(|error| match error {
            // It holds the address itself, and asking again would change nothing.
            ureq::Error::BadUri(_) | ureq::Error::Http(_) => {
                AdapterError::config("the address is not one that can be asked; copy it again")
            }
            error => AdapterError::transient(format!("no answer: {error}")),
        })?;
        let headers = response.headers().iter();
        let headers = headers
            .filter_map(|(name, value)| Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned())))
            .collect();
        let status = response.status().as_u16();
        let body = response.body_mut().with_config().limit(MOST_BYTES);
        let broken = |error| AdapterError::transient(format!("the answer broke off: {error}"));
        if request.file && status == 200 {
            return Ok(Response {
                status,
                headers,
                text: String::new(),
                bytes: body.read_to_vec().map_err(broken)?,
            });
        }
        let text = body.read_to_string().map_err(broken)?;
        Ok(Response { status, headers, text, bytes: Vec::new() })
    }
}

fn judge(response: &Response) -> Option<AdapterError> {
    let left = response.header("x-ratelimit-remaining").or_else(|| response.header("ratelimit-remaining"));
    let status = response.status;
    let class = match status {
        200..=299 | 304 | 404 | 410 => return None,
        429 => ErrorClass::RateLimited,
        // Some APIs say "too many requests" as 403; Google says it only in the words of its answer.
        403 if left == Some("0")
            || response.header("retry-after").is_some()
            || response.text.contains("ateLimitExceeded") =>
        {
            ErrorClass::RateLimited
        }
        401 | 403 => ErrorClass::Auth,
        408 | 500..=599 => ErrorClass::Transient,
        _ => ErrorClass::Permanent,
    };
    let wait =
        wait_told(response).filter(|_| class == ErrorClass::RateLimited || class == ErrorClass::Transient);
    let what = match (class, wait) {
        (ErrorClass::RateLimited, Some(wait)) => {
            format!("its limit of requests is used up for {wait} seconds")
        }
        (ErrorClass::RateLimited, None) => "its limit of requests is used up".to_owned(),
        (ErrorClass::Auth, _) => "the key is missing or wrong, or lacks a right".to_owned(),
        (ErrorClass::Transient, _) => "it has trouble of its own".to_owned(),
        _ => "it does not take the request".to_owned(),
    };
    // Google's own word for it: `notACalendarUser`. Only a word, never a sentence: that could hold a piece of what was asked.
    let told: Option<Value> = serde_json::from_str(&response.text).ok();
    let word = told.as_ref().and_then(|told| told.pointer("/error/errors/0/reason")?.as_str());
    let word = word.filter(|word| word.len() < 40 && word.chars().all(char::is_alphanumeric));
    let word = word.map(|word| format!(" ({word})")).unwrap_or_default();
    let mut error = AdapterError::new(class, format!("the source answered {status}: {what}{word}"));
    error.retry_after_seconds = wait;
    Some(error)
}

/// How long the source says to wait: in seconds, or by the moment its limit starts anew.
fn wait_told(response: &Response) -> Option<u64> {
    let number = |name: &str| response.header(name).and_then(|value| value.trim().parse::<i64>().ok());
    let until = || Some(number("x-ratelimit-reset")? - jiff::Timestamp::now().as_second());
    number("retry-after").or_else(until).and_then(|wait| u64::try_from(wait).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, headers: &[(&str, String)]) -> Option<AdapterError> {
        let headers = headers.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
        judge(&Response { status, headers, text: String::new(), bytes: Vec::new() })
    }

    #[test]
    fn a_used_up_limit_is_not_a_wrong_key() {
        let reset = jiff::Timestamp::now().as_second() + 600;
        let limit = [("x-ratelimit-remaining", "0".to_owned()), ("x-ratelimit-reset", reset.to_string())];
        let error = answer(403, &limit).unwrap();
        assert_eq!(error.class, ErrorClass::RateLimited);
        assert!((598..=600).contains(&error.retry_after_seconds.unwrap()));
        assert_eq!(answer(403, &[]).unwrap().class, ErrorClass::Auth);
        assert!(answer(404, &[]).is_none());
    }
}
