//! What is stored is told anew when a recipe says otherwise what it means, and an item is new only when it says something else.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

use bench::Bench;
use fabula_core::protocol::Body;
use fabula_core::{Stop, rusqlite};
use fabula_testkit::{FakeApi, Told};
use serde_json::{Value, json};

fn deals() -> FakeApi {
    FakeApi::start(|_| Told::json(&json!([{ "id": 1, "name": "Round", "region": "North" }])))
}

fn recipe(api: &FakeApi, title: &str) -> String {
    format!(
        "base = '{}'\n[[streams]]\nname = 'deals'\npath = '/deals'\n[streams.document]\nchannel = 'crm'\ntitle = '{title}'\n",
        api.url
    )
}

fn source(more: &str) -> String {
    format!(
        "[sources.crm]\nadapter = 'http'\naudience = 'everyone'\nconfig = {{ recipe = 'ours.toml'{more} }}\n"
    )
}

fn deal(bench: &Bench) -> Value {
    bench.rows("ann", "select title, fields, rev from items where source = 'crm'")[0].clone()
}

fn work(bench: &Bench) -> usize {
    bench.brain.work(&Stop::default()).unwrap()
}

#[test]
fn a_field_that_is_named_later_is_told_of_what_was_stored_before() {
    let api = deals();
    let bench = Bench::with_files(&source(""), &[("ours.toml", &recipe(&api, "{name}"))]);
    bench.brain.collect("crm", false, false, &Stop::default()).unwrap();
    work(&bench);
    assert_eq!(deal(&bench)["title"], "Round");
    let bench = bench.restart(&source(", fields = { deals = { region = 'region' } }"));
    work(&bench);
    let after = deal(&bench);
    assert!(after["fields"].to_string().contains("North"), "{after}");
    assert_eq!((api.asked().len(), &after["rev"]), (1, &json!(1)), "nothing was asked again");
}

#[test]
fn a_recipe_is_told_anew_when_its_words_change_and_kept_when_it_cannot_be_read() {
    let api = deals();
    let bench = Bench::with_files(&source(""), &[("ours.toml", &recipe(&api, "{name}"))]);
    bench.brain.collect("crm", false, false, &Stop::default()).unwrap();
    work(&bench);
    let file = bench.folder.path().join("ours.toml");
    let bench = bench.restart(&source(""));
    assert_eq!(work(&bench), 0, "the same recipe");
    let other = recipe(&api, "{name}").replace("/deals", "/all/deals");
    fs::write(&file, other).unwrap();
    let bench = bench.restart(&source(""));
    assert_eq!(work(&bench), 0, "only the way there is another");
    fs::remove_file(&file).unwrap();
    let bench = bench.restart(&source(""));
    assert_eq!(
        (work(&bench), &deal(&bench)["title"]),
        (0, &json!("Round")),
        "a file that is away for a while"
    );
    fs::write(&file, recipe(&api, "The {name}")).unwrap();
    let bench = bench.restart(&source(""));
    work(&bench);
    assert_eq!(deal(&bench)["title"], "The Round");
}

#[test]
fn a_query_whose_document_changes_is_told_anew() {
    let query = |title: &str| {
        format!(
            "[sources.shop]\nadapter = 'sql'\naudience = 'everyone'\nconfig = {{ file = 'shop.db', streams = [{{ name = 'accounts', \
             query = 'select id, name from account', document = {{ channel = 'product', title = '{title}' }} }}] }}\n"
        )
    };
    let bench = Bench::with_files(&query("{name}"), &[]);
    let database = rusqlite::Connection::open(bench.folder.path().join("shop.db")).unwrap();
    database
        .execute_batch("create table account (id integer, name text); insert into account values (1, 'Fund')")
        .unwrap();
    bench.brain.collect("shop", false, false, &Stop::default()).unwrap();
    work(&bench);
    let bench = bench.restart(&query("{name} of the shop"));
    work(&bench);
    let titles = bench.rows("ann", "select title from items where source = 'shop'");
    assert_eq!(titles, [json!({ "title": "Fund of the shop" })]);
}

/// The same deal, with its keys in one order and at the next asking in the other.
fn turning() -> FakeApi {
    let turned = AtomicBool::new(false);
    FakeApi::start(move |_| {
        let told = if turned.fetch_xor(true, Ordering::Relaxed) {
            r#"[{ "with": { "b": 2, "a": 1 }, "name": "Round", "id": 1 }]"#
        } else {
            r#"[{ "id": 1, "name": "Round", "with": { "a": 1, "b": 2 } }]"#
        };
        Told::json(&serde_json::from_str(told).unwrap())
    })
}

fn collect(bench: &Bench) -> (usize, usize) {
    let run = &bench.brain.collect("crm", false, false, &Stop::default()).unwrap()[0];
    work(bench);
    (run.changed, run.same)
}

#[test]
fn a_server_that_turns_its_keys_round_changes_nothing() {
    let turned = Body::Json(serde_json::from_str(r#"{ "with": { "b": 2, "a": 1 }, "id": 1 }"#).unwrap());
    assert_eq!(turned.bytes(), br#"{"id":1,"with":{"a":1,"b":2}}"#);
    let api = turning();
    let bench = Bench::with_files(&source(""), &[("ours.toml", &recipe(&api, "{name}"))]);
    collect(&bench);
    assert_eq!([collect(&bench), collect(&bench)], [(0, 1), (0, 1)]);
}

#[test]
fn what_an_older_version_stored_in_the_servers_order_is_no_change_either() {
    let api = deals();
    let bench = Bench::with_files(&source(""), &[("ours.toml", &recipe(&api, "{name}"))]);
    collect(&bench);
    let store_as = |text: &str| {
        let packed = zstd::encode_all(text.as_bytes(), 3).unwrap();
        bench.brain.store.write(|tx| {
            tx.execute(
                "insert into raw (hash, size, zstd) values (?1, 1, ?2)",
                rusqlite::params![text, packed],
            )?;
            tx.execute("update revision set raw_hash = ?1", [text])?;
            Ok(())
        })
    };
    store_as(r#"{"region":"North","name":"Round","id":1}"#).unwrap();
    assert_eq!(collect(&bench), (0, 1));
    store_as(r#"{"region":"South","name":"Round","id":1}"#).unwrap();
    assert_eq!(collect(&bench), (1, 0));
}
