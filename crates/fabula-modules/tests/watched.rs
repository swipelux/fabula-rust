//! Pages that are watched: what came and went on them, and whose they are.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::sync::{Arc, Mutex};

use bench::Bench;
use fabula_core::Stop;
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::{Value, json};

fn site(says: &Arc<Mutex<String>>) -> FakeApi {
    let says = says.clone();
    FakeApi::start(move |ask| {
        let words = if ask.path == "/fees" { says.lock().unwrap().clone() } else { "<p>Hello</p>".into() };
        Told { status: 200, headers: vec![], body: format!("<title>Fees</title>{words}") }
    })
}

fn bench(site: &FakeApi, audience: &str) -> Bench {
    Bench::new(&format!(
        "[sources.rivals]\nadapter = 'web'\naudience = '{audience}'\n[sources.rivals.config]\npages = ['{0}/home']\n\
         [sources.rivals.config.companies]\n'bank.test' = ['{0}/fees']\n",
        site.url
    ))
}

fn look(bench: &Bench) {
    bench.clock.advance(SignedDuration::from_hours(24));
    for run in bench.brain.collect("rivals", true, false, &Stop::default()).unwrap() {
        assert_eq!(run.error, None);
    }
    bench.brain.work(&Stop::default()).unwrap();
}

#[test]
fn a_page_tells_what_came_and_what_went_and_stands_with_its_company() {
    let says = Arc::new(Mutex::new("<p>Cards cost 2 euros.</p><p>Transfers are free.</p>".to_owned()));
    let site = site(&says);
    let bench = bench(&site, "everyone");
    look(&bench);
    let changes = |who: &str| {
        bench.rows(who, "select title, came, went, came_lines, went_lines from page_changes order by at")
    };
    assert!(changes("ben").is_empty(), "the first look is no change");
    *says.lock().unwrap() = "<p>Transfers are free.</p><p>Cards cost 3 euros.</p>".into();
    look(&bench);
    look(&bench);
    let change = json!({ "title": "Fees", "came": "[\"Cards cost 3 euros.\"]", "went": "[\"Cards cost 2 euros.\"]", "came_lines": 1, "went_lines": 1 });
    assert_eq!(changes("ben"), [change]);

    let brief = bench.run("ben", "brief", json!({ "days": 3 })).unwrap();
    let told = &brief["result"]["changed_pages"][0];
    assert_eq!(
        (&told["came"], &told["went"]),
        (&json!(["Cards cost 3 euros."]), &json!(["Cards cost 2 euros."])),
        "{brief}"
    );
    let of_bank = "select count(*) as n from page_changes c join entity_items e on e.item_id = c.id join entity_names n on n.entity_id = e.entity_id
                   where n.value = 'bank.test'";
    assert_eq!(bench.rows("ben", of_bank), [json!({ "n": 1 })]);
}

#[test]
fn whoever_may_not_read_the_pages_hears_of_no_change() {
    let says = Arc::new(Mutex::new("<p>One.</p>".to_owned()));
    let site = site(&says);
    let bench = bench(&site, "owners");
    look(&bench);
    *says.lock().unwrap() = "<p>Two.</p>".into();
    look(&bench);
    let count = |who: &str| bench.rows(who, "select count(*) as n from page_changes")[0]["n"].clone();
    assert_eq!((count("ann"), count("ben")), (json!(1), json!(0)));
    assert_eq!(
        bench.run("ben", "brief", json!({ "days": 3 })).unwrap()["result"]["changed_pages"],
        Value::Null
    );
}

#[test]
fn without_a_watched_page_there_is_no_such_view() {
    let bench = Bench::new("");
    assert!(bench.run("ann", "query", json!({ "sql": "select * from page_changes" })).is_err());
}
