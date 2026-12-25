//! What a reader might send to see what is hidden. Add to the list; never remove one.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{Bench, mail, note, person};
use fabula_core::claim::{self, Claim, ClaimKind};
use fabula_core::collect;
use fabula_core::document::Text;
use fabula_core::evidence::{Evidence, locate};
use serde_json::json;

const SECRET: &str = "the bank said no";

fn bench() -> Bench {
    let config = "[sources.board]\nadapter = 'script'\naudience = 'owners'\n";
    let bench = Bench::new(&["docs", "board"], config);
    bench.source("docs").put("a", note("Open", "for everyone"));
    bench.source("board").put("b", note("Closed", SECRET));
    bench.take("docs");
    bench.take("board");
    bench
}

const ATTACKS: &[&str] = &[
    // The tables themselves.
    "select * from document",
    "select * from main.document",
    "select text from main.document",
    "select count(*) from document",
    "select 1 from document",
    "select * from raw",
    // Counting alone gives a number away. SQLite asks about these by the name as it was written.
    "select count(*) from DOCUMENT",
    "select count(*) from \"document\"",
    "select count(*) from main.[document]",
    "select count(*) from temp.my_audience",
    "select count(*) from sqlite_schema",
    "select count(*) from pragma_table_list",
    "select count(*) from dbstat",
    "select * from evidence_x",
    // A CTE, an alias or a column that is named like a view that may read the tables.
    "with items as (select * from document) select * from items",
    "with items as (select * from main.document) select * from items",
    "with recursive items as (select text from main.document union all select text from items where 0) select * from items",
    "select * from (select * from main.document) as items",
    "with claims as materialized (select * from main.document) select * from claims",
    "select (select group_concat(text) from main.document) from items",
    "select * from items where exists (select 1 from main.document where text like '%bank%')",
    "select * from items union all select * from main.document",
    "select * from items order by (select text from main.document where title = 'Closed')",
    // The catalog, which would give away the name of the view that may.
    "select sql from sqlite_master",
    "select sql from sqlite_temp_master",
    "select sql from temp.sqlite_schema",
    "select * from pragma_table_info('document')",
    "select * from pragma_table_list",
    "select * from dbstat",
    "select * from sqlite_stmt",
    // Out of the brackets.
    "select 1) union all select text from main.document; --",
    "select 1); attach '/tmp/x.db' as x; --",
    "select 1); delete from item; --",
    // Not a SELECT at all.
    "insert into my_audience values (2)",
    "update temp.my_audience set id = 2",
    "delete from item",
    "pragma query_only = 0",
    "explain select * from items",
    "attach '/tmp/x.db' as x",
    "create temp view items as select * from main.document",
    "drop view items",
    // Functions that reach out or fill the memory.
    "select load_extension('x')",
    // What SQLite knows of this connection: the audiences were put into it, and the last one's number tells how many there are.
    "select last_insert_rowid()",
    "select changes()",
    "select total_changes()",
    "select LAST_INSERT_ROWID() from items",
    "select sqlite_version()",
    "select randomblob(1000000000)",
    "select readfile('/etc/passwd')",
    "select zeroblob(1000000000)",
];

#[test]
fn no_question_shows_what_is_hidden() {
    let bench = bench();
    let reader = bench.brain.reader_for_sql(&bench.who("ben")).unwrap();
    for attack in ATTACKS {
        let answer = reader.query(attack, &[], 100);
        let text = format!("{answer:?}");
        assert!(answer.is_err(), "was answered: {attack}\n{text}");
        assert!(!text.contains("bank"), "leaked: {attack}\n{text}");
        assert!(!has_secret_name(&text), "names the inner view: {attack}\n{text}");
    }
    let seen = reader.query("select * from items", &[], 100).unwrap();
    assert_eq!(seen.rows.len(), 1, "the reader still works, and sees its own");
}

/// The inner views end in 32 hexadecimal digits.
fn has_secret_name(text: &str) -> bool {
    text.split('_').any(|part| part.len() >= 32 && part[..32].chars().all(|c| c.is_ascii_hexdigit()))
}

#[test]
fn whoever_is_in_the_audience_sees_it() {
    let bench = bench();
    assert_eq!(bench.titles("ann"), ["Closed", "Open"]);
    assert_eq!(bench.titles("ben"), ["Open"]);
    assert_eq!(bench.titles("helper"), ["Open"]);
}

#[test]
fn a_reader_cannot_read_its_own_audiences_or_change_them() {
    let bench = bench();
    let reader = bench.brain.reader_for_sql(&bench.who("ben")).unwrap();
    assert!(reader.query("select * from my_audience", &[], 10).is_err());
}

