//! Sixth review, as the operator: settings that are made narrower, copies, labels that reach nobody. A test that fails here is a finding.
#![cfg(all(feature = "mail", feature = "calendar", feature = "backup"))]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;

use bench::{Bench, CONFIG, modules};
use fabula_core::status::Status;
use fabula_core::{Brain, Config, Stop, Who, by_key, make_key, rusqlite};
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::json;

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

fn told(bench: &Bench) -> Vec<String> {
    Status::of(&bench.brain)
        .unwrap()
        .troubles
        .into_iter()
        .map(|one| format!("{}: {}", one.about, one.what))
        .collect()
}

fn call_with(bench: &Bench, name: &str, email: &str) {
    let text = format!(
        "---\ntitle: {name}\ndate: 2026-01-03\nparticipants: Ben Low <ben@acme.test>, Vic Reed <{email}>\n---\nVic Reed: Our terms are secret."
    );
    fs::write(bench.folder.path().join("calls").join(format!("{name}.md")), text).unwrap();
}

// ---- The operator sees that too much is shown, and makes the source narrower

/// `docs` holds `public` and `staff-files`. The operator sees it, and lets Fabula read `docs/public` only.
#[test]
fn a_folder_that_is_made_narrower_shows_no_more_than_that() {
    let source = |path: &str| {
        format!("[sources.docs]\nadapter = 'folder'\naudience = 'everyone'\nconfig = {{ path = '{path}' }}\n")
    };
    let bench = Bench::new(&source("docs"));
    for (folder, title, many) in [("public", "Handbook", 5), ("staff-files", "Pay", 12)] {
        fs::create_dir_all(bench.folder.path().join("docs").join(folder)).unwrap();
        for at in 0..many {
            fs::write(
                bench.folder.path().join(format!("docs/{folder}/{title}{at}.md")),
                format!("# {title} {at}\n\nWords."),
            )
            .unwrap();
        }
    }
    collect(&bench, "docs");
    assert!(titles(&bench, "ben", "docs").contains("Pay"), "that was the mistake");
    let bench = bench.restart(&source("docs/public"));
    for _ in 0..3 {
        collect(&bench, "docs");
        bench.clock.advance(SignedDuration::from_hours(24 * 8));
    }
    let ben = titles(&bench, "ben", "docs").matches("Pay").count();
    assert_eq!(ben, 0, "weeks later ben still reads the pay of others; status: {:?}", told(&bench));
}

/// The same with a query: the rows of the board are left out of it now.
#[test]
fn a_query_that_is_made_narrower_shows_no_more_than_that() {
    let source = |which: &str| {
        format!(
            "[sources.shop]\nadapter = 'sql'\naudience = 'everyone'\n[sources.shop.config]\nfile = 'shop.db'\n\
             [[sources.shop.config.streams]]\nname = 'accounts'\nquery = \"select id, name from account {which}\"\n\
             document = {{ channel = 'crm', title = '{{name}}' }}\n"
        )
    };
    let bench = Bench::new(&source(""));
    let shop = rusqlite::Connection::open(bench.folder.path().join("shop.db")).unwrap();
    shop.execute_batch("create table account (id integer, name text)").unwrap();
    for at in 0..40 {
        let name = if at < 12 { format!("Secret {at}") } else { format!("Open {at}") };
        shop.execute("insert into account values (?1, ?2)", (at, name)).unwrap();
    }
    collect(&bench, "shop");
    let bench = bench.restart(&source("where name not like 'Secret%'"));
    for _ in 0..3 {
        collect(&bench, "shop");
        bench.clock.advance(SignedDuration::from_hours(24 * 8));
    }
    let ben = titles(&bench, "ben", "shop").matches("Secret").count();
    assert_eq!(ben, 0, "weeks later ben still reads what the query leaves out; status: {:?}", told(&bench));
}

