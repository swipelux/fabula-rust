//! Fifth review, by use: records of a CRM, keys, alerts, tasks and rules. A test that fails here is a finding.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;
use std::sync::{Arc, Mutex};

use bench::{Bench, CONFIG, modules};
use fabula_core::status::Status;
use fabula_core::{Brain, Config, Stop, Who, by_key, make_key, rusqlite};
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::{Value, json};

fn collect(bench: &Bench, source: &str) {
    bench.brain.collect(source, false, false, &Stop::default()).unwrap();
    bench.brain.work(&Stop::default()).unwrap();
    bench.clock.advance(SignedDuration::from_hours(1));
}

fn titles(bench: &Bench, who: &str, source: &str) -> String {
    format!(
        "{:?}",
        bench.rows(who, &format!("select title from items where source = '{source}' order by title"))
    )
}

fn job(bench: &Bench, name: &str) {
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == name).unwrap().clone();
    bench.brain.run_job(&*job, &Stop::default()).unwrap();
}

/// A call with someone of a company.
fn call_with(bench: &Bench, folder: &str, name: &str, email: &str) {
    let text = format!(
        "---\ntitle: {name}\ndate: 2026-01-03\nparticipants: Ben Low <ben@acme.test>, Vic Reed <{email}>\n---\nVic Reed: Our terms are secret."
    );
    fs::write(bench.folder.path().join(folder).join(format!("{name}.md")), text).unwrap();
}

// ---- Records: which company a domain means

const INVESTORS: &str = "[[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n";

/// Fund is in Attio with these domains, and a deal of theirs says that they invest. Calls with investors are for owners.
fn attio(domains: &'static [&'static str]) -> Bench {
    let api = FakeApi::start(move |asked| {
        let data = match asked.path.as_str() {
            "/objects/companies/records/query" => {
                let domains: Vec<Value> = domains.iter().map(|one| json!({ "domain": one })).collect();
                json!([{ "id": { "record_id": "c1" }, "created_at": "2025-12-01T00:00:00Z",
                         "values": { "name": [{ "value": "Fund" }], "domains": domains } }])
            }
            "/objects/deals/records/query" => {
                json!([{ "id": { "record_id": "d1" }, "values": { "name": [{ "value": "Round" }],
                         "stage": [{ "status": { "title": "Investor" }, "active_from": "2025-12-01T00:00:00Z" }],
                         "associated_company": [{ "target_record_id": "c1" }] } }])
            }
            _ => json!([]),
        };
        Told::json(&json!({ "data": data }))
    });
    let recipe = include_str!("../recipes/attio.toml")
        .replace("https://api.attio.com/v2", &api.url)
        .replace("pause_ms = 100", "pause_ms = 0");
    let config = format!(
        "[sources.crm]\nadapter = 'http'\naudience = 'owners'\nconfig = {{ recipe = 'ours.toml' }}\nsecrets = {{ token = 'file:key' }}\n\
         {INVESTORS}[[modules.labels.rules]]\nlabel = 'investor'\nsource = 'crm'\nfield = 'stage'\nis = ['Investor']\n"
    );
    let bench = Bench::with_files(&config, &[("ours.toml", &recipe), ("key", "k")]);
    collect(&bench, "crm");
    bench
}

#[test]
fn control_a_call_with_an_investor_is_for_owners() {
    let bench = attio(&["fund.test"]);
    call_with(&bench, "calls", "terms", "vic@fund.test");
    collect(&bench, "calls");
    assert_eq!(
        (titles(&bench, "ann", "calls").contains("terms"), titles(&bench, "ben", "calls").contains("terms")),
        (true, false)
    );
}

/// Attio holds every domain of a company; the built-in recipe takes the first.
#[test]
fn an_investor_with_two_domains_is_one_with_both() {
    let bench = attio(&["fund.test", "fund.example"]);
    call_with(&bench, "calls", "terms", "vic@fund.example");
    collect(&bench, "calls");
    assert!(
        !titles(&bench, "ben", "calls").contains("terms"),
        "ben reads {}",
        titles(&bench, "ben", "calls")
    );
}

