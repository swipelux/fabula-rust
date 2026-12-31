//! Everything can be taken back, and unknown is not empty.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{Bench, mail, note, person};
use fabula_core::claim::{self, Claim, ClaimKind};
use fabula_core::document::Text;
use fabula_core::evidence::{Evidence, locate};
use fabula_core::protocol::Readers;
use fabula_core::{collect, identity};
use serde_json::json;

/// Writes what a reading would: a claim resting on a quote in each of these items.
fn claim(bench: &Bench, topic: &str, quotes: &[(&str, &str, &str)]) -> String {
    let evidence = quotes.iter().map(|(source, external, words)| {
        let item = collect::item_id(source, "all", external);
        let text = bench.brain.store.read(|db| Text::load(db, &item)).unwrap().unwrap();
        Evidence { item, rev: 1, quote: Some(locate(&text, words).unwrap()) }
    });
    let claim = Claim {
        kind: ClaimKind::Said,
        topic: topic.into(),
        entity: None,
        value: json!("yes"),
        side: None,
        at: None,
        by: "test".into(),
        evidence: evidence.collect(),
    };
    bench.brain.store.write(|tx| claim::write(tx, &bench.clock, &claim)).unwrap()
}

fn topics(bench: &Bench, who: &str) -> Vec<String> {
    let rows = bench.ask(who, "select topic from claims order by topic");
    rows.iter().map(|row| row["topic"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn what_no_rule_covers_is_held() {
    let bench = Bench::new(&["docs"], "[sources.docs]\nadapter = 'script'\n");
    bench.source("docs").put("a", note("A", "words"));
    bench.take("docs");
    assert!(bench.titles("ann").is_empty());
    assert_eq!(bench.count("select count(*) from item where why = 'no rule covers it'"), 1);
}

#[test]
fn a_sources_own_list_of_readers_is_kept_and_an_unread_one_holds_the_item() {
    let bench = Bench::new(&["chat"], "");
    let only_ben = Readers::Only(vec!["Ben@acme.test".into(), "stranger@else.test".into()]);
    bench.source("chat").put_for("a", note("For Ben", "words"), only_ben);
    bench.source("chat").put_for("b", note("Nobody knows", "words"), Readers::Unknown);
    bench.take("chat");
    assert_eq!(bench.titles("ben"), ["For Ben"]);
    assert!(bench.titles("ann").is_empty());
    assert!(bench.titles("helper").is_empty(), "an agent that acts for nobody is on no list");
}

#[test]
fn a_change_of_readers_alone_counts_without_a_new_revision() {
    let bench = Bench::new(&["chat"], "");
    bench.source("chat").put("a", note("A", "words"));
    bench.take("chat");
    assert_eq!(bench.titles("ann"), ["A"]);
    bench.source("chat").put_for("a", note("A", "words"), Readers::Only(vec!["ben@acme.test".into()]));
    assert_eq!(bench.take("chat").same, 1);
    assert!(bench.titles("ann").is_empty());
    assert_eq!(bench.titles("ben"), ["A"]);
}

#[test]
fn a_claim_from_two_audiences_shows_only_to_who_is_in_both() {
    let bench = Bench::new(&["docs", "board"], "[sources.board]\nadapter = 'script'\naudience = 'owners'\n");
    bench.source("docs").put("a", note("A", "we open in May"));
    bench.source("board").put("b", note("B", "the money is there"));
    bench.take("docs");
    bench.take("board");
    claim(&bench, "open", &[("docs", "a", "open in May")]);
    claim(&bench, "both", &[("docs", "a", "open in May"), ("board", "b", "the money is there")]);
    assert_eq!(topics(&bench, "ann"), ["both", "open"]);
    assert_eq!(topics(&bench, "ben"), ["open"]);
}

#[test]
fn a_deleted_item_takes_its_claims_with_it() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "we open in May"));
    bench.take("docs");
    claim(&bench, "open", &[("docs", "a", "open in May")]);
    bench.source("docs").delete("a");
    bench.take("docs");
    assert!(topics(&bench, "ann").is_empty());
}

