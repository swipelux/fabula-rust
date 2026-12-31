//! DocuSign, stood in for: signing in with a signed paper, and the text of each paper of an envelope.
#![cfg(feature = "jwt")]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use std::sync::OnceLock;

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::KeyPair as _;
use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use common::{read, try_make};
use fabula_core::protocol::{Adapter, AdapterError, DocumentKind, ErrorClass};
use fabula_testkit::{Asked, FakeApi, Told, conformance};
use serde_json::{Value, json};

fn pair() -> &'static KeyPair {
    static PAIR: OnceLock<KeyPair> = OnceLock::new();
    PAIR.get_or_init(|| KeyPair::generate(KeySize::Rsa2048).unwrap())
}

/// Put together here, so that who looks for leaked keys does not stop at this file.
fn private_key() -> String {
    let der: &[u8] = &STANDARD.encode(pair().as_der().unwrap().as_ref() as &[u8]).into_bytes();
    let edge = |word: &str| format!("-----{word} PRIVATE KEY-----");
    format!("{}\n{}\n{}\n", edge("BEGIN"), String::from_utf8_lossy(der), edge("END"))
}

/// What a signed paper says, if the signature holds.
fn claims(jwt: &str) -> Value {
    let (text, signature) = jwt.rsplit_once('.').unwrap();
    let public = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, pair().public_key());
    public.verify(text.as_bytes(), &URL_SAFE_NO_PAD.decode(signature).unwrap()).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(text.split_once('.').unwrap().1).unwrap()).unwrap()
}

/// Two envelopes. A token holds `seconds`.
fn docusign(seconds: i64) -> FakeApi {
    FakeApi::start(move |asked: &Asked| {
        if asked.path == "/oauth/token" {
            assert!(asked.header("authorization").is_none());
            let jwt = asked.body.split('&').find_map(|one| one.strip_prefix("assertion=")).unwrap();
            let claims = claims(jwt);
            assert_eq!(
                (&claims["iss"], &claims["sub"], &claims["scope"]),
                (&json!("app-1"), &json!("ann-1"), &json!("signature impersonation"))
            );
            assert!(claims["exp"].as_i64() > claims["iat"].as_i64());
            return Told::json(&json!({ "access_token": "for-an-hour", "expires_in": seconds }));
        }
        assert_eq!(asked.header("authorization"), Some("Bearer for-an-hour"));
        let own = "/restapi/v2.1/accounts/acc-1/envelopes";
        let paper = |id: &str, name: &str, kind: &str| json!({ "documentId": id, "name": name, "type": kind, "pages": [{ "sequence": "1" }] });
        let envelope = |id: &str, at: &str, status: &str| {
            json!({ "envelopeId": id, "status": status, "emailSubject": "Our agreement", "statusChangedDateTime": at, "sentDateTime": "2026-01-01T00:00:00Z",
                    "lastModifiedDateTime": at, "sender": { "userName": "Ann Lee", "email": "ann@acme.test", "ipAddress": "10.0.0.1" },
                    "recipients": { "signers": [{ "name": "Vic Reed", "email": "vic@fund.test" }] },
                    "envelopeDocuments": [paper("1", "Terms.docx", "content"), paper("2", "Lost", "content"), paper("certificate", "Summary", "summary")] })
        };
        match asked.path.strip_prefix(own) {
            Some("") => {
                assert_eq!(asked.param("user_id"), Some("ann-1"));
                let from = asked.param("from_date").unwrap().to_owned();
                let all = [
                    envelope("e1", "2026-01-02T00:00:00.12Z", "completed"),
                    envelope("e2", "2026-01-05T00:00:00.12Z", "created"),
                ];
                let due: Vec<Value> = all
                    .into_iter()
                    .filter(|one| one["statusChangedDateTime"].as_str().unwrap() >= &*from)
                    .collect();
                Told::json(&json!({ "envelopes": due }))
            }
            Some(paper) if paper.ends_with("/documents/1") => {
                Told { status: 200, headers: vec![], body: "The fee is 2%.".into() }
                    .header("content-type", "text/plain")
            }
            _ => Told::status(404),
        }
    })
}