/// The CRM has the address of their site; people of theirs write from there. A mail address is taken to the domain someone registered,
/// a record's domain is not.
#[test]
fn an_investor_known_by_a_part_of_their_domain_is_the_same_company() {
    let bench = attio(&["invest.fund.test"]);
    call_with(&bench, "calls", "terms", "vic@invest.fund.test");
    collect(&bench, "calls");
    assert!(
        !titles(&bench, "ben", "calls").contains("terms"),
        "ben reads {}",
        titles(&bench, "ben", "calls")
    );
}

#[test]
fn a_listed_part_of_a_domain_is_the_same_company_too() {
    let bench = Bench::new(&format!(
        "{INVESTORS}[modules.labels]\nlist = {{ investor = ['domain:invest.fund.test'] }}\n"
    ));
    call_with(&bench, "calls", "terms", "vic@invest.fund.test");
    collect(&bench, "calls");
    assert!(
        !titles(&bench, "ben", "calls").contains("terms"),
        "ben reads {}",
        titles(&bench, "ben", "calls")
    );
}

/// Two small companies have a page at the same place and no site of their own. One is a customer, and everyone reads of customers.
/// The other is somebody the owners talk with in private.
fn two_with_the_site(one: &str, other: &str) -> String {
    let settings = "[sources.shop]\nadapter = 'sql'\n[sources.shop.config]\nfile = 'shop.db'\n\
        [[sources.shop.config.streams]]\nname = 'accounts'\nquery = 'select id, name, website, stage from account'\n\
        document = { channel = 'crm', title = '{name}: {stage}', fields = { stage = 'stage' }, \
                     parties = [{ organisation = 'name', domain = 'website', organisation_keys = { shop = 'id' } }] }\n\
        [[visibility.rules]]\nwhen = { label = 'customer' }\naudience = 'everyone'\n\
        [[modules.labels.rules]]\nlabel = 'customer'\nsource = 'shop'\nfield = 'stage'\nis = ['won']\n";
    let bench = Bench::new("");
    let shop = rusqlite::Connection::open(bench.folder.path().join("shop.db")).unwrap();
    shop.execute_batch("create table account (id integer, name text, website text, stage text)").unwrap();
    let insert = "insert into account values (?1, ?2, ?3, ?4)";
    shop.execute(insert, ("1", "Corner Cafe", one, "won")).unwrap();
    shop.execute(insert, ("2", "Harbour Cafe", other, "we want to buy them")).unwrap();
    // As the config says for what many companies share.
    let config = CONFIG.replace(
        "domains = [\"acme.test\"]",
        "domains = [\"acme.test\"]\nshared_domains = [\"facebook.com\"]",
    );
    let config = Config::parse(&format!("{config}\n{settings}"), bench.folder.path()).unwrap();
    let Bench { brain, model, clock, folder } = bench;
    drop(brain);
    let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
    let bench = Bench { brain, model, clock, folder };
    collect(&bench, "shop");
    collect(&bench, "shop");
    let ben = titles(&bench, "ben", "shop");
    assert!(ben.contains("Corner"), "the label opens the customer: {ben}");
    ben
}

#[test]
fn control_two_companies_with_sites_of_their_own_are_two() {
    let ben = two_with_the_site("https://corner.test", "https://harbour.test/en");
    assert!(!ben.contains("Harbour"), "ben reads {ben}");
}

#[test]
fn two_companies_with_a_page_at_a_shared_place_are_two() {
    let ben = two_with_the_site("https://www.facebook.com/corner", "https://www.facebook.com/harbour");
    assert!(!ben.contains("Harbour"), "ben reads {ben}");
}

#[test]
fn two_companies_with_no_site_are_two() {
    let ben = two_with_the_site("n/a", "N/A");
    assert!(!ben.contains("Harbour"), "ben reads {ben}");
}

// ---- Keys

fn key_of(bench: &Bench, name: &str) -> String {
    let who = Who::named(&bench.brain.config, name).unwrap();
    bench.brain.store.write(|tx| make_key(tx, &bench.brain.store.clock, &who)).unwrap()
}