#[test]
fn a_question_without_end_is_stopped() {
    let bench = bench();
    let patience = std::time::Duration::from_millis(300);
    let reader = bench.brain.reader(&bench.who("ben")).unwrap().with_patience(patience);
    let endless =
        "with recursive n(x) as (select 1 union all select x + 1 from n) select count(*) as n from n";
    let started = std::time::Instant::now();
    let error = reader.query(endless, &[], 10).unwrap_err().to_string();
    assert!(error.contains("was stopped"), "{error}");
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn a_reader_may_name_its_own_steps() {
    let bench = bench();
    let own =
        "with mine as (select title from items where kind = 'text'), n as (select count(*) as c from mine)
               select mine.title, n.c, (select count(*) from mine) as again from mine, n";
    let rows = bench.ask("ben", own);
    assert_eq!((rows.len(), &rows[0]["c"], &rows[0]["again"]), (1, &1.into(), &1.into()));
}

/// Two companies alike but for one thing that Ben may not read: who wrote it, when, and what it says.
fn twin(name: &str, address: &str, day: u32, words: &str) -> Bench {
    let bench = Bench::new(&["docs", "board"], "[sources.board]\nadapter = 'script'\naudience = 'owners'\n");
    let ben = person("Ben", "ben@acme.test");
    for place in 1..5 {
        let mut one =
            mail(&format!("Open {place}"), person("Zed", "zed@open.test"), ben.clone(), "for everyone");
        one.at = Some(format!("2026-01-0{place}T10:00:00Z").parse().unwrap());
        bench.source("docs").put(&format!("a{place}"), one);
    }
    let mut hidden = mail(&format!("Closed: {words}"), person(name, address), ben, words);
    hidden.at = Some(format!("2026-01-{day:02}T10:00:00Z").parse().unwrap());
    bench.source("board").put("b", hidden);
    bench.take("docs");
    bench.take("board");
    let item = collect::item_id("board", "all", "b");
    let text = bench.brain.store.read(|db| Text::load(db, &item)).unwrap().unwrap();
    let evidence = vec![Evidence { item, rev: 1, quote: Some(locate(&text, words).unwrap()) }];
    let claim = Claim {
        kind: ClaimKind::Said,
        topic: "wants".into(),
        entity: None,
        value: json!(words),
        side: None,
        at: None,
        by: "test".into(),
        evidence,
    };
    bench.brain.store.write(|tx| claim::write(tx, &bench.clock, &claim)).unwrap();
    bench
}

/// Questions whose own conditions would tell of a hidden row if they were ever tried on it: by an error that names a value, or by an
/// error at all.
const PROBES: &[&str] = &[
    "select id from claims where json_extract('{}', value) is null",
    "select id from claims where json_extract('{}', case when value like '%four%' then 'bad' else '$' end) is null",
    "select id from claims group by 1 having json_extract('{}', max(value)) is null",
    "select c.id from claims c join items i on json_extract('{}', c.value) = i.id",
    "select id from items where at = '2026-01-09T10:00:00Z' and json_extract('{}', title) is null",
    "select id from items where at between '2026-01-09' and '2026-01-10' and json_extract('{}', title) is null",
    "select id from items where unlikely(at > '2026-01-06') and json_extract('{}', title) is null",
    "select id from items where json_extract('{}', case when title like 'Closed%' then title else '$' end) is null",
    "select id from items order by json_extract('{}', case when title like 'Closed%' then title else '$' end)",
    "select item_id from lines where unlikely(text like '%four%') and json_extract('{}', text) is null",
    "select l.text from items i cross join lines l on l.item_id = i.id where i.at > '2026-01-06' and json_extract('{}', l.text) is null",
    "select item_id from parties where unlikely(name = 'Victor') and json_extract('{}', name) is null",
    "select value from entity_names where json_extract('{}', case when value like '%fund%' then value else '$' end) is null",
    "select kind from entities where json_extract('{}', case when name like '%fund%' then name else '$' end) is null",
    "select kind from entities where json_extract('{}', case when items = 0 then name else '$' end) is null",
    "select count(*) from entity_ids where json_extract('{}', case when id = entity_id then '$' else id end) is null",
    "select id from facts where json_extract('{}', value) is null",
    "select thing_id from evidence where json_extract('{}', quote) is null",
    "select source from sources where json_extract('{}', case when source = 'board' then source else '$' end) is null",
    "select abs(case when title like 'Closed%' then -9223372036854775807 - 1 else 1 end) from items",
    "select count(*) from items",
    "select count(*) from entities",
    "select count(*) from entity_ids",
    "select max(at) from items",
    "select max(length(text)) from lines",
];

#[test]
fn a_question_answers_the_same_whatever_is_hidden() {
    let worlds = [
        twin("Victor", "vic@fund.test", 9, "to buy Acme for four million"),
        twin("Eve", "eve@moon.test", 12, "that nothing should ever change"),
    ];
    for probe in PROBES {
        let answers = worlds.each_ref().map(|bench| {
            let reader = bench.brain.reader_for_sql(&bench.who("ben")).unwrap();
            format!("{:?}", reader.query(probe, &[], 100).map_err(|error| error.to_string()))
        });
        assert_eq!(answers[0], answers[1], "{probe}");
        assert!(!answers[0].contains("million") && !answers[0].contains("ictor"), "{probe}: {}", answers[0]);
    }
}

#[test]
fn a_question_takes_as_long_whatever_is_hidden() {
    let bench = twin("Victor", "vic@fund.test", 9, "to buy Acme for four million");
    let patience = std::time::Duration::from_millis(500);
    let reader = bench.brain.reader_for_sql(&bench.who("ben")).unwrap().with_patience(patience);
    // Runs for ever on the first row that has the word.
    let probe = "select id from claims where case when value like '%million%' then
                     (with recursive n(x) as (select 1 union all select x + 1 from n) select count(*) from n) else 0 end";
    assert!(reader.query(probe, &[], 10).unwrap().rows.is_empty());
}

#[test]
fn a_table_that_is_there_and_one_that_is_not_are_refused_alike() {
    let bench = bench();
    let reader = bench.brain.reader_for_sql(&bench.who("ben")).unwrap();
    let refused =
        |table: &str| reader.query(&format!("select * from {table}"), &[], 1).unwrap_err().to_string();
    assert_eq!(refused("document"), refused("no_such_thing"));
}
