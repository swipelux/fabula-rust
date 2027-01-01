//! Nobody reads what was not sorted yet, and what holds a private matter stays with those a rule names.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;

use bench::{Bench, said};
use fabula_core::model::Message;
use fabula_core::{Config, Error, Stop};
use serde_json::{Value, json};

const RULES: &str = "
[[visibility.rules]]
when = { source = 'calls', unsorted = true }
audience = 'owners'
[[visibility.rules]]
when = { matter = 'pay' }
audience = 'held'
[[visibility.rules]]
when = { matter = '*' }
audience = 'owners'
[models.sorter]
provider = 'scripted'
audiences = ['owners', 'everyone']
[modules.sorting]
model = 'sorter'
sources = ['calls']
[modules.sorting.matters]
hiring = 'a candidate for a job with us'
pay = 'what one of us earns'
";

/// Says what a talk holds by a word that stands in it, and nothing of one with `later`.
fn sorts(bench: &Bench) {
    bench.answer(|ask| {
        let Message::User(text) = &ask.messages[0] else { panic!() };
        let talk = text.split("===").nth(1).unwrap();
        if talk.contains("later") {
            return Ok(said(&json!({ "answers": [] })));
        }
        let holds: Vec<Value> = ["hiring", "pay", "gossip"]
            .iter()
            .filter(|one| talk.contains(**one))
            .map(|one| {
                let weight = if talk.contains(&format!("{one} in passing")) { "passing" } else { "told" };
                json!({ "matter": one, "quote": one, "weight": weight })
            })
            .collect();
        Ok(said(&json!({ "matters": holds })))
    });
}

fn titles(bench: &Bench, who: &str) -> Vec<String> {
    let rows = bench.rows(who, "select title from items where source = 'calls' order by title");
    rows.iter().map(|row| row["title"].as_str().unwrap().to_owned()).collect()
}

fn item(bench: &Bench, title: &str) -> String {
    let id = bench.brain.store.read(|db| {
        Ok(db.query_row("select item_id from document where title = ?1", [title], |row| row.get(0))?)
    });
    id.unwrap()
}

#[test]
fn a_talk_shows_to_all_only_when_it_was_sorted_and_holds_nothing_private() {
    let bench = Bench::new(RULES);
    bench.call("calls", "Terms", "Vic Reed: Our terms.");
    bench.call("calls", "Interview", "Vic Reed: The hiring of Kim.");
    bench.call("calls", "Raise", "Ben Low: My pay.");
    bench.call("calls", "Unclear", "Vic Reed: I tell you later.");
    // Before anybody looked.
    for run in bench.brain.collect("calls", false, false, &Stop::default()).unwrap() {
        assert_eq!(run.error, None);
    }
    assert!(titles(&bench, "ben").is_empty());
    sorts(&bench);
    bench.take();
    assert_eq!(titles(&bench, "ben"), ["Terms"]);
    assert_eq!(
        titles(&bench, "ann"),
        ["Interview", "Terms", "Unclear"],
        "an answer of another form sorts nothing"
    );
    let sorted = "select i.title, s.holds from sorted s join items i on i.id = s.item_id order by 1";
    assert_eq!(
        bench.rows("ann", sorted),
        [
            json!({ "title": "Interview", "holds": "[\"hiring\"]" }),
            json!({ "title": "Terms", "holds": "[]" })
        ]
    );
    assert_eq!(bench.rows("ben", sorted), [json!({ "title": "Terms", "holds": "[]" })]);
    assert!(bench.run("ben", "open", json!({ "id": item(&bench, "Interview") })).is_err());

    // More was said, and until that is sorted too nobody else reads it.
    let path = bench.folder.path().join("calls/Terms.md");
    fs::write(&path, fs::read_to_string(&path).unwrap() + "\nBen Low: And of hiring Kim.").unwrap();
    bench.answer(|_| Err(fabula_core::model::ModelError::Down("away".into())));
    bench.take();
    assert!(titles(&bench, "ben").is_empty(), "what was read of the old words says nothing of the new");
    sorts(&bench);
    bench
        .brain
        .store
        .write(|tx| {
            Ok(tx.execute("update step_state set due_at = '2000-01-01T00:00:00Z' where step = 'sort'", [])?)
        })
        .unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    assert!(titles(&bench, "ben").is_empty());
}

/// Else small talk would keep nearly every talk from those who work with it.
#[test]
fn what_only_comes_up_keeps_nothing_back() {
    let bench = Bench::new(RULES);
    bench.call("calls", "Terms", "Vic Reed: Our terms, and hiring in passing.");
    bench.call("calls", "Raise", "Ben Low: My pay, and hiring in passing.");
    sorts(&bench);
    bench.take();
    let holds = "select i.title, s.holds from sorted s join items i on i.id = s.item_id order by 1";
    assert_eq!(bench.rows("ben", holds), [json!({ "title": "Terms", "holds": "[]" })]);
    assert_eq!(titles(&bench, "ben"), ["Terms"]);
}

