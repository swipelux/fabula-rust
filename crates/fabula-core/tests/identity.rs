//! Who is who, and taking a join back.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{Bench, mail, person};
use fabula_core::identity::{self, Link};
use fabula_core::protocol::{Key, Party};

fn entity(bench: &Bench, key: &str) -> String {
    bench.brain.store.read(|db| identity::by_written_key(db, key)).unwrap().unwrap()
}

fn canonical(bench: &Bench, key: &str) -> String {
    let id = entity(bench, key);
    let sql = "select canonical_id from entity where id = ?1";
    bench.brain.store.read(|db| Ok(db.query_row(sql, [&id], |row| row.get(0))?)).unwrap()
}

fn organisations(bench: &Bench) -> i64 {
    bench.count("select count(distinct canonical_id) from entity where kind = 'organisation'")
}

fn bench_with(mails: &[(&str, &str)]) -> Bench {
    let bench = Bench::new(&["mail"], "");
    for (place, (name, email)) in mails.iter().enumerate() {
        let to = person("Ben", "ben@acme.test");
        bench.source("mail").put(&place.to_string(), mail("Hello", person(name, email), to, "hello there"));
    }
    bench.take("mail");
    bench
}

#[test]
fn a_company_is_its_registered_domain_and_a_mail_provider_is_none() {
    let bench =
        bench_with(&[("Vic", "vic@fund.co.uk"), ("Una", "una@eu.fund.co.uk"), ("Max", "max@gmail.com")]);
    assert_eq!(organisations(&bench), 1);
    assert_eq!(bench.count("select count(*) from entity where kind = 'person'"), 4);
}

#[test]
fn our_own_people_are_us_and_we_are_no_outside_company() {
    let bench = bench_with(&[("Vic", "vic@fund.test")]);
    let sides = bench.ask("ann", "select name, side from parties order by name");
    assert_eq!(sides[0]["side"], "us");
    assert_eq!(sides[1]["side"], "them");
    assert_eq!(organisations(&bench), 1);
}

#[test]
fn one_name_does_not_make_two_people_one() {
    let bench = bench_with(&[("Toma Quill", "toma@one.test"), ("Toma Quill", "toma@two.test")]);
    assert_ne!(canonical(&bench, "email:toma@one.test"), canonical(&bench, "email:toma@two.test"));
}

#[test]
fn an_item_that_gives_two_keys_for_one_party_joins_their_records() {
    let bench = bench_with(&[("Vic", "vic@fund.test")]);
    let mut vic = person("Vic", "vic@fund.test");
    let other = person("vreed", "vreed@else.test");
    bench
        .source("mail")
        .put("x", mail("From elsewhere", other, person("Ben", "ben@acme.test"), "hello there"));
    bench.take("mail");
    assert_ne!(canonical(&bench, "email:vic@fund.test"), canonical(&bench, "email:vreed@else.test"));
    vic.keys.push(Key::email("vreed@else.test"));
    bench.source("mail").put("y", mail("Both", vic, person("Ben", "ben@acme.test"), "hello there"));
    bench.take("mail");
    assert_eq!(canonical(&bench, "email:vic@fund.test"), canonical(&bench, "email:vreed@else.test"));
}

#[test]
fn taking_a_join_back_is_exact_even_after_later_joins() {
    let bench = bench_with(&[("A", "a@one.test"), ("B", "b@two.test"), ("C", "c@three.test")]);
    let ids = ["domain:one.test", "domain:two.test", "domain:three.test"].map(|key| entity(&bench, key));
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    let link = Link { rule: "said so", by: "ann", item: None };
    let join = |a: &str, b: &str| store.write(|tx| identity::join(tx, config, clock, a, b, &link)).unwrap();
    join(&ids[0], &ids[1]);
    join(&ids[1], &ids[2]);
    assert_eq!(organisations(&bench), 1);
    assert_eq!(bench.ask("ann", "select items from entities where kind = 'organisation'")[0]["items"], 3);

    store.write(|tx| identity::part(tx, config, clock, &ids[0], &ids[1], "ann")).unwrap();
    assert_eq!(organisations(&bench), 2);
    assert_eq!(canonical(&bench, "domain:one.test"), ids[0]);
    assert_eq!(canonical(&bench, "domain:two.test"), canonical(&bench, "domain:three.test"));
}

