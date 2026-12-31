//! A talk that gives a company by its name alone finds the company, and never by a guess that opens something.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use common::{Bench, mail, person};
use fabula_core::identity;
use fabula_core::protocol::{Document, DocumentKind, Key, Organisation, Party};

fn of(name: &str, keys: Vec<Key>) -> Option<Organisation> {
    Some(Organisation { name: Some(name.into()), keys })
}

/// A record of a CRM: a company with its name and its domain.
fn record(name: &str, domain: &str) -> Document {
    let company = Party { organisation: of(name, vec![Key::domain(domain)]), ..Party::default() };
    Document {
        kind: DocumentKind::Record,
        channel: "crm".into(),
        title: Some(name.into()),
        parties: vec![company],
        ..Document::default()
    }
}

/// A talk with someone whose profile says where they work, and nothing more.
fn talk(title: &str, who: &str, company: &str) -> Document {
    let handle = Key::new("linkedin", format!("in/{who}"));
    let them = Party {
        name: Some(who.into()),
        keys: vec![handle],
        organisation: of(company, vec![]),
        ..Party::default()
    };
    mail(title, them, person("Ben", "ben@acme.test"), "Tell me more.")
}

/// The titles of what is held of the company with this domain.
fn held_of(bench: &Bench, domain: &str) -> Vec<String> {
    let sql = format!(
        "select i.title from items i join entity_items e on e.item_id = i.id
         where e.entity_id in (select entity_id from entity_names where kind = 'domain' and value = '{domain}') order by 1"
    );
    bench.ask("ann", &sql).iter().map(|row| row["title"].as_str().unwrap().to_owned()).collect()
}

fn bench() -> Bench {
    Bench::new(&["crm", "chat"], "")
}

#[test]
fn a_talk_finds_the_company_that_a_record_calls_so_whichever_comes_first() {
    let bench = bench();
    bench.source("chat").put("a", talk("Early", "vic", "Lake Pay, Inc."));
    bench.take("chat");
    assert!(held_of(&bench, "lake.test").is_empty());
    bench.source("crm").put("lake", record("LAKE Pay", "lake.test"));
    bench.take("crm");
    bench.source("chat").put("b", talk("Late", "kim", "lake-pay"));
    bench.take("chat");
    assert_eq!(held_of(&bench, "lake.test"), ["Early", "LAKE Pay", "Late"]);
    assert_eq!(bench.titles("ben").len(), 3);
}

#[test]
fn two_companies_of_one_name_are_told_apart_and_neither_gets_the_talk() {
    let bench = bench();
    bench.source("crm").put("lake", record("Lake", "lake.test"));
    bench.source("chat").put("a", talk("Hello", "vic", "Lake"));
    bench.take("crm");
    bench.take("chat");
    assert_eq!(held_of(&bench, "lake.test"), ["Hello", "Lake"]);
    bench.source("crm").put("other", record("Lake Ltd", "lake.example"));
    bench.take("crm");
    assert_eq!(held_of(&bench, "lake.test"), ["Lake"]);
    assert_eq!(held_of(&bench, "lake.example"), ["Lake Ltd"]);
    // The other is called something else after all.
    bench.source("crm").put("other", record("Pond", "lake.example"));
    bench.take("crm");
    assert_eq!(held_of(&bench, "lake.test"), ["Hello", "Lake"]);
}

#[test]
fn a_word_that_names_nobody_ties_nothing() {
    let bench = Bench::new(&["crm", "chat"], "");
    let bench =
        bench.restart(|config| config.replace("name = \"Acme\"", "name = \"Acme\"\nno_company = [\"Web3\"]"));
    for (id, name) in [("a", "Stealth Startup"), ("b", "Web3"), ("c", "Acme")] {
        bench.source("crm").put(id, record(name, &format!("{id}.test")));
        bench.source("chat").put(id, talk(&format!("Talk {id}"), id, name));
    }
    bench.take("crm");
    bench.take("chat");
    for domain in ["a.test", "b.test", "c.test"] {
        assert_eq!(held_of(&bench, domain).len(), 1, "{domain}");
    }
}

