//! Signing in to Google: as one person, or for a whole company through a service account with domain-wide delegation.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::thread;

use fabula_core::http::{Http, Request};
use fabula_core::protocol::{AdapterError, SecretSpec, Timestamp};
use fabula_core::registry::SourceSetup;
use serde::Deserialize;
use serde_json::{Value, json};

use super::shape::text_at;
use super::token::{ask_token, signed};

const TOKEN: &str = "https://oauth2.googleapis.com/token";
const DIRECTORY: &str = "https://admin.googleapis.com/admin/directory/v1/users";
const DIRECTORY_SCOPE: &str = "https://www.googleapis.com/auth/admin.directory.user.readonly";
/// Requests on their way at the same time.
const AT_ONCE: usize = 8;

/// Whose mailboxes or calendars are read.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Users {
    Listed(Vec<String>),
    /// `users = { all_as = "admin@acme.example" }`: everyone in the company's directory, listed as this administrator.
    All {
        all_as: String,
    },
}

/// The part of a config schema that both Google adapters share.
pub fn users_schema() -> Value {
    json!({ "description": "Mail addresses, or { all_as = \"admin@acme.example\" } for everyone in the company's directory",
            "anyOf": [{ "type": "array", "items": { "type": "string" } },
                      { "type": "object", "required": ["all_as"], "properties": { "all_as": { "type": "string" } } }] })
}

pub fn secrets(scope: &str) -> Vec<SecretSpec> {
    let one =
        "To read one person's own, instead of `service_account`: from an OAuth client of your Google project";
    let spec = |name: &str, help: String| SecretSpec { name: name.into(), help, required: false };
    vec![
        spec(
            "service_account",
            format!(
                "The JSON key of a service account with domain-wide delegation for the scope {scope}, and for \
                 {DIRECTORY_SCOPE} when `users` is everyone."
            ),
        ),
        spec("client_id", format!("{one}, its id.")),
        spec("client_secret", format!("{one}, its secret.")),
        spec("refresh_token", format!("{one}, a refresh token with the scope {scope}.")),
    ]
}

#[derive(Clone, Deserialize)]
struct Account {
    client_email: String,
    private_key: String,
    #[serde(default = "token_address")]
    token_uri: String,
}

fn token_address() -> String {
    TOKEN.into()
}

#[derive(Clone)]
enum Grant {
    /// Acts as anyone in the company.
    Account(Account),
    /// Acts as whoever gave it.
    Refresh { form: Vec<(String, String)>, address: String },
}

/// Signed-in requests to Google.
pub struct Google {
    http: Http,
    grant: Result<Grant, AdapterError>,
    scope: String,
    directory: String,
    /// A token and the second it runs out, by user and scope.
    held: Mutex<BTreeMap<(String, String), (String, i64)>>,
}

impl Users {
    /// Whether an account without a mailbox or a calendar is as it should be: a directory has some, for a scanner or a role.
    pub const fn may_lack_some(&self) -> bool {
        matches!(self, Self::All { .. })
    }
}

impl Google {
    /// `token_url` stands in for Google's own in a test.
    pub fn new(
        source: &SourceSetup,
        scope: &str,
        token_url: Option<String>,
        directory: Option<String>,
    ) -> Self {
        Self {
            http: source.http.clone(),
            grant: grant(source, token_url),
            scope: scope.to_owned(),
            directory: directory.unwrap_or_else(|| DIRECTORY.to_owned()),
            held: Mutex::default(),
        }
    }

    /// Gets JSON as a user. `Ok(None)` when it is not there.
    pub fn get(&self, user: &str, request: &Request) -> Result<Option<Value>, AdapterError> {
        self.get_as(user, &self.scope, request)
    }

    fn get_as(&self, user: &str, scope: &str, request: &Request) -> Result<Option<Value>, AdapterError> {
        let bearer = format!("Bearer {}", self.token(user, scope)?);
        let answer = self.http.send(&request.clone().header("authorization", bearer))?;
        if answer.is_missing() { Ok(None) } else { answer.json().map(Some) }
    }