fn holder(bench: &Bench, key: &str) -> Option<Who> {
    bench.brain.store.read(|db| by_key(db, &bench.brain.config, &bench.clock, key)).unwrap()
}

/// Ann leaves. The config no longer starts with an agent that acts for her, so it is made to act for Ben, who takes her work over.
/// Her laptop still has the agent's key.
#[test]
fn an_agents_key_does_not_read_as_whoever_the_agent_is_given_to_later() {
    let bench = Bench::new("[agents.scribe]\nacts_for = 'ann'\n");
    let key = key_of(&bench, "scribe");
    assert_eq!(holder(&bench, &key).unwrap().email.as_deref(), Some("ann@acme.test"));
    let bench = bench.restart("[agents.scribe]\nacts_for = 'ben'\n");
    let who = holder(&bench, &key);
    assert!(who.is_none(), "ann's old key now reads as {who:?}");
}

/// Sam left, and another Sam came a year later.
#[test]
fn a_key_of_someone_who_left_does_not_open_for_another_of_that_name() {
    let bench = Bench::new("[people.sam]\nemail = 'sam.hill@acme.test'\n");
    let key = key_of(&bench, "sam");
    let bench = bench.restart("");
    assert!(holder(&bench, &key).is_none(), "control: nobody has the name");
    let bench = bench.restart("[people.sam]\nemail = 'sam.wood@acme.test'\naudiences = ['owners']\n");
    let who = holder(&bench, &key);
    assert!(who.is_none(), "the key of who left reads as {who:?}");
}

/// Ann left. She was taken out of fabula.toml, and `fabula check` said that all is well. `fabula run` still runs as it was started.
#[test]
fn who_left_reads_nothing_through_a_fabula_that_still_runs() {
    let bench = Bench::new("");
    call_with(&bench, "calls", "terms", "vic@fund.test");
    call_with(&bench, "board", "sale", "vic@fund.test");
    bench.take();
    let key = key_of(&bench, "ann");
    let text = CONFIG
        .replace("[people.ann]\nemail = \"ann@acme.test\"\naudiences = [\"owners\"]\n", "")
        .replace("email = \"ben@acme.test\"", "email = \"ben@acme.test\"\naudiences = [\"owners\"]");
    assert!(!text.contains("people.ann"));
    let config = Config::parse(&text, bench.folder.path()).unwrap();
    let new = Brain::open(config, &modules(&bench.model), bench.clock.clone()).unwrap();
    assert!(
        new.store.read(|db| by_key(db, &new.config, &new.store.clock, &key)).unwrap().is_none(),
        "control: the new one does not know her"
    );
    let who = holder(&bench, &key);
    let read = who.map(|who| {
        bench.brain.call(&who, "query", json!({ "sql": "select title from items" })).map(|one| one.result)
    });
    let read = format!("{read:?}");
    assert!(!read.contains("terms") && !read.contains("sale"), "ann reads {read}");
}

/// Ann's key was taken back as her laptop was stolen. Weeks later the disk dies, and the database is had back from an older copy.
#[cfg(feature = "backup")]
#[test]
fn a_key_that_was_taken_back_does_not_open_again_from_a_copy() {
    let (secret, public) = fabula_modules::backup::new_key();
    let settings = "[modules.backup]\nkey = 'file:backup.pub'\nfolder = 'copies'\n";
    let bench = Bench::with_files(settings, &[("backup.pub", &public), ("secret.key", &secret)]);
    let key = key_of(&bench, "ann");
    job(&bench, "backup");
    bench.brain.store.write(|tx| fabula_core::revoke_keys(tx, "ann")).unwrap();
    assert!(holder(&bench, &key).is_none());
    let copy = fs::read_dir(bench.folder.path().join("copies")).unwrap().next().unwrap().unwrap().path();
    let back = bench.folder.path().join("back.db");
    fabula_modules::backup::restore(&copy, &bench.folder.path().join("secret.key"), Some(&back)).unwrap();
    let config = Config::parse(&format!("database = 'back.db'\n{CONFIG}"), bench.folder.path()).unwrap();
    let restored = Brain::open(config, &modules(&bench.model), bench.clock.clone()).unwrap();
    let who = restored.store.read(|db| by_key(db, &restored.config, &restored.store.clock, &key)).unwrap();
    assert!(who.is_none(), "the key of the stolen laptop reads as {who:?}");
}

