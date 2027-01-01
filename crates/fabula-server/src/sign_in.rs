//! Opening the page with the account one has at work, by OpenID Connect. Whoever runs Fabula names who tells us who somebody is; the config says what that
//! person may read, as it does for a key.
//!
//! What they answer comes straight from them to us over HTTPS and not through the browser, so its seal needs no check of its own (section
//! 3.1.3.7). All that it says is checked.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use fabula_core::config::{self, is_safe};
use fabula_core::http::{Http, Request};
use fabula_core::{Brain, Error, Result, SIGNED_IN, Who, end_key, make_session};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::Desk;

/// How long somebody may take to sign in there.
const PATIENCE: i64 = 600;
/// Begun and not ended. Whoever begins more makes the oldest end.
const MOST_BEGUN: usize = 1_000;
/// A page of another site cannot send a header of its own here. So a call that comes with this browser's cookie alone is not ours.
const OURS: &str = "x-fabula";

pub struct SignIn {
    settings: config::SignIn,
    secret: String,
    http: Http,
    begun: Mutex<VecDeque<Begun>>,
}

/// What we remember of somebody who went to sign in.
#[derive(Clone)]
struct Begun {
    state: String,
    nonce: String,
    verifier: String,
    at: i64,
}

/// Where whoever tells us who somebody is wants to be asked.
#[derive(Deserialize)]
struct Ways {
    authorization_endpoint: String,
    token_endpoint: String,
}

#[derive(Deserialize)]
pub struct Back {
    code: Option<String>,
    state: Option<String>,
}

/// What they say of somebody.
#[derive(Deserialize)]
struct Told {
    iss: String,
    aud: Value,
    azp: Option<String>,
    exp: f64,
    nonce: Option<String>,
    email: Option<String>,
    #[serde(default)]
    email_verified: Value,
}

impl SignIn {
    pub fn new(brain: &Brain) -> Result<Option<Self>> {
        let Some(settings) = brain.config.server.sign_in.clone() else { return Ok(None) };
        let secret = brain.config.secret("server.sign_in.client_secret", &settings.client_secret)?;
        let http = Http::with_timeout(Duration::from_secs(20));
        Ok(Some(Self { settings, secret, http, begun: Mutex::default() }))
    }

    fn ways(&self) -> Result<Ways> {
        let address =
            format!("{}/.well-known/openid-configuration", self.settings.issuer.trim_end_matches('/'));
        let ways: Ways = serde_json::from_value(self.http.send(&Request::get(address))?.json()?)?;
        if is_safe(&ways.authorization_endpoint) && is_safe(&ways.token_endpoint) {
            Ok(ways)
        } else {
            Err(Error::broken("whoever signs people in gives an address without https"))
        }
    }

    fn back(&self) -> String {
        format!("{}/signed-in", self.settings.address.trim_end_matches('/'))
    }

