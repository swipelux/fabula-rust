//! The modules together, on a real database, with a model that says what a test tells it.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;
use std::sync::{Arc, Mutex};

use bench::{Answers, Bench, CONFIG, Scripted, modules, one, said};
use fabula_core::model::{Ask, Message, ModelError, Reply, ToolCall};
use fabula_core::{Brain, Clock, Config, Result, Stop};
use jiff::SignedDuration;
use serde_json::{Value, json};
use tempfile::TempDir;

const READ: &str = "[modules]\nreading = true\n";

#[test]
fn search_finds_other_forms_and_shows_only_what_one_may_read() {
    let bench = Bench::new("");
    bench.call("calls", "intro", "Vic: We need two invoices a month.\nBen: Fine.");
    bench.call("board", "secret", "Vic: The invoice for the sale of Acme is ready.");
    bench.take();
    let titles = |who: &str| -> Vec<Value> {
        let found = bench.run(who, "search", json!({ "words": "invoice" })).unwrap();
        found["result"].as_array().unwrap().iter().map(|hit| hit["title"].clone()).collect()
    };
    assert_eq!(titles("ben"), ["intro"]);
    assert_eq!(titles("ann").len(), 2);
    let theirs =
        bench.run("ben", "search", json!({ "words": "fine", "side": "us", "entity": bench.fund() })).unwrap();
    assert_eq!(theirs["result"].as_array().unwrap().len(), 1);
}

#[test]
fn who_took_part_in_some_items_is_told_of_those_one_may_read() {
    let bench = Bench::new("[modules]\nlabels = { list = { customer = ['domain:fund.test'] } }");
    bench.call("calls", "intro", "Vic: We need two invoices a month.");
    bench.call("board", "secret", "Vic: The sale of Acme is ready.");
    bench.take();
    let items = |title: &str| json!({ "items": [bench.rows("ann", &format!("select id from items where title = '{title}'"))[0]["id"]] });
    let found = |who: &str, title: &str| {
        let found = bench.run(who, "find", items(title)).unwrap()["result"]["entities"].clone();
        found
            .as_array()
            .unwrap()
            .iter()
            .map(|one| (one["id"].clone(), one["labels"].clone()))
            .collect::<Vec<_>>()
    };
    let fund = vec![(json!(bench.fund()), json!(["customer"]))];
    assert_eq!((found("ben", "intro"), found("ann", "secret")), (fund.clone(), fund));
    assert_eq!(found("ben", "secret"), []);
    // The names too are of the items one may read, and an address is told to nobody.
    let seen = |who: &str| bench.rows(who, "select distinct item_id from names_seen").len();
    assert_eq!((seen("ben"), seen("ann")), (1, 2));
    assert!(bench.rows("ann", "select value from names_seen where value like '%@%'").is_empty());
    assert!(bench.run("ben", "find", json!({})).is_err());
}

/// SQLite alone knows only that `A` is `a`.
#[test]
fn a_name_in_another_script_is_found_however_it_is_written() {
    let bench = Bench::new("");
    let talk = "---\ntitle: Знакомство\nparticipants: Ben Low <ben@acme.test>, Иван Петров <ivan@fund.test>\n---\nИван Петров: Нам нужны евро.";
    fs::write(bench.folder.path().join("calls").join("one.md"), talk).unwrap();
    bench.take();
    for name in ["Иван", "иван петров", "ПЕТРОВ"] {
        let found = bench.run("ben", "find", json!({ "name": name })).unwrap();
        assert_eq!(found["result"]["entities"][0]["name"], "Иван Петров", "{name}: {found}");
    }
    let found = bench.run("ben", "find", json!({ "name": "знакомство" })).unwrap();
    assert_eq!(found["result"]["items"][0]["title"], "Знакомство", "{found}");
    let same = "select lower('ÄB') as low, upper('äb') as up, lower(null) as empty, lower(5) as number, lower(1.0) as part";
    assert_eq!(
        bench.rows("ben", same),
        [json!({ "low": "äb", "up": "ÄB", "empty": null, "number": "5", "part": "1.0" })]
    );
}

