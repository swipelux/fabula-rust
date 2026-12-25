//! Fourth review: labels, joins and what is told. A test that fails here is a finding.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;

use bench::feed::{again, with};
use bench::{Bench, said};
use fabula_core::status::Status;
use fabula_core::{Stop, identity};
use jiff::SignedDuration;
use serde_json::{Value, json};

const CRM: &str = "[sources.crm]\nadapter = 'feed'\naudience = 'owners'\n";
const INVESTORS: &str = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";
const CUSTOMERS: &str =
    "[[visibility.rules]]\nwhen = { label = 'customer', source = 'board' }\naudience = 'everyone'\n";
const BY_RECORD: &str = "[[modules.labels.rules]]\nlabel = 'investor'\nsource = 'crm'\nfield = 'kind'\nis = ['investor']\n\
    [[modules.labels.rules]]\nlabel = 'customer'\nsource = 'crm'\nfield = 'kind'\nis = ['customer']\n";

fn key(kind: &str, value: &str) -> Value {
    json!({ "kind": kind, "value": value })
}

fn company(name: &str, keys: &[Value], kind: &str) -> Value {
    json!({ "kind": "record", "channel": "crm", "title": name, "at": "2025-12-01T00:00:00Z",
            "parties": [{ "organisation": { "keys": keys } }], "fields": { "kind": kind } })
}

/// As the `attio` recipe makes one: a person with an address, and the id of their company.
fn contact(name: &str, email: &str, company: &str) -> Value {
    json!({ "kind": "record", "channel": "crm", "title": name, "at": "2025-12-01T00:00:00Z",
            "parties": [{ "name": name, "keys": [key("email", email)],
                          "organisation": { "keys": [key("crm_company", company)] } }] })
}

fn collect(bench: &Bench, source: &str) {
    bench.brain.collect(source, false, false, &Stop::default()).unwrap();
}

fn work(bench: &Bench) {
    bench.brain.work(&Stop::default()).unwrap();
}

fn take(bench: &Bench, source: &str) {
    collect(bench, source);
    work(bench);
}

/// A call with someone else than Vic.
fn call_with(bench: &Bench, folder: &str, name: &str, who: &str, talk: &str) {
    let head =
        format!("---\ntitle: {name}\ndate: 2026-01-03\nparticipants: Ben Low <ben@acme.test>, {who}\n---\n");
    fs::write(bench.folder.path().join(folder).join(format!("{name}.md")), format!("{head}{talk}")).unwrap();
}

fn seen(bench: &Bench, who: &str, source: &str) -> usize {
    bench.rows(who, &format!("select id from items where source = '{source}'")).len()
}

fn entity(bench: &Bench, written: &str) -> String {
    bench.brain.store.read(|db| identity::by_written_key(db, written)).unwrap().unwrap()
}

// ---- 1. A record that comes back

/// Customers' board items are for everyone. The CRM leaves the record out once, and has it again an hour later.
#[test]
fn a_label_counts_again_when_its_record_is_back() {
    let (bench, feed) = with(&format!("{CRM}{CUSTOMERS}{BY_RECORD}"));
    let fund = [("fund", company("Fund", &[key("domain", "fund.test")], "customer"))];
    feed.table("companies", &fund);
    bench.call("board", "terms", "Vic: Our terms.");
    take(&bench, "crm");
    take(&bench, "board");
    assert_eq!(seen(&bench, "ben", "board"), 1, "the label opens it");
    feed.table("companies", &[]);
    take(&bench, "crm");
    assert_eq!(seen(&bench, "ben", "board"), 0);
    feed.table("companies", &fund);
    for _ in 0..3 {
        bench.clock.advance(SignedDuration::from_hours(1));
        take(&bench, "crm");
        take(&bench, "board");
    }
    assert_eq!(seen(&bench, "ann", "crm"), 1, "the record is back");
    let troubles = Status::of(&bench.brain).unwrap().troubles;
    assert_eq!(seen(&bench, "ben", "board"), 1, "the label is there as before; status: {troubles:?}");
}

// ---- 2. A source of labels that gets another stream, or none

