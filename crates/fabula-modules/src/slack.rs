//! What the Slack adapter and the answers in Slack share.

use fabula_core::protocol::{AdapterError, ErrorClass};
use serde_json::Value;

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