#[test]
fn the_companies_one_talks_with_come_with_the_last_talk_first() {
    let bench = Bench::new("[modules]\nlabels = { list = { customer = ['domain:lake.test'] } }");
    let talk = |folder: &str, name: &str, day: &str, who: &str, us: &str| {
        let head = format!("---\ntitle: {name}\ndate: 2026-01-{day}\nparticipants: {us}, {who}\n---\n");
        fs::write(bench.folder.path().join(folder).join(format!("{name}.md")), format!("{head}Hello."))
            .unwrap();
    };
    let ben = "Ben Low <ben@acme.test>";
    talk("calls", "first", "01", "Vic Reed <vic@fund.test>", ben);
    talk("calls", "second", "02", "Vic Reed <vic@fund.test>", ben);
    talk("calls", "lake", "03", "Lee <lee@lake.test>", ben);
    // Ahead of now, of colleagues alone, and what Ben may not know of.
    talk("calls", "ahead", "09", "Vic Reed <vic@fund.test>", ben);
    talk("calls", "ours", "04", "Ann <ann@acme.test>", ben);
    talk("board", "secret", "04", "Max <max@buyer.test>", "Ann <ann@acme.test>");
    // One that only wrote to us, and got no answer.
    let mail = json!({ "kind": "conversation", "channel": "mail", "title": "Buy now", "at": "2026-01-04T00:00:00Z",
                       "parties": [{ "name": "Eve", "keys": [{ "kind": "email", "value": "eve@shop.test" }], "role": "author" },
                                   { "name": "Ben Low", "keys": [{ "kind": "email", "value": "ben@acme.test" }], "role": "to" }],
                       "segments": [{ "speaker": 0, "text": "A lens for you." }] });
    fs::write(bench.folder.path().join("calls/shop.json"), mail.to_string()).unwrap();
    // One of hundreds whom Ben wrote to on LinkedIn, who never answered.
    let mut outreach = mail.clone();
    outreach["channel"] = json!("linkedin");
    outreach["parties"][1]["role"] = json!("sender");
    outreach["segments"][0]["speaker"] = json!(1);
    fs::write(bench.folder.path().join("calls/outreach.json"), outreach.to_string()).unwrap();
    bench.take();
    let hidden = bench.rows("ann", "select id from items where title = 'secret'")[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let named = format!("select entity_id from entity_items where item_id = '{hidden}'");
    assert_eq!((bench.rows("ben", &named).len(), bench.rows("ann", &named).is_empty()), (0, false));
    let list = |who: &str, ask: Value| bench.run(who, "companies", ask).unwrap();
    let domains = |answer: &Value| -> Vec<String> {
        let rows = answer["result"]["companies"].as_array().unwrap().clone();
        rows.iter().map(|one| one["domains"][0].as_str().unwrap().to_owned()).collect()
    };
    let all = list("ben", json!({}));
    assert_eq!(domains(&all), ["lake.test", "fund.test"]);
    let fund = &all["result"]["companies"][1];
    assert_eq!((&fund["talks"], &fund["last_title"]), (&json!(2), &json!("second")));
    assert_eq!(
        (&fund["last_at"], &fund["next_at"]),
        (&json!("2026-01-02T00:00:00Z"), &json!("2026-01-09T00:00:00Z"))
    );
    assert_eq!(domains(&list("ann", json!({}))), ["buyer.test", "lake.test", "fund.test"]);
    assert_eq!(domains(&list("ben", json!({ "order": "most" }))), ["fund.test", "lake.test"]);
    assert_eq!(domains(&list("ben", json!({ "order": "name" }))), ["fund.test", "lake.test"]);
    assert_eq!(domains(&list("ben", json!({ "label": "customer" }))), ["lake.test"]);

    let part = list("ben", json!({ "limit": 1 }));
    assert_eq!((domains(&part), &part["result"]["of"]), (vec!["lake.test".to_owned()], &json!(2)));
    assert!(part["notes"][0].as_str().unwrap().contains("go on with from = 1"));
    assert_eq!(domains(&list("ben", json!({ "from": 1 }))), ["fund.test"]);
}

#[test]
fn a_company_opens_with_what_was_and_what_is_ahead_apart_and_its_people_by_name() {
    let bench = Bench::new("");
    let call = |name: &str, day: &str, who: &str| {
        let head = format!(
            "---\ntitle: {name}\ndate: 2026-01-{day}\nparticipants: Ben Low <ben@acme.test>, {who}\n---\n"
        );
        fs::write(bench.folder.path().join(format!("calls/{name}.md")), format!("{head}Hello.")).unwrap();
    };
    call("known", "02", "Vic Reed <vic@fund.test>, <max@fund.test>");
    call("bare", "03", "<vic@fund.test>");
    bench.take();
    let fund = bench.run("ben", "open", json!({ "id": bench.fund() })).unwrap()["result"].clone();
    let titles = |name: &str| -> Vec<Value> {
        fund[name].as_array().unwrap().iter().map(|one| one["title"].clone()).collect()
    };
    assert_eq!(titles("latest_items"), ["bare", "known"]);
    assert!(titles("coming_up").is_empty() && titles("records").is_empty());
    let people: Vec<_> = fund["people"].as_array().unwrap().iter().map(|one| one["name"].clone()).collect();
    assert_eq!(people, ["Vic Reed", "no name"]);
    // The second call gives only his address. He is known by name from the first.
    let bare = fund["latest_items"][0]["id"].clone();
    let parties = bench.run("ben", "open", json!({ "id": bare })).unwrap()["result"]["parties"].clone();
    assert_eq!((&parties[1]["name"], parties[1]["organisation"].is_string()), (&json!("Vic Reed"), true));
}

#[test]
fn nothing_of_a_very_long_text_is_left_out_in_silence() {
    let bench = Bench::new("");
    let talk: Vec<String> =
        (0..1_300).map(|n| format!("{}: Line {n}.", if n % 2 == 0 { "Vic" } else { "Ben" })).collect();
    bench.call("calls", "long", &talk.join("\n"));
    bench.take();
    let id = bench.rows("ben", "select id from items")[0]["id"].clone();
    let open = |more: Value| {
        let mut ask = json!({ "id": id });
        ask.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        bench.run("ben", "open", ask).unwrap()
    };
    let first = open(json!({}));
    assert_eq!(
        (&first["result"]["lines_held"], first["result"]["lines"].as_array().unwrap().len()),
        (&json!(1300), 60)
    );
    assert_eq!(first["notes"][0], "lines 0 to 60 of 1300; go on with from = 60");
    let last = open(json!({ "from": 1_000, "lines": 500 }));
    assert_eq!(last["result"]["lines"][299]["text"], "Line 1299.");
    assert_eq!(last.get("notes"), None);
}

#[test]
fn a_company_gives_its_older_items_when_asked_for_them() {
    let bench = Bench::new("");
    for n in 0..45 {
        bench.call("calls", &format!("call{n}"), "Vic: Hello.");
    }
    bench.take();
    let fund = bench.fund();
    let mut seen = std::collections::BTreeSet::new();
    for from in [0, 20, 40] {
        let answer = bench.run("ben", "open", json!({ "id": fund, "from": from })).unwrap()["result"].clone();
        assert_eq!(answer["latest_items_held"], 45);
        seen.extend(answer["latest_items"].as_array().unwrap().iter().map(|one| one["id"].to_string()));
    }
    assert_eq!(seen.len(), 45);
}

#[test]
fn a_hidden_text_does_not_move_the_order_of_what_is_seen() {
    let talk = |bench: &Bench| {
        bench.call("calls", "a", "Vic: The lens and the lens and the mirror.");
        bench.call("calls", "bb", "Vic: The mirror and the mirror and the lens.");
    };
    let order = |bench: &Bench| {
        let found = bench.run("ben", "search", json!({ "words": "lens mirror" })).unwrap();
        found["result"].as_array().unwrap().iter().map(|hit| hit["title"].clone()).collect::<Vec<_>>()
    };
    let without = Bench::new("");
    talk(&without);
    without.take();
    let with = Bench::new("");
    talk(&with);
    for place in 0..12 {
        with.call("board", &format!("hidden{place}"), "Vic: lens lens lens lens.");
    }
    with.take();
    assert_eq!(order(&without), order(&with));
}

#[test]
fn a_text_that_gets_another_audience_is_found_by_the_new_readers_only() {
    let bench = Bench::new("");
    bench.call("calls", "intro", "Vic: We love your telescopes.");
    bench.take();
    let rule = "[[visibility.rules]]\nwhen = { source = 'calls' }\naudience = 'owners'\n";
    let bench = bench.restart(rule);
    let hits = |who: &str| {
        bench.run(who, "search", json!({ "words": "telescope" })).unwrap()["result"].as_array().unwrap().len()
    };
    assert_eq!(hits("ben"), 0, "from the first answer on, before any step ran");
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!((hits("ben"), hits("ann")), (0, 1));
}

#[test]
fn an_answer_is_kept_with_the_sources_own_words_and_a_made_up_quote_is_not() {
    let bench = Bench::new(READ);
    bench.call("calls", "intro", "Vic: We need a big telescope by May.\nBen: You are happy with us, I hope.");
    bench.answer(|_| {
        Ok(said(&json!({ "answers": [
            one("wants", "A big telescope by May", "we need a big telescope"),
            one("next_step", "Ben sends an offer", "I will send you an offer"),
            one("mood", "happy", "You are happy with us")
        ] })))
    });
    bench.take();
    let claims = bench.rows("ben", "select topic, value, side, entity_id from claims");
    assert_eq!(claims.len(), 1);
    assert_eq!((claims[0]["topic"].as_str(), claims[0]["side"].as_str()), (Some("wants"), Some("them")));
    assert_eq!(claims[0]["entity_id"], bench.fund());
    assert_eq!(bench.rows("ben", "select quote from evidence")[0]["quote"], "We need a big telescope");
    let why = bench.rows("ben", "select question, state, why from readings order by question");
    let states: Vec<_> =
        why.iter().map(|row| (row["question"].as_str().unwrap(), row["state"].as_str().unwrap())).collect();
    assert_eq!(
        states,
        [("mood", "refused"), ("next_step", "refused"), ("open_question", "not_said"), ("wants", "answered")]
    );
    assert_eq!(why[0]["why"], "the quote is the other side's");
}

#[test]
fn what_a_model_may_not_read_is_never_sent_to_it() {
    let bench = Bench::new(READ);
    bench.call("board", "secret", "Vic: We want to buy Acme.");
    bench.take();
    assert_eq!(bench.asked(), 0);
    let bench = bench.restart("[modules]\nreading = true\n[models.other]\nprovider = 'scripted'");
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!(bench.asked(), 0);
}

#[test]
fn a_text_is_read_once_and_again_when_a_question_changes() {
    let bench = Bench::new(READ);
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    bench.take();
    bench.take();
    assert_eq!(bench.asked(), 1);
    let bench = bench.restart(READ);
    bench.take();
    assert_eq!(bench.asked(), 1, "a start alone changes nothing");
    fs::create_dir_all(bench.folder.path().join("packs/base")).unwrap();
    let question = "[[questions]]\nid = 'wants'\nask = 'What do they need?'";
    fs::write(bench.folder.path().join("packs/base/a.toml"), question).unwrap();
    let bench = bench.restart(READ);
    bench.take();
    assert_eq!(bench.asked(), 2);
}

#[test]
fn what_no_question_is_for_is_passed_over_at_the_start_until_one_is() {
    let bench = Bench::new("");
    for channel in ["crm", "shop"] {
        let record = json!({ "kind": "record", "channel": channel, "title": channel });
        fs::write(bench.folder.path().join(format!("calls/{channel}.json")), record.to_string()).unwrap();
    }
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    bench.take();
    let waiting = |bench: &Bench| -> Vec<String> {
        let sql = "select d.title from step_state s join document d on d.item_id = s.item_id where s.step = 'read' and s.state = 'waiting' order by 1";
        bench
            .brain
            .store
            .read(|db| Ok(db.prepare(sql)?.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?))
            .unwrap()
    };
    let bench = bench.restart(READ);
    assert_eq!(waiting(&bench), ["intro"]);
    fs::create_dir_all(bench.folder.path().join("packs/base")).unwrap();
    let question = "[[questions]]\nid = 'size'\nask = 'How big are they?'\nchannels = ['crm']";
    fs::write(bench.folder.path().join("packs/base/a.toml"), question).unwrap();
    let bench = bench.restart(READ);
    assert!(waiting(&bench).contains(&"crm".to_owned()), "{:?}", waiting(&bench));
    assert!(!waiting(&bench).contains(&"shop".to_owned()));
}

#[test]
fn an_answer_that_is_cut_or_broken_is_a_failure_not_silence() {
    let bench = Bench::new(READ);
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    bench.answer(|_| Ok(Reply { text: "{\"answers\": [".into(), cut: true, ..Reply::default() }));
    bench.take();
    assert!(bench.rows("ben", "select * from readings").is_empty());
    let state = "select state from step_state where step = 'read'";
    let state = |bench: &Bench| -> String {
        bench.brain.store.read(|db| Ok(db.query_row(state, [], |row| row.get(0))?)).unwrap()
    };
    assert_eq!(state(&bench), "failed");
    for _ in 0..3 {
        bench.clock.advance(SignedDuration::from_mins(30));
        bench.take();
    }
    assert_eq!((state(&bench).as_str(), bench.asked()), ("stuck", 3));
}

#[test]
fn a_model_that_is_down_or_spent_costs_the_item_no_try() {
    let bench = Bench::new(READ);
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    bench.answer(|_| Err(ModelError::Down("busy".into())));
    for _ in 0..5 {
        bench.take();
        bench.clock.advance(SignedDuration::from_mins(30));
    }
    bench.answer(|_| Ok(said(&json!({ "answers": [one("wants", "A telescope", "need a big telescope")] }))));
    bench.take();
    assert_eq!(bench.rows("ben", "select * from claims").len(), 1);
}

#[test]
fn a_model_that_does_not_answer_is_told_and_what_waits_goes_on_when_it_is_put_right() {
    let bench = Bench::new(READ);
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    bench.answer(|_| Err(ModelError::Down("busy".into())));
    bench.take();
    let troubles = || fabula_core::status::Status::of(&bench.brain).unwrap().troubles.len();
    assert_eq!(troubles(), 0, "once can happen");
    bench.clock.advance(SignedDuration::from_mins(3));
    assert_eq!(troubles(), 1, "everything for it rests, so there is no second call to see");
    bench.answer(|_| Ok(said(&json!({ "answers": [] }))));
    bench.take();
    assert_eq!(bench.asked(), 1, "it still rests");
    bench.brain.engine().retry("read").unwrap();
    bench.take();
    assert_eq!((bench.asked(), troubles()), (2, 0));
}

#[test]
fn what_a_model_read_falls_at_once_when_the_words_turn_out_to_be_ours() {
    let bench = Bench::new(READ);
    // Max is of the same company and stays with it, so that the call is about it as before.
    let who = "Ben Low <ben@acme.test>, Vic Reed <vic@fund.test>, Max Ort <max@fund.test>";
    let text = format!(
        "---\ntitle: intro\ndate: 2026-01-02\nparticipants: {who}\n---\nVic: We need a big telescope.\nMax: Yes."
    );
    fs::write(bench.folder.path().join("calls/intro.md"), text).unwrap();
    bench.answer(reader_and_writer);
    bench.take();
    assert_eq!(bench.rows("ben", "select id from claims").len(), 1);
    // Vic is a colleague now, and no model answers.
    let bench = bench.restart(&format!("{READ}[people.vic]\nemail = 'vic@fund.test'\n"));
    bench.answer(|_| Err(ModelError::Down("busy".into())));
    bench.take();
    assert!(bench.rows("ben", "select id from claims").is_empty());
}

#[test]
fn a_model_that_is_down_is_asked_once_not_once_for_each_text() {
    let bench = Bench::new(READ);
    for place in 0..5 {
        bench.call("calls", &format!("call{place}"), "Vic: We need a big telescope.");
    }
    bench.answer(|_| Err(ModelError::Down("busy".into())));
    bench.take();
    bench.take();
    assert_eq!(bench.asked(), 1);
    bench.clock.advance(SignedDuration::from_mins(6));
    bench.answer(|_| Ok(said(&json!({ "answers": [] }))));
    bench.take();
    assert_eq!(bench.asked(), 6);
}

#[test]
fn the_newest_talk_is_read_first() {
    let bench = Bench::new(READ);
    // The day is from the name's length: 1, 4, 2 January.
    for name in ["aaaa", "bbb", "ccccc"] {
        bench.call("calls", name, &format!("Vic: We need {name}."));
    }
    bench.take();
    let asked = bench.model.asked.lock().unwrap();
    let texts = asked.iter().map(|ask| format!("{:?}", ask.messages[0]));
    let order: Vec<&str> = texts
        .map(|text| {
            ["aaaa", "bbb", "ccccc"].into_iter().find(|name| text.contains(&format!("need {name}."))).unwrap()
        })
        .collect();
    assert_eq!(order, ["bbb", "ccccc", "aaaa"]);
}

#[test]
fn the_budget_of_a_day_is_kept() {
    let folder = Bench::new(READ);
    for place in 0..4 {
        folder.call("calls", &format!("call{place}"), "Vic: We need a big telescope.");
    }
    let config = CONFIG.replace("provider = \"scripted\"", "provider = \"scripted\"\ncalls_per_day = 3");
    let config = Config::parse(&format!("{config}\n{READ}"), folder.folder.path()).unwrap();
    let Bench { brain, model, clock, folder } = folder;
    drop(brain);
    let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
    let bench = Bench { brain, model, clock, folder };
    bench.take();
    assert_eq!(bench.asked(), 3);
    bench.clock.advance(SignedDuration::from_hours(24));
    bench.take();
    assert_eq!(bench.asked(), 4);
}

const PAGES: &str = "[modules]\nreading = true\npages = { model = 'reader', least_claims = 1 }\n";

fn write_pages(bench: &Bench) -> String {
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == "pages").unwrap().clone();
    bench.brain.run_job(&*job, &Stop::default()).unwrap()
}