/// The CRM was read for its contacts. Then the operator adds the companies, with the label and the rule.
#[test]
fn a_stream_added_to_a_source_of_labels_is_waited_for() {
    let (bench, feed) = with(CRM);
    feed.table("contacts", &[]);
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    take(&bench, "crm");
    take(&bench, "calls");
    let bench = again(bench, &format!("{CRM}{INVESTORS}{BY_RECORD}"), &feed);
    feed.refuse("companies");
    take(&bench, "crm");
    bench.call("calls", "more", "Vic: Our terms are still secret.");
    take(&bench, "calls");
    assert_eq!(seen(&bench, "ben", "calls"), 0, "the companies, with the label, were never read");
}

/// A key that sees nothing yet: the source names no stream at all.
#[test]
fn a_source_of_labels_that_named_no_stream_was_not_read() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    take(&bench, "crm");
    take(&bench, "calls");
    let early = seen(&bench, "ben", "calls");
    feed.table("companies", &[("fund", company("Fund", &[key("domain", "fund.test")], "investor"))]);
    take(&bench, "crm");
    assert_eq!(seen(&bench, "ben", "calls"), 0, "held once the label is on");
    assert_eq!(early, 0, "ben read it while nothing of the CRM was read");
}

/// The table of customers is taken out of the CRM: nobody says any more who is one.
#[test]
fn a_label_of_a_stream_that_is_gone_opens_nothing() {
    let (bench, feed) = with(&format!("{CRM}{CUSTOMERS}{BY_RECORD}"));
    feed.table("other", &[]);
    feed.table("companies", &[("fund", company("Fund", &[key("domain", "fund.test")], "customer"))]);
    bench.call("board", "terms", "Vic: Our terms.");
    take(&bench, "crm");
    take(&bench, "board");
    assert_eq!(seen(&bench, "ben", "board"), 1, "the label opens it");
    feed.drop_table("companies");
    take(&bench, "crm");
    assert_eq!(seen(&bench, "ann", "crm"), 0, "the record is held");
    assert_eq!(seen(&bench, "ben", "board"), 0, "opened by a label of a record nobody keeps true");
}

// ---- 3. A contact with an address elsewhere

/// Jane of an agency is Fund's contact in the CRM. The agency works for others too, and is no investor.
#[test]
fn a_contact_with_an_address_elsewhere_does_not_make_two_companies_one() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    let fund = company("Fund", &[key("domain", "fund.test"), key("crm_company", "7")], "investor");
    feed.table("companies", &[("fund", fund)]);
    feed.table("people", &[("jane", contact("Jane", "jane@agency.test", "7"))]);
    call_with(&bench, "calls", "poster", "Una Moss <una@agency.test>", "Una: The poster is ready.");
    take(&bench, "crm");
    take(&bench, "calls");
    let troubles = Status::of(&bench.brain).unwrap().troubles;
    assert_eq!(seen(&bench, "ben", "calls"), 1, "ben was in the call; status: {troubles:?}");
}

/// The other way round: a label that opens what a customer said opens what the agency said to the board.
#[test]
fn a_contact_with_an_address_elsewhere_opens_nothing() {
    let (bench, feed) = with(&format!("{CRM}{CUSTOMERS}{BY_RECORD}"));
    let lake = company("Lake", &[key("domain", "lake.test"), key("crm_company", "8")], "customer");
    feed.table("companies", &[("lake", lake)]);
    feed.table("people", &[("jane", contact("Jane", "jane@lawyers.test", "8"))]);
    call_with(&bench, "board", "case", "Una Moss <una@lawyers.test>", "Una: You will lose the case.");
    take(&bench, "crm");
    take(&bench, "board");
    assert_eq!(seen(&bench, "ann", "board"), 1);
    assert_eq!(seen(&bench, "ben", "board"), 0, "ben reads what our lawyers told the board");
}

// ---- 4. What is told about more than one company

