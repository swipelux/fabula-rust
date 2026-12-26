//! Every built-in adapter against the conformance suite, and what is particular to each. The systems they read are stood in
//! for: nothing here shows that a live one answers so.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{make, read, try_make};
use fabula_core::http::{Http, Request};
use fabula_core::protocol::{ErrorClass, PartyKind, Readers};
use fabula_testkit::{Asked, FakeApi, Told, conformance};
use serde_json::{Value, json};

fn here() -> std::path::PathBuf {
    std::env::temp_dir()
}

fn github() -> FakeApi {
    let issue = |number: i64, updated: &str, comments: i64| {
        json!({ "number": number, "title": format!("Issue {number}"), "state": "open", "comments": comments,
                "created_at": "2026-01-01T00:00:00Z", "updated_at": updated, "html_url": format!("https://x/{number}"),
                "body": "It breaks.", "labels": [{ "name": "bug" }], "reactions": { "+1": number },
                "user": { "login": "Ann", "type": "User" } })
    };
    FakeApi::start(move |ask| match ask.path.as_str() {
        "/repos/a/b" => {
            Told::json(&json!({ "default_branch": "main", "html_url": "https://github.com/a/b" }))
        }
        "/repos/a/b/issues" => {
            let since = ask.param("since").unwrap_or_default().to_owned();
            let all = [
                issue(1, "2026-01-01T00:00:00Z", 1),
                issue(2, "2026-01-02T00:00:00Z", 0),
                issue(3, "2026-01-03T00:00:00Z", 0),
            ];
            let due: Vec<_> =
                all.into_iter().filter(|one| one["updated_at"].as_str().unwrap() >= since.as_str()).collect();
            // Two on a page.
            let second = ask.param("page") == Some("2");
            let page: Vec<_> =
                if second { due.into_iter().skip(2).collect() } else { due.into_iter().take(2).collect() };
            let told = Told::json(&json!(page));
            let more = !second && since.is_empty();
            let host = ask.header("host").unwrap();
            if more {
                told.header("link", format!("<http://{host}/repos/a/b/issues?page=2>; rel=\"next\""))
            } else {
                told
            }
        }
        "/repos/a/b/issues/1/comments" => Told::json(&json!([
            { "body": "Fixed.", "created_at": "2026-01-01T01:00:00Z", "user": { "login": "fixer[bot]", "type": "Bot" } }
        ])),
        "/repos/a/b/git/trees/main" => Told::json(&json!({ "truncated": false, "tree": [
            { "type": "blob", "path": "README.md", "sha": "s1" }, { "type": "blob", "path": "docs/a.md", "sha": "s2" },
            { "type": "blob", "path": "main.rs", "sha": "s3" }
        ] })),
        "/repos/a/b/git/blobs/s1" => {
            Told { status: 200, headers: vec![], body: "# The tool\n\nIt works.".into() }
        }
        "/repos/a/b/git/blobs/s2" => Told { status: 200, headers: vec![], body: "# How\n\nLike so.".into() },
        _ => Told::status(404),
    })
}