/// Reads every call as a wish, and writes one line per claim, one that cites nothing and one with a number of its own.
fn reader_and_writer(ask: &Ask) -> Result<Reply, ModelError> {
    let Message::User(text) = &ask.messages[0] else { panic!("the first message is a user's") };
    if ask.system.contains("You write a page") {
        let ids = text
            .lines()
            .filter_map(|line| line.split(" | ").next())
            .filter(|word| word.starts_with("claim_"));
        let mut lines: Vec<Value> =
            ids.map(|id| json!({ "section": "Where we stand", "text": format!("They want it, says {}.", text.lines().find(|l| l.starts_with(id)).unwrap().split(" | ").nth(3).unwrap()), "cites": [id] })).collect();
        let first = lines[0]["cites"].clone();
        lines.push(json!({ "section": "Worth knowing", "text": "They are lovely.", "cites": [] }));
        lines.push(json!({ "section": "Worth knowing", "text": "They want 77 of them.", "cites": first }));
        return Ok(said(&json!({ "lines": lines })));
    }
    let wish = if text.contains("a big telescope") { "need a big telescope" } else { "need a small lens" };
    Ok(said(&json!({ "answers": [one("wants", wish, wish)] })))
}

#[test]
fn a_page_keeps_only_lines_that_rest_on_something_and_loses_them_with_their_source() {
    let bench = Bench::new(PAGES);
    bench.call("calls", "one", "Vic: We need a big telescope.");
    bench.call("calls", "three", "Vic: We need a small lens.");
    bench.answer(reader_and_writer);
    bench.take();
    assert_eq!(write_pages(&bench), "1 written, 0 unchanged, 0 failed");
    let fund = bench.fund();
    let lines = |bench: &Bench| {
        let page = bench.run("ben", "page", json!({ "entity": fund })).unwrap();
        let sections = page["result"]["sections"].as_array().unwrap().clone();
        sections.iter().flat_map(|one| one["lines"].as_array().unwrap().clone()).collect::<Vec<_>>()
    };
    assert_eq!(lines(&bench).len(), 2);
    assert_eq!(write_pages(&bench), "0 written, 1 unchanged, 0 failed");

    fs::remove_file(bench.folder.path().join("calls/one.md")).unwrap();
    bench.brain.collect("calls", false, false, &Stop::default()).unwrap();
    // The line about the lens is right still, but its writer had seen the telescope too.
    assert!(lines(&bench).is_empty(), "gone with its source, though the page was not written again");
    bench.clock.advance(SignedDuration::from_hours(1));
    assert_eq!(write_pages(&bench), "1 written, 0 unchanged, 0 failed");
    let left = lines(&bench);
    assert_eq!(left.len(), 1);
    assert!(left[0]["text"].as_str().unwrap().contains("lens"));
}

#[test]
fn a_persons_word_stands_over_a_reading_and_can_be_taken_back() {
    let bench = Bench::new(READ);
    bench.call("calls", "intro", "Vic: We are quite happy with you.");
    bench.answer(|_| Ok(said(&json!({ "answers": [one("mood", "happy", "quite happy with you")] }))));
    bench.take();
    let fund = bench.fund();
    let mood = || bench.rows("ben", "select value from facts where topic = 'mood'")[0]["value"].clone();
    assert_eq!(mood(), "\"happy\"");
    let ask =
        json!({ "entity": fund, "topic": "mood", "value": "unhappy", "why": "He told me after the call." });
    let id = bench.run("ann", "correct", ask).unwrap()["result"]["id"].clone();
    assert_eq!(mood(), "\"unhappy\"");
    assert!(bench.run("ben", "retract", json!({ "id": id, "why": "no" })).is_err(), "only its author");
    bench.run("ann", "retract", json!({ "id": id, "why": "I mixed them up" })).unwrap();
    assert_eq!(mood(), "\"happy\"");
}