    pub fn users(&self, users: &Users) -> Result<Vec<String>, AdapterError> {
        let mut found = match users {
            Users::Listed(list) => list.iter().map(|one| one.trim().to_lowercase()).collect(),
            Users::All { all_as } => self.everyone(all_as)?,
        };
        found.sort();
        found.dedup();
        if found.is_empty() {
            return Err(AdapterError::config("`users` names nobody"));
        }
        Ok(found)
    }

    fn everyone(&self, admin: &str) -> Result<Vec<String>, AdapterError> {
        let mut found = Vec::new();
        let mut page = None;
        loop {
            let mut request =
                Request::get(&self.directory).query("customer", "my_customer").query("maxResults", 500);
            if let Some(page) = &page {
                request = request.query("pageToken", page);
            }
            let answer = self.get_as(admin, DIRECTORY_SCOPE, &request)?.unwrap_or_default();
            let active = |user: &&Value| user["suspended"] != true && user["archived"] != true;
            let users = answer["users"].as_array().into_iter().flatten().filter(active);
            found.extend(users.filter_map(|user| Some(text_at(user, "primaryEmail")?.to_lowercase())));
            page = text_at(&answer, "nextPageToken");
            if page.is_none() {
                return Ok(found);
            }
        }
    }

    fn token(&self, user: &str, scope: &str) -> Result<String, AdapterError> {
        let key = (user.to_owned(), scope.to_owned());
        let now = Timestamp::now().as_second();
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((token, _)) = held.get(&key).filter(|(_, until)| *until > now + 60) {
            return Ok(token.clone());
        }
        let request = match self.grant.clone()? {
            Grant::Account(account) => {
                let claims = json!({ "iss": account.client_email, "sub": user, "scope": scope, "aud": account.token_uri,
                                     "iat": now, "exp": now + 3_600 });
                let signed = signed(&claims, &account.private_key)?;
                let kind = "urn:ietf:params:oauth:grant-type:jwt-bearer";
                Request::form(&account.token_uri, &[("grant_type", kind), ("assertion", &signed)])
            }
            Grant::Refresh { form, address } => Request { form, ..Request::get(address) },
        };
        let (token, seconds) = ask_token(&self.http, &request, "Google")?;
        held.insert(key, (token.clone(), now + seconds));
        Ok(token)
    }

    /// Does the same for many things, a few at a time, and gives the results in the order they were asked for.
    pub fn for_each<T: Sync, R: Send>(&self, many: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
        let mut done = Vec::with_capacity(many.len());
        for group in many.chunks(AT_ONCE) {
            thread::scope(|scope| {
                let running: Vec<_> = group.iter().map(|one| scope.spawn(|| work(one))).collect();
                let joined = running
                    .into_iter()
                    .map(|one| one.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
                done.extend(joined);
            });
        }
        done
    }
}

fn grant(source: &SourceSetup, token_url: Option<String>) -> Result<Grant, AdapterError> {
    if let Some(key) = source.secrets.get("service_account") {
        let account: Account = serde_json::from_str(key).map_err(|_| {
            AdapterError::config("the secret `service_account` is not a service account's JSON key")
        })?;
        let token_uri = token_url.unwrap_or(account.token_uri);
        return Ok(Grant::Account(Account { token_uri, ..account }));
    }
    refresh(source, token_url.unwrap_or_else(token_address))
        .map(|(form, address)| Grant::Refresh { form, address })
}

/// What to send for a new token, from the secrets `client_id`, `client_secret` and `refresh_token`.
fn refresh(source: &SourceSetup, address: String) -> Result<(Vec<(String, String)>, String), AdapterError> {
    let mut form = vec![("grant_type".to_owned(), "refresh_token".to_owned())];
    for name in ["client_id", "client_secret", "refresh_token"] {
        form.push((name.to_owned(), source.secret(name)?.to_owned()));
    }
    Ok((form, address))
}

/// Asks for a token at a service that speaks OAuth, with the refresh token of a source. For mail servers.
pub fn token_by_refresh(source: &SourceSetup, address: &str) -> Result<String, AdapterError> {
    let (form, address) = refresh(source, address.to_owned())?;
    ask_token(&source.http, &Request { form, ..Request::get(address) }, "the mail provider")
        .map(|(token, _)| token)
}