#[test]
fn github_keeps_the_contract() {
    let api = github();
    let config = json!({ "repos": ["a/b"], "url": api.url });
    let found = conformance::problems(&mut || make("github", config.clone(), &[], &here()));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_github_thread_has_its_people_and_its_bots() {
    let api = github();
    let mut adapter = make("github", json!({ "repos": ["a/b"], "url": api.url }), &[], &here());
    let (got, done) = read(&mut *adapter, "a/b issues", None);
    assert!(done.unwrap().everything);
    assert_eq!(got.items.len(), 3);
    let raw = &got.items["a/b#1"].body.bytes();
    assert!(!String::from_utf8_lossy(raw).contains("reactions"));
    let document = adapter.normalize("a/b issues", "a/b#1", raw).unwrap();
    assert_eq!(document.parties[1].kind, PartyKind::Bot);
    assert_eq!(document.fields["labels"], json!(["bug"]));
}

#[test]
fn a_file_gone_from_the_repository_is_told_and_an_unchanged_one_is_not_fetched() {
    let api = github();
    let mut adapter = make("github", json!({ "repos": ["a/b"], "url": api.url }), &[], &here());
    let held = json!({ "README.md": "s1", "docs/a.md": "old", "docs/gone.md": "s9" });
    let (got, _) = read(&mut *adapter, "a/b files", Some(held));
    assert_eq!(got.items.keys().collect::<Vec<_>>(), ["a/b/docs/a.md"]);
    assert_eq!(got.gone, ["a/b/docs/gone.md"]);
}

fn slack(refuse: Option<&'static str>) -> FakeApi {
    FakeApi::start(move |ask: &Asked| {
        if let Some(error) = refuse {
            return Told::json(&json!({ "ok": false, "error": error, "needed": "channels:history" }));
        }
        let day = |day: i64, hour: i64| format!("{}.000100", 1_767_225_600 + day * 86_400 + hour * 3_600);
        let answer = match ask.path.as_str() {
            "/conversations.list" => json!({ "channels": [
                { "id": "C1", "name": "general", "is_member": true, "is_private": false },
                { "id": "C2", "name": "deal", "is_member": true, "is_private": true },
                { "id": "C3", "name": "elsewhere", "is_member": false, "is_private": false }
            ] }),
            "/conversations.members" => json!({ "members": ["U1", "U3"] }),
            "/users.info" => match ask.param("user") {
                Some("U1") => {
                    json!({ "user": { "profile": { "real_name": "Ann Lee", "email": "ann@acme.test" } } })
                }
                Some("U3") => json!({ "user": { "profile": { "real_name": "Cat" } } }),
                Some("U9") => return Told::json(&json!({ "ok": false, "error": "user_not_found" })),
                _ => json!({ "user": { "is_bot": true, "profile": { "real_name": "Robo" } } }),
            },
            "/conversations.history" => {
                let oldest: i64 = ask.param("oldest").unwrap().parse().unwrap();
                let all = [
                    json!({ "ts": day(0, 9), "user": "U1", "text": "Ask <@U3> about <https://x.test|the plan> &amp; tell me", "reply_count": 1, "reactions": [] }),
                    json!({ "ts": day(9, 9), "user": "U1", "text": "Later news" }),
                    json!({ "ts": day(9, 10), "user": "U9", "text": "I am leaving" }),
                    json!({ "ts": day(10, 9), "user": "U2", "text": "build done" }),
                ];
                let second = |one: &Value| one["ts"].as_str().unwrap()[..10].parse::<i64>().unwrap();
                json!({ "messages": all.into_iter().filter(|one| second(one) >= oldest).collect::<Vec<_>>() })
            }
            "/conversations.replies" => json!({ "messages": [
                { "ts": day(0, 9), "user": "U1", "text": "root" }, { "ts": day(3, 9), "user": "U3", "text": "It is ready" }
            ] }),
            _ => return Told::status(404),
        };
        let mut answer = answer;
        answer["ok"] = true.into();
        Told::json(&answer)
    })
}

#[test]
fn slack_keeps_the_contract() {
    let api = slack(None);
    let config = json!({ "channels": ["general"], "url": api.url });
    let found = conformance::problems(&mut || make("slack", config.clone(), &[("token", "x")], &here()));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_slack_day_holds_its_replies_and_reads_as_people_wrote() {
    let api = slack(None);
    let mut adapter = make("slack", json!({ "url": api.url }), &[("token", "x")], &here());
    let (got, _) = read(&mut *adapter, "C1", None);
    assert_eq!(got.items.keys().collect::<Vec<_>>(), ["C1/2026-01-01", "C1/2026-01-10", "C1/2026-01-11"]);
    let document = adapter.normalize("general", "", &got.items["C1/2026-01-01"].body.bytes()).unwrap();
    let words: Vec<_> = document.segments.iter().map(|one| one.text.as_str()).collect();
    assert_eq!(words, ["Ask @Cat about the plan (https://x.test) & tell me", "It is ready"]);
    let bots = adapter.normalize("general", "", &got.items["C1/2026-01-11"].body.bytes()).unwrap();
    assert!(bots.noise.is_some());
}

#[test]
fn a_user_whom_slack_no_longer_knows_does_not_end_the_reading_of_a_channel() {
    let api = slack(None);
    let mut adapter = make("slack", json!({ "url": api.url }), &[("token", "x")], &here());
    let (got, _) = read(&mut *adapter, "C1", None);
    let document = adapter.normalize("general", "", &got.items["C1/2026-01-10"].body.bytes()).unwrap();
    let words: Vec<_> = document.segments.iter().map(|one| one.text.as_str()).collect();
    assert_eq!(words, ["Later news", "I am leaving"]);
    assert_eq!((document.parties[1].name.as_deref(), document.parties[1].kind), (None, PartyKind::Person));
}

#[test]
fn slack_reads_back_a_week_for_late_replies() {
    let api = slack(None);
    let mut adapter = make("slack", json!({ "url": api.url }), &[("token", "x")], &here());
    let (got, _) = read(&mut *adapter, "C1", Some(json!(1_767_225_600 + 10 * 86_400)));
    assert_eq!(got.items.keys().collect::<Vec<_>>(), ["C1/2026-01-10", "C1/2026-01-11"]);
}

#[test]
fn slack_is_read_from_a_first_day_on_and_no_faster_than_told() {
    let api = slack(None);
    let read_with = |config: Value| {
        let mut config = config;
        config["url"] = json!(api.url);
        let mut adapter = make("slack", config, &[("token", "x")], &here());
        let began = std::time::Instant::now();
        let (got, _) = read(&mut *adapter, "C1", None);
        (got.items.into_keys().collect::<Vec<_>>(), began.elapsed().as_millis())
    };
    // The channels, the messages, and who two people are.
    let (days, took) = read_with(json!({ "since": "2026-01-10", "pause_ms": 100 }));
    assert_eq!(days, ["C1/2026-01-10", "C1/2026-01-11"]);
    assert!(took >= 300, "{took} ms");
    let wrong = try_make("slack", json!({ "since": "January" }), &[("token", "x")], &here()).err().unwrap();
    assert!(wrong.message.contains("`since` is a day"), "{wrong}");
}

#[test]
fn a_private_channel_with_a_member_we_cannot_name_has_unknown_readers() {
    let api = slack(None);
    let mut adapter = make("slack", json!({ "private": true, "url": api.url }), &[("token", "x")], &here());
    let (got, _) = read(&mut *adapter, "deal", None);
    assert!(got.items.values().all(|item| item.readers == Readers::Unknown));
}

#[test]
fn slack_says_what_a_refusal_means() {
    let api = slack(Some("missing_scope"));
    let mut adapter = make("slack", json!({ "url": api.url }), &[("token", "x")], &here());
    let error = adapter.streams().unwrap_err();
    assert_eq!(error.class, ErrorClass::Auth);
    assert!(error.message.contains("needs channels:history"), "{error}");
}

fn recipe(url: &str, paging: Value) -> Value {
    json!({ "base": url, "headers": { "authorization": "Bearer {token}" }, "streams": [{
        "name": "deals", "path": "/deals", "items": "data", "id": "{id}", "paging": paging,
        "changes": { "param": "since", "field": "updated" },
        "document": { "channel": "crm", "title": "{name}", "at": "updated", "fields": { "stage": "stage" } }
    }] })
}

/// Five deals, two on a page, paged in every way at once.
fn deals() -> FakeApi {
    FakeApi::start(|ask| {
        let since = ask.param("since").unwrap_or_default();
        let deal = |n: usize| json!({ "id": n, "name": format!("Deal {n}"), "stage": "won", "updated": format!("2026-01-0{n}") });
        let all: Vec<_> = (1..=5).map(deal).filter(|one| one["updated"].as_str().unwrap() >= since).collect();
        let number = |name: &str| ask.param(name).and_then(|value| value.parse::<usize>().ok());
        let from =
            number("offset").or(number("after")).or(number("page").map(|page| (page - 1) * 2)).unwrap_or(0);
        let next = (from + 2 < all.len()).then_some(from + 2);
        let link = next.map(|next| format!("http://{}/deals?offset={next}", ask.header("host").unwrap()));
        Told::json(
            &json!({ "data": all.into_iter().skip(from).take(2).collect::<Vec<_>>(), "next": next, "link": link }),
        )
    })
}

#[test]
fn a_recipe_keeps_the_contract_however_the_api_pages() {
    let api = deals();
    for paging in [
        json!({ "kind": "cursor", "next": "next", "param": "after" }),
        json!({ "kind": "page", "param": "page", "size": 2 }),
        json!({ "kind": "offset", "param": "offset", "size": 2 }),
        json!({ "kind": "link", "next": "link" }),
    ] {
        let config = recipe(&api.url, paging.clone());
        let found = conformance::problems(&mut || make("http", config.clone(), &[("token", "x")], &here()));
        assert!(found.is_empty(), "{paging}: {found:?}");
    }
    assert!(api.asked().iter().all(|ask| ask.header("authorization") == Some("Bearer x")));
}

#[test]
fn a_recipe_pages_in_the_body_or_by_the_last_id_and_leaves_out_what_only_flickers() {
    let api = FakeApi::start(|asked| {
        let number = |text: Option<&str>| text.and_then(|text| text.parse::<u64>().ok());
        let first = if asked.body.is_empty() {
            assert_eq!(asked.path, "/of/acme");
            number(asked.param("after")).unwrap_or(0)
        } else {
            serde_json::from_str::<Value>(&asked.body).unwrap()["offset"].as_u64().unwrap()
        };
        let one = |id: u64| json!({ "id": id.to_string(), "stage": "x", "seen": { "views": asked.query.len() + asked.body.len() } });
        let page: Vec<Value> = (first + 1..=5).take(2).map(one).collect();
        Told::json(&json!({ "data": page, "more": first + 2 < 5 }))
    });
    let last = recipe(&api.url, json!({ "kind": "last", "param": "after", "more": "more" }));
    let offset = recipe(&api.url, json!({ "kind": "offset", "param": "offset", "size": 2 }));
    for (mut config, body) in [(last, None), (offset, Some(json!({ "limit": 2 })))] {
        config["vars"] = json!({ "who": "acme" });
        let stream = config["streams"][0].as_object_mut().unwrap();
        stream.insert("path".into(), json!("/of/{who}"));
        stream.insert("leave_out".into(), json!(["seen.views", "not.there"]));
        stream.remove("changes");
        if let Some(body) = body {
            stream.insert("body".into(), body);
        }
        let found = conformance::problems(&mut || make("http", config.clone(), &[("token", "t")], &here()));
        assert!(found.is_empty(), "{found:?}");
        let (got, _) = read(&mut *make("http", config.clone(), &[("token", "t")], &here()), "deals", None);
        assert_eq!(got.items.len(), 5);
        config["vars"] = json!({});
        assert!(try_make("http", config, &[("token", "t")], &here()).is_err());
    }
}

#[test]
fn every_built_in_recipe_is_whole() {
    for (name, vars) in
        [("attio", json!({})), ("stripe", json!({})), ("github-releases", json!({ "repo": "a/b" }))]
    {
        let config = json!({ "recipe": name, "vars": vars });
        assert!(!make("http", config, &[("token", "t")], &here()).streams().unwrap().is_empty());
    }
}

#[test]
fn an_answer_of_another_form_is_an_error_not_an_empty_list() {
    let api = FakeApi::start(|_| Told::json(&json!({ "message": "we moved" })));
    let mut adapter = make("http", recipe(&api.url, json!({ "kind": "none" })), &[("token", "x")], &here());
    let (_, done) = read(&mut *adapter, "deals", None);
    assert!(done.unwrap_err().message.contains("no list at"));
}

#[test]
fn pages_that_go_round_in_circles_end() {
    let api = FakeApi::start(|_| {
        Told::json(&json!({ "data": [{ "id": 1, "name": "x", "stage": "won" }], "next": "same" }))
    });
    let paging = json!({ "kind": "cursor", "next": "next", "param": "after" });
    let mut adapter = make("http", recipe(&api.url, paging), &[("token", "x")], &here());
    let (_, done) = read(&mut *adapter, "deals", None);
    assert!(done.unwrap_err().message.contains("same cursor twice"));
}

#[test]
fn a_busy_source_is_asked_again_and_a_locked_one_is_not() {
    let count = std::sync::atomic::AtomicUsize::new(0);
    let busy = FakeApi::start(move |_| match count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
        0 => Told::status(429).header("retry-after", "0"),
        _ => Told::json(&json!({ "data": [] })),
    });
    let mut adapter = make("http", recipe(&busy.url, json!({ "kind": "none" })), &[("token", "x")], &here());
    assert!(read(&mut *adapter, "deals", None).1.is_ok());
    let locked = FakeApi::start(|_| Told::status(401));
    let mut adapter =
        make("http", recipe(&locked.url, json!({ "kind": "none" })), &[("token", "x")], &here());
    assert_eq!(read(&mut *adapter, "deals", None).1.unwrap_err().class, ErrorClass::Auth);
    assert_eq!(locked.asked().len(), 1);
}

#[test]
fn a_database_keeps_the_contract() {
    let folder = tempfile::tempdir().unwrap();
    let database = fabula_core::rusqlite::Connection::open(folder.path().join("shop.db")).unwrap();
    let rows = "create table account (id integer, name text, plan text); insert into account values (1, 'Fund', 'pro'), (2, 'Bank', 'free')";
    database.execute_batch(rows).unwrap();
    let config = json!({ "file": "shop.db", "streams": [{
        "name": "accounts", "query": "select id, name, plan from account",
        "document": { "channel": "product", "title": "{name}", "fields": { "plan": "plan" } }
    }] });
    let found = conformance::problems(&mut || make("sql", config.clone(), &[], folder.path()));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_query_cannot_write() {
    let folder = tempfile::tempdir().unwrap();
    let database = fabula_core::rusqlite::Connection::open(folder.path().join("shop.db")).unwrap();
    database.execute_batch("create table account (id integer); insert into account values (1)").unwrap();
    let config = json!({ "file": "shop.db", "streams": [{
        "name": "a", "query": "delete from account returning id", "document": { "channel": "x", "fields": { "id": "id" } }
    }] });
    let mut adapter = make("sql", config, &[], folder.path());
    assert!(read(&mut *adapter, "a", None).1.is_err());
    let left: i64 = database.query_row("select count(*) from account", [], |row| row.get(0)).unwrap();
    assert_eq!(left, 1);
}

#[test]
fn web_pages_keep_the_contract_and_only_words_count() {
    let visits = std::sync::atomic::AtomicUsize::new(0);
    let site = FakeApi::start(move |ask| {
        let visit = visits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let body = format!(
            "<html><head><title>Prices</title><script>var visit = {visit};</script></head>\
                            <body data-visit='{visit}'><h1>Prices</h1><p>From 9 euros, {}.</p></body></html>",
            ask.path
        );
        Told { status: 200, headers: vec![("content-type".into(), "text/html".into())], body }
    });
    let config = json!({ "pages": [format!("{}/a", site.url), format!("{}/b", site.url)] });
    let found = conformance::problems(&mut || make("web", config.clone(), &[], &here()));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_page_that_is_down_does_not_stop_the_others_and_one_that_is_gone_is_told() {
    let site = FakeApi::start(|ask| match ask.path.as_str() {
        "/a" => Told::status(403),
        "/b" => Told::status(404),
        _ => Told { status: 200, headers: vec![], body: "<p>Hello there</p>".into() },
    });
    let pages = ["/a", "/b", "/c"].map(|path| format!("{}{path}", site.url));
    let config = json!({ "pages": pages });
    let mut adapter = make("web", config, &[], &here());
    let (got, _) = read(&mut *adapter, "pages", None);
    assert_eq!((got.items.len(), got.gone.len(), got.failed.len()), (1, 1, 1));
}

/// A source of deals whose one answer is `told`, with its key in two headers.
fn deals_with_keys(url: &str, paging: Value) -> Box<dyn fabula_core::protocol::Adapter> {
    let mut config = recipe(url, paging);
    config["headers"]["x-api-key"] = json!("{token}");
    make("http", config, &[("token", "secret-key")], &here())
}

fn holds_the_key(asked: &Asked) -> bool {
    asked.headers.iter().any(|(_, value)| value.contains("secret-key"))
}

#[test]
fn a_next_page_elsewhere_is_not_asked_as_the_key_would_go_there() {
    let elsewhere = deals();
    let next = format!("{}/deals", elsewhere.url);
    let place = next.clone();
    let api = FakeApi::start(move |_| Told::json(&json!({ "data": [], "link": place })));
    let mut adapter = deals_with_keys(&api.url, json!({ "kind": "link", "next": "link" }));
    let error = read(&mut *adapter, "deals", None).1.unwrap_err();
    assert_eq!(error.class, ErrorClass::Permanent);
    assert!(error.message.contains(&elsewhere.url) && error.message.contains(&api.url), "{error}");

    let link = move || format!("<{next}>; rel=\"next\"");
    let api = FakeApi::start(move |_| Told::json(&json!([])).header("link", link()));
    let config = json!({ "repos": ["a/b"], "url": api.url });
    let mut adapter = make("github", config, &[("token", "secret-key")], &here());
    assert!(read(&mut *adapter, "a/b issues", None).1.is_err());
    assert!(api.asked().iter().all(holds_the_key));
    assert!(elsewhere.asked().is_empty(), "{:?}", elsewhere.asked());
}

#[test]
fn a_redirect_takes_the_key_along_to_the_same_place_only() {
    let elsewhere = deals();
    for (to, status) in [("", 301), (elsewhere.url.as_str(), 302), (elsewhere.url.as_str(), 307)] {
        let to = format!("{to}/moved");
        let api = FakeApi::start(move |asked| match asked.path.as_str() {
            "/deals" => Told::status(status).header("location", &to),
            _ => Told::json(&json!({ "data": [{ "id": 9, "name": "Nine", "updated": "2026-01-09" }] })),
        });
        let mut adapter = deals_with_keys(&api.url, json!({ "kind": "none" }));
        let (got, done) = read(&mut *adapter, "deals", None);
        done.unwrap();
        let (came, home) = (elsewhere.asked().len(), api.asked());
        assert!(home.iter().all(holds_the_key));
        assert_eq!((got.items.len(), home.len()), if status == 301 { (1, 2) } else { (2, 1) }, "{came}");
    }
    assert_eq!(elsewhere.asked().len(), 2);
    assert!(!elsewhere.asked().iter().any(holds_the_key), "{:?}", elsewhere.asked());
}

#[test]
fn what_is_posted_is_not_posted_again_elsewhere_and_redirects_end() {
    let elsewhere = deals();
    let to = elsewhere.url.clone();
    let api = FakeApi::start(move |asked| match asked.path.as_str() {
        "/again" => Told::status(307).header("location", &to),
        "/seen" => Told::status(303).header("location", "/there"),
        "/round" => Told::status(302).header("location", "/round"),
        _ => Told::json(&json!({})),
    });
    let http = Http::new();
    let post = |path: &str| http.once(&Request::post(format!("{}{path}", api.url), json!({ "a": 1 })));
    assert_eq!(post("/again").unwrap().status, 307);
    assert!(elsewhere.asked().is_empty());
    assert_eq!(post("/seen").unwrap().status, 200);
    assert_eq!(
        api.asked().last().map(|asked| (asked.path.as_str(), asked.body.as_str())),
        Some(("/there", ""))
    );
    assert!(post("/round").is_err());
}