#[test]
fn what_is_told_rests_on_what_it_cites_and_cannot_cite_what_one_may_not_see() {
    let bench = Bench::new("");
    bench.call("board", "secret", "Vic: We want to buy Acme.");
    bench.call("calls", "intro", "Vic: Hello there, Ben.");
    bench.take();
    let item = |who: &str, title: &str| {
        bench.rows(who, &format!("select id from items where title = '{title}'"))[0]["id"].clone()
    };
    let (secret, intro) = (item("ann", "secret"), item("ann", "intro"));
    let refused = bench
        .run("ben", "tell", json!({ "text": "They want us.", "about": [secret] }))
        .unwrap_err()
        .to_string();
    let unknown =
        bench.run("ben", "open", json!({ "id": "item_000000000000000000000000" })).unwrap_err().to_string();
    assert_eq!(
        refused.replace(secret.as_str().unwrap(), "X"),
        unknown.replace("item_000000000000000000000000", "X")
    );
    bench
        .run("ann", "tell", json!({ "text": "They want us.", "about": [secret], "audience": "owners" }))
        .unwrap();
    bench.run("ann", "tell", json!({ "text": "Be kind to Vic.", "about": [intro] })).unwrap();
    let texts = |who: &str| bench.rows(who, "select value from claims where kind = 'decided'").len();
    assert_eq!((texts("ann"), texts("ben")), (2, 1));
    assert!(bench.run("ben", "tell", json!({ "text": "x", "audience": "owners" })).is_err());
}

#[test]
fn nobody_learns_of_a_company_from_what_is_told_about_it() {
    let bench = Bench::new("");
    bench.call("board", "secret", "Vic: We want to buy Acme.");
    bench.take();
    let fund = bench.fund();
    let word = |audience: &str| {
        let ask = json!({ "entity": fund, "topic": "offer", "value": "four million", "why": "He said so.", "audience": audience });
        bench.run("ann", "correct", ask)
    };
    assert!(word("everyone").unwrap_err().to_string().contains("`everyone` may not read"));
    assert!(bench.run("ann", "tell", json!({ "text": "They want us.", "about": [fund] })).is_err());
    word("owners").unwrap();
    assert!(bench.rows("ben", "select * from claims").is_empty());
    assert_eq!(bench.rows("ann", "select * from claims").len(), 1);
}

#[test]
fn a_listed_company_is_labelled_and_its_calls_move_to_whom_the_rule_says() {
    let labels = "[modules.labels]\nlist = { investor = ['domain:fund.test'] }\n\
                  [[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";
    let bench = Bench::new(labels);
    bench.call("calls", "intro", "Vic: Hello there, Ben.");
    bench.take();
    assert!(bench.rows("ben", "select * from items").is_empty());
    assert_eq!(bench.rows("ann", "select label from labels")[0]["label"], "investor");
    let bench = bench.restart("");
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!(bench.rows("ben", "select * from items").len(), 1);
    assert!(bench.rows("ann", "select * from labels").is_empty());
}

#[test]
fn a_task_is_held_by_one_until_their_claim_runs_out() {
    let bench = Bench::new("[modules]\ntasks = true\n");
    let id = |answer: Value| answer["result"]["id"].as_str().unwrap().to_owned();
    let first = id(bench.run("ann", "tasks", json!({ "do": "add", "title": "Call Vic" })).unwrap());
    let second =
        id(bench.run("ann", "tasks", json!({ "do": "add", "title": "Send it", "after": [first] })).unwrap());
    let ready =
        || bench.run("helper", "tasks", json!({ "do": "list" })).unwrap()["result"].as_array().unwrap().len();
    assert_eq!(ready(), 1);
    assert!(
        bench
            .run("helper", "tasks", json!({ "do": "claim", "id": second }))
            .unwrap_err()
            .to_string()
            .contains("waits")
    );
    bench.run("helper", "tasks", json!({ "do": "claim", "id": first })).unwrap();
    assert!(
        bench
            .run("ben", "tasks", json!({ "do": "claim", "id": first }))
            .unwrap_err()
            .to_string()
            .contains("helper holds it")
    );
    bench.clock.advance(SignedDuration::from_hours(3));
    assert_eq!(ready(), 1, "the claim ran out");
    bench.run("ben", "tasks", json!({ "do": "claim", "id": first })).unwrap();
    bench.run("ben", "tasks", json!({ "do": "done", "id": first, "note": "He is in." })).unwrap();
    bench.run("ben", "tasks", json!({ "do": "claim", "id": second })).unwrap();
}

#[test]
fn what_was_read_is_not_paid_for_again_when_only_the_config_or_the_program_changed() {
    let bench = Bench::new(READ);
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    bench.answer(reader_and_writer);
    bench.take();
    assert_eq!((bench.asked(), bench.rows("ben", "select id from claims").len()), (1, 1));
    // Whoever joins may be someone who took part, so every item is looked at again. This one is as it was.
    let bench = bench.restart(&format!("{READ}[people.cat]\nemail = 'cat@acme.test'\n"));
    bench.take();
    let parsed = "select count(*) from step_state where step = 'parse' and state = 'done' and made_with = (
                      select made_with from step_state where step = 'parse' order by at desc limit 1)";
    let anew: i64 = bench.brain.store.read(|db| Ok(db.query_row(parsed, [], |row| row.get(0))?)).unwrap();
    assert_eq!((anew, bench.asked()), (1, 1));
    // When it turns out that the other side is one of us, the words are not theirs any more.
    let bench = bench.restart(&format!("{READ}[people.vic]\nemail = 'vic@fund.test'\n"));
    bench.take();
    let state = "select state from step_state where step = 'read'";
    let state: String = bench.brain.store.read(|db| Ok(db.query_row(state, [], |row| row.get(0))?)).unwrap();
    assert!(state == "skipped" || bench.asked() == 2, "{state}, asked {}", bench.asked());
}

#[test]
fn a_question_is_looked_up_with_the_askers_rights_less_what_the_model_may_not_see() {
    let bench = Bench::new("[modules]\nask = { model = 'reader' }\n");
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    bench.call("board", "secret", "Vic: We want to buy Acme and its telescope.");
    bench.take();
    bench.answer(|ask| {
        if let Some(Message::Tool { text, .. }) = ask.messages.last() {
            assert!(!text.contains("buy Acme"), "{text}");
            let found: Value = serde_json::from_str(text).unwrap();
            let id = found["result"][0]["item_id"].as_str().unwrap().to_owned();
            let text = format!("A big telescope [{id}] and a boat [item_000000000000000000000000].");
            return Ok(Reply { text, ..Reply::default() });
        }
        assert!(ask.tools.iter().all(|tool| tool.name != "tell" && tool.name != "ask"));
        let call =
            ToolCall { id: "1".into(), name: "search".into(), arguments: json!({ "words": "telescope" }) };
        Ok(Reply { calls: vec![call], ..Reply::default() })
    });
    let answer = bench.run("ann", "ask", json!({ "question": "What does Fund need?" })).unwrap();
    assert_eq!(answer["result"]["sources"].as_array().unwrap().len(), 1);
    let notes = answer["notes"].to_string();
    assert!(
        notes.contains("item_000000000000000000000000") && notes.contains("not shown to the model"),
        "{notes}"
    );
}

#[test]
fn a_model_is_not_told_what_broke_in_a_lookup() {
    let bench = Bench::new("[modules]\nask = { model = 'reader' }\n");
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    bench.take();
    // Something else stands where the index was.
    let index = "select name from sqlite_schema where name like 'words_%' and sql like 'create virtual%'";
    let index: String = bench.brain.store.read(|db| Ok(db.query_row(index, [], |row| row.get(0))?)).unwrap();
    let damage = format!("drop table {index}; create table {index} (broken text)");
    bench.brain.store.write(|tx| Ok(tx.execute_batch(&damage)?)).unwrap();
    let broke = bench.run("ann", "search", json!({ "words": "telescope" })).unwrap_err().to_string();
    assert!(broke.contains("words_"), "{broke}");
    bench.answer(|ask| {
        let Some(Message::Tool { text, .. }) = ask.messages.last() else {
            let arguments = json!({ "words": "telescope" });
            let calls = vec![ToolCall { id: "1".into(), name: "search".into(), arguments }];
            return Ok(Reply { calls, ..Reply::default() });
        };
        Ok(Reply { text: text.clone(), ..Reply::default() })
    });
    let answer = bench.run("ann", "ask", json!({ "question": "What does Fund need?" })).unwrap();
    let told = answer["result"]["answer"].as_str().unwrap();
    assert!(told.contains("did not complete") && !told.contains("words_"), "{told}");
}