fn find(bench: &Bench, key: &str) -> String {
    bench.brain.store.read(|db| identity::by_written_key(db, key)).unwrap().unwrap()
}

#[test]
fn whose_the_name_is_not_a_person_says_and_it_stays_so() {
    let bench = Bench::new(&["crm", "bills", "chat"], "");
    bench.source("crm").put("lake", record("Lake", "lake.test"));
    bench.source("chat").put("a", talk("Hello", "vic", "Lake"));
    bench.take("crm");
    bench.take("chat");
    let (name, lake) = (find(&bench, "name:Lake"), find(&bench, "domain:lake.test"));
    let (config, clock) = (&bench.brain.config, &bench.clock);
    bench.brain.store.write(|tx| identity::part(tx, config, clock, &name, &lake, "ann")).unwrap();
    assert_eq!(held_of(&bench, "lake.test"), ["Lake"]);
    // Another system calls the same company so too, and knows it by a number.
    let known_by = |name: Option<&str>, keys: Vec<Key>| {
        let mut record = record("A bill", "lake.test");
        record.parties[0].organisation = Some(Organisation { name: name.map(Into::into), keys });
        record
    };
    let number = Key::new("bills", "7");
    let both = known_by(None, vec![number.clone(), Key::domain("lake.test")]);
    bench.source("bills").put("a", both).put("b", known_by(Some("Lake"), vec![number]));
    bench.take("bills");
    assert_eq!(held_of(&bench, "lake.test"), ["A bill", "A bill", "Lake"]);
}

#[test]
fn whose_the_name_is_a_person_says_against_what_a_record_calls_so() {
    let bench = bench();
    bench.source("crm").put("lake", record("Lake", "lake.test")).put("pond", record("Pond", "pond.test"));
    bench.source("chat").put("a", talk("Hello", "vic", "Lake"));
    bench.take("crm");
    bench.take("chat");
    assert_eq!(held_of(&bench, "lake.test"), ["Hello", "Lake"]);
    let (name, pond) = (find(&bench, "name:Lake"), find(&bench, "domain:pond.test"));
    let (config, clock) = (&bench.brain.config, &bench.clock);
    let link = identity::Link { rule: "told", by: "ann", item: None };
    bench.brain.store.write(|tx| identity::join(tx, config, clock, &name, &pond, &link)).unwrap();
    let both = |bench: &Bench| (held_of(bench, "lake.test"), held_of(bench, "pond.test"));
    let wanted = (vec!["Lake".to_owned()], vec!["Hello".to_owned(), "Pond".to_owned()]);
    assert_eq!(both(&bench), wanted);
    let bench = bench.restart(ToOwned::to_owned);
    assert_eq!(both(&bench), wanted);
}

#[test]
fn of_two_with_the_name_it_is_the_others_when_a_person_says_it_is_not_the_ones() {
    let bench = bench();
    bench.source("crm").put("lake", record("Lake", "lake.test")).put("pond", record("Lake", "pond.test"));
    bench.source("chat").put("a", talk("Hello", "vic", "Lake"));
    bench.take("crm");
    bench.take("chat");
    assert_eq!((held_of(&bench, "lake.test").len(), held_of(&bench, "pond.test").len()), (1, 1));
    let (name, lake) = (find(&bench, "name:Lake"), find(&bench, "domain:lake.test"));
    let (config, clock) = (&bench.brain.config, &bench.clock);
    bench.brain.store.write(|tx| identity::part(tx, config, clock, &name, &lake, "ann")).unwrap();
    assert_eq!(held_of(&bench, "pond.test"), ["Hello", "Lake"]);
}