/// Ann compares two offers. Then the only call that names the second company is made private.
#[test]
fn a_note_about_two_companies_goes_with_either() {
    let (bench, feed) = with("");
    bench.call("calls", "first", "Vic: We want to buy Acme.");
    call_with(&bench, "calls", "secret", "Una Moss <una@lake.test>", "Una: So do we.");
    take(&bench, "calls");
    let (fund, lake) = (entity(&bench, "domain:fund.test"), entity(&bench, "domain:lake.test"));
    let told = json!({ "text": "Lake offered nine million, Fund four.", "about": [fund, lake] });
    bench.run("ann", "tell", told).unwrap();
    work(&bench);
    let hide = "[[visibility.rules]]\nwhen = { title_words = ['secret'] }\naudience = 'owners'\n";
    let bench = again(bench, hide, &feed);
    work(&bench);
    assert!(bench.run("ben", "open", json!({ "id": lake })).is_err(), "ben may not know of Lake any more");
    let notes = bench.rows("ben", "select title from items where source = 'fabula'");
    assert!(notes.is_empty(), "ben reads {notes:?}");
}

/// The same with one deletion and no other config, and the second named only by the call that is deleted.
#[test]
fn a_note_about_two_companies_goes_when_the_call_of_the_second_is_deleted() {
    // Ids are random, and which of the two comes first with them.
    for _ in 0..6 {
        let (bench, _feed) = with("");
        bench.call("calls", "first", "Vic: We want to buy Acme.");
        call_with(&bench, "calls", "secret", "Una Moss <una@lake.test>", "Una: So do we.");
        take(&bench, "calls");
        let (fund, lake) = (entity(&bench, "domain:fund.test"), entity(&bench, "domain:lake.test"));
        let told = json!({ "text": "Lake offered nine million, Fund four.", "about": [fund, lake] });
        bench.run("ann", "tell", told).unwrap();
        work(&bench);
        fs::remove_file(bench.folder.path().join("calls/secret.md")).unwrap();
        take(&bench, "calls");
        let notes = bench.rows("ben", "select title from items where source = 'fabula'");
        assert!(notes.is_empty(), "ben reads {notes:?}");
    }
}

/// A note about a task, and a task about a task: what the first is about is hidden.
#[test]
fn a_note_about_a_task_goes_with_the_task() {
    let on = "[modules]\ntasks = true\n";
    let (bench, feed) = with(on);
    call_with(&bench, "calls", "secret", "Una Moss <una@lake.test>", "Una: We want to buy Acme.");
    take(&bench, "calls");
    let lake = entity(&bench, "domain:lake.test");
    let task = json!({ "do": "add", "title": "Answer Lake", "about": [lake] });
    let task = bench.run("ann", "tasks", task).unwrap()["result"]["id"].clone();
    bench.run("ann", "tell", json!({ "text": "Lake gets a no, at nine million.", "about": [task] })).unwrap();
    let next = json!({ "do": "add", "title": "Tell the lawyers about Lake", "about": [task] });
    bench.run("ann", "tasks", next).unwrap();
    work(&bench);
    let hide = "[[visibility.rules]]\nwhen = { title_words = ['secret'] }\naudience = 'owners'\n";
    let bench = again(bench, &format!("{on}{hide}"), &feed);
    work(&bench);
    assert!(bench.run("ben", "open", json!({ "id": task })).is_err(), "the task is hidden");
    let notes = bench.rows("ben", "select title from items where source = 'fabula'");
    let tasks = bench.rows("ben", "select title from tasks");
    assert!(notes.is_empty() && tasks.is_empty(), "ben reads {notes:?} and {tasks:?}");
}

// ---- 5. Parting and joining, and the notes about whom it is

fn mail_of(title: &str, keys: &[Value]) -> Value {
    json!({ "kind": "conversation", "channel": "chat", "title": title, "at": "2026-01-03T00:00:00Z",
            "parties": [{ "name": title, "keys": keys }], "segments": [{ "text": "hello there", "speaker": 0 }] })
}

