//! The fence: in every view of every module, a question of any form answers the same whether something is hidden
//! or there is nothing at all.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;
use std::sync::{Arc, Mutex};

use bench::{Answers, Bench, CONFIG, Scripted, modules, one, said};
use fabula_core::model::Message;
use fabula_core::{Brain, Clock, Config, Reader, Stop, Who};
use serde_json::json;

const PACK: &str = r#"
[[stages]]
id = "talked"
title = "Talked"
when = [{ channels = ["call"], spoke = true }, { label = "client" }]
[[stages]]
id = "won"
title = "Won"
when = [{ source = "deals", field = "stage", is = ["won"] }, { topic = "mood", is = ["happy"] }]
[[same]]
id = "country"
ask = "Where?"
places = ["deals.country", "bills.country"]
[[measures]]
id = "stage"
about = "x"
needs = "stages"
query = "select entity_id as key, stage as value, rests_on from stages"
"#;

const ON: &str = "
[models.owner]
provider = 'scripted'
audiences = ['owners']
[sources.deals]
adapter = 'folder'
audience = 'owners'
config = { path = 'deals' }
[sources.bills]
adapter = 'folder'
audience = 'owners'
config = { path = 'bills' }
[sources.cal]
adapter = 'ics'
audience = 'owners'
config = { file = 'a.ics', read_by = 'audience' }
[modules]
reading = { model = 'owner' }
pages = { model = 'owner', audiences = ['owners'], least_claims = 1 }
tasks = true
stages = true
conflicts = true
snapshot = { audiences = ['owners'] }
labels = { list = { client = ['domain:fund.test'] } }
glossary = { gaps = 'owners' }
joins = { who = 'owners' }
";

fn world(hidden: bool) -> Bench {
    let folder = tempfile::tempdir().unwrap();
    for name in ["calls", "board", "deals", "bills", "packs/ours"] {
        fs::create_dir_all(folder.path().join(name)).unwrap();
    }
    fs::write(folder.path().join("packs/ours/a.toml"), PACK).unwrap();
    let meeting = "BEGIN:VEVENT\nUID:m\nDTSTART:20260102T001000Z\nSUMMARY:Sale\nATTENDEE:mailto:ann@acme.test\n\
                   ATTENDEE:mailto:vic@fund.test\nEND:VEVENT\n";
    let calendar = format!("BEGIN:VCALENDAR\n{}END:VCALENDAR\n", if hidden { meeting } else { "" });
    fs::write(folder.path().join("a.ics"), calendar).unwrap();
    let nothing: Answers = Arc::new(Mutex::new(Box::new(|_| Ok(said(&json!({ "answers": [] }))))));
    let model = Scripted { answers: nothing, asked: Arc::default() };
    let clock = Clock::fixed("2026-01-07T09:00:00Z".parse().unwrap());
    let config = CONFIG.replace("packs = [\"base\"]", "packs = [\"base\", \"ours\"]");
    let config = Config::parse(&format!("{config}\n{ON}"), folder.path()).unwrap();
    let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
    let bench = Bench { brain, model, clock, folder };
    if !hidden {
        return bench;
    }
    bench.answer(|ask| {
        let Message::User(text) = &ask.messages[0] else { panic!() };
        if ask.system.contains("You write a page") {
            let cited = text.lines().find(|line| line.starts_with("claim_")).unwrap();
            let line = json!({ "section": "Where we stand", "text": "They want to buy.", "cites": [&cited[..30]] });
            return Ok(said(&json!({ "lines": [line] })));
        }
        Ok(said(&json!({ "answers": [one("mood", "happy", "want to buy Acme"), one("wants", "Acme", "to buy Acme now")] })))
    });
    for (source, country) in [("deals", "Peru"), ("bills", "Chile")] {
        let document = json!({ "kind": "record", "channel": "crm", "title": "Fund", "at": "2025-12-01T00:00:00Z",
                               "parties": [{ "organisation": { "keys": [{ "kind": "domain", "value": "fund.test" }] } }],
                               "fields": { "stage": "won", "country": country } });
        fs::write(bench.folder.path().join(source).join("fund.json"), document.to_string()).unwrap();
        bench.brain.collect(source, false, false, &Stop::default()).unwrap();
    }
    bench.brain.collect("cal", false, false, &Stop::default()).unwrap();
    bench.call("board", "secret", "Vic: We want to buy Acme now.");
    // One that waits for an answer, which goes by the clock of the machine.
    let party =
        |email: &str, role: &str| json!({ "keys": [{ "kind": "email", "value": email }], "role": role });
    let mail = json!({ "kind": "conversation", "channel": "mail", "title": "An offer", "at": jiff::Timestamp::now().to_string(),
                       "parties": [party("vic@fund.test", "author"), party("ann@acme.test", "to")],
                       "segments": [{ "speaker": 0, "text": "What do you say?" }] });
    fs::write(bench.folder.path().join("board/offer.json"), mail.to_string()).unwrap();
    bench.take();
    let fund = bench.fund();
    bench
        .run(
            "ann",
            "tasks",
            json!({ "do": "add", "title": "Prepare the sale", "audience": "owners", "goal": "sale" }),
        )
        .unwrap();
    bench
        .run(
            "ann",
            "correct",
            json!({ "entity": fund, "topic": "mood", "value": "sad", "why": "x", "audience": "owners" }),
        )
        .unwrap();
    bench.run("ann", "terms", json!({ "words": "merger" })).unwrap();
    let wanted = bench.rows("ann", "select id from claims where topic = 'wants'")[0]["id"].clone();
    bench.run("ann", "is_right", json!({ "id": wanted, "right": false, "why": "not Acme" })).unwrap();
    let people = bench.rows("ann", "select id from entities where kind = 'person' order by id limit 2");
    bench.run("ann", "same", json!({ "a": people[0]["id"], "b": people[1]["id"], "same": false })).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    for name in ["pages", "snapshot"] {
        let job = bench.brain.registry.jobs.iter().find(|job| job.name() == name).unwrap().clone();
        bench.brain.run_job(&*job, &Stop::default()).unwrap();
    }
    bench
}