#[test]
fn an_answer_that_names_a_claim_leads_to_the_words_it_rests_on() {
    let bench = Bench::new("[modules]\nreading = true\nask = { model = 'reader' }\n");
    bench.call("calls", "intro", "Vic: We need a big telescope.");
    bench.answer(reader_and_writer);
    bench.take();
    let claim = bench.rows("ben", "select id from claims")[0]["id"].as_str().unwrap().to_owned();
    let item = bench.rows("ben", "select id from items")[0]["id"].clone();
    let text = format!("A telescope [{claim}].");
    bench.answer(move |_| Ok(Reply { text: text.clone(), ..Reply::default() }));
    // Ann is in `owners` too, which the model may not read. It holds nothing, so nothing was kept back.
    let answer = bench.run("ann", "ask", json!({ "question": "What do they need?" })).unwrap();
    assert_eq!(answer.get("notes"), None);
    let source = &answer["result"]["sources"][0];
    assert_eq!(
        (&source["id"], &source["item"], &source["quote"], &source["title"]),
        (&json!(claim), &item, &json!("need a big telescope"), &json!("intro"))
    );
}

#[test]
fn a_module_that_is_off_gives_nothing_and_one_that_lacks_something_says_what() {
    let bench = Bench::new("[modules]\nsearch = false\n");
    assert!(
        bench.brain.tool("search").is_none()
            && bench.brain.tool("tasks").is_none()
            && bench.brain.tool("find").is_some()
    );
    assert!(bench.run("ann", "query", json!({ "sql": "select * from passages" })).is_err());
    bench.call("calls", "intro", "Vic: Hello there.");
    bench.take();
    assert_eq!(bench.asked(), 0);

    let folder = tempfile::tempdir().unwrap();
    let open = |config: &str| {
        let config = Config::parse(&format!("{CONFIG}\n{config}"), folder.path()).unwrap();
        Brain::open(config, &modules(&bench.model), bench.clock.clone()).err().unwrap().to_string()
    };
    assert_eq!(open("[modules]\npages = true"), "modules.pages: needs `reading = true` under [modules]");
    assert!(open("[modules]\nask = true").contains("add [models.asker]"));
    assert!(open("[modules]\nserach = true").contains("no such module"));
    assert!(open("[modules]\ntasks = { claim_hour = 1 }").contains("unknown field"));
}

#[test]
fn only_a_command_that_asks_nobody_runs_without_the_secrets() {
    let bench = Bench::new("");
    let folder = tempfile::tempdir().unwrap();
    let open = |asks_nobody: bool| {
        let more = "[models.other]\nprovider = 'scripted'\nmodel = 'm'\nkey = 'env:FABULA_NOT_THERE'\n";
        let mut config = Config::parse(&format!("{CONFIG}\n{more}"), folder.path()).unwrap();
        config.asks_nobody = asks_nobody;
        Brain::open(config, &modules(&bench.model), bench.clock.clone()).map(|_| ())
    };
    open(true).unwrap();
    assert!(open(false).unwrap_err().to_string().contains("models.other.key: the environment has no"));
}

#[test]
fn an_answer_says_first_what_it_leaves_out() {
    let bench = Bench::new("");
    for place in 0..5 {
        bench.call("calls", &format!("call{place}"), "Vic: We need a big telescope.");
    }
    bench.take();
    let answer =
        bench.run("ben", "query", json!({ "sql": "select id from items", "limit": 2 })).unwrap().to_string();
    assert!(answer.starts_with("{\"notes\":[\"only the first 2 rows; there are more\"]"), "{answer}");
}

// ---- Meetings

#[cfg(feature = "calendar")]
#[test]
fn a_meeting_knows_the_call_that_took_place_for_those_who_may_read_it() {
    let cal = "[sources.cal]\nadapter = 'ics'\naudience = 'everyone'\nconfig = { file = 'a.ics', read_by = 'audience' }";
    let bench = Bench::new(cal);
    let meeting = |uid: &str, at: &str, guest: &str| {
        format!(
            "BEGIN:VEVENT\nUID:{uid}\nDTSTART:{at}\nSUMMARY:{uid}\nATTENDEE:mailto:ben@acme.test\nATTENDEE:mailto:{guest}\nEND:VEVENT\n"
        )
    };
    let all = [
        meeting("held", "20260102T001000Z", "someone.else@fund.test"),
        meeting("other-company", "20260102T001000Z", "eve@moon.test"),
        meeting("next-day", "20260103T100000Z", "vic@fund.test"),
        meeting("behind-doors", "20260103T001000Z", "vic@fund.test"),
    ];
    let text = format!("BEGIN:VCALENDAR\n{}END:VCALENDAR\n", all.concat());
    fs::write(bench.folder.path().join("a.ics"), text).unwrap();
    // A call's day is from its name's length: these are at midnight of 2 and 3 January.
    bench.call("calls", "intro", "Vic: Hello.");
    bench.call("board", "bo", "Vic: Hello, owners.");
    bench.brain.collect("cal", false, false, &Stop::default()).unwrap();
    bench.take();
    let calls = |who: &str| -> Vec<(String, bool)> {
        let rows = bench.rows(who, "select title, outside, call_id from meetings order by title");
        rows.iter().map(|row| (row["title"].as_str().unwrap().into(), row["call_id"].is_string())).collect()
    };
    let with = |name: &str, held: bool| (name.to_owned(), held);
    let ben = [
        with("behind-doors", false),
        with("held", true),
        with("next-day", false),
        with("other-company", false),
    ];
    assert_eq!(calls("ben"), ben);
    assert_eq!(calls("ann")[0], with("behind-doors", true));
    assert_eq!(bench.rows("ben", "select title from meetings where outside = 1").len(), 4);
}

// ---- Stages, conflicts and what changed

const LADDER: &str = r#"
[[stages]]
id = "talked"
title = "Talked"
when = [{ channels = ["call"], spoke = true }]
[[stages]]
id = "happy"
title = "Happy"
when = [{ topic = "mood", is = ["happy"] }]
[[stages]]
id = "won"
title = "Won"
when = [{ source = "deals", field = "stage", is = ["won"] }, { label = "client" }]
[[stages]]
id = "lost"
title = "Lost"
ends = true
when = [{ source = "deals", field = "stage", is = ["lost"] }]
[[same]]
id = "country"
ask = "Where is the company registered?"
places = ["deals.country", "bills.country"]
[[measures]]
id = "stage"
about = "How far each is"
needs = "stages"
query = "select entity_id as key, stage as value, rests_on from stages"
[[measures]]
id = "calls"
about = "Calls that week"
query = "select count(*) as value from items where channel = 'call' and at >= ?1 and at < ?2"
"#;

/// A bench with a pack of its own, and two systems that keep records of companies.
fn with_ladder(more: &str) -> Bench {
    let folder = tempfile::tempdir().unwrap();
    for name in ["calls", "board", "deals", "bills", "packs/ours"] {
        fs::create_dir_all(folder.path().join(name)).unwrap();
    }
    fs::write(folder.path().join("packs/ours/a.toml"), LADDER).unwrap();
    let nothing: Answers = Arc::new(Mutex::new(Box::new(|_| Ok(said(&json!({ "answers": [] }))))));
    let model = Scripted { answers: nothing, asked: Arc::default() };
    let clock = Clock::fixed("2026-01-07T09:00:00Z".parse().unwrap());
    let brain = open_ladder(more, &folder, &model, &clock);
    Bench { brain, model, clock, folder }
}

fn open_ladder(more: &str, folder: &TempDir, model: &Scripted, clock: &Clock) -> Brain {
    let config = CONFIG.replace("packs = [\"base\"]", "packs = [\"base\", \"ours\"]");
    let sources = "[sources.deals]\nadapter = 'folder'\naudience = 'everyone'\nconfig = { path = 'deals' }\n\
                   [sources.bills]\nadapter = 'folder'\naudience = 'owners'\nconfig = { path = 'bills' }\n";
    let config = Config::parse(&format!("{config}\n{sources}\n{more}"), folder.path()).unwrap();
    Brain::open(config, &modules(model), clock.clone()).unwrap()
}