/// The owl and Vic were taken for one. The owl's own words are deleted, and Ann says that the two are two.
#[test]
fn a_note_goes_when_whom_it_is_about_is_parted_from_whom_all_know() {
    let (bench, feed) = with("[sources.chat]\nadapter = 'feed'\naudience = 'everyone'\n");
    let (vic, owl) = (key("email", "vic@home.test"), key("chat", "owl"));
    let both = ("c", mail_of("Both", &[vic.clone(), owl.clone()]));
    let of_vic = ("v", mail_of("Vic", &[vic]));
    feed.table("all", &[of_vic.clone(), both, ("o", mail_of("Owl", &[owl]))]);
    take(&bench, "chat");
    let (vic, owl) = (entity(&bench, "email:vic@home.test"), entity(&bench, "chat:owl"));
    bench.run("ann", "tell", json!({ "text": "The owl will sue us.", "about": [owl] })).unwrap();
    feed.table("all", &[of_vic]);
    take(&bench, "chat");
    let notes = || bench.rows("ben", "select title from items where source = 'fabula'").len();
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    store.write(|tx| identity::part(tx, config, clock, &vic, &owl, "ann")).unwrap();
    work(&bench);
    assert!(bench.run("ben", "open", json!({ "id": owl })).is_err(), "nothing ben may read names the owl");
    assert_eq!(notes(), 0, "ben knows of the owl by the note only");
    // And back: now it is about someone ben knows.
    let link = identity::Link { rule: "said so", by: "ann", item: None };
    store.write(|tx| identity::join(tx, config, clock, &vic, &owl, &link)).unwrap();
    work(&bench);
    assert_eq!(notes(), 1);
}

// ---- 6. A record that cannot be worked through, and is deleted

#[test]
fn a_broken_record_that_is_deleted_holds_nothing_back() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    feed.table("companies", &[("fund", company("Fund", &[key("domain", "fund.test")], "customer"))]);
    bench.call("calls", "one", "Vic: Hello.");
    take(&bench, "crm");
    take(&bench, "calls");
    assert_eq!(seen(&bench, "ben", "calls"), 1);
    feed.table("companies", &[("fund", json!({ "channel": 7 }))]);
    collect(&bench, "crm");
    for _ in 0..4 {
        work(&bench);
        bench.clock.advance(SignedDuration::from_mins(20));
    }
    feed.table("companies", &[]);
    take(&bench, "crm");
    bench.call("calls", "second", "Vic: Hello again.");
    take(&bench, "calls");
    let troubles = Status::of(&bench.brain).unwrap().troubles;
    assert_eq!(seen(&bench, "ben", "calls"), 2, "the record is gone and holds back; status: {troubles:?}");
}

// ---- 7. A record that makes the adapter's program end

/// One record of the CRM makes its program crash, each time. It is of a company nobody else speaks of.
#[test]
fn a_record_that_crashes_its_program_does_not_hold_everything_for_ever_in_silence() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    let other = company("poison", &[key("domain", "other.test")], "customer");
    feed.table("companies", &[("other", other)]);
    bench.call("calls", "terms", "Vic: Hello.");
    collect(&bench, "crm");
    collect(&bench, "calls");
    // Two days, looked at every half hour.
    for _ in 0..96 {
        work(&bench);
        bench.clock.advance(SignedDuration::from_mins(30));
    }
    let troubles = Status::of(&bench.brain).unwrap().troubles;
    assert!(
        seen(&bench, "ben", "calls") == 1 || !troubles.is_empty(),
        "nobody reads the call for two days, and status says: All well"
    );
}

/// The new record says that Fund is an investor, and cannot be parsed. Ben goes on reading, and nobody is told.
#[test]
fn a_record_that_crashes_its_program_is_told() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    feed.table("companies", &[]);
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    take(&bench, "crm");
    take(&bench, "calls");
    feed.table("companies", &[("fund", company("poison", &[key("domain", "fund.test")], "investor"))]);
    collect(&bench, "crm");
    for _ in 0..96 {
        work(&bench);
        bench.clock.advance(SignedDuration::from_mins(30));
    }
    let troubles = Status::of(&bench.brain).unwrap().troubles;
    assert!(
        seen(&bench, "ben", "calls") == 0 || !troubles.is_empty(),
        "ben reads an investor's call for two days, and status says: All well"
    );
    // It was given up after some tries, not put off for ever.
    assert!(troubles.iter().any(|one| one.about == "step parse"), "{troubles:?}");
}

// ---- 8. A consultant of two clients