#[test]
fn a_quote_moves_with_its_words_and_goes_when_anything_is_taken_out() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "We open in May. The rent is paid."));
    bench.take("docs");
    claim(&bench, "open", &[("docs", "a", "open in May")]);
    claim(&bench, "rent", &[("docs", "a", "The rent is paid")]);
    bench.source("docs").put("a", note("A", "Good news. We open in May. The rent is paid."));
    bench.take("docs");
    assert_eq!(topics(&bench, "ann"), ["open", "rent"]);
    let quote = &bench.ask("ann", "select quote, start from evidence order by start desc")[0];
    assert_eq!(
        (quote["quote"].as_str().unwrap(), quote["start"].as_i64().unwrap()),
        ("The rent is paid", 27)
    );
    // What a model wrote of the rent may tell of May, in words of its own.
    bench.source("docs").put("a", note("A", "Good news. The rent is paid."));
    bench.take("docs");
    assert!(topics(&bench, "ann").is_empty());
}

#[test]
fn a_label_moves_every_item_of_its_company_at_once() {
    let rule = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";
    let bench = Bench::new(&["mail"], rule);
    let (ben, vic) = (person("Ben", "ben@acme.test"), person("Vic", "vic@fund.test"));
    bench.source("mail").put("a", mail("Terms", vic, ben, "here are the terms we spoke of"));
    bench.take("mail");
    claim(&bench, "terms", &[("mail", "a", "here are the terms")]);
    assert_eq!((bench.titles("ben").len(), topics(&bench, "ben").len()), (1, 1));

    let store = &bench.brain.store;
    let fund = store.read(|db| identity::by_written_key(db, "domain:fund.test")).unwrap().unwrap();
    let label = |on: bool| {
        store
            .write(|tx| match on {
                true => {
                    identity::label(tx, &bench.brain.config, &bench.clock, &fund, "investor", ("ann", None))
                }
                false => identity::unlabel(tx, &bench.brain.config, &bench.clock, &fund, "investor", "ann"),
            })
            .unwrap();
    };
    label(true);
    // No step has run since.
    assert!(bench.titles("ben").is_empty() && topics(&bench, "ben").is_empty());
    assert_eq!((bench.titles("ann").len(), topics(&bench, "ann").len()), (1, 1));
    label(false);
    assert_eq!(bench.titles("ben").len(), 1);
}

#[test]
fn a_changed_rule_counts_from_the_first_answer_after_a_start() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("Salary review", "words")).put("b", note("Lunch", "words"));
    bench.take("docs");
    assert_eq!(bench.titles("ben").len(), 2);
    let rule = "\n[[visibility.rules]]\nwhen = { title_words = ['salary'] }\naudience = 'owners'\n";
    let bench = bench.restart(|config| format!("{config}{rule}"));
    assert_eq!(bench.titles("ben"), ["Lunch"]);
    assert_eq!(bench.titles("ann"), ["Lunch", "Salary review"]);
}

#[test]
fn noise_shows_to_nobody() {
    let bench = Bench::new(&["mail"], "");
    let mut document = note("Your receipt", "thank you");
    document.noise = Some("automatic mail".into());
    bench.source("mail").put("a", document);
    bench.take("mail");
    assert!(bench.titles("ann").is_empty());
}

#[test]
fn a_new_revision_is_hidden_until_it_is_parsed() {
    let bench = Bench::new(&["docs"], "");
    bench.source("docs").put("a", note("A", "words"));
    bench.take("docs");
    bench.source("docs").put("a", note("A", "other words"));
    bench.brain.collect("docs", false, false, &fabula_core::Stop::default()).unwrap();
    assert!(bench.titles("ann").is_empty());
    bench.brain.work(&fabula_core::Stop::default()).unwrap();
    assert_eq!(bench.titles("ann"), ["A"]);
}