    /// Where to send somebody who wants to sign in, and what their browser is to keep until they are back.
    fn begin(&self, brain: &Brain) -> Result<(String, String)> {
        let ways = self.ways()?;
        let begun = Begun {
            state: random(brain)?,
            nonce: random(brain)?,
            verifier: random(brain)?,
            at: brain.store.clock.now().as_second(),
        };
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(begun.verifier.as_bytes()));
        let mut address = url::Url::parse(&ways.authorization_endpoint)
            .map_err(|_| Error::broken("no address to sign in at"))?;
        address.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("scope", "openid email"),
            ("client_id", &self.settings.client_id),
            ("redirect_uri", &self.back()),
            ("state", &begun.state),
            ("nonce", &begun.nonce),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        let state = begun.state.clone();
        let mut all = self.begun.lock().unwrap_or_else(PoisonError::into_inner);
        all.push_back(begun);
        if all.len() > MOST_BEGUN {
            all.pop_front();
        }
        Ok((address.into(), state))
    }

    /// The key for this browser, when they are back and one of ours. None when the config does not know them.
    fn end(&self, brain: &Brain, back: &Back, kept: Option<&str>) -> Result<Option<String>> {
        let refused = |what: &str| Error::refused(format!("signing in did not work: {what}"));
        let (Some(code), Some(state)) = (&back.code, &back.state) else {
            return Err(refused("they gave no code"));
        };
        // Who began it in another browser would else be signed in here as themselves, and read along what is asked.
        if kept != Some(state.as_str()) {
            return Err(refused("it was begun in another browser"));
        }
        let begun = {
            let mut all = self.begun.lock().unwrap_or_else(PoisonError::into_inner);
            let place = all.iter().position(|one| one.state == *state);
            place.and_then(|place| all.remove(place))
        };
        let now = brain.store.clock.now().as_second();
        let begun =
            begun.filter(|begun| now - begun.at <= PATIENCE).ok_or_else(|| refused("it took too long"))?;
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &self.back()),
            ("client_id", &self.settings.client_id),
            ("client_secret", &self.secret),
            ("code_verifier", &begun.verifier),
        ];
        let answer = self.http.send_once(&Request::form(self.ways()?.token_endpoint, &form))?.json()?;
        let told = answer["id_token"]
            .as_str()
            .and_then(read)
            .ok_or_else(|| refused("they did not say who it is"))?;
        let email = self.believe(&told, &begun.nonce, now).map_err(refused)?;
        let Some(who) = Who::of_keys(&brain.config, Some(email), "") else { return Ok(None) };
        let days = self.settings.days;
        brain.store.write(|tx| make_session(tx, &brain.store.clock, &who, days)).map(Some)
    }

    /// Their mail address, when all that stands beside it is right.
    fn believe<'a>(&self, told: &'a Told, nonce: &str, now: i64) -> Result<&'a str, &'static str> {
        let ours = self.settings.client_id.as_str();
        let for_us = match &told.aud {
            Value::String(one) => one == ours,
            Value::Array(all) => {
                all.iter().any(|one| one == ours) && (all.len() == 1 || told.azp.as_deref() == Some(ours))
            }
            _ => false,
        };
        if told.iss.trim_end_matches('/') != self.settings.issuer.trim_end_matches('/') {
            return Err("another one answered");
        }
        if !for_us || told.nonce.as_deref() != Some(nonce) {
            return Err("the answer is not for us");
        }
        if told.exp <= now as f64 {
            return Err("the answer is too old");
        }
        // Else anyone could write the address of a colleague into an account of their own.
        if told.email_verified != true && told.email_verified != "true" {
            return Err("they do not say that the mail address is checked");
        }
        told.email.as_deref().filter(|email| !email.is_empty()).ok_or("they gave no mail address")
    }

    /// A cookie that only this address gets, and no script.
    fn cookie(&self, name: &str, value: &str, seconds: u32, same_site: &str) -> String {
        let (name, secure) = self.named(name);
        format!("{name}={value}; Path=/; Max-Age={seconds}; HttpOnly; SameSite={same_site}{secure}")
    }

    /// With `__Host-` no other name under the same domain can put one in its place.
    fn named(&self, name: &str) -> (String, &'static str) {
        if self.settings.address.starts_with("https://") {
            (format!("__Host-{name}"), "; Secure")
        } else {
            (name.to_owned(), "")
        }
    }

    fn held(&self, headers: &HeaderMap, name: &str) -> Option<String> {
        let (name, _) = self.named(name);
        let all = headers.get_all(header::COOKIE).iter().filter_map(|value| value.to_str().ok());
        let mut pairs = all.flat_map(|text| text.split(';')).filter_map(|pair| pair.trim().split_once('='));
        pairs.find(|(held, _)| *held == name).map(|(_, value)| value.to_owned())
    }

    /// The key of the browser in which somebody signed in, when our own page asks.
    pub fn key(&self, headers: &HeaderMap) -> Option<String> {
        headers.get(OURS)?;
        self.held(headers, KEY).filter(|key| key.starts_with(SIGNED_IN))
    }
}

const KEY: &str = "fabula";
const BEGUN: &str = "fabula-begun";

fn random(brain: &Brain) -> Result<String> {
    brain.store.read(|db| Ok(db.query_row("select lower(hex(randomblob(32)))", [], |row| row.get(0))?))
}