#[test]
fn a_consultant_of_two_companies_does_not_make_them_one() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    let fund = company("Fund", &[key("domain", "fund.test"), key("crm_company", "7")], "investor");
    let lake = company("Lake", &[key("domain", "lake.test"), key("crm_company", "8")], "customer");
    feed.table("companies", &[("fund", fund), ("lake", lake)]);
    let people =
        [("a", contact("Jane", "jane@agency.test", "7")), ("b", contact("Max", "max@agency.test", "8"))];
    feed.table("people", &people);
    take(&bench, "crm");
    let stands_for = |written: &str| -> String {
        let id = entity(&bench, written);
        let sql = "select canonical_id from entity where id = ?1";
        bench.brain.store.read(|db| Ok(db.query_row(sql, [&id], |row| row.get(0))?)).unwrap()
    };
    assert_ne!(stands_for("domain:fund.test"), stands_for("domain:lake.test"));
}

// ---- 9. A note that a join would show again

#[test]
fn a_note_shows_again_when_a_person_joins_whom_it_is_about_to_one_all_know() {
    let (bench, feed) = with("[sources.chat]\nadapter = 'feed'\naudience = 'everyone'\n");
    let (vic, owl) = (key("email", "vic@home.test"), key("chat", "owl"));
    let of_vic = ("v", mail_of("Vic", &[vic]));
    feed.table("all", &[of_vic.clone(), ("o", mail_of("Owl", &[owl]))]);
    take(&bench, "chat");
    let (vic, owl) = (entity(&bench, "email:vic@home.test"), entity(&bench, "chat:owl"));
    bench.run("ann", "tell", json!({ "text": "The owl likes us.", "about": [owl] })).unwrap();
    feed.table("all", &[of_vic]);
    take(&bench, "chat");
    let notes = || bench.rows("ben", "select title from items where source = 'fabula'").len();
    assert_eq!(notes(), 0, "nothing names the owl any more");
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    let link = identity::Link { rule: "said so", by: "ann", item: None };
    store.write(|tx| identity::join(tx, config, clock, &vic, &owl, &link)).unwrap();
    work(&bench);
    assert!(bench.run("ben", "open", json!({ "id": owl })).is_err() || notes() == 1);
    assert_eq!(notes(), 1, "the owl is Vic, whom ben knows");
}

// ---- Controls: these pass, and show that the tests above fail for the reason they give

#[test]
fn control_the_agencys_call_shows_without_the_contact() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    let fund = company("Fund", &[key("domain", "fund.test"), key("crm_company", "7")], "investor");
    feed.table("companies", &[("fund", fund)]);
    feed.table("people", &[("vic", contact("Vic", "vic@fund.test", "7"))]);
    call_with(&bench, "calls", "poster", "Una Moss <una@agency.test>", "Una: The poster is ready.");
    bench.call("calls", "terms", "Vic: Our terms.");
    take(&bench, "crm");
    take(&bench, "calls");
    let titles = format!("{:?}", bench.rows("ben", "select title from items where source = 'calls'"));
    assert!(titles.contains("poster") && !titles.contains("terms"), "{titles}");
}

#[test]
fn control_a_note_about_one_company_goes_with_it() {
    let (bench, _feed) = with("");
    bench.call("calls", "first", "Vic: We want to buy Acme.");
    call_with(&bench, "calls", "secret", "Una Moss <una@lake.test>", "Una: So do we.");
    take(&bench, "calls");
    let lake = entity(&bench, "domain:lake.test");
    bench.run("ann", "tell", json!({ "text": "Lake offered nine million.", "about": [lake] })).unwrap();
    work(&bench);
    fs::remove_file(bench.folder.path().join("calls/secret.md")).unwrap();
    take(&bench, "calls");
    assert!(bench.rows("ben", "select title from items where source = 'fabula'").is_empty());
}

#[test]
fn control_why_the_second_call_is_held() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    feed.table("companies", &[("fund", company("Fund", &[key("domain", "fund.test")], "customer"))]);
    take(&bench, "crm");
    feed.table("companies", &[]);
    take(&bench, "crm");
    bench.call("calls", "second", "Vic: Hello again.");
    take(&bench, "calls");
    assert_eq!(seen(&bench, "ben", "calls"), 1, "a record that was well and is deleted holds nothing back");
}

