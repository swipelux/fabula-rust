//! What is said in a channel is of the company that a record gives the channel to, and that is never a way to open something.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{Bench, mail, person};
use fabula_core::identity;
use fabula_core::protocol::{Document, DocumentKind, Key, Organisation, Party};

/// A record of a company that says which channel is its.
fn record(name: &str, room: Option<&str>) -> Document {
    let mut keys = vec![Key::domain(format!("{}.test", name.to_lowercase()))];
    keys.extend(room.map(|room| Key::new("room", room)));
    let organisation = Some(Organisation { name: Some(name.into()), keys });
    Document {
        kind: DocumentKind::Record,
        channel: "crm".into(),
        title: Some(format!("Record of {name}")),
        parties: vec![Party { organisation, ..Party::default() }],
        ..Document::default()
    }
}

fn among_us(title: &str) -> Document {
    mail(title, person("Ann", "ann@acme.test"), person("Ben", "ben@acme.test"), "They want ten.")
}

fn with(title: &str, email: &str) -> Document {
    mail(title, person("Vic", email), person("Ben", "ben@acme.test"), "We want ten.")
}

fn held_of(bench: &Bench, who: &str, company: &str) -> Vec<String> {
    let sql = format!(
        "select i.title from items i join entity_items e on e.item_id = i.id where e.entity_id in (
             select entity_id from entity_names where kind = 'domain' and value = '{company}.test') order by 1"
    );
    bench.ask(who, &sql).iter().map(|row| row["title"].as_str().unwrap().to_owned()).collect()
}

fn told(bench: &Bench, id: &str, record: Document) {
    bench.source("crm").put(id, record);
    bench.take("crm");
}

#[test]
fn a_channel_is_the_companys_from_when_a_record_says_so_until_it_does_not() {
    let bench = Bench::new(&["crm", "chat"], "");
    bench.source("chat").put("a", among_us("Monday"));
    bench.take("chat");
    told(&bench, "lake", record("Lake", Some("chat/all")));
    assert_eq!(held_of(&bench, "ben", "lake"), ["Monday", "Record of Lake"], "what was said before too");
    bench.source("chat").put("b", among_us("Tuesday"));
    bench.take("chat");
    assert_eq!(held_of(&bench, "ben", "lake"), ["Monday", "Record of Lake", "Tuesday"]);
    let names = bench.ask("ben", "select name from entities where kind = 'organisation'");
    assert_eq!(names.len(), 1, "the channel is no company of its own: {names:?}");
    // The channel was another's, and then nobody's.
    told(&bench, "lake", record("Lake", None));
    assert_eq!(held_of(&bench, "ben", "lake"), ["Record of Lake"]);
    told(&bench, "pond", record("Pond", Some("chat/all")));
    assert_eq!(held_of(&bench, "ben", "pond"), ["Monday", "Record of Pond", "Tuesday"]);
    told(&bench, "pond", record("Pond", Some("chat/another")));
    assert_eq!(held_of(&bench, "ben", "pond"), ["Record of Pond"]);
    let left = bench.ask("ben", "select name from entities where kind = 'organisation' order by 1");
    assert_eq!(left.len(), 2, "{left:?}");
}

#[test]
fn whoever_speaks_there_is_the_better_proof() {
    let bench = Bench::new(&["crm", "chat"], "");
    bench.source("chat").put("a", with("Theirs", "vic@pond.test")).put("b", among_us("Ours"));
    bench.take("chat");
    told(&bench, "lake", record("Lake", Some("chat/all")));
    assert_eq!(held_of(&bench, "ben", "lake"), ["Record of Lake"], "only people of Pond are there");
    bench.source("chat").put("c", with("Both", "kim@lake.test"));
    bench.take("chat");
    assert_eq!(held_of(&bench, "ben", "lake"), ["Both", "Ours", "Record of Lake", "Theirs"]);
    // Two records give the channel to two companies: it is neither's.
    told(&bench, "pond", record("Pond", Some("chat/all")));
    assert_eq!(held_of(&bench, "ben", "lake"), ["Both", "Record of Lake"]);
}

