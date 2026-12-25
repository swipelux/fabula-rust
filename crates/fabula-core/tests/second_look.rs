//! What a second review found, and must not come back.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{Bench, COMPANY, ScriptModule, mail, note, person};
use fabula_core::claim::{self, Claim, ClaimKind};
use fabula_core::document::Text;
use fabula_core::evidence::{Evidence, locate};
use fabula_core::protocol::{Key, Party, Readers};
use fabula_core::{Brain, Config, Module, Stop, collect, identity};
use serde_json::json;

const SALARY: &str = "\n[[visibility.rules]]\nwhen = { title_words = ['salary'] }\naudience = 'owners'\n";

/// Another process on the same database, with a config of its own.
fn beside(bench: &Bench, config: &str) -> Brain {
    let config = Config::parse(config, &bench.brain.config.root).unwrap();
    let modules: Vec<Box<dyn Module>> = vec![Box::new(ScriptModule(bench.scripts.clone()))];
    Brain::open(config, &modules, bench.clock.clone()).unwrap()
}

fn titles(brain: &Brain, who: &str) -> Vec<String> {
    let who = fabula_core::Who::named(&brain.config, who).unwrap();
    let rows =
        brain.reader(&who).unwrap().query("select title from items order by title", &[], 99).unwrap().rows;
    rows.iter().map(|row| row["title"].as_str().unwrap().to_owned()).collect()
}

/// The operator changes the config and runs any command (`fabula status`) before the service is started again.
#[test]
fn what_an_older_process_took_in_is_decided_by_the_new_rules_after_its_restart() {
    let bench = Bench::new(&["docs"], "");
    let new = format!("{COMPANY}\n[sources.docs]\nadapter = 'script'\naudience = 'everyone'\n{SALARY}");
    drop(beside(&bench, &new));
    // The service still runs with the old config.
    bench.source("docs").put("a", note("Salary review", "ann gets more"));
    bench.take("docs");
    // Now it is started again with the new one.
    let after = beside(&bench, &new);
    after.work(&Stop::default()).unwrap();
    assert_eq!(titles(&after, "ann"), ["Salary review"]);
    assert!(titles(&after, "ben").is_empty(), "ben reads {:?}", titles(&after, "ben"));
}

/// Two names of one person, tied together by one item. A label on the one; what the other wrote is what Ben sees or not. Gives how many
/// titles Ben sees while they are tied, and after that item was deleted.
fn tied_and_not(rule: &str) -> (usize, usize) {
    let bench = Bench::new(&["docs"], rule);
    let ben = person("Ben", "ben@acme.test");
    let owl =
        Party { name: Some("nightowl".into()), keys: vec![Key::new("chat", "owl")], ..Party::default() };
    let mut both = person("Vic", "vic@fund.test");
    both.keys.push(Key::new("chat", "owl"));
    bench.source("docs").put("c", mail("Who is the owl", both, ben.clone(), "it is Vic"));
    bench.source("docs").put("a", mail("Rant", owl, ben, "we will pull our money out"));
    bench.take("docs");
    let store = &bench.brain.store;
    let vic = store.read(|db| identity::by_written_key(db, "email:vic@fund.test")).unwrap().unwrap();
    store
        .write(|tx| identity::label(tx, &bench.brain.config, &bench.clock, &vic, "known", ("ann", None)))
        .unwrap();
    let rant = || bench.titles("ben").iter().filter(|title| *title == "Rant").count();
    let tied = rant();
    bench.source("docs").delete("c");
    bench.take("docs");
    (tied, rant())
}

/// Ids are random, and which of two records comes first with them: so each is tried on many databases.
const DATABASES: usize = 24;

/// The rule holds what an investor wrote under any of their names. The one mail that ties the names together is deleted.
#[test]
fn deleting_the_item_that_joined_two_does_not_open_what_a_label_held() {
    let rule = "[[visibility.rules]]\nwhen = { label = 'known' }\naudience = 'owners'\n";
    let seen: Vec<_> = (0..DATABASES).map(|_| tied_and_not(rule)).collect();
    assert!(seen.iter().all(|(tied, _)| *tied == 0));
    let opened = seen.iter().filter(|(_, after)| *after > 0).count();
    assert_eq!(opened, 0, "of {DATABASES} databases, those where ben can read it then");
}

/// Ann says that the owl is not Vic after all. The owl's label then no longer counts for what Vic wrote, whichever is named first and
/// whichever stood for both.
#[test]
fn parting_two_decides_anew_for_both() {
    let config = "[sources.docs]\nadapter = 'script'\naudience = 'owners'\n
                  [[visibility.rules]]\nwhen = { label = 'known' }\naudience = 'everyone'\n";
    let open = (0..DATABASES).filter(|turn| {
        let bench = Bench::new(&["docs"], config);
        let ben = person("Ben", "ben@acme.test");
        let mut both = person("Vic", "vic@fund.test");
        both.keys.push(Key::new("chat", "owl"));
        bench.source("docs").put("a", mail("Offer", person("Vic", "vic@fund.test"), ben.clone(), "we buy"));
        bench.source("docs").put("c", mail("Who is the owl", both, ben, "it is Vic"));
        bench.take("docs");
        let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
        let record = |key: &str| store.read(|db| identity::by_written_key(db, key)).unwrap().unwrap();
        let (vic, owl) = (record("email:vic@fund.test"), record("chat:owl"));
        store.write(|tx| identity::label(tx, config, clock, &owl, "known", ("ann", None))).unwrap();
        let offer = || bench.titles("ben").iter().any(|title| title == "Offer");
        assert!(offer(), "the label of the one opens it");
        let (a, b) = if turn % 2 == 0 { (&vic, &owl) } else { (&owl, &vic) };
        store.write(|tx| identity::part(tx, config, clock, a, b, "ann")).unwrap();
        offer()
    });
    assert_eq!(open.count(), 0, "of {DATABASES} databases, those where ben can still read it");
}