impl Bench {
    /// The two systems too, though they are empty.
    fn take_all(&self) {
        for source in ["deals", "bills"] {
            self.brain.collect(source, false, false, &Stop::default()).unwrap();
        }
        self.take();
    }

    /// A record of Fund in one of the two systems.
    fn record(&self, source: &str, day: &str, fields: &Value) {
        let document = json!({ "kind": "record", "channel": "crm", "title": "Fund", "at": format!("{day}T00:00:00Z"),
                               "parties": [{ "organisation": { "keys": [{ "kind": "domain", "value": "fund.test" }] } }],
                               "fields": fields });
        fs::write(self.folder.path().join(source).join("fund.json"), document.to_string()).unwrap();
        self.brain.collect(source, true, false, &Stop::default()).unwrap();
        self.brain.work(&Stop::default()).unwrap();
    }

    fn stage(&self, who: &str) -> Value {
        self.run(who, "open", json!({ "id": self.fund() })).unwrap()["result"]["stage"]["stage"].clone()
    }
}

#[test]
fn a_stage_is_as_far_as_its_reader_may_know() {
    let bench = with_ladder("[modules]\nstages = true\nreading = true");
    bench.answer(|ask| {
        let Message::User(text) = &ask.messages[0] else { panic!() };
        let answers = if text.contains("love") { vec![one("mood", "happy", "we love it")] } else { vec![] };
        Ok(said(&json!({ "answers": answers })))
    });
    bench.call("calls", "intro", "Vic: Hello.\nBen: Hi.");
    bench.take();
    assert_eq!((bench.stage("ben"), bench.stage("ann")), (json!("talked"), json!("talked")));
    bench.call("calls", "second", "Vic: And we love it.");
    bench.take();
    assert_eq!(bench.stage("ben"), "happy");
    let steps = bench.rows("ben", "select stage, rests_on from stage_steps order by rank");
    assert_eq!(steps.len(), 2);
    assert!(steps[1]["rests_on"].as_str().unwrap().starts_with("claim_"));
    // The call it rests on goes, and the stage with it.
    fs::remove_file(bench.folder.path().join("calls/second.md")).unwrap();
    bench.brain.collect("calls", true, false, &Stop::default()).unwrap();
    assert_eq!(bench.stage("ben"), "talked");
}

#[test]
fn a_company_that_was_lost_and_came_back_is_not_lost() {
    let bench = with_ladder("[modules]\nstages = true");
    bench.call("calls", "intro", "Vic: Hello.");
    bench.take();
    bench.record("deals", "2026-01-04", &json!({ "stage": "lost" }));
    assert_eq!(bench.stage("ben"), "lost");
    bench.record("deals", "2026-01-05", &json!({ "stage": "won" }));
    assert_eq!(bench.stage("ben"), "won");
}

#[test]
fn a_label_is_a_stage_and_a_meeting_still_to_come_is_none() {
    let bench =
        with_ladder("[modules]\nstages = true\nlabels = { list = { client = ['domain:fund.test'] } }");
    let ahead = "---\ntitle: ahead\ndate: 2999-01-01\nparticipants: Eve <eve@moon.test>\n---\nEve: Hello.";
    fs::write(bench.folder.path().join("calls/ahead.md"), ahead).unwrap();
    bench.call("board", "secret", "Vic: Hello.");
    bench.take();
    assert_eq!(bench.stage("ann"), "won");
    assert!(bench.rows("ben", "select * from stages").is_empty(), "ben does not know of either");
}

/// All may read the calls. That a label keeps other things back shows by no stage either.
#[test]
fn a_stage_by_a_label_that_keeps_things_back_is_not_told_to_those_it_keeps_them_from() {
    let bench = with_ladder(
        "[modules]\nstages = true\nlabels = { list = { client = ['domain:fund.test'] } }\n\
         [[visibility.rules]]\nwhen = { source = 'calls' }\naudience = 'everyone'\n\
         [[visibility.rules]]\nwhen = { label = 'client' }\naudience = 'owners'\n",
    );
    bench.call("calls", "intro", "Vic: Hello.");
    bench.take();
    assert_eq!(bench.stage("ann"), "won");
    assert_eq!(bench.stage("ben"), "talked");
}

#[test]
fn two_sources_that_disagree_are_a_question_until_a_person_settles_it() {
    let bench = with_ladder("[modules]\nconflicts = true");
    bench.call("calls", "intro", "Vic: Hello.");
    bench.take();
    bench.record("deals", "2026-01-04", &json!({ "country": "Estonia" }));
    bench.record("bills", "2026-01-05", &json!({ "country": "estonia " }));
    let conflicts =
        |who: &str| bench.run(who, "conflicts", json!({})).unwrap()["result"].as_array().unwrap().clone();
    assert!(conflicts("ann").is_empty(), "the same but for its letters");
    bench.record("bills", "2026-01-06", &json!({ "country": "Malta" }));
    let found = conflicts("ann");
    assert_eq!((found.len(), &found[0]["ask"]), (1, &json!("Where is the company registered?")));
    assert_eq!(found[0]["says"][0]["value"], "Malta");
    assert!(conflicts("ben").is_empty(), "ben may read only one of the two");
    let settle =
        json!({ "entity": bench.fund(), "topic": "country", "value": "Malta", "why": "They moved." });
    bench.run("ann", "correct", settle).unwrap();
    assert!(conflicts("ann").is_empty());
    bench.clock.advance(SignedDuration::from_hours(72));
    bench.record("deals", "2026-01-09", &json!({ "country": "Latvia" }));
    assert_eq!(conflicts("ann").len(), 1, "something new was said since");
}

#[test]
fn a_later_text_that_says_otherwise_than_a_person_is_shown() {
    let bench = with_ladder("[modules]\nconflicts = true\nreading = true");
    bench.call("calls", "intro", "Vic: Hello.");
    bench.take();
    let set = json!({ "entity": bench.fund(), "topic": "mood", "value": "happy", "why": "Met them." });
    bench.run("ann", "correct", set).unwrap();
    bench.answer(|_| Ok(said(&json!({ "answers": [one("mood", "unhappy", "this is bad")] }))));
    let late = "---\ntitle: late\ndate: 2026-01-08\nparticipants: Vic Reed <vic@fund.test>\n---\nVic: Frankly this is bad.";
    fs::write(bench.folder.path().join("calls/late.md"), late).unwrap();
    bench.take();
    let found = bench.run("ben", "conflicts", json!({ "entity": bench.fund() })).unwrap();
    assert_eq!(found["result"][0]["says"][1]["value"], "unhappy");
    assert_eq!(bench.rows("ben", "select value from facts where topic = 'mood'")[0]["value"], "\"happy\"");
}

#[test]
fn a_week_is_written_down_once_and_the_next_says_what_changed_and_why() {
    let on = "[modules]\nstages = true\nsnapshot = { audiences = ['everyone', 'owners'] }";
    let bench = with_ladder(on);
    let end_week = || {
        let due = bench.brain.due_jobs().unwrap();
        due.iter()
            .filter(|job| job.name() == "snapshot")
            .map(|job| bench.brain.run_job(&**job, &Stop::default()).unwrap())
            .next()
    };
    bench.call("calls", "intro", "Vic: Hello.");
    bench.take_all();
    assert_eq!(end_week().unwrap(), "2026-W01: 2 written");
    bench.clock.advance(SignedDuration::from_hours(2));
    assert_eq!(end_week().unwrap(), "2026-W01: 0 written");
    bench.record("deals", "2026-01-08", &json!({ "stage": "won" }));
    bench.clock.advance(SignedDuration::from_hours(7 * 24));
    end_week();

    let changes = |who: &str| bench.run(who, "changes", json!({})).unwrap()["result"].clone();
    let found = changes("ben");
    assert_eq!((&found["week"], &found["against"]), (&json!("2026-W02"), &json!("2026-W01")));
    let of = |found: &Value, measure: &str| -> Value {
        let all = found["measures"].as_array().unwrap().clone();
        all.into_iter().find(|one| one["measure"] == measure).unwrap()["changes"].clone()
    };
    let stage = of(&found, "stage");
    assert_eq!((&stage[0]["was"], &stage[0]["is"]), (&json!("talked"), &json!("won")));
    assert!(stage[0]["rests_on"].is_string() && stage[0]["name"].is_string());
    assert_eq!(
        (of(&found, "calls")[0]["was"].clone(), of(&found, "calls")[0]["is"].clone()),
        (json!("1"), json!("0"))
    );

    // The record is gone at its source: what it showed is no longer told, not even of last week.
    fs::remove_file(bench.folder.path().join("deals/fund.json")).unwrap();
    bench.brain.collect("deals", true, true, &Stop::default()).unwrap();
    assert!(!changes("ben").to_string().contains("won"));
}