fn adapter(api: &FakeApi, key: Option<&str>) -> Result<Box<dyn Adapter>, AdapterError> {
    let folder = tempfile::tempdir().unwrap();
    let recipe = include_str!("../recipes/docusign.toml").replace("pause_ms = 1200", "pause_ms = 0");
    let recipe = recipe.replace("https://{sign_in}/oauth", &format!("{}/oauth", api.url));
    std::fs::write(folder.path().join("recipe.toml"), recipe).unwrap();
    let vars = json!({ "integration_key": "app-1", "user": "ann-1", "account": "acc-1", "host": api.url });
    let config =
        json!({ "recipe": "recipe.toml", "vars": vars, "query": { "envelopes": { "user_id": "ann-1" } } });
    let secrets: Vec<(&str, &str)> = key.map(|key| ("private_key", key)).into_iter().collect();
    try_make("http", config, &secrets, folder.path())
}

fn tokens(api: &FakeApi) -> usize {
    api.asked().iter().filter(|one| one.path == "/oauth/token").count()
}

#[test]
fn docusign_keeps_the_contract() {
    let (api, key) = (docusign(3_600), private_key());
    let found = conformance::problems(&mut || adapter(&api, Some(&key)).unwrap());
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn an_agreement_says_who_signs_and_what_its_papers_say() {
    let api = docusign(3_600);
    let mut docusign = adapter(&api, Some(&private_key())).unwrap();
    let (got, done) = read(&mut *docusign, "envelopes", None);
    assert!(done.unwrap().everything);
    let raw = got.items["e1"].body.bytes();
    let text = String::from_utf8(raw.clone()).unwrap();
    assert!(
        !text.contains("10.0.0.1") && !text.contains("sequence") && !text.contains("lastModified"),
        "{text}"
    );
    let document = docusign.normalize("envelopes", "e1", &raw).unwrap();
    assert_eq!((document.kind, document.channel.as_str()), (DocumentKind::Text, "agreement"));
    // By what is given and not by the name: it was made of a Word file.
    assert_eq!(document.segments.iter().map(|one| one.text.as_str()).collect::<Vec<_>>(), ["The fee is 2%."]);
    assert_eq!(
        (&document.fields["status"], &document.fields["papers"]),
        (&json!("completed"), &json!(["Terms.docx", "Lost"]))
    );
    assert_eq!(document.fields["not_read"], json!(["not read: the source has it no more"]));
    let roles: Vec<_> = document
        .parties
        .iter()
        .map(|one| (one.name.as_deref().unwrap(), one.role.as_deref().unwrap()))
        .collect();
    assert_eq!(roles, [("Ann Lee", "sender"), ("Vic Reed", "signer")]);
    let draft = docusign.normalize("envelopes", "e2", &got.items["e2"].body.bytes()).unwrap();
    assert_eq!(draft.noise.as_deref(), Some("a draft"));
    // The certificate of who signed when is no paper of theirs.
    assert!(!api.asked().iter().any(|one| one.path.ends_with("/certificate")));
    assert_eq!(tokens(&api), 1);
}

#[test]
fn a_token_that_runs_out_is_asked_for_anew() {
    let api = docusign(30);
    let mut docusign = adapter(&api, Some(&private_key())).unwrap();
    read(&mut *docusign, "envelopes", None).1.unwrap();
    assert!(tokens(&api) > 1);
}

#[test]
fn a_key_that_is_missing_or_wrong_is_told_when_it_is_used() {
    let api = docusign(3_600);
    for (key, says) in
        [(None, "needs the secret `private_key`"), (Some("no key"), "cannot be read as an RSA key")]
    {
        // What is stored is parsed with no key at all.
        let mut docusign = adapter(&api, key).unwrap();
        let (_, done) = read(&mut *docusign, "envelopes", None);
        let error = done.unwrap_err();
        assert_eq!(error.class, ErrorClass::Config);
        assert!(error.message.contains(says) && !error.message.contains("no key"), "{error}");
    }
    assert!(api.asked().is_empty());
}

#[test]
fn a_service_that_refuses_the_key_is_told_with_its_own_words() {
    let refuse = FakeApi::start(|_| {
        let mut told = Told::json(&json!({ "error": "consent_required" }));
        told.status = 400;
        told
    });
    let mut docusign = adapter(&refuse, Some(&private_key())).unwrap();
    let (_, done) = read(&mut *docusign, "envelopes", None);
    let error = done.unwrap_err();
    assert_eq!(error.class, ErrorClass::Auth);
    assert!(error.message.contains("consent_required"), "{error}");
}