/// The setting that says who may read is taken back while the source is off: nothing of it is ever given again.
#[test]
fn a_source_that_is_off_and_held_is_told() {
    let source = |more: &str| {
        format!(
            "[sources.cal]\nadapter = 'ics'\naudience = 'everyone'\nconfig = {{ file = 'a.ics', owner = 'ann@acme.test'{more} }}\n"
        )
    };
    let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:u1\r\nDTSTART:20260107T100000Z\r\nSUMMARY:Fund\r\n\
        ORGANIZER:mailto:ann@acme.test\r\nATTENDEE:mailto:ben@acme.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let bench = Bench::with_files(&source(", read_by = 'audience'"), &[("a.ics", text)]);
    collect(&bench, "cal");
    assert!(titles(&bench, "ann", "cal").contains("Fund"), "control");
    let bench =
        bench.restart(&source("").replace("audience = 'everyone'", "audience = 'everyone'\nenabled = false"));
    assert!(
        titles(&bench, "ann", "cal").contains("Fund") || !told(&bench).is_empty(),
        "held for good, and status says that all is well"
    );
}

// ---- A copy that is had back

/// The machine went down hard, so SQLite's journal still lies beside the database. The operator moves the broken database away, as
/// `fabula restore` asks, and has the copy back under the old name. Ann's key was taken back before.
#[test]
fn a_copy_that_is_had_back_is_not_mixed_with_what_the_old_database_left() {
    let (secret, public) = fabula_modules::backup::new_key();
    let settings = "[modules.backup]\nkey = 'file:backup.pub'\nfolder = 'copies'\n";
    let bench = Bench::with_files(settings, &[("backup.pub", &public), ("secret.key", &secret)]);
    call_with(&bench, "first", "vic@fund.test");
    bench.take();
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == "backup").unwrap().clone();
    bench.brain.run_job(&*job, &Stop::default()).unwrap();
    for at in 0..40 {
        call_with(&bench, &format!("later{at}"), "vic@fund.test");
    }
    bench.take();
    let who = Who::named(&bench.brain.config, "ann").unwrap();
    let key = bench.brain.store.write(|tx| make_key(tx, &bench.brain.store.clock, &who)).unwrap();
    let folder = bench.folder.path().to_owned();
    // What a crash leaves.
    fs::copy(folder.join("fabula.db-wal"), folder.join("left")).unwrap();
    let Bench { brain, model, clock, folder: held } = bench;
    drop(brain);
    fs::rename(folder.join("fabula.db"), folder.join("broken.db")).unwrap();
    fs::rename(folder.join("left"), folder.join("fabula.db-wal")).unwrap();
    let copy = fs::read_dir(folder.join("copies")).unwrap().next().unwrap().unwrap().path();
    let back =
        fabula_modules::backup::restore(&copy, &folder.join("secret.key"), Some(&folder.join("fabula.db")));
    let Ok((items, _)) = back else { return };
    let config = Config::parse(&format!("{CONFIG}\n{settings}"), held.path()).unwrap();
    let brain = Brain::open(config, &modules(&model), clock).unwrap();
    let now: i64 =
        brain.store.read(|db| Ok(db.query_row("select count(*) from item", [], |row| row.get(0))?)).unwrap();
    let who = brain.store.read(|db| by_key(db, &brain.config, &brain.store.clock, &key)).unwrap();
    let problems = fabula_core::store::problems(&folder.join("fabula.db")).unwrap();
    assert!(
        now == items && who.is_none() && problems.is_empty(),
        "restored {items} items, there are {now}; the old key is of {who:?}; {problems:?}"
    );
}

