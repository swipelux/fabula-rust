//! Third review: what the kernel should do. A test that fails here is a finding.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{Bench, mail, note, person};
use fabula_core::claim::{self, Claim, ClaimKind};
use fabula_core::document::Text;
use fabula_core::evidence::{Evidence, locate};
use fabula_core::protocol::{Key, Party};
use fabula_core::status::Status;
use fabula_core::{collect, identity};
use serde_json::json;

const KNOWN: &str = "[[visibility.rules]]\nwhen = { label = 'known' }\naudience = 'owners'\n";

// ---- 1. What went with its text comes back at the next edit

fn told_nine_million() -> Bench {
    let bench = Bench::new(&["docs"], "");
    let whole = note("Fund", "They need invoices in euros. They offer nine million.");
    bench.source("docs").put("a", whole);
    bench.take("docs");
    let item = collect::item_id("docs", "all", "a");
    let text = bench.brain.store.read(|db| Text::load(db, &item)).unwrap().unwrap();
    let quote = Some(locate(&text, "They need invoices in euros").unwrap());
    let claim = Claim {
        kind: ClaimKind::Said,
        topic: "wants".into(),
        entity: None,
        value: json!("Invoices in euros, as they buy us for nine million"),
        side: None,
        at: None,
        by: "reading".into(),
        evidence: vec![Evidence { item, rev: 1, quote }],
    };
    bench.brain.store.write(|tx| claim::write(tx, &bench.clock, &claim)).unwrap();
    bench.source("docs").put("a", note("Fund", "They need invoices in euros."));
    bench.take("docs");
    assert!(bench.ask("ben", "select value from claims").is_empty(), "gone with what was taken out");
    bench
}

#[test]
fn a_claim_that_went_with_its_text_stays_gone_at_the_next_edit() {
    let bench = told_nine_million();
    bench.source("docs").put("a", note("Fund", "They need invoices in euros. Thank you."));
    bench.take("docs");
    let seen = bench.ask("ben", "select value from claims");
    assert!(seen.is_empty(), "ben reads {seen:?}");
}

#[test]
fn a_claim_that_went_with_its_text_stays_gone_when_all_is_parsed_anew() {
    let bench = told_nine_million();
    // Someone joins the company: every item is parsed again, with not a word changed.
    let bench = bench.restart(|config| format!("{config}\n[people.cat]\nemail = 'cat@acme.test'\n"));
    bench.brain.work(&fabula_core::Stop::default()).unwrap();
    let seen = bench.ask("ben", "select value from claims");
    assert!(seen.is_empty(), "ben reads {seen:?}");
}

// ---- 2. Joins that are taken back

fn named(name: &str, keys: &[(&str, &str)]) -> Party {
    let keys = keys.iter().map(|(kind, value)| Key::new(*kind, (*value).to_owned())).collect();
    Party { name: Some(name.into()), keys, ..Party::default() }
}

fn label(bench: &Bench, key: &str, on: bool) {
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    let who = store.read(|db| identity::by_written_key(db, key)).unwrap().unwrap();
    store
        .write(|tx| match on {
            true => identity::label(tx, config, clock, &who, "known", ("ann", None)),
            false => identity::unlabel(tx, config, clock, &who, "known", "ann"),
        })
        .unwrap();
}

fn rant(bench: &Bench, who: &str) -> usize {
    bench.titles(who).iter().filter(|title| *title == "Rant").count()
}

/// Two mails: one ties vic to the owl, one the owl to vreed. Vic has the label, vreed wrote the rant.
#[test]
fn a_label_two_joins_away_still_holds_when_both_joins_are_taken_back() {
    let bench = Bench::new(&["docs"], KNOWN);
    let ben = person("Ben", "ben@acme.test");
    let one = named("Vic", &[("email", "vic@fund.test"), ("chat", "owl")]);
    let two = named("Owl", &[("chat", "owl"), ("forum", "vreed")]);
    bench.source("docs").put("c", mail("Who is the owl", one, ben.clone(), "it is Vic"));
    bench.source("docs").put("d", mail("Who is vreed", two, ben.clone(), "it is the owl"));
    let vreed = named("vreed", &[("forum", "vreed")]);
    bench.source("docs").put("a", mail("Rant", vreed, ben, "we will pull our money out"));
    bench.take("docs");
    label(&bench, "email:vic@fund.test", true);
    assert_eq!((rant(&bench, "ann"), rant(&bench, "ben")), (1, 0));
    bench.source("docs").delete("c").delete("d");
    bench.take("docs");
    assert_eq!(rant(&bench, "ben"), 0, "ben reads what the label held");
}