/// What a company is to us holds back what only names it. It opens nothing: another may go by the name.
#[test]
fn a_label_that_comes_by_a_name_only_holds_back() {
    let rules = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n\
                 [[visibility.rules]]\nwhen = { source = 'chat', label = 'customer' }\naudience = 'everyone'\n\
                 [[visibility.rules]]\nwhen = { source = 'chat', person = 'ann' }\naudience = 'owners'\n";
    let bench = Bench::new(&["crm", "chat"], rules);
    bench.source("crm").put("fund", record("Fund", "fund.test")).put("lake", record("Lake", "lake.test"));
    let with_ann = |title: &str, who: &str, company: &str| {
        let mut talk = talk(title, who, company);
        talk.parties[1] = person("Ann", "ann@acme.test");
        talk
    };
    bench
        .source("chat")
        .put("a", talk("Investor", "vic", "Fund"))
        .put("b", with_ann("Customer", "kim", "Lake"));
    bench.take("crm");
    bench.take("chat");
    assert_eq!(bench.titles("ben"), ["Fund", "Investor", "Lake"]);
    let (config, clock) = (&bench.brain.config, &bench.clock);
    for (key, label) in [("domain:fund.test", "investor"), ("domain:lake.test", "customer")] {
        let one = bench.brain.store.read(|db| identity::by_written_key(db, key)).unwrap().unwrap();
        bench.brain.store.write(|tx| identity::label(tx, config, clock, &one, label, ("ann", None))).unwrap();
    }
    assert_eq!(bench.titles("ben"), ["Lake"]);
    // Someone whose address shows that they are of the company.
    let sure = mail("By mail", person("Lea", "lea@lake.test"), person("Ann", "ann@acme.test"), "Hello.");
    bench.source("chat").put("c", sure);
    bench.take("chat");
    assert_eq!(bench.titles("ben"), ["By mail", "Lake"]);
}

/// The fund is an investor. A second company of its name, or the end of its record, does not open what was held.
#[test]
fn what_a_name_held_back_stays_so_when_it_fits_two_or_its_record_is_gone() {
    let rule = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";
    let bench = Bench::new(&["crm", "chat"], rule);
    bench.source("crm").put("fund", record("Lake", "fund.test"));
    bench.source("chat").put("a", talk("Terms", "vic", "Lake"));
    bench.take("crm");
    bench.take("chat");
    let (config, clock) = (&bench.brain.config, &bench.clock);
    let fund =
        bench.brain.store.read(|db| identity::by_written_key(db, "domain:fund.test")).unwrap().unwrap();
    bench
        .brain
        .store
        .write(|tx| identity::label(tx, config, clock, &fund, "investor", ("ann", None)))
        .unwrap();
    assert!(bench.titles("ben").is_empty());
    bench.source("crm").put("pond", record("Lake", "pond.test"));
    bench.take("crm");
    assert_eq!(bench.titles("ben"), ["Lake"], "the other company's record alone");
    bench.source("crm").delete("fund");
    bench.take_all("crm");
    assert_eq!(bench.titles("ben"), ["Lake"]);
    let status = bench.brain.store.read(|db| identity::unsure_pairs(db, 9)).unwrap();
    assert!(status.is_empty(), "{status:?}");
    // The fund is called something else, and always was.
    bench.source("crm").put("fund", record("Fund", "fund.test"));
    bench.take("crm");
    assert_eq!(bench.titles("ben"), ["Lake", "Terms"]);
}

/// The program starts for each question asked on the command line. Nothing but another list of sources makes it look at every name anew.
#[test]
fn a_start_with_the_same_sources_does_not_go_through_all_names() {
    let bench = bench();
    bench.source("crm").put("lake", record("Lake", "lake.test"));
    bench.source("chat").put("a", talk("Hello", "vic", "Lake"));
    bench.take("crm");
    bench.take("chat");
    let links = "select count(*) from entity_link where rule = 'a record calls it so'";
    // A trace: were the names looked at, the link would be made again.
    let bench = bench.restart(ToOwned::to_owned);
    bench.brain.store.write(|tx| Ok(tx.execute("delete from entity_link", [])?)).unwrap();
    let bench = bench.restart(ToOwned::to_owned);
    assert_eq!(bench.count(links), 0);
    let bench = bench.restart(|config| {
        format!(
            "{config}[sources.more]\nadapter = 'folder'\naudience = 'everyone'\nconfig = {{ path = '.' }}\n"
        )
        .replace("adapter = 'folder'", "adapter = 'script'")
    });
    assert_eq!(bench.count(links), 1);
}