#[test]
fn no_week_is_written_down_while_everything_is_read_for_the_first_time() {
    let bench = Bench::new("[modules]\nsnapshot = true");
    let write = |bench: &Bench| {
        let job = bench.brain.registry.jobs.iter().find(|job| job.name() == "snapshot").unwrap().clone();
        bench.brain.run_job(&*job, &Stop::default()).unwrap()
    };
    let read = |bench: &Bench, source: &str| bench.brain.collect(source, false, false, &Stop::default());
    bench.call("calls", "intro", "Vic: Hello.");
    assert!(write(&bench).contains("not written yet, the source board was not read"), "nothing is read");
    read(&bench, "board").unwrap();
    read(&bench, "calls").unwrap();
    assert!(write(&bench).contains("still worked through"));
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!(write(&bench), "2026-W01: 1 written");

    // A source that can never be read does not keep it from being written for ever.
    let bench = Bench::new("[modules]\nsnapshot = true");
    read(&bench, "board").unwrap();
    assert!(write(&bench).contains("not written yet"));
    bench.clock.advance(SignedDuration::from_hours(7 * 24));
    assert_eq!(write(&bench), "2026-W02: 1 written");
}

#[test]
fn a_measure_that_could_not_be_taken_back_is_refused() {
    let bench = with_ladder("[modules]\nsnapshot = true");
    let bad = "[[measures]]\nid = 'names'\nabout = 'x'\nquery = 'select id as key, 1 as value from entities'";
    fs::write(bench.folder.path().join("packs/ours/b.toml"), bad).unwrap();
    bench.call("calls", "intro", "Vic: Hello.");
    bench.take_all();
    let Bench { brain, model, clock, folder } = bench;
    drop(brain);
    let brain = open_ladder("[modules]\nsnapshot = true", &folder, &model, &clock);
    let job = brain.registry.jobs.iter().find(|job| job.name() == "snapshot").unwrap().clone();
    let error = brain.run_job(&*job, &Stop::default()).unwrap_err().to_string();
    assert!(error.contains("needs `rests_on`"), "{error}");
}

// ---- What a review found once, and must not come back

#[test]
fn what_is_told_about_something_hidden_is_not_told_to_everyone() {
    let bench = Bench::new("[modules]\ntasks = true");
    bench.call("board", "secret", "Vic: We want to buy Acme.");
    bench.call("calls", "intro", "Vic: Hello there, Ben.");
    bench.take();
    let secret = bench.rows("ann", "select id from items where title = 'secret'")[0]["id"].clone();
    let tell = |audience: Option<&str>| {
        let mut told = json!({ "text": "Fund offered four million for us.", "about": [secret] });
        if let Some(audience) = audience {
            told["audience"] = json!(audience);
        }
        bench.run("ann", "tell", told)
    };
    assert!(tell(None).unwrap_err().to_string().contains("`everyone` may not read"));
    tell(Some("owners")).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    assert!(bench.rows("ben", "select id from items where channel = 'note'").is_empty());
    assert_eq!(bench.rows("ann", "select id from items where channel = 'note'").len(), 1);

    // Nor does a task for everyone name it, or wait for what only some may see.
    let owners = json!({ "do": "add", "title": "Sign", "audience": "owners" });
    let sign = bench.run("ann", "tasks", owners).unwrap()["result"]["id"].clone();
    for named in [json!({ "about": [secret] }), json!({ "after": [sign] })] {
        let mut task = json!({ "do": "add", "title": "Order cake" });
        task.as_object_mut().unwrap().extend(named.as_object().unwrap().clone());
        assert!(bench.run("ann", "tasks", task).is_err());
    }
}

#[test]
fn a_rule_can_hold_back_what_was_told_but_not_give_it_to_others() {
    let bench = Bench::new("");
    let Bench { brain, model, clock, folder } = bench;
    drop(brain);
    let people =
        CONFIG.replace("email = \"ben@acme.test\"", "email = \"ben@acme.test\"\naudiences = [\"finance\"]");
    let rules = "[[visibility.rules]]\nwhen = { title_words = ['password'] }\naudience = 'held'\n\
                 [[visibility.rules]]\nwhen = { title_words = ['invoice'] }\naudience = 'finance'\n";
    let config = Config::parse(&format!("{people}\n{rules}"), folder.path()).unwrap();
    let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
    let bench = Bench { brain, model, clock, folder };
    let tell = |text: &str| bench.run("ann", "tell", json!({ "text": text, "audience": "owners" })).unwrap();
    tell("The last invoice before we sell the company.");
    assert_eq!(
        (bench.rows("ann", "select id from claims").len(), bench.rows("ben", "select id from claims").len()),
        (1, 0)
    );
    tell("The password is swordfish.");
    assert_eq!(bench.rows("ann", "select id from claims").len(), 1);
}

const INVESTORS: &str = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";

#[test]
fn an_item_waits_for_its_label_before_anyone_or_any_model_reads_it() {
    let labels = |domain: &str| {
        format!(
            "[modules]\nreading = true\nlabels = {{ list = {{ investor = ['domain:{domain}'] }} }}\n{INVESTORS}"
        )
    };
    let bench = Bench::new(&labels("fund.test"));
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    bench.brain.collect("calls", false, false, &Stop::default()).unwrap();
    let titles = |bench: &Bench, who: &str| bench.rows(who, "select title from items").len();
    // The kernel's own step alone, as when many others wait before the label's turn.
    let parse =
        bench.brain.registry.steps.iter().filter(|step| step.name() == "parse").cloned().collect::<Vec<_>>();
    let engine =
        fabula_core::steps::Engine { store: &bench.brain.store, config: &bench.brain.config, steps: &parse };
    engine.drain(fabula_core::steps::Lane::Machine, &Stop::default()).unwrap();
    let item = fabula_core::collect::item_id("calls", "files", "terms.md");
    for step in ["label", "index", "read"] {
        let clock = &bench.clock;
        bench.brain.store.write(|tx| fabula_core::steps::wake(tx, clock, step, &item, 1)).unwrap();
    }
    assert_eq!((titles(&bench, "ann"), titles(&bench, "ben")), (0, 0));
    bench.brain.engine().drain(fabula_core::steps::Lane::Model, &Stop::default()).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!((titles(&bench, "ann"), titles(&bench, "ben"), bench.asked()), (1, 0, 0));

    // Listed only later: hidden from the first answer after the start.
    let bench = bench.restart(&labels("else.test"));
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!(titles(&bench, "ben"), 1);
    let bench = bench.restart(&labels("fund.test"));
    assert_eq!(titles(&bench, "ben"), 0);
    bench.brain.work(&Stop::default()).unwrap();
    assert_eq!((titles(&bench, "ann"), titles(&bench, "ben")), (1, 0));
}

#[test]
fn a_rule_by_label_needs_something_that_puts_labels_on() {
    let folder = tempfile::tempdir().unwrap();
    let config =
        Config::parse(&format!("{CONFIG}\n[modules]\nlabels = false\n{INVESTORS}"), folder.path()).unwrap();
    let bench = Bench::new("");
    let error = Brain::open(config, &modules(&bench.model), bench.clock.clone()).err().unwrap().to_string();
    assert!(error.contains("nothing puts labels on"), "{error}");
}

#[test]
fn a_page_goes_with_anything_its_writer_saw() {
    let bench = Bench::new("[modules]\nreading = true\npages = { model = 'reader', least_claims = 2 }");
    bench.call("calls", "one", "Vic: We need a big telescope.");
    bench.call("calls", "three", "Vic: We are nearly bankrupt.");
    bench.answer(|ask| {
        let Message::User(text) = &ask.messages[0] else { panic!() };
        if ask.system.contains("You write a page") {
            // It cites one claim and tells of two.
            let cited = text.lines().find(|line| line.starts_with("claim_") && line.contains("telescope")).unwrap();
            let line = json!({ "section": "Where we stand", "text": "They want a telescope and are nearly bankrupt.", "cites": [&cited[..30]] });
            return Ok(said(&json!({ "lines": [line] })));
        }
        let wish = if text.contains("big telescope") { "need a big telescope" } else { "are nearly bankrupt" };
        Ok(said(&json!({ "answers": [one("wants", wish, wish)] })))
    });
    bench.take();
    write_pages(&bench);
    assert_eq!(bench.rows("ben", "select text from page_lines").len(), 1);
    fs::remove_file(bench.folder.path().join("calls/three.md")).unwrap();
    bench.brain.collect("calls", true, true, &Stop::default()).unwrap();
    assert!(bench.rows("ben", "select text from page_lines").is_empty());
}