/// The same with nothing gone wrong: Fabula was stopped as `docs/running.md` says. What is in the database must be in the file, as that is
/// what an operator copies to another machine, or moves away before a restore or on the way back from an upgrade.
#[test]
fn a_database_that_was_closed_well_is_whole_in_its_one_file() {
    let bench = Bench::new("");
    for at in 0..40 {
        call_with(&bench, &format!("call{at}"), "vic@fund.test");
    }
    bench.take();
    let folder = bench.folder.path().to_owned();
    let Bench { brain, folder: _held, .. } = bench;
    drop(brain);
    let left = fs::metadata(folder.join("fabula.db-wal")).map_or(0, |file| file.len());
    fs::copy(folder.join("fabula.db"), folder.join("moved.db")).unwrap();
    let there = fabula_core::store::size(&folder.join("moved.db"));
    assert!(
        left == 0 && there.as_ref().is_ok_and(|size| size.0 == 40),
        "{left} bytes stay beside it; the file alone holds {there:?}"
    );
}

// ---- Which company a record means

const OPENS: &str = "[sources.shop]\nadapter = 'sql'\n[sources.shop.config]\nfile = 'shop.db'\n\
    [[sources.shop.config.streams]]\nname = 'accounts'\nquery = 'select id, name, website, stage from account'\n\
    document = { channel = 'crm', title = '{name}: {stage}', fields = { stage = 'stage' }, parties = [{ organisation = 'name', domain = 'website' }] }\n\
    [[visibility.rules]]\nwhen = { label = 'customer' }\naudience = 'everyone'\n\
    [[modules.labels.rules]]\nlabel = 'customer'\nsource = 'shop'\nfield = 'stage'\nis = ['won']\n";

/// A customer has the first site, somebody the owners talk with in private the other.
fn ben_reads_the_other(one: &str, other: &str) -> bool {
    let bench = Bench::new(OPENS);
    let shop = rusqlite::Connection::open(bench.folder.path().join("shop.db")).unwrap();
    shop.execute_batch("create table account (id integer, name text, website text, stage text)").unwrap();
    let insert = "insert into account values (?1, ?2, ?3, ?4)";
    shop.execute(insert, (1, "Corner Cafe", one, "won")).unwrap();
    shop.execute(insert, (2, "Harbour Cafe", other, "we want to buy them")).unwrap();
    collect(&bench, "shop");
    let ben = titles(&bench, "ben", "shop");
    // A place that is known to be of many makes no company, and so no label either.
    assert!(ben.contains("Corner") || !one.ends_with("corner.test"), "control: {ben}");
    ben.contains("Harbour")
}

#[test]
fn two_companies_with_a_page_at_a_place_of_many_are_two() {
    assert!(!ben_reads_the_other("https://corner.test", "https://harbour.test"), "control");
    let places = [
        "https://sites.google.com/view/",
        "https://www.yelp.com/biz/",
        "https://www.tripadvisor.com/",
        "https://www.google.com/maps/place/",
        "https://maps.app.goo.gl/",
        "https://www.amazon.com/shops/",
        "https://www.notion.so/",
        "https://threads.net/@",
        "https://www.pinterest.com/",
        "https://www.behance.net/",
        "https://bsky.app/profile/",
        "https://vk.com/",
        "https://wolt.com/en/",
        "https://www.booking.com/hotel/",
    ];
    let merged: Vec<&str> = places
        .into_iter()
        .filter(|place| ben_reads_the_other(&format!("{place}corner"), &format!("{place}harbour")))
        .collect();
    let hosts = [
        ".substack.com",
        ".wordpress.com",
        ".blogspot.com",
        ".myshopify.com",
        ".wixsite.com",
        ".webflow.io",
        ".carrd.co",
        ".notion.site",
        ".tumblr.com",
        ".squarespace.com",
        ".business.site",
        ".eatbu.com",
        ".weebly.com",
        ".bigcartel.com",
        ".etsy.com",
    ];
    let hosted: Vec<&str> = hosts
        .into_iter()
        .filter(|host| {
            ben_reads_the_other(&format!("https://corner{host}"), &format!("https://harbour{host}"))
        })
        .collect();
    assert!(merged.is_empty() && hosted.is_empty(), "taken for one company: {merged:?} {hosted:?}");
}