#[test]
fn a_name_known_only_from_a_hidden_item_is_not_told() {
    let bench = Bench::new(&["mail", "board"], "[sources.board]\nadapter = 'script'\naudience = 'owners'\n");
    let ben = person("Ben", "ben@acme.test");
    bench
        .source("mail")
        .put("a", mail("Hello", person("V. Reed", "vic@fund.test"), ben.clone(), "hello there"));
    let secret = person("Victor Reed, buyer of Acme", "vic@fund.test");
    bench.source("board").put("b", mail("Sale", secret.clone(), ben.clone(), "about the sale"));
    bench.source("board").put("c", mail("Sale 2", secret, ben, "about the sale again"));
    bench.take("mail");
    bench.take("board");
    let names = |who: &str| -> Vec<String> {
        let rows = bench.ask(who, "select name from entities where kind = 'person' order by name");
        rows.iter().map(|row| row["name"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(names("ben"), ["Ben", "V. Reed"]);
    assert_eq!(names("ann"), ["Ben", "Victor Reed, buyer of Acme"]);
}

#[test]
fn a_stream_its_source_no_longer_names_is_held_until_it_is_named_again() {
    let bench = Bench::new(&["chat"], "");
    bench.source("chat").put("a", note("Layoffs", "in March"));
    bench.take("chat");
    assert_eq!(bench.titles("ben").len(), 1);
    // Closed, renamed or removed: we cannot tell which.
    bench.source("chat").unlist(true);
    bench.brain.collect("chat", false, false, &fabula_core::Stop::default()).unwrap();
    assert!(bench.titles("ben").is_empty() && bench.titles("ann").is_empty());
    bench.source("chat").unlist(false);
    assert!(bench.take("chat").full, "it is read from its start, as anything may have changed");
    assert_eq!(bench.titles("ben").len(), 1);
}

#[test]
fn a_streams_shorter_list_counts_for_what_was_given_long_ago() {
    let bench = Bench::new(&["chat"], "");
    bench.source("chat").put("a", note("Layoffs", "in March"));
    bench.take("chat");
    bench.source("chat").all_read_by(Readers::Only(vec!["ann@acme.test".into()]));
    bench.brain.collect("chat", false, false, &fabula_core::Stop::default()).unwrap();
    assert!(bench.titles("ben").is_empty());
    assert_eq!(bench.titles("ann").len(), 1);
}

#[test]
fn an_address_that_goes_to_another_person_does_not_bring_the_old_ones_mail() {
    let bench = Bench::new(&["board"], "[sources.board]\nadapter = 'script'\naudience = 'owners'\n");
    bench.source("board").put_for("a", note("For ann", "words"), Readers::Only(vec!["ann@acme.test".into()]));
    bench.take("board");
    assert_eq!((bench.titles("ann").len(), bench.titles("ben").len()), (1, 0));
    let bench = bench.restart(|config| {
        config
            .replace("email = \"ann@acme.test\"", "email = \"ann.lee@acme.test\"")
            .replace("email = \"ben@acme.test\"", "email = \"ann@acme.test\"")
    });
    // He has her address and is no owner. No step has run since the start.
    assert!(bench.titles("ben").is_empty());
}

#[test]
fn an_answer_for_several_is_for_each_of_them_however_often_it_is_said() {
    let bench = Bench::new(&["board"], "[sources.board]\nadapter = 'script'\naudience = 'owners'\n");
    bench.source("board").put("b", note("For owners", "words"));
    bench.take("board");
    let (ann, ben) = (bench.who("ann"), bench.who("ben"));
    let sees = |who: &fabula_core::Who| {
        bench.brain.reader(who).unwrap().query("select title from items", &[], 9).unwrap().rows.len()
    };
    assert_eq!(sees(&ann), 1);
    let one = std::slice::from_ref::<fabula_core::Who>;
    assert_eq!(sees(&ann.beside(one(&ben)).beside(one(&ann))), 0);
    assert_eq!(sees(&ann.within(&["owners".into()]).within(&["everyone".into()])), 0);
}

/// Ann's own mail is for her alone, but for what she writes with a customer.
const ANNS_MAIL: &str = "[[visibility.rules]]\nwhen = { source = 'mail', label = 'customer' }\naudience = 'everyone'\n\
                         [[visibility.rules]]\nwhen = { source = 'mail', person = 'ann' }\naudience = 'owners'\n";

#[test]
fn a_rule_can_ask_whether_a_person_of_ours_took_part() {
    let bench = Bench::new(&["mail", "chat"], ANNS_MAIL);
    let (ann, ben) = (person("Ann", "Ann@acme.test"), person("Ben", "ben@acme.test"));
    let (kim, lea) = (person("Kim", "kim@lake.test"), person("Lea", "lea@home.test"));
    bench.source("mail").put("a", mail("An offer", ann.clone(), lea.clone(), "Do you want to join us?"));
    bench.source("mail").put("b", mail("Lunch", ben.clone(), lea, "At noon?"));
    bench.source("mail").put("c", mail("Prices", kim, ann.clone(), "What does it cost?"));
    bench.source("chat").put("d", mail("In a channel", ann, ben, "Hello."));
    bench.take("mail");
    bench.take("chat");
    assert_eq!(bench.titles("ben"), ["In a channel", "Lunch"]);
    assert_eq!(bench.titles("ann"), ["An offer", "In a channel", "Lunch", "Prices"]);
    let lake = bench.ask("ann", "select id from entities where name = 'lake.test' or name = 'Lake'");
    let lake = lake.first().map(|row| row["id"].as_str().unwrap().to_owned());
    let lake = lake.unwrap_or_else(|| entity_of(&bench, "lake.test"));
    let (config, clock) = (&bench.brain.config, &bench.clock);
    bench
        .brain
        .store
        .write(|tx| identity::label(tx, config, clock, &lake, "customer", ("ann", None)))
        .unwrap();
    assert_eq!(bench.titles("ben"), ["In a channel", "Lunch", "Prices"]);
}

fn entity_of(bench: &Bench, domain: &str) -> String {
    let sql = "select entity_id from entity_key where kind = 'domain' and value = ?1";
    bench.brain.store.read(|db| Ok(db.query_row(sql, [domain], |row| row.get(0))?)).unwrap()
}

/// Ben has another address now, and his old one went to Ann. What was written to it before was for him.
#[test]
fn a_rule_for_a_person_goes_by_who_had_the_address_then() {
    let rule = "[[visibility.rules]]\nwhen = { person = 'ben' }\naudience = 'owners'\n";
    let bench = Bench::new(&["mail"], rule);
    let before = mail("Before", person("Lea", "lea@home.test"), person("Ben", "ben@acme.test"), "Hello.");
    bench.source("mail").put("a", before);
    bench.take("mail");
    assert_eq!((bench.titles("ben").len(), bench.titles("ann").len()), (0, 1));
    let bench = bench.restart(|config| {
        config
            .replace(
                "email = \"ben@acme.test\"",
                "email = \"ben.ray@acme.test\"\nformer = [\"ben@acme.test\"]",
            )
            .replace("email = \"ann@acme.test\"", "email = \"ben@acme.test\"\nsince = \"2026-02-01\"")
    });
    assert_eq!((bench.titles("ben").len(), bench.titles("ann").len()), (0, 1));
}

#[test]
fn a_rule_for_someone_there_is_not_is_a_mistake() {
    let folder = std::env::temp_dir();
    let rule = "[[visibility.rules]]\nwhen = { person = 'anne' }\naudience = 'owners'\n";
    let wrong = fabula_core::Config::parse(&format!("{}\n{rule}", common::COMPANY), &folder).unwrap_err();
    assert!(wrong.to_string().contains("no person `anne`"), "{wrong}");
}

/// Ben may read the talk in the channel, whoever is in it. That they are an investor he learns nowhere.
#[test]
fn a_label_is_not_told_to_whom_it_keeps_things_from() {
    let rules = "[[visibility.rules]]\nwhen = { source = 'chat' }\naudience = 'everyone'\n\
                 [[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";
    let bench = Bench::new(&["chat"], rules);
    let vic = person("Vic", "vic@fund.test");
    bench.source("chat").put("a", mail("Hello", vic, person("Ben", "ben@acme.test"), "Hello."));
    bench.take("chat");
    let fund = entity_of(&bench, "fund.test");
    for label in ["investor", "customer"] {
        let (config, clock) = (&bench.brain.config, &bench.clock);
        bench
            .brain
            .store
            .write(|tx| identity::label(tx, config, clock, &fund, label, ("ann", None)))
            .unwrap();
    }
    let told = |who: &str| {
        let rows = bench.ask(who, "select label from labels order by label");
        rows.iter().map(|row| row["label"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(bench.titles("ben"), ["Hello"]);
    assert_eq!(told("ann"), ["customer", "investor"]);
    assert_eq!(told("ben"), ["customer"]);
    assert_eq!(told("helper"), ["customer"]);
}