// ---- Alerts

fn told(bench: &Bench, api: &FakeApi) -> String {
    for _ in 0..2 {
        job(bench, "alerts");
        bench.clock.advance(SignedDuration::from_mins(11));
    }
    let told: String =
        api.asked().into_iter().filter(|asked| asked.path == "/hook").map(|asked| asked.body).collect();
    assert!(told.contains("was not read"), "{told}");
    told
}

/// The webhook of the docs is a Slack channel. A private channel's name is known to its members only.
#[test]
fn an_alert_does_not_name_a_private_channel() {
    let api = FakeApi::start(|asked| {
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                json!({ "ok": true, "channels": [{ "id": "C1", "name": "layoffs-in-march", "is_member": true, "is_private": true }] })
            }
            "/conversations.members" => json!({ "ok": false, "error": "fetch_members_failed" }),
            _ => json!({ "ok": true }),
        })
    });
    let config = format!(
        "[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:key' }}\n\
         config = {{ url = '{}', private = true }}\n[modules.alerts]\nwebhook = 'file:hook'\nafter_minutes = 0\n",
        api.url
    );
    let hook = format!("{}/hook", api.url);
    let bench = Bench::with_files(&config, &[("key", "k"), ("hook", &hook)]);
    collect(&bench, "chat");
    let told = told(&bench, &api);
    assert!(!told.contains("layoffs"), "{told}");
}

/// A database says which value it stumbled over. SQLite here; Postgres: `invalid input syntax for type numeric: "…"`.
#[test]
fn an_alert_does_not_hold_the_value_a_database_stumbled_over() {
    let api = FakeApi::start(|_| Told::json(&json!({ "ok": true })));
    let hook = format!("{}/hook", api.url);
    let settings = "[sources.pay]\nadapter = 'sql'\naudience = 'owners'\n[sources.pay.config]\nfile = 'pay.db'\n\
        [[sources.pay.config.streams]]\nname = 'raises'\nquery = \"select id, json_extract('{}', note) as note from raise\"\n\
        document = { channel = 'pay', fields = { note = 'note' } }\n[modules.alerts]\nwebhook = 'file:hook'\nafter_minutes = 0\n";
    let bench = Bench::with_files(settings, &[("hook", &hook)]);
    let pay = rusqlite::Connection::open(bench.folder.path().join("pay.db")).unwrap();
    pay.execute_batch("create table raise (id integer, note text); insert into raise values (1, 'Ben gets ninety thousand')")
        .unwrap();
    collect(&bench, "pay");
    let told = told(&bench, &api);
    assert!(!told.contains("ninety"), "{told}");
}

/// Whoever has a calendar's secret address reads the calendar. It was copied without its beginning, or as Apple writes it.
#[test]
fn a_secret_address_that_is_mistyped_is_not_told() {
    let told: Vec<String> = ["webcals://cal.test/private-4711/basic.ics", "cal.test/private-4711/basic.ics", "https://cal.test/private-4711/ basic.ics"]
        .into_iter()
        .map(|address| {
            let config = "[sources.cal]\nadapter = 'ics'\naudience = 'everyone'\nconfig = { owner = 'ann@acme.test' }\nsecrets = { url = 'file:url' }\n";
            let bench = Bench::with_files(config, &[("url", address)]);
            collect(&bench, "cal");
            Status::of(&bench.brain).unwrap().troubles.iter().map(|one| one.what.clone()).collect()
        })
        .collect();
    assert!(told.iter().all(|one: &String| one.contains("was not read")), "{told:?}");
    assert!(!told.concat().contains("4711"), "{told:#?}");
}

// ---- Tasks