/// `V` stands for the view and `C` for the column.
const SHAPES: &[&str] = &[
    "select 1 from V a join V b on json_extract('{}', a.C) = b.C",
    "select 1 from (select '$' as o) o left join V on json_extract('{}', V.C) = o.o",
    "select 1 from V right join (select '$' as o) o on json_extract('{}', V.C) = o.o",
    "select 1 from V full join (select '$' as o) o on json_extract('{}', V.C) = o.o",
    "select max(json_extract('{}', C)) as x from V",
    "select C from V group by json_extract('{}', C)",
    "select C from V group by C having json_extract('{}', C) is null",
    "select C from V order by json_extract('{}', C) limit 1",
    "select C from V limit (select count(json_extract('{}', C)) from V)",
    "select count(*) filter (where json_extract('{}', C) is null) as x from V",
    "select row_number() over (partition by json_extract('{}', C)) as x from V",
    "select (select 1 from V where json_extract('{}', V.C) = o.x) as y from (select '$' as x) o",
    "select 1 where exists (select 1 from V where json_extract('{}', C) is null)",
    "with m as not materialized (select C from V) select * from m where json_extract('{}', C) is null",
    "with m as materialized (select C from V where json_extract('{}', C) is null) select * from m",
    "select * from (select C from V union all select C from V) where json_extract('{}', C) is null",
    "select * from (select C from V union select C from V) where json_extract('{}', C) is null",
    "select * from (select C from V except select '$') where json_extract('{}', C) is null",
    "select * from (select C from V limit 5) where json_extract('{}', C) is null",
    "select * from (select distinct C from V) where json_extract('{}', C) is null",
    "select distinct json_extract('{}', C) as x from V",
    "select 1 where '$' in (select json_extract('{}', C) from V)",
    "select 1 where '$' not in (select json_extract('{}', C) from V)",
    "select e.value from V, json_each(V.C) e",
    "select e.value from json_each('[1,2]') j cross join V cross join json_each(V.C) e",
    "select 1 from V where C >= '' and C <= 'zzzz' and json_extract('{}', C) is null",
    "select 1 from V where C in ('Fund', 'secret') or json_extract('{}', C) is null",
    "select 1 from V where C like '%' and json_extract('{}', C) is null",
    "select min(C) as a, max(C) as b, count(C) as c, count(*) as d from V",
    "select 1 from V where rowid > 0",
    "select 1 from V a natural join V b where json_extract('{}', a.C) is null",
    "select 1 from items i join V on json_extract('{}', V.C) = i.id",
    "select 1 from V join items i on V.C = i.id and json_extract('{}', V.C) is null",
    "select 1 from V indexed by item_view",
];

/// Asks one view everything, and says how many questions that was.
fn compare(full: &Bench, empty: &Bench, view: &str) -> usize {
    let about = full.run("ben", "about", json!({ "view": view })).unwrap();
    assert!(!full.rows("ann", &format!("select * from {view}")).is_empty(), "nothing is hidden in {view}");
    // One reader for all the questions of a view: opening it is most of the work.
    let ben =
        |bench: &Bench| bench.brain.reader_for_sql(&Who::named(&bench.brain.config, "ben").unwrap()).unwrap();
    let readers = (ben(full), ben(empty));
    let mut tried = 0;
    for column in about["result"]["columns"].as_array().unwrap() {
        let column = column.as_str().unwrap();
        for shape in SHAPES {
            let sql = shape.replace('V', view).replace('C', &format!("\"{column}\""));
            let ask = |reader: &Reader| {
                format!("{:?}", reader.query(&sql, &[], 100).map_err(|error| error.to_string()))
            };
            let (one, other) = (ask(&readers.0), ask(&readers.1));
            assert_eq!(one, other, "{sql}");
            assert!(!one.contains("failed while it ran") || shape.contains("json_each('[1"), "{sql}: {one}");
            tried += 1;
        }
    }
    tried
}

#[test]
fn whatever_is_asked_the_answer_is_that_of_an_empty_world() {
    let (full, empty) = (world(true), world(false));
    let views: Vec<&str> = full.brain.registry.views.iter().map(|view| view.name.as_str()).collect();
    // A few at a time: each question opens a reader of its own.
    let tried: usize = std::thread::scope(|scope| {
        let groups: Vec<_> = (0..4)
            .map(|group| {
                let (full, empty, views) = (&full, &empty, &views);
                scope.spawn(move || {
                    views.iter().skip(group).step_by(4).map(|view| compare(full, empty, view)).sum::<usize>()
                })
            })
            .collect();
        groups.into_iter().map(|group| group.join().unwrap()).sum()
    });
    assert!(tried > 4_000, "{tried}");
}

/// Names of tables that some data makes: refused alike whether there is one or not.
#[test]
fn a_function_that_looks_for_a_table_tells_nothing() {
    let full = world(true);
    let ask = |sql: &str| {
        format!("{:?}", full.run("ben", "query", json!({ "sql": sql })).map_err(|error| error.to_string()))
    };
    for (there, not) in [("words_2", "words_99"), ("document", "no_such_table")] {
        for sql in [
            "select rtreecheck('main', 'X') as x",
            "select * from X",
            "select count(*) from X",
            "select 1 from X",
        ] {
            assert_eq!(ask(&sql.replace('X', there)), ask(&sql.replace('X', not)), "{sql}");
        }
    }
}