const HOLDS: &str = "[sources.shop]\nadapter = 'sql'\naudience = 'owners'\n[sources.shop.config]\nfile = 'shop.db'\n\
    [[sources.shop.config.streams]]\nname = 'accounts'\nquery = 'select id, name, website, stage from account'\n\
    document = { channel = 'crm', title = '{name}', fields = { stage = 'stage' }, parties = [{ organisation = 'name', domain = 'website' }] }\n\
    [[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n\
    [[modules.labels.rules]]\nlabel = 'investor'\nsource = 'shop'\nfield = 'stage'\nis = ['investor']\n";

/// Whether Ben reads a call with an investor whose record has this site, and what status says.
fn with_the_site(site: Option<&str>, email: &str) -> (bool, Vec<String>) {
    let bench = Bench::new(HOLDS);
    let shop = rusqlite::Connection::open(bench.folder.path().join("shop.db")).unwrap();
    shop.execute_batch("create table account (id integer, name text, website text, stage text)").unwrap();
    shop.execute("insert into account values (1, 'Fund', ?1, 'investor')", [site]).unwrap();
    collect(&bench, "shop");
    call_with(&bench, "terms", email);
    collect(&bench, "calls");
    (titles(&bench, "ben", "calls").contains("terms"), told(&bench))
}

/// The record says "müller.test"; a mail address is written `vic@xn--mller-kva.test`.
#[test]
fn a_domain_with_an_umlaut_is_one_however_it_is_written() {
    assert_eq!(with_the_site(Some("fund.test"), "vic@fund.test"), (false, vec![]), "control");
    let (reads, told) = with_the_site(Some("müller.test"), "vic@xn--mller-kva.test");
    assert!(!reads || !told.is_empty(), "ben reads the investor's call, status is silent");
}

/// The recipe of `docs/recipes.md`. The investor's record has no site yet, so its label is on nobody.
#[test]
fn a_record_whose_label_reaches_nobody_is_told() {
    let (reads, told) = with_the_site(None, "vic@fund.test");
    assert!(!reads || !told.is_empty(), "ben reads the investor's call, status is silent");
}

// ---- Two entries with one address, and an address in Slack that is another

#[test]
fn two_people_with_one_address_are_a_mistake_or_told() {
    let bench = Bench::new("");
    let config =
        Config::parse(&format!("{CONFIG}\n[people.front]\nemail = 'ben@acme.test'\n"), bench.folder.path());
    let Ok(config) = config else { return };
    let brain = Brain::open(config, &modules(&bench.model), bench.clock.clone()).unwrap();
    assert!(!Status::of(&brain).unwrap().troubles.is_empty());
}

/// `docs/where-people-are.md`: "You are known by your mail address in Slack, or by `keys = ["slack:U0123"]`". The private channel's
/// member list goes by the address alone.
#[test]
fn a_member_known_by_a_slack_key_reads_the_private_channel_or_the_operator_is_told() {
    let api = FakeApi::start(|asked| {
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                json!({ "ok": true, "channels": [{ "id": "C1", "name": "deals", "is_member": true, "is_private": true }] })
            }
            "/conversations.members" => json!({ "ok": true, "members": ["UCARA"] }),
            "/users.info" => {
                json!({ "ok": true, "user": { "real_name": "Cara", "profile": { "email": "cara@home.test" } } })
            }
            "/conversations.history" => {
                json!({ "ok": true, "messages": [{ "ts": "1767600000.000100", "user": "UCARA", "text": "Lunch at noon." }] })
            }
            _ => json!({ "ok": true }),
        })
    });
    let config = format!(
        "[people.cara]\nemail = 'cara@acme.test'\nkeys = ['slack:UCARA']\n[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\n\
         secrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}', private = true }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("bot", "xoxb")]);
    collect(&bench, "chat");
    let cara = titles(&bench, "cara", "chat");
    assert!(
        cara.contains("deals") || !told(&bench).is_empty(),
        "cara reads {cara}, and status says that all is well"
    );
}