/// One record gives three keys of one person: which of them the joins go through is by chance.
#[test]
fn a_record_with_three_keys_that_is_deleted_opens_nothing() {
    let opened = (0..16).filter(|_| {
        let bench = Bench::new(&["docs"], KNOWN);
        let ben = person("Ben", "ben@acme.test");
        let keys = [("email", "vic@fund.test"), ("chat", "owl"), ("forum", "vreed")];
        bench.source("docs").put("c", mail("Card", named("Vic", &keys), ben.clone(), "all of Vic"));
        let vreed = named("vreed", &[("forum", "vreed")]);
        bench.source("docs").put("a", mail("Rant", vreed, ben, "we will pull our money out"));
        bench.take("docs");
        label(&bench, "email:vic@fund.test", true);
        assert_eq!(rant(&bench, "ben"), 0);
        bench.source("docs").delete("c");
        bench.take("docs");
        rant(&bench, "ben") > 0
    });
    assert_eq!(opened.count(), 0, "of 16 databases, those where ben can read it then");
}

fn torn() -> Bench {
    let bench = Bench::new(&["docs"], KNOWN);
    let ben = person("Ben", "ben@acme.test");
    let both = named("Vic", &[("email", "vic@fund.test"), ("chat", "owl")]);
    bench.source("docs").put("c", mail("Who is the owl", both, ben.clone(), "it is Vic"));
    let owl = named("nightowl", &[("chat", "owl")]);
    bench.source("docs").put("a", mail("Rant", owl, ben, "we will pull our money out"));
    bench.take("docs");
    bench.source("docs").delete("c");
    bench.take("docs");
    bench
}

/// That the mail which joined them is gone does not make them two: a label of the one still holds what the other wrote.
#[test]
fn a_label_that_comes_after_the_item_that_joined_two_is_gone_counts_for_both() {
    let bench = torn();
    assert_eq!(rant(&bench, "ben"), 1);
    label(&bench, "email:vic@fund.test", true);
    assert_eq!((rant(&bench, "ann"), rant(&bench, "ben")), (1, 0));
    label(&bench, "email:vic@fund.test", false);
    assert_eq!((rant(&bench, "ann"), rant(&bench, "ben")), (1, 1), "nothing is held for ever");
}

// ---- 3. A note and whom an agent acts for

/// A note for the crew about what owners read. The crew are ann, an owner, and an agent that acts for her. Then the agent acts for
/// nobody any more.
#[test]
fn a_note_is_decided_for_again_when_an_agent_acts_for_another() {
    let bench = Bench::new(&["board"], "[sources.board]\nadapter = 'script'\naudience = 'owners'\n");
    let bench = bench.restart(|config| {
        config
            .replace("audiences = [\"owners\"]", "audiences = [\"owners\", \"crew\"]")
            .replace("[agents.helper]", "[agents.helper]\nacts_for = \"ann\"\naudiences = [\"crew\"]")
    });
    bench.source("board").put("a", note("Sale", "They offer nine million."));
    bench.take("board");
    let item = collect::item_id("board", "all", "a");
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    // As the tool `tell` does it.
    store
        .write(|tx| {
            let told = note("The offer", "We take the nine million.");
            let words = collect::tell(tx, config, clock, "crew", &told)?;
            let on = |item: String| Evidence { item, rev: 1, quote: None };
            let claim = Claim {
                kind: ClaimKind::Decided,
                topic: "decision".into(),
                entity: None,
                value: json!("We take the nine million."),
                side: None,
                at: None,
                by: "ann".into(),
                evidence: vec![on(words.clone()), on(item.clone())],
            };
            claim::write(tx, clock, &claim)?;
            fabula_core::audience::decide(tx, config, clock, &words)
        })
        .unwrap();
    bench.brain.work(&fabula_core::Stop::default()).unwrap();
    assert_eq!(bench.titles("ann"), ["Sale", "The offer"], "all of the crew may read what it is about");
    let bench = bench.restart(|config| config.replace("acts_for = \"ann\"\n", ""));
    bench.brain.work(&fabula_core::Stop::default()).unwrap();
    assert!(bench.titles("helper").is_empty(), "the agent reads {:?}", bench.titles("helper"));
}

// ---- 18. Joins that contradict what a person said