#[test]
fn an_id_cannot_be_guessed_and_numbers_do_not_count_what_is_hidden() {
    let bench = Bench::new("");
    bench.call("calls", "intro", "Vic: Hello there, Ben.");
    bench.take();
    let guess = fabula_core::id::make("ent", &["organisation", "domain", "fund.test"]);
    assert_ne!(bench.fund(), guess);
    assert!(bench.run("ann", "open", json!({ "id": guess })).is_err());
    let columns =
        bench.run("ann", "about", json!({ "view": "passages" })).unwrap()["result"]["columns"].clone();
    assert!(!columns.as_array().unwrap().contains(&json!("id")), "{columns}");
    let ask = |table: &str| {
        bench.run("ben", "query", json!({ "sql": format!("select * from {table}") })).unwrap_err().to_string()
    };
    assert_eq!(ask("words_1"), ask("words_99"));
}

#[test]
fn a_question_of_ones_own_never_runs_on_hidden_rows_of_any_module() {
    let on = "[modules]\nreading = true\ntasks = true\nstages = true\nconflicts = true\nsnapshot = { audiences = ['owners'] }\n";
    let bench = with_ladder(on);
    bench.answer(|_| Ok(said(&json!({ "answers": [one("mood", "happy", "want to buy Acme")] }))));
    bench.call("board", "secret", "Vic: We want to buy Acme.");
    bench.take();
    bench
        .run("ann", "tasks", json!({ "do": "add", "title": "Prepare the sale", "audience": "owners" }))
        .unwrap();
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == "snapshot").unwrap().clone();
    bench.brain.run_job(&*job, &Stop::default()).unwrap();
    let mut tried = 0;
    for view in &bench.brain.registry.views {
        let name = &view.name;
        let about = bench.run("ben", "about", json!({ "view": name })).unwrap();
        for column in about["result"]["columns"].as_array().unwrap() {
            let column = column.as_str().unwrap();
            for sql in [
                format!("select {column} from {name} where json_extract('{{}}', {column}) is null"),
                format!(
                    "select {column} from {name} where unlikely({column} > '') and json_extract('{{}}', {column}) is null"
                ),
            ] {
                // Of all this Ben may read nothing but how fresh the sources of his own are.
                let found = bench.run("ben", "query", json!({ "sql": sql }));
                let rows = found.map(|found| found["result"].as_array().unwrap().len());
                assert!(matches!(rows, Ok(0)), "{sql}: {rows:?}");
                tried += 1;
            }
        }
    }
    assert!(tried > 150, "{tried}");
}

#[test]
fn taking_back_ones_word_leaves_the_word_it_was_about() {
    let bench = Bench::new("");
    let tell = |who: &str, told: Value| bench.run(who, "tell", told).unwrap()["result"]["id"].clone();
    let hers = tell("ann", json!({ "text": "We never discount." }));
    let his = tell("ben", json!({ "text": "Ann is right.", "about": [hers] }));
    bench.run("ben", "retract", json!({ "id": his, "why": "x" })).unwrap();
    assert_eq!(bench.rows("ann", "select id from claims"), [json!({ "id": hers })]);
}

#[test]
fn outreach_that_nobody_answered_is_shown_and_costs_no_model() {
    let write = |bench: &Bench, name: &str, answer: &str| {
        let talk = json!({ "kind": "conversation", "channel": "linkedin", "title": name, "at": "2026-01-04T00:00:00Z",
                           "parties": [{ "name": "Ben Low", "keys": [{ "kind": "email", "value": "ben@acme.test" }] },
                                       { "name": "Vic Reed", "keys": [{ "kind": "email", "value": "vic@fund.test" }] }],
                           "segments": [{ "speaker": 0, "text": "We make lenses." }, { "speaker": 1, "text": answer }] });
        fs::write(bench.folder.path().join(format!("calls/{name}.json")), talk.to_string()).unwrap();
    };
    let bench = Bench::new(READ);
    write(&bench, "silent", "");
    write(&bench, "open", "We need two.");
    bench.take();
    assert_eq!((bench.rows("ben", "select id from items").len(), bench.asked()), (2, 1));
    // An answer makes it a conversation.
    write(&bench, "silent", "Tell me more.");
    bench.take();
    assert_eq!(bench.asked(), 2);
}

#[test]
fn an_answer_in_parts_is_kept_when_each_of_them_can_be_so() {
    let pack = "[[questions]]\nid = 'price'\nask = 'What do they pay?'\nmany = true\n[questions.parts]\n\
                amount = { needed = true, quoted = true }\nper = { values = ['month', 'once'], about = 'How often.' }\nnote = {}\n";
    let bench =
        Bench::with_files("[modules]\nreading = true\nconflicts = true", &[("packs/base/a.toml", pack)]);
    bench.call("calls", "intro", "Vic: We pay 900 a month for it today.");
    let answer = |parts: Value| json!({ "question": "price", "value": "", "parts": parts, "quotes": ["We pay 900 a month"] });
    bench.answer(move |ask| {
        let sent = format!("{ask:?}");
        for words in ["`amount`, copied letter by letter from a quote, always given", "`per` (How often), one of month, once"] {
            assert!(sent.contains(words), "{sent}");
        }
        let part = |name: &str, value: &str| json!({ "name": name, "value": value });
        Ok(said(&json!({ "answers": [
            answer(json!([part("amount", "900"), part("per", "month"), part("note", " "), part("else", "x")])),
            answer(json!([part("amount", "9,000"), part("per", "month")])),
            answer(json!([part("amount", "900"), part("per", "week")])),
            answer(json!([part("per", "month")])),
            answer(json!([])),
        ] })))
    });
    bench.take();
    let kept =
        bench.rows("ben", "select value ->> 'amount' as amount, value ->> 'per' as per, value from claims");
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!((&kept[0]["amount"], &kept[0]["per"]), (&json!("900"), &json!("month")));
    assert_eq!(kept[0]["value"], r#"{"amount":"900","per":"month"}"#);
}

#[test]
fn a_question_with_no_parts_is_asked_as_ever() {
    let bench = Bench::new(READ);
    bench.call("calls", "intro", "Vic: We need two invoices a month.");
    bench.answer(|ask| {
        assert!(!format!("{ask:?}").contains("parts"));
        Ok(said(&json!({ "answers": [] })))
    });
    bench.take();
    assert_eq!(bench.asked(), 1);
}

#[test]
fn a_document_that_is_handed_in_is_found_and_goes_with_whoever_may_not_read_what_it_is_about() {
    let bench = Bench::new("");
    bench.call("board", "Sale", "Vic Reed: We want to buy Acme.");
    bench.call("calls", "Terms", "Vic Reed: Our terms.");
    bench.take();
    let words = "# Domes\n\n".to_owned() + &"Of all the domes the copper one weathers best. ".repeat(80);
    let add = |who: &str, more: Value| {
        let mut ask =
            json!({ "title": "A study of domes", "text": words, "link": "https://domes.test/study" });
        ask.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        bench.run(who, "add", ask)
    };
    let id = add("ben", json!({ "about": [bench.fund()] })).unwrap()["result"]["id"].clone();
    bench.brain.work(&Stop::default()).unwrap();
    let found =
        bench.run("ann", "search", json!({ "words": "copper weathers" })).unwrap()["result"][0].clone();
    assert_eq!(
        (&found["title"], &found["channel"], &found["url"]),
        (&json!("A study of domes"), &json!("doc"), &json!("https://domes.test/study"))
    );
    bench.run("ben", "retract", json!({ "id": id, "why": "It was a draft." })).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    assert!(
        bench.run("ann", "search", json!({ "words": "copper weathers" })).unwrap()["result"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let sale = bench.rows("ann", "select id from items where title = 'Sale'")[0]["id"].clone();
    assert!(add("ben", json!({ "about": [sale] })).is_err(), "ben may not know of it");
    assert!(add("ann", json!({ "about": [sale] })).is_err(), "nor may everyone");
    for wrong in [
        json!({ "title": " " }),
        json!({ "text": "" }),
        json!({ "link": "domes.test" }),
        json!({ "audience": "owners" }),
    ] {
        assert!(add("ben", wrong.clone()).is_err(), "{wrong}");
    }
}
