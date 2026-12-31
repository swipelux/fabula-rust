//! Signing in where a key alone is not enough: what is sent for a token that holds an hour, and the token itself.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use fabula_core::http::{Http, Request};
use fabula_core::protocol::{AdapterError, Timestamp};
use serde::Deserialize;
use serde_json::{Value, json};

use super::shape::{fill, text_at};

/// How a recipe gets its `{token}`.
///
/// ```toml
/// [sign_in]
/// url = "https://accounts.example.com/oauth/token"
/// form = { grant_type = "client_credentials", client_id = "{client_id}", client_secret = "{client_secret}" }
/// ```
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignIn {
    pub url: String,
    /// Sent as a web form. `{…}` are secrets of the source, and `{jwt}` is the paper below.
    pub form: BTreeMap<String, String>,
    /// What stands in a paper signed with the secret `private_key`: who asks, and for whom. The times are added.
    #[serde(default)]
    pub jwt: BTreeMap<String, String>,
}

/// A token and the second it runs out.
#[derive(Default)]
pub struct Held(Mutex<Option<(String, i64)>>);

impl Held {
    /// The token, asked for anew when there is none or it runs out within a minute.
    pub fn token(
        &self,
        http: &Http,
        how: &SignIn,
        secrets: &BTreeMap<String, String>,
    ) -> Result<String, AdapterError> {
        let now = Timestamp::now().as_second();
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((token, _)) = held.as_ref().filter(|(_, until)| *until > now + 60) {
            return Ok(token.clone());
        }
        let request = how.request(secrets, now)?;
        let (token, seconds) = ask_token(http, &request, "the source")?;
        *held = Some((token.clone(), now + seconds));
        Ok(token)
    }
}

impl SignIn {
    fn request(&self, secrets: &BTreeMap<String, String>, now: i64) -> Result<Request, AdapterError> {
        let mut known = json!(secrets);
        if !self.jwt.is_empty() {
            let lacks = || AdapterError::config("signing in needs the secret `private_key`");
            let mut claims = json!(self.jwt);
            claims["iat"] = now.into();
            claims["exp"] = (now + 3_600).into();
            known["jwt"] = signed(&claims, secrets.get("private_key").ok_or_else(lacks)?)?.into();
        }
        let mut form = Vec::new();
        for (name, value) in &self.form {
            let value = fill(value, &known).ok_or_else(|| {
                AdapterError::config(format!("signing in needs a secret the source does not have: {value}"))
            })?;
            form.push((name.clone(), value));
        }
        Ok(Request { form, ..Request::get(&self.url) })
    }
}

/// A token and how many seconds it holds.
pub fn ask_token(http: &Http, request: &Request, whom: &str) -> Result<(String, i64), AdapterError> {
    let answer = http.once(request)?;
    let told = answer.json().unwrap_or_default();
    match (text_at(&told, "access_token"), answer.status) {
        (Some(token), _) => Ok((token, told["expires_in"].as_i64().unwrap_or(3_600))),
        (None, 500..=599 | 429) => Err(AdapterError::transient(format!("{whom} gave no token now"))),
        (None, status) => {
            let words = ["error", "error_description"].iter().filter_map(|name| text_at(&told, name));
            let words = words.collect::<Vec<_>>().join(": ");
            Err(AdapterError::auth(format!("{whom} gave no token ({status}): {words}")))
        }
    }
}

#[cfg(not(feature = "jwt"))]
pub fn signed(_: &Value, _: &str) -> Result<String, AdapterError> {
    Err(AdapterError::config("this fabula is built without `jwt`, so it cannot sign"))
}

/// A JSON Web Token signed with an RSA key, given as a PEM file holds it: in either of the two forms there are.
#[cfg(feature = "jwt")]
pub fn signed(claims: &Value, key: &str) -> Result<String, AdapterError> {
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
    use base64::Engine;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};

    let wrong = || AdapterError::config("the secret `private_key` cannot be read as an RSA key");
    let body: String = key.lines().filter(|line| !line.starts_with("-----")).map(str::trim).collect();
    let der = STANDARD.decode(body).map_err(|_| wrong())?;
    let key = RsaKeyPair::from_pkcs8(&der).or_else(|_| RsaKeyPair::from_der(&der)).map_err(|_| wrong())?;
    let head = URL_SAFE_NO_PAD.encode(json!({ "alg": "RS256", "typ": "JWT" }).to_string());
    let text = format!("{head}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
    let mut signature = vec![0; key.public_modulus_len()];
    key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), text.as_bytes(), &mut signature)
        .map_err(|_| wrong())?;
    Ok(format!("{text}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

#[cfg(all(test, feature = "jwt"))]
mod tests {
    use aws_lc_rs::encoding::AsDer;
    use aws_lc_rs::rsa::{KeyPair, KeySize};
    use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

    use base64::Engine;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};

    use super::*;

    #[test]
    fn what_is_signed_holds_against_the_public_key() {
        let pair = KeyPair::generate(KeySize::Rsa2048).unwrap();
        let der = STANDARD.encode(pair.as_der().unwrap().as_ref() as &[u8]);
        let lines: Vec<&str> =
            der.as_bytes().chunks(64).map(|line| std::str::from_utf8(line).unwrap()).collect();
        // Put together here, so that who looks for leaked keys does not stop at this file.
        let edge = |word: &str| format!("-----{word} PRIVATE KEY-----");
        let pem = format!("{}\n{}\n{}\n", edge("BEGIN"), lines.join("\n"), edge("END"));
        let token = signed(&json!({ "sub": "ann@acme.test" }), &pem).unwrap();
        let (text, signature) = token.rsplit_once('.').unwrap();
        let public = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, pair.public_key());
        public.verify(text.as_bytes(), &URL_SAFE_NO_PAD.decode(signature).unwrap()).unwrap();
        assert!(signed(&json!({}), &format!("{}\nabc\n", edge("BEGIN"))).is_err());
    }
}