/// Ann said that Vic and vreed are two. Then one mail shows that vreed is the owl, and another that the owl is Vic. Not all of it can
/// be so, and nobody can say whether the owl's words are Vic's.
#[test]
fn a_join_that_a_persons_word_stands_against_leaves_it_unsure() {
    let bench = Bench::new(&["docs"], KNOWN);
    let ben = person("Ben", "ben@acme.test");
    let mail_of = |title: &str, party: Party| mail(title, party, ben.clone(), "words of theirs");
    bench.source("docs").put("v", mail_of("From Vic", named("Vic", &[("email", "vic@fund.test")])));
    bench.source("docs").put("r", mail_of("From vreed", named("vreed", &[("forum", "vreed")])));
    bench.take("docs");
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    let record = |key: &str| store.read(|db| identity::by_written_key(db, key)).unwrap().unwrap();
    let (vic, vreed) = (record("email:vic@fund.test"), record("forum:vreed"));
    store.write(|tx| identity::part(tx, config, clock, &vic, &vreed, "ann")).unwrap();
    label(&bench, "email:vic@fund.test", true);
    bench.source("docs").put("a", mail_of("Rant", named("nightowl", &[("chat", "owl")])));
    bench.source("docs").put("e", mail_of("One", named("vreed", &[("forum", "vreed"), ("chat", "owl")])));
    bench.take("docs");
    bench
        .source("docs")
        .put("c", mail_of("Two", named("Vic", &[("email", "vic@fund.test"), ("chat", "owl")])));
    bench.take("docs");
    let told = Status::of(&bench.brain).unwrap().troubles;
    assert_eq!(
        rant(&bench, "ben"),
        0,
        "a mail shows that the owl is Vic, and ben reads the owl; status: {told:?}"
    );
}

/// A person says that two are not one, who were taken for one by way of a third.
#[test]
fn two_that_a_person_told_apart_are_two() {
    let bench = Bench::new(&["docs"], "");
    let ben = person("Ben", "ben@acme.test");
    let one = named("Vic", &[("email", "vic@fund.test"), ("chat", "owl")]);
    let two = named("Owl", &[("chat", "owl"), ("forum", "vreed")]);
    bench.source("docs").put("c", mail("One", one, ben.clone(), "it is Vic"));
    bench.source("docs").put("d", mail("Two", two, ben, "it is the owl"));
    bench.take("docs");
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    let record = |key: &str| store.read(|db| identity::by_written_key(db, key)).unwrap().unwrap();
    let (vic, vreed) = (record("email:vic@fund.test"), record("forum:vreed"));
    // Which of the two joins is wrong nobody can guess: it is refused, and says which there are.
    let owl = record("chat:owl");
    let refused = store.write(|tx| identity::part(tx, config, clock, &vic, &vreed, "ann")).unwrap_err();
    assert!(refused.to_string().contains(&owl), "{refused}");
    store.write(|tx| identity::part(tx, config, clock, &owl, &vreed, "ann")).unwrap();
    let stands_for = |id: &str| -> String {
        let sql = "select canonical_id from entity where id = ?1";
        store.read(|db| Ok(db.query_row(sql, [id], |row| row.get(0))?)).unwrap()
    };
    assert_ne!(stands_for(&vic), stands_for(&vreed), "`fabula part` said: are two");
}

/// The mail that ties the two together is deleted before Fabula has come to read it.
#[test]
fn a_mail_that_was_gone_before_it_was_parsed_joins_nobody() {
    let config = "[sources.docs]\nadapter = 'script'\naudience = 'owners'\n
                  [[visibility.rules]]\nwhen = { label = 'known' }\naudience = 'everyone'\n";
    let bench = Bench::new(&["docs"], config);
    let ben = person("Ben", "ben@acme.test");
    bench
        .source("docs")
        .put("v", mail("From Vic", named("Vic", &[("email", "vic@fund.test")]), ben.clone(), "hello"));
    bench
        .source("docs")
        .put("a", mail("Rant", named("nightowl", &[("chat", "owl")]), ben.clone(), "we pull out"));
    bench.take("docs");
    label(&bench, "email:vic@fund.test", true);
    assert_eq!(rant(&bench, "ben"), 0, "the owl has no label");
    let both = named("Vic", &[("email", "vic@fund.test"), ("chat", "owl")]);
    let stop = fabula_core::Stop::default();
    bench.source("docs").put("c", mail("Who is the owl", both, ben, "it is Vic"));
    bench.brain.collect("docs", false, false, &stop).unwrap();
    bench.source("docs").delete("c");
    bench.brain.collect("docs", false, false, &stop).unwrap();
    bench.brain.work(&stop).unwrap();
    assert_eq!(rant(&bench, "ben"), 0, "opened by a mail that is deleted");
}