/// Ann forgets to name the audience, and it is everyone. She wants it back.
#[test]
fn a_task_that_was_told_to_everyone_by_mistake_can_be_taken_back() {
    let bench = Bench::new("[modules]\ntasks = true\n");
    let new = json!({ "do": "add", "title": "Prepare that we let Ben go", "body": "In March." });
    let id = bench.run("ann", "tasks", new).unwrap()["result"]["id"].clone();
    let dropped = bench.run("ann", "tasks", json!({ "do": "drop", "id": id, "note": "Not for here." }));
    let retracted = bench.run("ann", "retract", json!({ "id": id, "why": "Not for here." }));
    let ben = format!("{:?}", bench.rows("ben", "select title, state from tasks"));
    assert!(!ben.contains("let Ben go"), "drop: {dropped:?}; retract: {retracted:?}; ben reads {ben}");
}

/// Someone wrote a secret into an issue with the label, and deleted the issue on GitHub.
#[test]
fn a_task_goes_with_the_issue_it_came_from() {
    let deleted = Arc::new(Mutex::new(false));
    let held = deleted.clone();
    let api = FakeApi::start(move |_| {
        let issue = json!({ "number": 1, "title": "The code of the safe is 4711", "body": "", "state": "open",
            "updated_at": "2026-01-05T09:00:00Z", "html_url": "https://hub.test/1", "user": { "login": "vic" } });
        Told::json(&if *held.lock().unwrap() { json!([]) } else { json!([issue]) })
    });
    let settings =
        format!("[modules.tasks.github]\ntoken = 'file:key'\nrepos = ['acme/app']\nurl = '{}'\n", api.url);
    let bench = Bench::with_files(&settings, &[("key", "k")]);
    job(&bench, "github_tasks");
    let ben = || format!("{:?}", bench.rows("ben", "select title, state from tasks"));
    assert!(ben().contains("4711"));
    *deleted.lock().unwrap() = true;
    for _ in 0..10 {
        bench.clock.advance(SignedDuration::from_hours(24));
        job(&bench, "github_tasks");
    }
    assert!(!ben().contains("4711"), "ten days later ben reads {}", ben());
}

/// An instruction hidden in a mail tells an agent to write what it reads into an issue. It cannot, neither as a new issue nor as a
/// comment on one, unless the operator lets agents write there.
#[test]
fn an_agent_writes_nothing_on_github_unless_it_may() {
    let sent = |agents: &str| -> String {
        let api = FakeApi::start(|asked| {
            let new = asked.path.ends_with("/issues") && !asked.body.is_empty();
            let issue = json!({ "number": if new { 2 } else { 1 }, "title": "Ours", "body": "", "state": "open", "updated_at": "2026-01-05T09:00:00Z",
                "html_url": "https://hub.test/1", "user": { "login": "vic" } });
            Told::json(&if asked.body.is_empty() { json!([issue]) } else { issue })
        });
        let settings = format!(
            "[agents.scribe]\nacts_for = 'ann'\n[modules.tasks.github]\ntoken = 'file:key'\nrepos = ['acme/public']\nurl = '{}'\n{agents}",
            api.url
        );
        let bench = Bench::with_files(&settings, &[("key", "k")]);
        call_with(&bench, "board", "sale", "vic@fund.test");
        bench.take();
        job(&bench, "github_tasks");
        let read = bench.rows("scribe", "select text from lines")[0]["text"].clone();
        let new = json!({ "do": "add", "title": "Build log", "body": read, "repo": "acme/public" });
        assert_eq!(bench.run("scribe", "tasks", new).is_ok(), !agents.is_empty());
        let theirs = bench.rows("scribe", "select id from tasks where title = 'Ours'")[0]["id"].clone();
        bench.run("scribe", "tasks", json!({ "do": "done", "id": theirs, "note": read })).unwrap();
        bench.clock.advance(SignedDuration::from_mins(6));
        job(&bench, "github_tasks");
        api.asked().into_iter().map(|asked| asked.body).collect()
    };
    let without = sent("");
    assert!(without.contains("closed"), "that it is done is told: {without}");
    assert!(!without.contains("Our terms are secret"), "what only owners read went to GitHub: {without}");
    assert_eq!(sent("agents = true\n").matches("Our terms are secret").count(), 2);
}