/// What a token says. Its three parts are divided by dots, and the second says it.
fn read(token: &str) -> Option<Told> {
    let said = token.split('.').nth(1)?;
    serde_json::from_slice(&BASE64_URL_SAFE_NO_PAD.decode(said.trim_end_matches('=')).ok()?).ok()
}

/// What the page is to offer to whoever has no key.
pub async fn ways(State(desk): State<Desk>) -> Json<Value> {
    let issuer = desk.sign_in.as_ref().as_ref().and_then(|one| url::Url::parse(&one.settings.issuer).ok());
    Json(json!({ "sign_in": issuer.and_then(|issuer| issuer.host_str().map(ToOwned::to_owned)) }))
}

pub async fn begin(State(desk): State<Desk>) -> Response {
    let (brain, sign_in) = (desk.brain.clone(), desk.sign_in.clone());
    if sign_in.is_none() {
        return (StatusCode::NOT_FOUND, "signing in is not set up here; use a key").into_response();
    }
    let begun = tokio::task::spawn_blocking(move || {
        let sign_in = (*sign_in).as_ref()?;
        let begun = sign_in.begin(&brain);
        // Lax, as they come back from elsewhere.
        begun.map(|(address, state)| (address, sign_in.cookie(BEGUN, &state, 600, "Lax"))).map_err(log).ok()
    });
    match begun.await {
        Ok(Some((address, cookie))) => to(&address, vec![cookie]),
        _ => to("/?signed=failed", Vec::new()),
    }
}

pub async fn end(State(desk): State<Desk>, Query(back): Query<Back>, headers: HeaderMap) -> Response {
    let (brain, sign_in) = (desk.brain.clone(), desk.sign_in.clone());
    let ended = tokio::task::spawn_blocking(move || {
        let sign_in = (*sign_in).as_ref()?;
        let kept = sign_in.held(&headers, BEGUN);
        let gone = sign_in.cookie(BEGUN, "", 0, "Lax");
        Some(match sign_in.end(&brain, &back, kept.as_deref()).map_err(log) {
            Ok(Some(key)) => {
                let seconds = sign_in.settings.days.saturating_mul(86_400);
                ("/?signed=in", vec![gone, sign_in.cookie(KEY, &key, seconds, "Strict")])
            }
            Ok(None) => ("/?signed=unknown", vec![gone]),
            Err(()) => ("/?signed=failed", vec![gone]),
        })
    });
    match ended.await {
        Ok(Some((address, cookies))) => to(address, cookies),
        _ => to("/?signed=failed", Vec::new()),
    }
}

/// Ends the key of this browser.
pub async fn out(State(desk): State<Desk>, headers: HeaderMap) -> Response {
    let (brain, sign_in) = (desk.brain.clone(), desk.sign_in.clone());
    let gone = tokio::task::spawn_blocking(move || {
        let sign_in = (*sign_in).as_ref()?;
        let key = sign_in.key(&headers)?;
        brain.store.write(|tx| end_key(tx, &key)).map_err(log).ok()?;
        Some(sign_in.cookie(KEY, "", 0, "Strict"))
    });
    match gone.await {
        Ok(Some(cookie)) => (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response(),
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

fn log(error: Error) {
    tracing::warn!(%error, "somebody could not sign in");
}

/// Sends the browser on. Nothing of it is kept on the way, as it holds what opens the page.
fn to(address: &str, cookies: Vec<String>) -> Response {
    let mut answer = (
        StatusCode::SEE_OTHER,
        [(header::CACHE_CONTROL, "no-store"), (header::REFERRER_POLICY, "no-referrer")],
    )
        .into_response();
    let set = |name, value: &str, answer: &mut Response| {
        if let Ok(value) = value.parse() {
            answer.headers_mut().append(name, value);
        }
    };
    set(header::LOCATION, address, &mut answer);
    cookies.iter().for_each(|cookie| set(header::SET_COOKIE, cookie, &mut answer));
    answer
}

/// Shared by all who ask at once.
pub type Shared = Arc<Option<SignIn>>;