/// Whoever may write into a record could put any channel there.
#[test]
fn a_record_that_names_a_channel_holds_back_and_opens_nothing() {
    let rules = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n\
                 [[visibility.rules]]\nwhen = { source = 'chat', label = 'customer' }\naudience = 'everyone'\n\
                 [[visibility.rules]]\nwhen = { source = 'chat', person = 'ann' }\naudience = 'owners'\n";
    for (label, seen) in [("investor", false), ("customer", false), ("supplier", false)] {
        let bench = Bench::new(&["crm", "chat"], rules);
        bench.source("chat").put("a", among_us("Of the owners"));
        bench.take("chat");
        told(&bench, "lake", record("Lake", None));
        let (config, clock) = (&bench.brain.config, &bench.clock);
        let lake =
            bench.brain.store.read(|db| identity::by_written_key(db, "domain:lake.test")).unwrap().unwrap();
        bench
            .brain
            .store
            .write(|tx| identity::label(tx, config, clock, &lake, label, ("ann", None)))
            .unwrap();
        told(&bench, "lake", record("Lake", Some("chat/all")));
        assert_eq!(bench.titles("ben").contains(&"Of the owners".to_owned()), seen, "{label}");
    }
    // And an investor's channel is held back though nobody of theirs is there, also when it may be another's.
    let rule = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";
    let bench = Bench::new(&["crm", "chat"], rule);
    bench.source("chat").put("a", among_us("Terms"));
    bench.take("chat");
    told(&bench, "fund", record("Fund", Some("chat/all")));
    let (config, clock) = (&bench.brain.config, &bench.clock);
    let fund =
        bench.brain.store.read(|db| identity::by_written_key(db, "domain:fund.test")).unwrap().unwrap();
    assert_eq!(bench.titles("ben"), ["Record of Fund", "Terms"]);
    bench
        .brain
        .store
        .write(|tx| identity::label(tx, config, clock, &fund, "investor", ("ann", None)))
        .unwrap();
    assert!(bench.titles("ben").is_empty());
    told(&bench, "lake", record("Lake", Some("chat/all")));
    assert_eq!(bench.titles("ben"), ["Record of Lake"]);
    told(&bench, "fund", record("Fund", None));
    assert_eq!(bench.titles("ben"), ["Record of Lake", "Terms"]);
}

#[test]
fn a_person_gives_a_channel_to_a_company_and_takes_it_back() {
    let bench = Bench::new(&["crm", "chat"], "");
    bench.source("chat").put("a", among_us("Monday"));
    bench.take("chat");
    told(&bench, "lake", record("Lake", None));
    let (config, clock) = (&bench.brain.config, &bench.clock);
    let room =
        |written: &str| bench.brain.store.write(|tx| identity::room(tx, config, clock, written)).unwrap();
    assert_eq!(room("chat/nowhere"), None);
    let room = room("chat/all").unwrap();
    let lake =
        bench.brain.store.read(|db| identity::by_written_key(db, "domain:lake.test")).unwrap().unwrap();
    let link = identity::Link { rule: "told", by: "ann", item: None };
    bench.brain.store.write(|tx| identity::join(tx, config, clock, &room, &lake, &link)).unwrap();
    bench.source("chat").put("b", among_us("Tuesday"));
    bench.take("chat");
    assert_eq!(held_of(&bench, "ben", "lake"), ["Monday", "Record of Lake", "Tuesday"]);
    // Her word stands against a record.
    told(&bench, "pond", record("Pond", Some("chat/all")));
    assert_eq!(held_of(&bench, "ben", "pond"), ["Record of Pond"]);
    bench.brain.store.write(|tx| identity::part(tx, config, clock, &room, &lake, "ann")).unwrap();
    assert_eq!(held_of(&bench, "ben", "lake"), ["Record of Lake"]);
    assert_eq!(held_of(&bench, "ben", "pond"), ["Monday", "Record of Pond", "Tuesday"]);
}

/// A channel that stood for two companies would make the two one, with all that is held of either.
#[test]
fn a_channel_or_a_name_never_makes_two_companies_one() {
    let bench = Bench::new(&["crm", "chat"], "");
    bench.source("chat").put("a", among_us("Monday"));
    bench.take("chat");
    told(&bench, "lake", record("Lake", None));
    told(&bench, "pond", record("Pond", None));
    let (config, clock) = (&bench.brain.config, &bench.clock);
    let find = |key: &str| bench.brain.store.read(|db| identity::by_written_key(db, key)).unwrap().unwrap();
    let (lake, pond) = (find("domain:lake.test"), find("domain:pond.test"));
    let room = bench.brain.store.write(|tx| identity::room(tx, config, clock, "chat/all")).unwrap().unwrap();
    let link = identity::Link { rule: "told", by: "ann", item: None };
    let join = |company: &str| {
        bench.brain.store.write(|tx| identity::join(tx, config, clock, &room, company, &link))
    };
    join(&lake).unwrap();
    join(&lake).unwrap();
    assert!(join(&pond).unwrap_err().to_string().contains("part them first"));
    let give = |company: Option<&str>| {
        bench.brain.store.write(|tx| identity::give(tx, config, clock, "chat/all", company, "ann")).unwrap()
    };
    give(Some(&pond));
    assert_eq!(
        (held_of(&bench, "ben", "lake").len(), held_of(&bench, "ben", "pond")),
        (1, vec!["Monday".to_owned(), "Record of Pond".to_owned()])
    );
    give(Some(&lake));
    assert_eq!((held_of(&bench, "ben", "lake").len(), held_of(&bench, "ben", "pond").len()), (2, 1));
    give(None);
    assert_eq!((held_of(&bench, "ben", "lake").len(), held_of(&bench, "ben", "pond").len()), (1, 1));
}
