//! Recipes that ask for more about each item and tell who said what: Granola, Calendly and HeyReach, stood in for.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{ask, make, read, try_make};
use fabula_core::protocol::{Adapter, Document, DocumentKind, ErrorClass, Key, Mode, ReadRequest};
use fabula_testkit::{Asked, FakeApi, Told, conformance};
use serde_json::{Value, json};

/// A built-in recipe that asks the stand-in, without its pauses.
fn adapter(name: &str, api: &FakeApi, vars: Value) -> Box<dyn Adapter> {
    let folder = tempfile::tempdir().unwrap();
    let recipe =
        std::fs::read_to_string(format!("{}/recipes/{name}.toml", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let mine = |line: &str| match line.split(' ').next() {
        Some("base") => format!("base = \"{}\"", api.url),
        Some("pause_ms") => "pause_ms = 0".into(),
        _ => line.to_owned(),
    };
    let recipe: Vec<String> = recipe.lines().map(mine).collect();
    std::fs::write(folder.path().join("recipe.toml"), recipe.join("\n")).unwrap();
    make("http", json!({ "recipe": "recipe.toml", "vars": vars }), &[("token", "the-key")], folder.path())
}

fn again(stream: &str, known: &str) -> ReadRequest {
    ReadRequest { stream: stream.into(), mode: Mode::Full, cursor: None, known: Some(json!(known)) }
}

fn document(adapter: &mut dyn Adapter, stream: &str, id: &str) -> Document {
    let (got, done) = read(adapter, stream, None);
    done.unwrap();
    adapter.normalize(stream, id, &got.items[id].body.bytes()).unwrap()
}

fn said(document: &Document) -> Vec<(Option<&str>, &str)> {
    let name = |place: usize| document.parties[place].name.as_deref();
    document.segments.iter().map(|one| (one.speaker.and_then(name), one.text.as_str())).collect()
}

const NOTES: [(&str, &str); 4] = [
    ("n1", "2026-01-02T00:00:00Z"),
    ("n2", "2026-01-05T00:00:00Z"),
    ("deleted", "2026-01-06T00:00:00Z"),
    ("silent", "2026-01-07T00:00:00Z"),
];

/// `lost` is listed, and is not there when it is asked for.
fn granola(lost: Option<&'static str>) -> FakeApi {
    FakeApi::start(move |ask: &Asked| {
        if ask.header("authorization") != Some("Bearer the-key") {
            return Told::status(401);
        }
        if ask.path == "/notes" {
            let after = ask.param("updated_after").unwrap_or_default().to_owned();
            let due: Vec<Value> = NOTES
                .iter()
                .filter(|(_, at)| **at > *after)
                .map(|(id, at)| json!({ "id": id, "updated_at": at, "deleted_at": (*id == "deleted").then_some(at) }))
                .collect();
            let from: usize = ask.param("cursor").map_or(0, |at| at.parse().unwrap());
            let to = (from + 2).min(due.len());
            // The last page gives a cursor too: only `hasMore` says that nothing follows.
            return Told::json(
                &json!({ "notes": due[from..to], "hasMore": to < due.len(), "cursor": to.to_string() }),
            );
        }
        let id = ask.path.trim_start_matches("/notes/");
        let Some((_, at)) = NOTES.iter().find(|(one, _)| *one == id && Some(*one) != lost) else {
            return Told::status(404);
        };
        assert_eq!(ask.param("include"), Some("transcript"));
        let turn = |who: &str, text: &str| json!({ "text": text, "start_time": "2026-01-01T09:00:00Z", "speaker": { "source": who } });
        let mut note = json!({
            "id": id, "title": "", "created_at": "2026-01-01T00:00:00Z", "updated_at": at, "web_url": "https://x.test/n",
            "owner": { "name": "Ben Low", "email": "ben@acme.test" },
            "attendees": [{ "name": "Ben Low", "email": "BEN@acme.test" }, { "name": "Vic Reed", "email": "vic@fund.test" }],
            "calendar_event": { "event_title": "Intro", "scheduled_start_time": "2026-01-01T09:00:00Z", "invitees": [{ "email": "vic@fund.test" }] },
            "private_notes_text": "they seem tired", "folder_membership": [{ "id": "f" }],
            "transcript": [turn("microphone", "Hello."), turn("microphone", "How are you?"), turn("speaker", "Fine."), turn("speaker", " ")]
        });
        match id {
            "n2" => note["attendees"]
                .as_array_mut()
                .unwrap()
                .push(json!({ "name": "Cat", "email": "cat@fund.test" })),
            "silent" => note["transcript"] = json!([]),
            _ => {}
        }
        Told::json(&note)
    })
}

#[test]
fn granola_keeps_the_contract() {
    let api = granola(None);
    let found = conformance::problems(&mut || adapter("granola", &api, json!({})));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_call_is_asked_for_by_its_id_and_says_who_spoke() {
    let api = granola(None);
    let mut calls = adapter("granola", &api, json!({}));
    let (got, done) = read(&mut *calls, "calls", None);
    assert!(done.unwrap().everything);
    assert_eq!(got.items.keys().collect::<Vec<_>>(), ["n1", "n2", "silent"]);
    assert_eq!(got.gone, ["deleted"]);
    // One that was listed a moment ago and is not there when it is asked for.
    let without = granola(Some("n2"));
    let (gone, _) = read(&mut *adapter("granola", &without, json!({})), "calls", None);
    assert_eq!((gone.gone, gone.failed.len()), (vec!["n2".to_owned(), "deleted".into()], 0));
    let raw = String::from_utf8(got.items["n1"].body.bytes()).unwrap();
    assert!(!raw.contains("tired") && !raw.contains("folder_membership"), "{raw}");
    assert_eq!(got.items["n1"].changed_at.unwrap().to_string(), "2026-01-02T00:00:00Z");

    let call = document(&mut *calls, "calls", "n1");
    assert_eq!((call.kind, call.title.as_deref()), (DocumentKind::Conversation, Some("Intro")));
    assert_eq!(call.at.unwrap().to_string(), "2026-01-01T09:00:00Z");
    // Ben recorded it, took part and was asked: he is told once, as the host.
    let roles: Vec<_> = call.parties.iter().map(|one| (one.name.as_deref(), one.role.as_deref())).collect();
    assert_eq!(roles, [(Some("Ben Low"), Some("host")), (Some("Vic Reed"), Some("attendee"))]);
    assert_eq!(said(&call), [(Some("Ben Low"), "Hello. How are you?"), (Some("Vic Reed"), "Fine.")]);

    // With two others on the call nobody can say which of them it was.
    let call = document(&mut *calls, "calls", "n2");
    assert_eq!(said(&call)[1], (Some("Someone else on the call"), "Fine."));
    assert_eq!(call.parties[3].role.as_deref(), Some("speaker"));
    let silent = document(&mut *calls, "calls", "silent");
    assert_eq!(silent.noise.as_deref(), Some("no transcript yet"));
}

#[test]
fn what_did_not_change_is_not_asked_for_again() {
    let api = granola(None);
    let mut calls = adapter("granola", &api, json!({}));
    let (got, _) = read(&mut *calls, "calls", None);
    assert_eq!(got.cursor, Some(json!("2026-01-07T00:00:00Z")));
    let before = api.asked().len();
    let (got, _) = ask(&mut *calls, &again("calls", "2026-01-06T00:30:00Z"));
    assert_eq!((got.seen, got.items.len()), (vec!["n1".to_owned(), "n2".into()], 1));
    let asked = api.asked()[before..].iter().filter(|one| one.path != "/notes").count();
    assert_eq!(asked, 1);
    // An hour is looked back: a note that changed just before the last read began is asked for once more.
    let (got, _) = read(&mut *calls, "calls", Some(json!("2026-01-07T00:30:00Z")));
    assert_eq!(got.items.keys().collect::<Vec<_>>(), ["silent"]);
}

fn calendly(elsewhere: Option<String>) -> FakeApi {
    FakeApi::start(move |ask: &Asked| {
        let own = format!("http://{}", ask.header("host").unwrap());
        let host = elsewhere.as_ref().unwrap_or(&own);
        let booking = |name: &str, day: &str| {
            json!({ "uri": format!("{host}/scheduled_events/{name}"), "name": "Intro call", "status": "active", "created_at": "2026-01-01T00:00:00Z",
                    "start_time": format!("{day}T09:00:00.000000Z"), "end_time": format!("{day}T09:30:00.000000Z"), "calendar_event": { "kind": "google" },
                    "event_memberships": [{ "user_name": "Ben Low", "user_email": "ben@acme.test" }] })
        };
        match ask.path.as_str() {
            "/users/me" => Told::json(&json!({ "resource": { "current_organization": "org-1" } })),
            "/scheduled_events" => {
                assert_eq!(ask.param("organization"), Some("org-1"));
                let from = ask.param("min_start_time").unwrap()[..10].to_owned();
                let all = [("a", "2025-12-01"), ("b", "2099-01-01")];
                let due: Vec<Value> = all
                    .iter()
                    .filter(|(_, day)| **day >= *from)
                    .map(|(name, day)| booking(name, day))
                    .collect();
                Told::json(&json!({ "collection": due, "pagination": { "next_page_token": null } }))
            }
            path if path.ends_with("/invitees") => {
                let second = ask.param("page_token").is_some();
                let name = if second { "Cat" } else { "Vic Reed" };
                let token = if second { Value::Null } else { json!("2") };
                Told::json(&json!({ "pagination": { "next_page_token": token }, "collection": [
                    { "name": name, "email": format!("{}@fund.test", &name[..3].to_lowercase()), "cancel_url": "https://x.test/cancel",
                      "tracking": { "utm_source": "news" }, "questions_and_answers": [{ "question": "What for?", "answer": "Payouts" }] }
                ] }))
            }
            _ => Told::status(404),
        }
    })
}

#[test]
fn calendly_keeps_the_contract() {
    let api = calendly(None);
    let found = conformance::problems(&mut || adapter("calendly", &api, json!({})));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_booking_has_everyone_who_was_invited_and_no_address_that_calls_it_off() {
    let api = calendly(None);
    let mut bookings = adapter("calendly", &api, json!({}));
    let (got, _) = read(&mut *bookings, "bookings", None);
    let id = format!("{}/scheduled_events/a", api.url);
    let raw = String::from_utf8(got.items[&id].body.bytes()).unwrap();
    assert!(raw.contains("Cat") && !raw.contains("cancel") && !raw.contains("google"), "{raw}");
    let booking = document(&mut *bookings, "bookings", &id);
    assert_eq!(booking.title.as_deref(), Some("Intro call: Vic Reed"));
    assert_eq!(
        (&booking.fields["utm_source"], &booking.fields["status"]),
        (&json!("news"), &json!("active"))
    );
    let roles: Vec<_> = booking.parties.iter().filter_map(|one| one.role.as_deref()).collect();
    assert_eq!(roles, ["host", "invitee", "invitee"]);
    // Two were invited, so nobody can say whose answer it is.
    assert_eq!(said(&booking)[0], (None, "What for?\nPayouts"));
}

#[test]
fn a_booking_far_ahead_does_not_hide_the_one_that_is_made_next() {
    let api = calendly(None);
    let mut bookings = adapter("calendly", &api, json!({}));
    let (got, _) = read(&mut *bookings, "bookings", None);
    let cursor = got.cursor.unwrap();
    assert!(cursor.as_str().unwrap() < "2099", "{cursor}");
    let asked_from = |api: &FakeApi| {
        let asked = api.asked();
        asked
            .iter()
            .rev()
            .find(|one| one.path == "/scheduled_events")
            .unwrap()
            .param("min_start_time")
            .unwrap()
            .to_owned()
    };
    read(&mut *bookings, "bookings", Some(json!("2026-01-20T00:00:00Z"))).1.unwrap();
    assert_eq!(asked_from(&api), "2026-01-06T00:00:00Z");
    // Looking back does not go behind the first day that is wanted.
    let mut late = adapter("calendly", &api, json!({ "since": "2026-01-10" }));
    read(&mut *late, "bookings", Some(json!("2026-01-20T00:00:00Z"))).1.unwrap();
    assert_eq!(asked_from(&api), "2026-01-10T00:00:00Z");
}

#[test]
fn the_key_goes_to_no_address_of_another_host_that_an_item_gives() {
    let other = FakeApi::start(|_| Told::json(&json!({ "collection": [] })));
    let api = calendly(Some(other.url.clone()));
    let mut bookings = adapter("calendly", &api, json!({}));
    let (got, done) = read(&mut *bookings, "bookings", None);
    done.unwrap();
    assert_eq!((got.items.len(), got.failed.len()), (0, 2));
    assert!(other.asked().is_empty());
    // It is told when the source is checked, too.
    let checks = bookings.check().unwrap();
    assert_eq!(checks.iter().map(|one| one.ok).collect::<Vec<_>>(), [true, false]);
}

fn heyreach() -> FakeApi {
    FakeApi::start(|ask: &Asked| {
        assert_eq!(
            (ask.header("x-api-key"), ask.path.as_str()),
            (Some("the-key"), "/inbox/GetConversationsV3")
        );
        let body: Value = serde_json::from_str(&ask.body).unwrap();
        let message = |who: &str, text: &str| json!({ "createdAt": "2026-01-03T00:00:00.1Z", "body": text, "sender": who });
        let talk = |id: &str, at: &str, messages: Value| {
            json!({ "id": id, "linkedInAccountId": 7, "lastMessageAt": at, "read": false, "messages": messages,
                    "linkedInAccount": { "firstName": "Ben", "lastName": "Low", "emailAddress": "ben@acme.test", "searchCooldown": true },
                    "correspondentProfile": { "firstName": "Vic", "lastName": "Reed", "companyName": "Fund", "followers": 12,
                                              "profileUrl": "https://www.linkedin.com/in/Vic-Reed/",
                                              "autoTags": [{ "campaignName": "Spring" }, { "campaignName": "Spring" }] } })
        };
        let all = [
            talk(
                "c1",
                "2026-01-03T00:00:00.1Z",
                json!([message("ME", "Hello Vic"), message("CORRESPONDENT", "Hello Ben")]),
            ),
            talk(
                "c2",
                "2026-01-09T00:00:00.1Z",
                json!([message("ME", "Anyone there?"), message("CORRESPONDENT", "")]),
            ),
        ];
        let from = body["from"].as_str().unwrap();
        let due: Vec<_> =
            all.into_iter().filter(|one| one["lastMessageAt"].as_str().unwrap() >= from).collect();
        let at = body["cursor"].as_str().map_or(0, |at| at.parse().unwrap());
        Told::json(
            &json!({ "items": due.get(at).into_iter().collect::<Vec<_>>(), "hasNextPage": at + 1 < due.len(),
                            "nextCursor": (at + 1).to_string() }),
        )
    })
}

#[test]
fn heyreach_keeps_the_contract() {
    let api = heyreach();
    let found = conformance::problems(&mut || adapter("heyreach", &api, json!({})));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_conversation_on_linkedin_knows_both_sides_by_their_page() {
    let api = heyreach();
    let mut talks = adapter("heyreach", &api, json!({}));
    let talk = document(&mut *talks, "conversations", "7:c1");
    assert_eq!(talk.title.as_deref(), Some("Vic Reed (Fund)"));
    assert_eq!(talk.parties[1].keys, [Key::new("linkedin", "in/vic-reed")]);
    assert_eq!(talk.fields["campaigns"], json!(["Spring"]));
    assert_eq!(said(&talk), [(Some("Ben Low"), "Hello Vic"), (Some("Vic Reed"), "Hello Ben")]);
    // A picture alone has no words.
    assert_eq!(said(&document(&mut *talks, "conversations", "7:c2")), [(Some("Ben Low"), "Anyone there?")]);
    let (got, _) = read(&mut *talks, "conversations", Some(json!("2026-01-09T00:00:00.1Z")));
    assert_eq!(got.items.keys().collect::<Vec<_>>(), ["7:c2"]);
    let body: Value = serde_json::from_str(&api.asked().last().unwrap().body).unwrap();
    assert_eq!(body["from"], "2026-01-07T00:00:00.1Z");
}

#[test]
fn what_a_recipe_leaves_open_is_told_when_it_is_read() {
    let recipe = |path: &str, first: Value| {
        json!({ "base": "https://x.test", "first": first,
                "streams": [{ "name": "a", "path": path, "document": { "channel": "crm", "title": "{name}" } }] })
    };
    let here = std::env::temp_dir();
    let made = |config: Value| try_make("http", config, &[], &here).map(|_| ()).map_err(|error| error.class);
    assert_eq!(made(recipe("/{me.org}/a", json!({ "me": { "path": "/me" } }))), Ok(()));
    assert_eq!(made(recipe("/{me.org}/a", json!({}))), Err(ErrorClass::Config));
    // An answer without what the path needs is a mistake of the recipe, and nothing is listed.
    let api = FakeApi::start(|_| Told::json(&json!({ "name": "Ben" })));
    let mut config = recipe("/{me.org}/a", json!({ "me": { "path": "/me" } }));
    config["base"] = json!(api.url);
    let (_, done) = read(&mut *make("http", config, &[], &here), "a", None);
    assert_eq!((done.unwrap_err().class, api.asked().len()), (ErrorClass::Config, 1));
}