#[test]
fn a_long_talk_is_read_to_its_end() {
    let bench = Bench::new(&RULES.replace("sources = ['calls']", "sources = ['calls']\nmost_chars = 400"));
    let long =
        "Vic Reed: Our terms are these and those, and more of them.\n\nBen Low: Fine by us, go on.\n\n"
            .repeat(12);
    bench.call("calls", "Long", &format!("{long}Vic Reed: And now the hiring of Kim."));
    sorts(&bench);
    bench.take();
    assert!(titles(&bench, "ben").is_empty());
    assert!(bench.asked() > 2, "in several requests");
}

#[test]
fn a_model_gets_nothing_that_it_may_not_read() {
    let bench = Bench::new(&RULES.replace("audiences = ['owners', 'everyone']", "audiences = ['everyone']"));
    bench.call("calls", "Terms", "Vic Reed: Our terms.");
    sorts(&bench);
    bench.take();
    assert_eq!((bench.asked(), titles(&bench, "ben").len(), titles(&bench, "ann").len()), (0, 0, 1));
}

#[test]
fn a_persons_word_stands_and_only_a_person_opens() {
    let bench = Bench::new(&format!("{RULES}[agents.scribe]\nacts_for = 'ann'\n"));
    bench.call("calls", "Terms", "Vic Reed: Our terms.");
    bench.call("calls", "Interview", "Vic Reed: The hiring of Kim.");
    sorts(&bench);
    bench.take();
    let (terms, interview) = (item(&bench, "Terms"), item(&bench, "Interview"));
    let sort =
        |who: &str, id: &str, holds: Value| bench.run(who, "sort", json!({ "id": id, "holds": holds }));
    assert!(sort("ben", &interview, json!([])).is_err(), "ben does not know of it");
    assert!(sort("scribe", &interview, json!([])).unwrap_err().to_string().contains("only a person"));
    assert!(sort("ann", &interview, json!(["gossip"])).is_err());
    sort("ann", &interview, json!([])).unwrap();
    assert_eq!(titles(&bench, "ben"), ["Interview", "Terms"]);
    // Whoever reads it may keep it back, and it stays so when more is said and a model finds nothing in it.
    sort("scribe", &terms, json!(["hiring"])).unwrap();
    assert_eq!(titles(&bench, "ben"), ["Interview"]);
    for name in ["Terms", "Interview"] {
        let path = bench.folder.path().join(format!("calls/{name}.md"));
        fs::write(&path, fs::read_to_string(&path).unwrap() + "\nBen Low: Fine.").unwrap();
    }
    bench.take();
    assert!(titles(&bench, "ben").is_empty(), "that an interview held nothing was said of the words it had");
    assert_eq!(titles(&bench, "ann"), ["Interview", "Terms"]);
}

#[test]
fn a_config_that_would_keep_nothing_back_is_a_mistake() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["calls", "board"] {
        fs::create_dir(folder.path().join(name)).unwrap();
    }
    let model = Bench::new("").model;
    let refused = |config: &str| -> Error {
        let config = Config::parse(&format!("{}\n{config}", bench::CONFIG), folder.path()).unwrap();
        fabula_core::Brain::open(config, &bench::modules(&model), fabula_core::Clock::default())
            .map(|_| ())
            .unwrap_err()
    };
    let off = RULES.split("[modules.sorting]").next().unwrap();
    for (config, why) in [
        (off.to_owned(), "nothing sorts them"),
        (RULES.replace("matter = 'pay'", "matter = 'wages'"), "`wages`"),
        (RULES.replace("sources = ['calls']", "sources = ['phone']"), "no source `phone`"),
        (
            RULES.replace("source = 'calls', unsorted = true", "source = 'calls', matter = 'hiring'"),
            "not sorted yet",
        ),
    ] {
        let said = refused(&config).to_string();
        assert!(said.contains(why), "{why}: {said}");
    }
}

/// Beside a hundred thousand records a few hundred talks would else wait for hours.
#[test]
fn a_new_step_passes_over_at_once_what_is_not_for_it() {
    let bench = Bench::new("");
    bench.call("calls", "Terms", "Vic Reed: Our terms.");
    bench.call("board", "Sale", "Vic Reed: We want to buy.");
    let record = json!({ "kind": "record", "channel": "crm", "title": "Fund" });
    fs::write(bench.folder.path().join("calls/fund.json"), record.to_string()).unwrap();
    bench.take();
    let bench = bench.restart(RULES);
    let state = |title: &str| -> (String, Option<String>) {
        let sql = "select s.state, s.why from step_state s join document d on d.item_id = s.item_id where s.step = 'sort' and d.title = ?1";
        bench
            .brain
            .store
            .read(|db| Ok(db.query_row(sql, [title], |row| Ok((row.get(0)?, row.get(1)?)))?))
            .unwrap()
    };
    assert_eq!(
        state("Sale"),
        ("skipped".into(), Some("it has nothing to do with these".into())),
        "before any work was done"
    );
    assert_eq!(state("Terms").0, "waiting");
    sorts(&bench);
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!(titles(&bench, "ben"), ["Fund", "Terms"]);

    bench.call("board", "Later", "Vic Reed: We want more.");
    bench.take();
    let asked = "select count(*) from step_state s join document d on d.item_id = s.item_id where s.step = 'sort' and d.title = 'Later'";
    let asked: i64 = bench.brain.store.read(|db| Ok(db.query_row(asked, [], |row| row.get(0))?)).unwrap();
    assert_eq!(asked, 0, "nor is one that comes later put into its queue");
}