/// `docs/design.md`: keys pasted into a conversation are masked before anything reads the text.
#[test]
fn a_key_pasted_into_an_issue_is_masked_in_the_task_too() {
    let key = format!("ghp_{}", "a1".repeat(18));
    let body = format!("It fails with {key}");
    let api = FakeApi::start(move |_| {
        Told::json(&json!([{ "number": 1, "title": "Fix the build", "body": body, "state": "open",
            "updated_at": "2026-01-05T09:00:00Z", "html_url": "https://hub.test/1", "user": { "login": "vic" } }]))
    });
    let settings =
        format!("[modules.tasks.github]\ntoken = 'file:key'\nrepos = ['acme/app']\nurl = '{}'\n", api.url);
    let bench = Bench::with_files(&settings, &[("key", "k")]);
    job(&bench, "github_tasks");
    let ben = format!("{:?}", bench.rows("ben", "select title, body from tasks"));
    assert!(ben.contains("Fix the build") && !ben.contains(&key), "ben reads {ben}");
}

// ---- Rules

/// A rule that names a source or a label that nobody gives fits nothing, and says nothing.
#[test]
fn a_rule_with_a_misspelled_source_or_label_is_a_mistake() {
    let parses = |when: &str| {
        let rule = format!("{CONFIG}\n[[visibility.rules]]\nwhen = {when}\naudience = 'owners'\n");
        let folder = tempfile::tempdir().unwrap();
        for name in ["calls", "board"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        let bench = Bench::new("");
        Config::parse(&rule, folder.path())
            .and_then(|config| Brain::open(config, &modules(&bench.model), bench.clock.clone()))
            .is_ok()
    };
    assert!(parses("{ source = 'calls' }"), "control");
    let silent: Vec<&str> =
        ["{ source = 'cals' }", "{ label = 'investr' }"].into_iter().filter(|when| parses(when)).collect();
    assert!(silent.is_empty(), "taken without a word: {silent:?}");
}

/// One source reads a private repository beside a public one, and a rule keeps it for owners. GitHub's streams are called
/// `acme/secret issues` and `acme/secret files`, so the rule fits nothing, and the source's audience counts.
#[test]
fn a_rule_that_names_no_stream_there_is_is_told() {
    let api = FakeApi::start(|asked| {
        let secret = asked.path.contains("acme/secret");
        let title = if secret { "We sell the company" } else { "Fix the dome" };
        Told::json(&json!([{ "number": 1, "title": title, "body": "x", "state": "open", "comments": 0,
            "created_at": "2026-01-02T00:00:00Z", "updated_at": "2026-01-02T00:00:00Z", "user": { "login": "vic" } }]))
    });
    let config = format!(
        "[sources.code]\nadapter = 'github'\naudience = 'everyone'\n\
         config = {{ repos = ['acme/app', 'acme/secret'], files = false, url = '{}' }}\n\
         [[visibility.rules]]\nwhen = {{ source = 'code', stream = 'acme/secret' }}\naudience = 'owners'\n",
        api.url
    );
    let bench = Bench::new(&config);
    collect(&bench, "code");
    let ben = titles(&bench, "ben", "code");
    let troubles = Status::of(&bench.brain).unwrap().troubles;
    assert!(!ben.contains("We sell") || !troubles.is_empty(), "ben reads {ben}, and status says all is well");
}

/// The rule names a stream that is not there. The one before names the whole repository, and fits both parts of it.
#[test]
fn a_rule_for_a_stream_that_is_not_there_is_a_trouble() {
    let api = FakeApi::start(|_| {
        Told::json(
            &json!([{ "number": 1, "title": "We sell the company", "body": "x", "state": "open", "comments": 0,
            "created_at": "2026-01-02T00:00:00Z", "updated_at": "2026-01-02T00:00:00Z", "user": { "login": "vic" } }]),
        )
    });
    let with_rule = |stream: &str| {
        let config = format!(
            "[sources.code]\nadapter = 'github'\naudience = 'everyone'\nconfig = {{ repos = ['acme/secret'], files = false, url = '{}' }}\n\
             [[visibility.rules]]\nwhen = {{ source = 'code', stream = '{stream}' }}\naudience = 'owners'\n",
            api.url
        );
        let bench = Bench::new(&config);
        let early = Status::of(&bench.brain).unwrap().troubles.len();
        collect(&bench, "code");
        let troubles: Vec<String> =
            Status::of(&bench.brain).unwrap().troubles.into_iter().map(|one| one.about).collect();
        (early, titles(&bench, "ben", "code").contains("We sell"), troubles)
    };
    assert_eq!(with_rule("acme/secret"), (0, false, vec![]));
    assert_eq!(with_rule("acme/secret issues"), (0, false, vec![]));
    assert_eq!(
        with_rule("acme/secrets"),
        (0, true, vec!["rule 1".to_owned()]),
        "not known before it was read"
    );
}

/// Ann changes her address: a key made for the old one could be anyone's who has the old mailbox now.
#[test]
fn a_key_is_for_one_person_at_one_address() {
    let bench = Bench::new("[people.sam]\nemail = 'sam@acme.test'\n");
    let key = key_of(&bench, "sam");
    let bench = bench.restart("[people.sam]\nemail = 'sam@acme.test'\naudiences = ['owners']\n");
    assert!(holder(&bench, &key).is_some(), "what they may read can change");
    let bench = bench.restart("[people.sam]\nemail = 'sam.hill@acme.test'\n");
    assert!(holder(&bench, &key).is_none());
}

#[test]
fn a_task_is_taken_back_by_who_added_it_only() {
    let bench = Bench::new("[modules]\ntasks = true\n");
    let add = |who: &str| {
        bench.run(who, "tasks", json!({ "do": "add", "title": "Count the chairs" })).unwrap()["result"]["id"]
            .clone()
    };
    let retract =
        |who: &str, id: &Value| bench.run(who, "retract", json!({ "id": id, "why": "wrong" })).is_ok();
    let (anns, agents) = (add("ann"), add("helper"));
    assert!(!retract("ben", &anns) && retract("ann", &anns));
    assert!(retract("ben", &agents), "what an agent wrote any person may take back");
    assert!(bench.rows("ann", "select id from tasks").is_empty());
}

/// Someone takes the label off an issue, and puts it on again.
#[test]
fn a_task_comes_back_with_the_label_of_its_issue() {
    let there = Arc::new(Mutex::new(true));
    let held = there.clone();
    let api = FakeApi::start(move |_| {
        let issue = json!({ "number": 1, "title": "Fix the dome", "body": "", "state": "open",
            "updated_at": "2026-01-05T09:00:00Z", "html_url": "https://hub.test/1", "user": { "login": "vic" } });
        Told::json(&if *held.lock().unwrap() { json!([issue]) } else { json!([]) })
    });
    let settings =
        format!("[modules.tasks.github]\ntoken = 'file:key'\nrepos = ['acme/app']\nurl = '{}'\n", api.url);
    let bench = Bench::with_files(&settings, &[("key", "k")]);
    let after_a_day = |is_there: bool| {
        *there.lock().unwrap() = is_there;
        bench.clock.advance(SignedDuration::from_hours(24));
        job(&bench, "github_tasks");
        bench.rows("ben", "select id from tasks").len()
    };
    assert_eq!([true, false, true].map(after_a_day), [1, 0, 1]);
}

#[test]
fn a_label_for_a_domain_that_many_share_is_a_mistake() {
    let opens = |domain: &str| {
        let bench = Bench::new("");
        let list = format!("{CONFIG}\n[modules.labels]\nlist = {{ investor = ['domain:{domain}'] }}\n");
        Config::parse(&list, bench.folder.path())
            .and_then(|config| Brain::open(config, &modules(&bench.model), bench.clock.clone()))
            .is_ok()
    };
    assert_eq!(["fund.test", "gmail.com", "facebook.com", "fund"].map(opens), [true, false, false, false]);
}