#[test]
fn code_does_not_join_what_a_person_told_apart() {
    let bench = bench_with(&[("A", "a@one.test"), ("B", "b@two.test")]);
    let (a, b) = (entity(&bench, "domain:one.test"), entity(&bench, "domain:two.test"));
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    store.write(|tx| identity::part(tx, config, clock, &a, &b, "ann")).unwrap();
    let link = Link { rule: "one item gives both keys", by: "fabula", item: None };
    assert!(!store.write(|tx| identity::join(tx, config, clock, &a, &b, &link)).unwrap());
    assert_eq!(organisations(&bench), 2);
}

#[test]
fn a_handle_alone_does_not_say_whose_side_someone_is_on() {
    let bench = Bench::new(&["chat"], "");
    let by_handle = Party { keys: vec![Key::new("slack", "U1")], ..Party::default() };
    bench.source("chat").put("a", mail("A", by_handle, person("Vic", "vic@fund.test"), "words"));
    bench.take("chat");
    let sides = bench.ask("ann", "select side from parties order by ord");
    assert_eq!(
        sides.iter().map(|row| row["side"].as_str().unwrap()).collect::<Vec<_>>(),
        ["unknown", "them"]
    );
}

/// That they are one was shown once. That the item is deleted does not make them two: a person can.
#[test]
fn a_join_stays_when_its_item_is_gone_until_a_person_parts_them() {
    let bench = Bench::new(&["docs"], "");
    let ben = person("Ben", "ben@acme.test");
    let owl =
        Party { name: Some("nightowl".into()), keys: vec![Key::new("chat", "owl")], ..Party::default() };
    let mut both = person("Vic", "vic@fund.test");
    both.keys.push(Key::new("chat", "owl"));
    // The item that names both comes first, so that neither key was known.
    bench.source("docs").put("c", mail("Who is the owl", both.clone(), ben.clone(), "it is Vic"));
    bench.source("docs").put("a", mail("Rant", owl, ben.clone(), "this is bad"));
    bench
        .source("docs")
        .put("b", mail("Offer", person("Vic Reed", "vic@fund.test"), ben.clone(), "we love it"));
    bench.take("docs");
    let people = || {
        let sql = "select distinct p.person_id from parties p join items i on i.id = p.item_id
                   where i.title in ('Rant', 'Offer') and p.side <> 'us'";
        bench.ask("ann", sql).len()
    };
    assert_eq!(people(), 1);
    bench.source("docs").delete("c");
    bench.take("docs");
    assert_eq!(people(), 1);
    let (vic, owl) = (entity(&bench, "email:vic@fund.test"), entity(&bench, "chat:owl"));
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    store.write(|tx| identity::part(tx, config, clock, &vic, &owl, "ann")).unwrap();
    assert_eq!(people(), 2);
    bench.source("docs").put("d", mail("Who is the owl", both, ben, "it is Vic"));
    bench.take("docs");
    assert_eq!(people(), 2, "what a person said stands");
}

#[test]
fn a_join_a_person_made_needs_no_item() {
    let bench = bench_with(&[("A", "a@one.test"), ("B", "b@two.test")]);
    let (a, b) = (entity(&bench, "domain:one.test"), entity(&bench, "domain:two.test"));
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    let link = Link { rule: "said so", by: "ann", item: None };
    store.write(|tx| identity::join(tx, config, clock, &a, &b, &link)).unwrap();
    bench.brain.engine().sync().unwrap();
    bench.take_all("mail");
    assert_eq!(organisations(&bench), 1);
}