// ---- 10. An item that shows and is edited while some record waits

/// A record of another company waits in the queue. Someone corrects a word in a call that Ben reads: nobody new would read it.
#[test]
fn an_edited_call_stays_while_a_record_of_another_company_waits() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    feed.table("companies", &[]);
    bench.call("calls", "terms", "Vic: The dome leeks.");
    take(&bench, "crm");
    take(&bench, "calls");
    assert_eq!(seen(&bench, "ben", "calls"), 1);
    feed.table("companies", &[("other", company("poison", &[key("domain", "other.test")], "customer"))]);
    collect(&bench, "crm");
    work(&bench);
    assert_eq!(seen(&bench, "ben", "calls"), 1, "what is shown stays so");
    bench.call("calls", "terms", "Vic: The dome leaks.");
    take(&bench, "calls");
    let sql = "select why from item where source = 'calls'";
    let why: String = bench.brain.store.read(|db| Ok(db.query_row(sql, [], |row| row.get(0))?)).unwrap();
    assert_eq!(seen(&bench, "ben", "calls"), 1, "a word was corrected; held as `{why}`");
}

// ---- 11. A wrong join that is taken back

/// While the agency was taken for Fund a model read its call. Ann parts the two. The claim is about the agency.
#[test]
fn what_was_read_while_two_were_one_goes_with_its_own_when_they_are_parted() {
    let (bench, feed) = with(&format!("{CRM}[modules]\nreading = true\n"));
    let fund = company("Fund", &[key("domain", "fund.test"), key("crm_company", "7")], "investor");
    feed.table("companies", &[("fund", fund)]);
    take(&bench, "crm");
    bench.clock.advance(SignedDuration::from_hours(1));
    // Someone wrote the agency's domain into a record of Fund's.
    let wrong = company("Fund", &[key("domain", "agency.test"), key("crm_company", "7")], "investor");
    feed.table("more", &[("wrong", wrong)]);
    take(&bench, "crm");
    let wants = json!({ "answers": [bench::one("wants", "to be paid", "We want to be paid")] });
    bench.answer(move |_| Ok(said(&wants)));
    call_with(&bench, "calls", "poster", "Una Moss <una@agency.test>", "Una: We want to be paid.");
    take(&bench, "calls");
    let (store, config, clock) = (&bench.brain.store, &bench.brain.config, &bench.clock);
    let (agency, crm) = (entity(&bench, "domain:agency.test"), entity(&bench, "crm_company:7"));
    store.write(|tx| identity::part(tx, config, clock, &agency, &crm, "ann")).unwrap();
    work(&bench);
    let claims = bench.rows("ann", "select entity_id from claims");
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0]["entity_id"], json!(agency), "the agency said it, and it stands under Fund");
}

/// Control: a task keeps all it is about, and goes with the second company too.
#[test]
fn control_a_task_about_two_companies_goes_with_the_second() {
    let (bench, _feed) = with("[modules]\ntasks = true\n");
    bench.call("calls", "first", "Vic: We want to buy Acme.");
    call_with(&bench, "calls", "secret", "Una Moss <una@lake.test>", "Una: So do we.");
    take(&bench, "calls");
    let (fund, lake) = (entity(&bench, "domain:fund.test"), entity(&bench, "domain:lake.test"));
    let task = json!({ "do": "add", "title": "Compare Fund and Lake", "about": [fund, lake] });
    bench.run("ann", "tasks", task).unwrap();
    assert_eq!(bench.rows("ben", "select id from tasks").len(), 1);
    fs::remove_file(bench.folder.path().join("calls/secret.md")).unwrap();
    take(&bench, "calls");
    assert!(bench.rows("ben", "select id from tasks").is_empty());
}

// ---- 12. A company no domain is known of