/// A claim's value is the model's own sentence over all it saw, the title too. What was private is taken out and the rest opened; the
/// quote still stands.
#[test]
fn a_claim_made_from_an_older_text_does_not_tell_what_was_taken_out_of_it() {
    let (euros, millions) = ("They need invoices in euros.", "They offer nine million.");
    let of_the_text = [note("Confidential: Fund", &format!("{euros} {millions}")), note("Fund", euros)];
    let of_the_title = [note("Confidential: Fund offers nine million", euros), note("Fund", euros)];
    for [before, after] in [of_the_text, of_the_title] {
        let rule = "[[visibility.rules]]\nwhen = { title_words = ['confidential'] }\naudience = 'owners'\n";
        let bench = Bench::new(&["docs"], rule);
        bench.source("docs").put("a", before);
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
        assert!(bench.ask("ben", "select value from claims").is_empty());
        bench.source("docs").put("a", after);
        bench.take("docs");
        assert_eq!(bench.titles("ben"), ["Fund"], "ben reads the item now");
        let seen = bench.ask("ben", "select value from claims");
        assert!(!format!("{seen:?}").contains("nine million"), "ben reads {seen:?}");
    }
}

/// A source with lists of its own is taken out of the config: nobody keeps its lists true any more.
#[test]
fn what_a_removed_source_gave_is_held() {
    let rule = "[[visibility.rules]]\nwhen = { channel = 'doc' }\naudience = 'everyone'\n";
    let bench = Bench::new(&["chat"], rule);
    bench.source("chat").put_for(
        "a",
        note("Layoffs", "in March"),
        Readers::Only(vec!["ben@acme.test".into()]),
    );
    bench.take("chat");
    assert_eq!(bench.titles("ben").len(), 1);
    // As in a database from before it was kept with which settings a source was read.
    let forget = "delete from meta where key like 'readers_by.%'";
    bench.brain.store.write(|tx| Ok(tx.execute(forget, [])?)).unwrap();
    let without = beside(&bench, &format!("{COMPANY}\n{rule}"));
    assert!(titles(&without, "ben").is_empty(), "ben still reads {:?}", titles(&without, "ben"));
}

/// Ann said that Vic and vreed are two. Items show that vreed is the owl, and that the owl is Vic: it cannot all be so. A label of
/// Vic then counts for the owl where it makes fewer read, until a person says whether these two are one.
#[test]
fn what_items_and_a_person_say_apart_is_read_by_the_fewer() {
    // Where the label holds back, and where it opens; and how many Bens read the owl when it is surely Vic, and when surely not.
    let known = |audience: &str| {
        format!("[[visibility.rules]]\nwhen = {{ label = 'known' }}\naudience = '{audience}'\n")
    };
    let holds = (known("owners"), [0, 1]);
    let source = "[sources.docs]\nadapter = 'script'\naudience = 'owners'\n";
    let opens = (format!("{source}{}", known("everyone")), [1, 0]);
    for (config, sure) in [holds, opens] {
        for one in [true, false] {
            let bench = Bench::new(&["docs"], &config);
            let named = |name: &str, keys: &[(&str, &str)]| {
                let keys = keys.iter().map(|(kind, value)| Key::new(*kind, (*value).to_owned())).collect();
                Party { name: Some(name.into()), keys, ..Party::default() }
            };
            let (vic, owl, vreed) = (("email", "vic@fund.test"), ("chat", "owl"), ("forum", "vreed"));
            let put = |id: &str, keys: &[(&str, &str)]| {
                let ben = person("Ben", "ben@acme.test");
                bench.source("docs").put(id, mail(id, named(id, keys), ben, "words of theirs"));
                bench.take("docs");
            };
            put("Of Vic", &[vic]);
            put("Of vreed", &[vreed]);
            let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
            let record = |key: &str| store.read(|db| identity::by_written_key(db, key)).unwrap().unwrap();
            let (is_vic, is_vreed) = (record("email:vic@fund.test"), record("forum:vreed"));
            store.write(|tx| identity::part(tx, config, clock, &is_vic, &is_vreed, "ann")).unwrap();
            store.write(|tx| identity::label(tx, config, clock, &is_vic, "known", ("ann", None))).unwrap();
            put("Rant", &[owl]);
            put("One", &[vreed, owl]);
            put("Two", &[vic, owl]);
            let rant = |who: &str| bench.titles(who).iter().filter(|title| *title == "Rant").count();
            assert_eq!((rant("ann"), rant("ben")), (1, 0), "the fewer of either way");
            let status = fabula_core::status::Status::of(&bench.brain).unwrap();
            assert!(status.troubles.iter().any(|trouble| trouble.fix.contains("fabula join")), "{status:?}");
            let is_owl = record("chat:owl");
            store
                .write(|tx| {
                    let link = identity::Link { rule: "said so", by: "ann", item: None };
                    if one {
                        identity::join(tx, config, clock, &is_vic, &is_owl, &link).map(|_| ())
                    } else {
                        identity::part(tx, config, clock, &is_vic, &is_owl, "ann")
                    }
                })
                .unwrap();
            assert_eq!((rant("ann"), rant("ben")), (1, sure[usize::from(!one)]), "as a person says: {one}");
        }
    }
}
