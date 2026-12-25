//! Fourth review: what the kernel should do. A test that fails here is a finding.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{Bench, mail, note, person};
use fabula_core::claim::{self, Claim, ClaimKind};
use fabula_core::document::Text;
use fabula_core::evidence::{Evidence, locate};
use fabula_core::protocol::{Document, DocumentKind, Key, Party, Readers, Segment};
use fabula_core::{collect, identity};
use serde_json::json;

fn named(name: &str, keys: &[(&str, &str)]) -> Party {
    let keys = keys.iter().map(|(kind, value)| Key::new(*kind, (*value).to_owned())).collect();
    Party { name: Some(name.into()), keys, ..Party::default() }
}

/// As `what_items_and_a_person_say_apart_is_read_by_the_fewer`, but vreed has a label too, whose rule comes first. If the owl is Vic,
/// the rant is for owners; if vreed, for everyone. It cannot be both.
#[test]
fn of_two_labels_in_doubt_the_one_that_opens_does_not_win() {
    let rules = "[[visibility.rules]]\nwhen = { label = 'customer' }\naudience = 'everyone'\n\
                 [[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";
    let bench = Bench::new(&["docs"], rules);
    let ben = person("Ben", "ben@acme.test");
    let put = |id: &str, keys: &[(&str, &str)]| {
        bench.source("docs").put(id, mail(id, named(id, keys), ben.clone(), "words of theirs"));
        bench.take("docs");
    };
    let (vic, owl, vreed) = (("email", "vic@home.test"), ("chat", "owl"), ("forum", "vreed"));
    put("Of Vic", &[vic]);
    put("Of vreed", &[vreed]);
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    let record = |key: &str| store.read(|db| identity::by_written_key(db, key)).unwrap().unwrap();
    let (is_vic, is_vreed) = (record("email:vic@home.test"), record("forum:vreed"));
    store.write(|tx| identity::part(tx, config, clock, &is_vic, &is_vreed, "ann")).unwrap();
    store.write(|tx| identity::label(tx, config, clock, &is_vic, "investor", ("ann", None))).unwrap();
    store.write(|tx| identity::label(tx, config, clock, &is_vreed, "customer", ("ann", None))).unwrap();
    put("Rant", &[owl]);
    put("One", &[vreed, owl]);
    put("Two", &[vic, owl]);
    let rant = bench.titles("ben").iter().filter(|title| *title == "Rant").count();
    assert_eq!(rant, 0, "a mail shows that the owl is Vic, whose words are for owners");
}

/// Two people answer the same. One takes the answer back.
#[test]
fn a_claim_goes_when_one_of_two_equal_lines_is_taken_out() {
    let bench = Bench::new(&["docs"], "");
    let talk = |lines: &[(usize, &str)]| Document {
        kind: DocumentKind::Conversation,
        channel: "chat".into(),
        title: Some("Day".into()),
        parties: vec![person("Vic", "vic@fund.test"), person("Una", "una@fund.test")],
        segments: lines.iter().map(|(who, words)| Segment::by(*who, *words)).collect(),
        ..Document::default()
    };
    let asked = (0, "Shall we sell our shares?");
    bench.source("docs").put("a", talk(&[asked, (0, "Yes."), (1, "Yes.")]));
    bench.take("docs");
    let item = collect::item_id("docs", "all", "a");
    let text = bench.brain.store.read(|db| Text::load(db, &item)).unwrap().unwrap();
    let quote = Some(locate(&text, "Shall we sell our shares?").unwrap());
    let claim = Claim {
        kind: ClaimKind::Said,
        topic: "wants".into(),
        entity: None,
        value: json!("Vic and Una both want to sell"),
        side: None,
        at: None,
        by: "reading".into(),
        evidence: vec![Evidence { item, rev: 1, quote }],
    };
    bench.brain.store.write(|tx| claim::write(tx, &bench.clock, &claim)).unwrap();
    bench.source("docs").put("a", talk(&[asked, (1, "Yes.")]));
    bench.take("docs");
    let seen = bench.ask("ben", "select value from claims");
    assert!(seen.is_empty(), "Vic took it back, and ben reads {seen:?}");
}

/// One thing that lies in two places is for both who have it. Another thing that bears its id is not.
#[test]
fn whoever_had_a_copy_reads_it_but_not_another_thing_with_its_id() {
    let bench = Bench::new(&["docs"], "");
    let give = |who: &str, words: &str| {
        let readers = Readers::Also(vec![format!("{who}@acme.test")]);
        bench.source("docs").put_for("a", note(words, words), readers);
        bench.take("docs");
        (bench.titles("ann"), bench.titles("ben"))
    };
    let words = |text: &str| vec![text.to_owned()];
    assert_eq!(give("ann", "Offer"), (words("Offer"), vec![]));
    assert_eq!(give("ben", "Offer"), (words("Offer"), words("Offer")));
    assert_eq!(give("ann", "Raise"), (words("Raise"), vec![]), "ben had another");
}