/// Someone typed Fund into the CRM with no domain. Vic is its contact, with an address of its own.
#[test]
fn a_company_with_no_domain_may_be_that_of_its_peoples_addresses() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    let fund = |keys: &[Value]| [("fund", company("Fund", keys, "investor"))];
    feed.table("companies", &fund(&[key("crm_company", "7")]));
    feed.table("people", &[("vic", contact("Vic", "vic@fund.test", "7"))]);
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    take(&bench, "crm");
    take(&bench, "calls");
    let calls = || (seen(&bench, "ann", "calls"), seen(&bench, "ben", "calls"));
    assert_eq!(calls(), (1, 0), "it may be the investor's");
    let told = || Status::of(&bench.brain).unwrap().troubles;
    assert!(told().iter().any(|one| one.fix.contains("fabula join")), "{:?}", told());
    // Its own domain is another: Vic only has an address there.
    feed.table("companies", &fund(&[key("domain", "fund-seven.test"), key("crm_company", "7")]));
    take(&bench, "crm");
    assert_eq!(calls(), (1, 1));
    assert!(told().is_empty(), "{:?}", told());
}

// ---- 13. The settings of a source of labels change

/// The operator lets the CRM be read for more. Until it was, what it said of who is an investor is not all it says.
#[test]
fn a_source_of_labels_with_new_settings_was_not_read() {
    let more = format!("{INVESTORS}{BY_RECORD}");
    let (bench, feed) = with(&format!("{CRM}{more}"));
    feed.table("companies", &[]);
    take(&bench, "crm");
    let bench = again(bench, &format!("{CRM}config = {{ objects = ['funds'] }}\n{more}"), &feed);
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    take(&bench, "calls");
    assert_eq!(seen(&bench, "ben", "calls"), 0, "it was read for less");
    take(&bench, "crm");
    assert_eq!(seen(&bench, "ben", "calls"), 1);
}

/// The other side of `an_edited_call_stays_while_a_record_of_another_company_waits`: the call now names a company it did not name.
#[test]
fn an_edited_call_that_names_another_company_waits() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    feed.table("companies", &[]);
    call_with(&bench, "calls", "terms", "Vic Reed <vic@fund.test>", "Vic: Hello.");
    take(&bench, "crm");
    take(&bench, "calls");
    assert_eq!(seen(&bench, "ben", "calls"), 1);
    feed.table("companies", &[("lake", company("poison", &[key("domain", "lake.test")], "investor"))]);
    collect(&bench, "crm");
    let both = "Vic Reed <vic@fund.test>, Una Moss <una@lake.test>";
    call_with(&bench, "calls", "terms", both, "Vic: Hello.");
    take(&bench, "calls");
    assert_eq!(seen(&bench, "ben", "calls"), 0, "Lake is an investor, as the record that waits says");
}

/// A customer is typed into the CRM and deleted again, all before Fabula comes to work through it. Found by `settled.rs`.
#[test]
fn a_record_that_was_deleted_before_it_was_worked_through_opens_nothing() {
    let (bench, feed) = with(&format!("{CRM}{CUSTOMERS}{BY_RECORD}"));
    bench.call("board", "terms", "Vic: Our terms.");
    feed.table("companies", &[]);
    take(&bench, "crm");
    take(&bench, "board");
    feed.table("companies", &[("fund", company("Fund", &[key("domain", "fund.test")], "customer"))]);
    collect(&bench, "crm");
    feed.table("companies", &[]);
    collect(&bench, "crm");
    work(&bench);
    assert_eq!((seen(&bench, "ann", "board"), seen(&bench, "ben", "board")), (1, 0));
}

/// An investor's record is deleted. Whether it still is one nobody says: what it said stays with the owners.
#[test]
fn a_label_that_a_deleted_record_gave_still_holds() {
    let (bench, feed) = with(&format!("{CRM}{INVESTORS}{BY_RECORD}"));
    feed.table("companies", &[("fund", company("Fund", &[key("domain", "fund.test")], "investor"))]);
    bench.call("calls", "terms", "Vic: Our terms are secret.");
    take(&bench, "crm");
    take(&bench, "calls");
    feed.table("companies", &[]);
    take(&bench, "crm");
    assert_eq!((seen(&bench, "ann", "crm"), seen(&bench, "ben", "calls")), (0, 0));
}