#[test]
fn a_record_that_is_gone_or_whose_source_was_taken_out_names_nobody() {
    let bench = Bench::new(&["crm", "old", "chat"], "");
    bench.source("old").put("lake", record("Lake", "lake.example"));
    bench.source("crm").put("lake", record("Lake", "lake.test"));
    bench.source("chat").put("a", talk("Hello", "vic", "Lake"));
    for source in ["old", "crm", "chat"] {
        bench.take(source);
    }
    assert_eq!(held_of(&bench, "lake.test"), ["Lake"]);
    bench.source("old").delete("lake");
    bench.take("old");
    assert_eq!(held_of(&bench, "lake.test"), ["Hello", "Lake"]);
    bench.source("old").put("lake", record("Lake", "lake.example"));
    bench.take("old");
    assert_eq!(held_of(&bench, "lake.test"), ["Lake"]);
    let bench = bench
        .restart(|config| config.replace("[sources.old]\nadapter = 'script'\naudience = 'everyone'\n", ""));
    assert_eq!(held_of(&bench, "lake.test"), ["Hello", "Lake"]);
}

/// A CRM's company without a domain, and a contact of it with an address.
fn contact(company: &str, called: Option<&str>, email: Option<&str>) -> Document {
    let organisation =
        Some(Organisation { name: called.map(Into::into), keys: vec![Key::new("crm_company", company)] });
    let party = Party {
        name: email.map(Into::into),
        keys: email.map(Key::email).into_iter().collect(),
        organisation,
        ..Party::default()
    };
    Document {
        kind: DocumentKind::Record,
        channel: "crm".into(),
        title: Some(format!("{company} {email:?}")),
        parties: vec![party],
        ..Document::default()
    }
}

#[test]
fn a_domain_that_its_people_write_from_and_that_spells_its_name_is_the_companys() {
    for (called, address, theirs) in [
        ("Lake Pay, Inc.", "vic@lakepay.test", true),
        ("Lake Pay", "vic@lake-pay.test", true),
        ("Lake.test", "vic@lake.test", true),
        ("Lake Pay", "vic@adviser.test", false),
        ("Lak", "vic@lak.test", false),
    ] {
        // Whichever of the two comes first.
        for first in [true, false] {
            let bench = bench();
            let crm = bench.source("crm");
            crm.put(if first { "a" } else { "b" }, contact("7", Some(called), None));
            bench.take("crm");
            crm.put("c", contact("7", None, Some(address)));
            if !first {
                crm.put("b", contact("7", Some(called), None));
            }
            bench.take("crm");
            bench.source("chat").put(
                "m",
                mail(
                    "Hello",
                    person("Kim", &address.replace("vic", "kim")),
                    person("Ben", "ben@acme.test"),
                    "Hi.",
                ),
            );
            bench.take("chat");
            let sql = "select count(*) as n from items i join entity_items s on s.item_id = i.id
                       where i.title = 'Hello' and s.entity_id in (select entity_id from entity_names where kind = 'crm_company')";
            assert_eq!(bench.ask("ann", sql)[0]["n"], i32::from(theirs), "{called} {address} {first}");
        }
    }
}

#[test]
fn what_an_older_version_only_proposed_is_looked_at_once() {
    let bench = bench();
    bench
        .source("crm")
        .put("a", contact("7", Some("Lake Pay"), None))
        .put("c", contact("7", None, Some("vic@lakepay.test")));
    bench.take("crm");
    let joined = "select count(*) from entity_link where state = 'joined' and rule = 'its people have addresses at a domain that spells its name'";
    assert_eq!(bench.count(joined), 1);
    let as_before = "update entity_link set state = 'proposed', rule = 'someone of the one has an address of the other' where rule like 'its people%'";
    bench.brain.store.write(|tx| Ok(tx.execute(as_before, [])?)).unwrap();
    let bench = bench.restart(ToOwned::to_owned);
    assert_eq!(bench.count(joined), 0, "not at each start");
    bench
        .brain
        .store
        .write(|tx| Ok(tx.execute("delete from meta where key = 'domains_spelled'", [])?))
        .unwrap();
    let bench = bench.restart(ToOwned::to_owned);
    assert_eq!(bench.count(joined), 1);
}
