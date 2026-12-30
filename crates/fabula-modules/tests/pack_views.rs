//! A pack's own views: a reader gets from them what they may see and nothing else, whatever the pack's SQL says.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;

use bench::{Bench, CONFIG, modules};
use fabula_core::{Brain, Config};
use serde_json::{Value, json};

const CALLS: &str = "[[views]]\nid = 'calls_by_company'\nabout = 'How many calls with each company.'\n\
    query = \"select e.name, count(*) as calls, group_concat(i.title) as titles from items i \
              join parties p on p.item_id = i.id join entities e on e.id = p.organisation_id where p.side = 'them' group by e.id\"\n";

/// A call that everyone may read and one for the owners, and this pack.
fn world(pack: &str) -> Bench {
    let bench = Bench::new("");
    bench.call("calls", "Plain", "Vic Reed: Hello.");
    bench.call("board", "Secret", "Vic Reed: The bank said no.");
    bench.take();
    write(&bench, pack);
    let config = CONFIG.replace("[\"base\"]", "[\"ours\"]");
    let Bench { brain, model, clock, folder } = bench;
    drop(brain);
    let config = Config::parse(&config, folder.path()).unwrap();
    let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
    Bench { brain, model, clock, folder }
}

fn write(bench: &Bench, pack: &str) {
    let ours = bench.folder.path().join("packs/ours");
    fs::create_dir_all(&ours).unwrap();
    fs::write(ours.join("pack.toml"), pack).unwrap();
}

/// The one in docs/packs.md.
#[test]
fn the_view_of_the_docs_stands() {
    let docs = include_str!("../../../docs/packs.md");
    let view = docs.split("```toml\n").find(|part| part.starts_with("[[views]]")).unwrap();
    let bench = world(view.split("```").next().unwrap());
    assert_eq!(bench.rows("ann", "select * from quiet_customers"), [Value::Null; 0]);
}

/// What Fabula says at its start to a pack with this view.
fn refused(id: &str, query: &str) -> String {
    let bench = Bench::new("");
    write(&bench, &format!("[[views]]\nid = '{id}'\nabout = 'x'\nquery = \"\"\"{query}\"\"\"\n"));
    let config = Config::parse(&CONFIG.replace("[\"base\"]", "[\"ours\"]"), bench.folder.path()).unwrap();
    match Brain::open(config, &modules(&bench.model), bench.clock.clone()) {
        Ok(_) => "nothing".into(),
        Err(error) => error.to_string(),
    }
}

#[test]
fn a_view_of_a_pack_answers_each_reader_with_what_they_may_see() {
    let bench = world(CALLS);
    let sql = "select calls, titles from calls_by_company";
    assert_eq!(bench.rows("ben", sql), [json!({ "calls": 1, "titles": "Plain" })]);
    assert_eq!(bench.rows("ann", sql)[0]["calls"], 2);
    let about = bench.run("ben", "about", json!({ "view": "calls_by_company" })).unwrap();
    assert_eq!(about["result"]["columns"], json!(["name", "calls", "titles"]));
}

#[test]
fn a_view_may_stand_on_another_and_waits_for_a_module_that_is_off() {
    let more = "[[views]]\nid = 'busy'\nabout = 'x'\nquery = 'select name from calls_by_company where calls > 1'\n\
        [[views]]\nid = 'far'\nabout = 'x'\nneeds = 'stages'\nquery = 'select * from stages'\n\
        [[views]]\nid = 'farther'\nabout = 'x'\nneeds = 'far'\nquery = 'select * from far;'\n";
    let bench = world(&format!("{more}{CALLS}"));
    assert_eq!(
        (bench.rows("ben", "select * from busy").len(), bench.rows("ann", "select * from busy").len()),
        (0, 1)
    );
    let views = bench.run("ann", "about", json!({})).unwrap()["result"]["views"].clone();
    let has = |name: &str| views.get(name).is_some_and(Value::is_object);
    assert_eq!((has("busy"), has("far"), has("farther")), (true, false, false));
}

#[test]
fn a_pack_cannot_open_a_table_to_its_readers() {
    for query in [
        "select text from main.document",
        "select text from document",
        "select count(*) as n from main.document",
        "select count(*) as n from raw",
        "select 1 as x from items where exists (select 1 from main.document where text like '%bank%')",
        "with items as (select * from main.document) select text from items",
        "select 1) union all select text from (select text from main.document",
        "select * from temp.my_audience",
        "select sql from sqlite_master",
        "select last_insert_rowid() as n",
    ] {
        let said = refused("ours", query);
        assert!(said.contains("the view `ours`"), "{query}: {said}");
    }
}

/// The search makes a table for each audience as it goes, long after the pack was looked at.
#[test]
fn a_table_that_comes_later_stays_shut_though_a_view_has_its_name() {
    let view = "[[views]]\nid = 'words_9'\nabout = 'x'\nquery = 'select 1 as body'\n";
    let bench = world(view);
    bench.brain.store.write(|tx| {
        tx.execute_batch("create table words_9 (body text); insert into words_9 values ('the bank said no'), ('and no again')")?;
        Ok(())
    })
    .unwrap();
    for sql in ["select * from words_9", "select count(*) as body from words_9"] {
        assert_eq!(bench.rows("ben", sql), [json!({ "body": 1 })], "{sql}");
    }
    for sql in [
        "select * from main.words_9",
        "select count(*) from main.words_9",
        "select body from main.\"WORDS_9\"",
    ] {
        let said = bench.run("ben", "query", json!({ "sql": sql })).unwrap_err().to_string();
        assert!(said.contains("only the views"), "{sql}: {said}");
    }
}

#[test]
fn a_view_that_takes_a_name_or_goes_round_in_circles_is_told_at_the_start() {
    for name in ["items", "document", "item", "claim", "json_each", "my_audience", "select"] {
        let said = refused(name, "select 1 as x");
        assert!(said.contains(&format!("the view `{name}`")), "{name}: {said}");
    }
    assert!(refused("ours", "select * from ours").contains("circular"));
    assert!(refused("ours", "select 1; delete from item").contains("the view `ours`"));
    assert!(refused("ours", "select mood from items").contains("no such column: mood"));
    assert!(refused("ours", "select * from stages").contains("needs"));
    assert_eq!(refused("ours", "select 1 as x -- no more"), "nothing");
}
