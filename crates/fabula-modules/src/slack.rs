//! What the Slack adapter and the answers in Slack share.

use fabula_core::http::{Http, Request};
use fabula_core::protocol::{AdapterError, ErrorClass};
use serde_json::Value;

use crate::files::{self, FileText};
use crate::sources::shape::text_at;

/// Slack says in the body whether it did what was asked.
pub fn accepted(method: &str, answer: Value) -> Result<Value, AdapterError> {
    if answer["ok"] == true {
        return Ok(answer);
    }
    let error = text_at(&answer, "error").unwrap_or_else(|| "no reason given".into());
    let class = match error.as_str() {
        "ratelimited" => ErrorClass::RateLimited,
        "internal_error" | "fatal_error" | "request_timeout" | "service_unavailable" => ErrorClass::Transient,
        "invalid_auth"
        | "not_authed"
        | "account_inactive"
        | "token_revoked"
        | "token_expired"
        | "missing_scope"
        | "no_permission"
        | "not_allowed_token_type" => ErrorClass::Auth,
        _ => ErrorClass::Permanent,
    };
    let needed =
        text_at(&answer, "needed").map(|scope| format!("; the token needs {scope}")).unwrap_or_default();
    Err(AdapterError::new(class, format!("Slack refused {method}: {error}{needed}")))
}

/// What a file of a message says. None for a kind that is not read, and for one that lies elsewhere, such as a link to a drive: our key must not go
/// there. `ours` is the address of Slack's API as the config gives it.
pub fn file(http: &Http, ours: &str, file: &Value) -> Result<Option<FileText>, AdapterError> {
    let name = text_at(file, "name").unwrap_or_default();
    let mime = text_at(file, "mimetype").unwrap_or_default();
    let address = text_at(file, "url_private_download").filter(|address| is_slacks(ours, address));
    let Some((address, ending)) = address.zip(files::ending(&name, &mime)) else { return Ok(None) };
    let refused =
        |name| FileText { name, why: Some("not read: Slack does not give it".into()), parts: Vec::new() };
    let answer = match http.send(&Request::file(address)) {
        Ok(answer) => answer,
        // One that is closed to us holds up nothing else.
        Err(error) if matches!(error.class, ErrorClass::Permanent | ErrorClass::Auth) => {
            return Ok(Some(refused(name)));
        }
        Err(error) => return Err(error),
    };
    let page = answer.header("content-type").is_some_and(|kind| kind.starts_with("text/html"));
    if answer.is_missing() || page && !ending.starts_with("htm") {
        return Ok(Some(refused(name)));
    }
    Ok(files::read(&name, &mime, &answer.bytes))
}

fn is_slacks(ours: &str, address: &str) -> bool {
    let host =
        |address: &str| Some(address.split_once("://")?.1.split(['/', '?', '#']).next()?.to_lowercase());
    let there = host(address);
    there == host(ours)
        || address.starts_with("https://")
            && there.is_some_and(|host| host.ends_with(".slack.com") && !host.contains('@'))
}
