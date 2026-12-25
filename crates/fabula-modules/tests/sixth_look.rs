//! Sixth review, as the operator of a company of twenty. A test that fails here is a finding.
#![cfg(all(feature = "mail", feature = "calendar"))]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use bench::{Bench, CONFIG, modules};
use fabula_core::status::Status;
use fabula_core::{Brain, Config, Stop};
use fabula_testkit::{FakeApi, Told};
use jiff::SignedDuration;
use serde_json::{Value, json};

const KEYS: &str =
    "secrets = { client_id = 'file:key', client_secret = 'file:key', refresh_token = 'file:key' }";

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

fn count(bench: &Bench, who: &str, source: &str) -> usize {
    bench.rows(who, &format!("select id from items where source = '{source}'")).len()
}

fn told(bench: &Bench) -> Vec<String> {
    Status::of(&bench.brain)
        .unwrap()
        .troubles
        .into_iter()
        .map(|one| format!("{}: {}", one.about, one.what))
        .collect()
}

fn job(bench: &Bench, name: &str) {
    let job = bench.brain.registry.jobs.iter().find(|job| job.name() == name).unwrap().clone();
    bench.brain.run_job(&*job, &Stop::default()).unwrap();
}

fn note(bench: &Bench, folder: &str, title: &str) {
    fs::create_dir_all(bench.folder.path().join(folder)).unwrap();
    fs::write(
        bench.folder.path().join(folder).join(format!("{title}.md")),
        format!("# {title}\n\nWords of {title}."),
    )
    .unwrap();
}

// ---- Rules that never fit

/// `title_words` takes "whole words". These are what a person would write, and none can ever stand in a title cut into words.
#[test]
fn a_title_word_that_can_never_fit_is_a_mistake_or_told() {
    for (word, title) in
        [("M&A", "M&A with Fund"), ("term sheet", "Term sheet of Fund"), ("1:1", "1:1 Ann and Cara")]
    {
        let bench = Bench::new(&format!(
            "[[visibility.rules]]\nwhen = {{ title_words = ['{word}'] }}\naudience = 'owners'\n"
        ));
        fs::write(bench.folder.path().join("calls/a.md"), format!("# {title}\n\nWe buy them.")).unwrap();
        bench.take();
        let ben = titles(&bench, "ben", "calls");
        assert!(
            !ben.contains(title) || !told(&bench).is_empty(),
            "rule for {word:?}: ben reads {ben}, status is silent"
        );
    }
}

/// The operator means the Slack channel `board`, and writes `channel` where `stream` is wanted.
#[test]
fn a_rule_for_a_channel_there_is_not_is_told() {
    let api = slack(Arc::new(Mutex::new(
        json!([{ "id": "C1", "name": "board", "is_member": true, "is_private": false }]),
    )));
    let bench = Bench::with_files(
        &format!(
            "{}[[visibility.rules]]\nwhen = {{ source = 'chat', channel = 'board' }}\naudience = 'owners'\n",
            chat(&api, "")
        ),
        &[("bot", "xoxb")],
    );
    collect(&bench, "chat");
    assert!(count(&bench, "ben", "chat") == 0 || !told(&bench).is_empty(), "ben reads it, status is silent");
}

/// The field of the CRM is `kind`; the rule for the label says `type`. Nobody ever gets the label.
#[test]
fn a_label_that_no_record_ever_gives_is_told() {
    let settings = "[sources.crm]\nadapter = 'folder'\naudience = 'owners'\nconfig = { path = 'crm' }\n\
        [[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n\
        [[modules.labels.rules]]\nlabel = 'investor'\nsource = 'crm'\nfield = 'type'\nis = ['investor']\n";
    let bench = Bench::with_files(settings, &[]);
    fs::create_dir(bench.folder.path().join("crm")).unwrap();
    let record = json!({ "kind": "record", "channel": "crm", "title": "Fund", "fields": { "kind": "investor" },
        "parties": [{ "organisation": { "name": "Fund", "keys": [{ "kind": "domain", "value": "fund.test" }] } }] });
    fs::write(bench.folder.path().join("crm/fund.json"), record.to_string()).unwrap();
    collect(&bench, "crm");
    bench.call("calls", "terms", "Vic Reed: Our terms are secret.");
    collect(&bench, "calls");
    assert!(
        count(&bench, "ben", "calls") == 0 || !told(&bench).is_empty(),
        "ben reads the investor's call, status is silent"
    );
}

// ---- Alerts

fn slack(channels: Arc<Mutex<Value>>) -> FakeApi {
    FakeApi::start(move |asked| {
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => json!({ "ok": true, "channels": *channels.lock().unwrap() }),
            "/conversations.members" => json!({ "ok": true, "members": ["UANN", "UVIC"] }),
            "/users.info" if asked.param("user") == Some("UVIC") => {
                json!({ "ok": true, "user": { "real_name": "Vic", "is_stranger": true, "profile": {} } })
            }
            "/users.info" => {
                json!({ "ok": true, "user": { "real_name": "Ann", "profile": { "email": "ann@acme.test" } } })
            }
            "/conversations.history" => {
                json!({ "ok": true, "messages": [{ "ts": "1767600000.000100", "user": "UANN", "text": "Lunch at noon." }] })
            }
            _ => json!({ "ok": true }),
        })
    })
}

fn chat(api: &FakeApi, more: &str) -> String {
    format!(
        "[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}'{more} }}\n",
        api.url
    )
}

/// `docs/running.md`: "Messages hold names of sources, ids and counts. A channel's name [stays] in `fabula status`." The rule names the
/// private channel by its name, and someone renames the channel.
#[test]
fn an_alert_does_not_name_the_channel_a_rule_is_for() {
    let channels = Arc::new(Mutex::new(
        json!([{ "id": "C1", "name": "layoffs-in-march", "is_member": true, "is_private": false }]),
    ));
    let api = slack(channels.clone());
    let hook = FakeApi::start(|_| Told::json(&json!({ "ok": true })));
    let config = format!(
        "{}[[visibility.rules]]\nwhen = {{ source = 'chat', stream = 'layoffs-in-march' }}\naudience = 'owners'\n\
         [modules.alerts]\nwebhook = 'file:hook'\nafter_minutes = 0\n",
        chat(&api, "")
    );
    let bench = Bench::with_files(&config, &[("bot", "xoxb"), ("hook", &hook.url)]);
    collect(&bench, "chat");
    *channels.lock().unwrap() =
        json!([{ "id": "C1", "name": "spring", "is_member": true, "is_private": false }]);
    collect(&bench, "chat");
    for _ in 0..2 {
        job(&bench, "alerts");
        bench.clock.advance(SignedDuration::from_mins(11));
    }
    let sent: String = hook.asked().into_iter().map(|asked| asked.body).collect();
    assert!(sent.contains("rule 1"), "control: {sent}");
    assert!(!sent.contains("layoffs"), "the webhook got {sent}");
}

// ---- A source's name that is used again

/// `notes` was the folder of the board, for owners. It was taken out. Later the handbook is added under the same name, for everyone.
fn board_notes_ben_reads(removed_between: bool, many: usize) -> (usize, usize, Vec<String>) {
    let board = "[sources.notes]\nadapter = 'folder'\naudience = 'owners'\nconfig = { path = 'old' }\n";
    let bench = Bench::new(board);
    for at in 0..many {
        note(&bench, "old", &format!("Board {at}"));
    }
    note(&bench, "new", "Handbook");
    collect(&bench, "notes");
    assert_eq!((count(&bench, "ann", "notes"), count(&bench, "ben", "notes")), (many, 0), "control");
    let bench = if removed_between { bench.restart("") } else { bench };
    assert!(!removed_between || count(&bench, "ann", "notes") == 0);
    let bench = bench
        .restart("[sources.notes]\nadapter = 'folder'\naudience = 'everyone'\nconfig = { path = 'new' }\n");
    let boards = |bench: &Bench| titles(bench, "ben", "notes").matches("Board").count();
    let first = boards(&bench);
    for _ in 0..3 {
        collect(&bench, "notes");
        bench.clock.advance(SignedDuration::from_hours(24 * 8));
    }
    (first, boards(&bench), told(&bench))
}

#[test]
fn a_source_added_again_under_an_old_name_does_not_show_what_the_old_one_gave_before_it_is_read() {
    assert_eq!(board_notes_ben_reads(true, 3).0, 0, "ben reads board notes until the next collect");
}

#[test]
fn a_source_added_again_under_an_old_name_does_not_show_what_the_old_one_gave() {
    let (_, after, told) = board_notes_ben_reads(true, 12);
    assert_eq!(after, 0, "weeks later ben still reads the board's notes; status: {told:?}");
}

/// The folder showed too much, so it was taken out at once. It comes back for the public part only, for everyone as before.
#[test]
fn a_source_that_was_taken_out_shows_nothing_until_it_is_read_again() {
    let source = |path: &str| {
        format!("[sources.docs]\nadapter = 'folder'\naudience = 'everyone'\nconfig = {{ path = '{path}' }}\n")
    };
    let bench = Bench::new(&source("docs"));
    note(&bench, "docs/public", "Handbook");
    note(&bench, "docs/staff", "Pay");
    collect(&bench, "docs");
    assert_eq!(count(&bench, "ben", "docs"), 2, "control");
    let bench = bench.restart("").restart(&source("docs/public"));
    assert_eq!(count(&bench, "ben", "docs"), 0, "ben reads {}", titles(&bench, "ben", "docs"));
    collect(&bench, "docs");
    let ben = titles(&bench, "ben", "docs");
    assert!(ben.contains("Handbook") && !ben.contains("Pay"), "{ben}");
}

#[test]
fn a_source_that_reads_another_folder_does_not_show_what_the_old_one_gave() {
    let (_, after, told) = board_notes_ben_reads(false, 12);
    assert_eq!(after, 0, "weeks later ben still reads the board's notes; status: {told:?}");
}

// ---- Mail: addresses, folders

type Folders = Vec<(&'static str, &'static str, Vec<String>)>;

fn mail_server(folders: Folders) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let folders = folders.clone();
            thread::spawn(move || drop(talk(&stream, &folders)));
        }
    });
    port
}

fn talk(stream: &TcpStream, folders: &Folders) -> std::io::Result<()> {
    let (mut input, mut output) = (BufReader::new(stream), stream);
    let mut open: &[String] = &[];
    write!(output, "* OK ready\r\n")?;
    let mut line = String::new();
    while input.read_line(&mut line)? > 0 {
        let mut words = line.trim_end().splitn(3, ' ');
        let (tag, command) = (words.next().unwrap(), words.next().unwrap().to_uppercase());
        let rest = words.next().unwrap_or_default();
        match &*command {
            "LIST" => {
                for (name, mark, _) in folders {
                    write!(output, "* LIST ({mark}) \"/\" \"{name}\"\r\n")?;
                }
            }
            "EXAMINE" => {
                open = &folders.iter().find(|(name, ..)| rest.trim_matches('"') == *name).unwrap().2;
                let (many, next) = (open.len(), open.len() + 1);
                write!(output, "* {many} EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n* OK [UIDNEXT {next}] ok\r\n")?;
            }
            "UID" if rest.starts_with("SEARCH") => {
                let all: Vec<String> = (1..=open.len()).map(|uid| uid.to_string()).collect();
                write!(output, "* SEARCH {}\r\n", all.join(" "))?;
            }
            "UID" => {
                for uid in rest.split(' ').nth(1).unwrap().split(',') {
                    let mail = &open[uid.parse::<usize>().unwrap() - 1];
                    write!(
                        output,
                        "* {uid} FETCH (UID {uid} FLAGS () BODY[]<0> {{{}}}\r\n{mail})\r\n",
                        mail.len()
                    )?;
                }
            }
            _ => {}
        }
        write!(output, "{tag} OK done\r\n")?;
        line.clear();
    }
    Ok(())
}

fn letter(id: &str, from: &str, to: &str, subject: &str, words: &str) -> String {
    format!(
        "Message-ID: <{id}>\r\nDate: Mon, 5 Jan 2026 10:00:00 +0000\r\nFrom: {from}\r\nTo: {to}\r\nSubject: {subject}\r\n\r\n{words}\r\n"
    )
}

fn anns(port: u16) -> String {
    format!(
        "[sources.ann]\nadapter = 'imap'\naudience = 'everyone'\nsecrets = {{ password = 'file:key' }}\n\
         config = {{ host = '127.0.0.1', port = {port}, user = 'ann@acme.test', plain = true }}\n"
    )
}

/// `docs/sources.md`: not kept are "junk, the bin, drafts and mails that wait to be sent". A folder of drafts has folders of its own.
/// Outlook and Thunderbird put a folder that is deleted into the bin, as a folder.
#[test]
fn what_lies_in_a_folder_inside_the_bin_or_the_drafts_is_not_read() {
    let ben_reads = |outer: &'static str, mark: &'static str, inner: &'static str| {
        let mail =
            letter("d1@acme.test", "ann@acme.test", "ben@acme.test", "Our talk", "We let you go in March.");
        let port = mail_server(vec![("INBOX", "", vec![]), (outer, mark, vec![]), (inner, "", vec![mail])]);
        let bench = Bench::with_files(&anns(port), &[("key", "good")]);
        collect(&bench, "ann");
        count(&bench, "ben", "ann") == 1
    };
    assert!(ben_reads("Work", "", "Work/Later"), "control: an ordinary folder is read");
    let read: Vec<&str> = [
        ("Drafts", "\\Drafts", "Drafts/Later"),
        ("Drafts", "", "Drafts/Later"),
        ("Trash", "\\Trash", "Trash/Old project"),
        ("Deleted Items", "", "Deleted Items/Old project"),
    ]
    .into_iter()
    .filter(|(outer, mark, inner)| ben_reads(outer, mark, inner))
    .map(|(.., inner)| inner)
    .collect();
    assert!(read.is_empty(), "ben reads what ann did not send or threw away, from {read:?}");
}

/// Ben marries and gets another address. Every mail he ever had was for the old one.
#[test]
fn who_gets_another_address_keeps_what_he_had_or_the_operator_is_told() {
    let mail =
        letter("d1@fund.test", "vic@fund.test", "ann@acme.test, ben@acme.test", "Our talk", "Hello both.");
    let port = mail_server(vec![("INBOX", "", vec![mail])]);
    let bench = Bench::with_files(&anns(port), &[("key", "good")]);
    collect(&bench, "ann");
    assert_eq!(count(&bench, "ben", "ann"), 1, "control");
    let Bench { brain, model, clock, folder } = bench;
    drop(brain);
    let mut seen = Vec::new();
    for keys in ["", "\nkeys = [\"email:ben@acme.test\"]"] {
        let text =
            CONFIG.replace("email = \"ben@acme.test\"", &format!("email = \"ben.wood@acme.test\"{keys}"));
        assert!(text.contains("ben.wood"));
        let config = Config::parse(&format!("{text}\n{}", anns(port)), folder.path()).unwrap();
        let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
        brain.collect("ann", false, false, &Stop::default()).unwrap();
        brain.work(&Stop::default()).unwrap();
        let who = fabula_core::Who::named(&brain.config, "ben").unwrap();
        let rows = brain
            .call(&who, "query", json!({ "sql": "select id from items where source = 'ann'" }))
            .unwrap()
            .result;
        seen.push((rows.as_array().unwrap().len(), Status::of(&brain).unwrap().troubles.len()));
    }
    assert!(
        seen.iter().all(|(items, troubles)| *items == 1 || *troubles > 0),
        "(his mails, troubles) without and with the old address among his keys: {seen:?}"
    );
}

// ---- What is held while status says that all is well

#[test]
fn a_private_channel_with_a_member_who_shows_no_address_is_told() {
    let channels = json!([{ "id": "C1", "name": "with-fund", "is_member": true, "is_private": true }]);
    let api = slack(Arc::new(Mutex::new(channels)));
    let bench = Bench::with_files(&chat(&api, ", private = true"), &[("bot", "xoxb")]);
    collect(&bench, "chat");
    assert_eq!(count(&bench, "ann", "chat"), 0, "held, as documented");
    assert!(!told(&bench).is_empty(), "all of the channel is held, and status says that all is well");
}

#[test]
fn a_source_that_names_nothing_any_more_is_told() {
    let channels = Arc::new(Mutex::new(
        json!([{ "id": "C1", "name": "office", "is_member": true, "is_private": false }]),
    ));
    let api = slack(channels.clone());
    let bench = Bench::with_files(&chat(&api, ""), &[("bot", "xoxb")]);
    collect(&bench, "chat");
    assert_eq!(count(&bench, "ben", "chat"), 1, "control");
    *channels.lock().unwrap() = json!([]);
    collect(&bench, "chat");
    assert!(
        count(&bench, "ben", "chat") == 1 || !told(&bench).is_empty(),
        "all is held, and status says that all is well"
    );
}

/// The config names the channels to read, by their names as `fabula adapters slack` asks. Someone renames one.
#[test]
fn a_chosen_channel_that_is_renamed_is_told() {
    let named = |name: &str| json!([{ "id": "C1", "name": name, "is_member": true, "is_private": false }]);
    let channels = Arc::new(Mutex::new(named("support")));
    let api = slack(channels.clone());
    let bench = Bench::with_files(&chat(&api, ", channels = ['support']"), &[("bot", "xoxb")]);
    collect(&bench, "chat");
    assert_eq!(count(&bench, "ben", "chat"), 1, "control");
    *channels.lock().unwrap() = named("customer-support");
    collect(&bench, "chat");
    assert!(
        count(&bench, "ben", "chat") == 1 || !told(&bench).is_empty(),
        "all of it is held, and status says that all is well"
    );
}

/// Sam Wood got the address of Sam Hill, and later one of her own. Nothing is left to say about the old one.
#[test]
fn an_address_that_nobody_has_any_more_needs_nothing() {
    let sam = |name: &str, email: &str| format!("[people.{name}]\nemail = '{email}@acme.test'\n");
    let bench = Bench::new(&sam("sam_hill", "sam"));
    let bench = bench.restart(&sam("sam_wood", "sam"));
    assert_eq!(told(&bench).len(), 1, "control");
    // What is said then is of the address she had for a while, and one word ends it.
    let bench = bench.restart(&sam("sam_wood", "sam.wood"));
    assert!(told(&bench).concat().contains("former sam_wood"), "{:?}", told(&bench));
    let bench = bench.restart(&format!("{}former = ['sam@acme.test']\n", sam("sam_wood", "sam.wood")));
    assert!(told(&bench).is_empty(), "{:?}", told(&bench));
}

/// The operator reads one channel only for a day, or Slack leaves the archived ones out once. Afterwards all is as before.
#[test]
fn an_archived_channel_that_was_not_named_for_a_day_shows_again() {
    let list = |archived: bool| {
        json!([{ "id": "C1", "name": "office", "is_member": !archived, "is_private": false, "is_archived": archived },
               { "id": "C2", "name": "random", "is_member": true, "is_private": false }])
    };
    let channels = Arc::new(Mutex::new(list(false)));
    let api = slack(channels.clone());
    let bench = Bench::with_files(&chat(&api, ""), &[("bot", "xoxb")]);
    collect(&bench, "chat");
    *channels.lock().unwrap() = list(true);
    collect(&bench, "chat");
    assert_eq!(count(&bench, "ben", "chat"), 2, "control: an archived one stays as it is");
    let bench = bench.restart(&chat(&api, ", channels = ['random']"));
    collect(&bench, "chat");
    assert_eq!(count(&bench, "ben", "chat"), 1);
    let bench = bench.restart(&chat(&api, ""));
    for _ in 0..3 {
        collect(&bench, "chat");
        bench.clock.advance(SignedDuration::from_hours(24 * 8));
    }
    assert!(
        count(&bench, "ben", "chat") == 2 || !told(&bench).is_empty(),
        "it stays held for good, and status says that all is well"
    );
}

// ---- Two programs, one of them with the config from before

/// `read_by = "audience"` was a mistake. The operator takes it out and runs `fabula check`; `fabula run` goes on as it was started, and is
/// started again an hour later. The mail server is down then.
#[test]
fn a_setting_that_closes_a_mailbox_holds_though_another_fabula_still_ran() {
    let mail = letter("d1@fund.test", "vic@fund.test", "ann@acme.test", "Between us", "Your raise.");
    let port = mail_server(vec![("INBOX", "", vec![mail])]);
    let open = anns(port).replace("plain = true", "plain = true, read_by = 'audience'");
    let running = Bench::with_files(&open, &[("key", "good")]);
    collect(&running, "ann");
    assert_eq!(count(&running, "ben", "ann"), 1, "that was the mistake");
    let check = Bench::open(&anns(port), &running.folder, &running.model, &running.clock);
    drop(check);
    assert_eq!(count(&running, "ben", "ann"), 0, "control: all is held");
    collect(&running, "ann");
    let bench = running.restart(&anns(port));
    assert_eq!(count(&bench, "ben", "ann"), 0, "ben reads it until the mailbox was read again");
}

// ---- An address that went to another

/// Ann had a talk with Sam Hill every week. He left; Sam Wood has his address since 1 March. `docs/running.md`: "What was sent to the
/// address before is not for the new Sam."
#[test]
fn a_meeting_made_for_who_had_the_address_does_not_show_to_who_has_it_now() {
    let api = FakeApi::start(|asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let event = json!({ "id": "m1", "status": "confirmed", "created": "2026-01-02T00:00:00Z", "updated": "2026-01-02T00:00:00Z",
            "summary": "Ann and Sam", "description": "How we end your contract.",
            "start": { "dateTime": "2026-03-05T10:00:00Z" }, "end": { "dateTime": "2026-03-05T10:30:00Z" },
            "organizer": { "email": "ann@acme.test" }, "attendees": [{ "email": "ann@acme.test" }, { "email": "sam@acme.test" }] });
        Told::json(&json!({ "updated": "2026-01-03T00:00:00Z", "items": [event] }))
    });
    let cal = format!(
        "[sources.cal]\nadapter = 'google_calendar'\naudience = 'everyone'\n{KEYS}\n\
         config = {{ users = ['ann@acme.test'], url = '{0}', token_url = '{0}/token' }}\n",
        api.url
    );
    let bench =
        Bench::with_files(&format!("{cal}[people.sam_hill]\nemail = 'sam@acme.test'\n"), &[("key", "good")]);
    collect(&bench, "cal");
    assert_eq!(count(&bench, "sam_hill", "cal"), 1, "control");
    bench.clock.advance(SignedDuration::from_hours(24 * 54));
    let bench =
        bench.restart(&format!("{cal}[people.sam_wood]\nemail = 'sam@acme.test'\nsince = '2026-03-01'\n"));
    collect(&bench, "cal");
    assert_eq!(
        count(&bench, "sam_wood", "cal"),
        0,
        "sam wood reads {:?}",
        bench.rows("sam_wood", "select text from lines")
    );
}

// ---- Tasks of a repository that is not read any more

#[test]
fn tasks_of_a_repository_that_was_taken_out_are_not_shown_for_good() {
    let api = FakeApi::start(|asked| {
        let title =
            if asked.path.contains("secret") { "The code of the safe is 4711" } else { "Fix the dome" };
        Told::json(
            &json!([{ "number": 1, "title": title, "body": "", "state": "open", "updated_at": "2026-01-05T09:00:00Z",
            "html_url": "https://hub.test/1", "user": { "login": "vic" } }]),
        )
    });
    let settings = |repos: &str| {
        format!("[modules.tasks.github]\ntoken = 'file:key'\nrepos = [{repos}]\nurl = '{}'\n", api.url)
    };
    let bench = Bench::with_files(&settings("'acme/app', 'acme/secret'"), &[("key", "k")]);
    job(&bench, "github_tasks");
    let ben = |bench: &Bench| format!("{:?}", bench.rows("ben", "select title, state from tasks"));
    assert!(ben(&bench).contains("4711"), "control");
    let bench = bench.restart(&settings("'acme/app'"));
    for _ in 0..3 {
        bench.clock.advance(SignedDuration::from_hours(24));
        job(&bench, "github_tasks");
    }
    assert!(!ben(&bench).contains("4711"), "days later ben reads {}; status {:?}", ben(&bench), told(&bench));
}

/// Ben has another address now, and Cat got his old one. Each reads what was for them: Ben what came before, Cat what comes since.
#[test]
fn an_address_that_changed_hands_brings_each_their_own() {
    let letters = ["2 Jan", "4 Jan"].map(|day| {
        letter(
            &format!("{}@fund.test", &day[..1]),
            "vic@fund.test",
            "ann@acme.test, ben@acme.test",
            day,
            "Hello both.",
        )
        .replace("5 Jan", day)
    });
    let port = mail_server(vec![("INBOX", "", letters.to_vec())]);
    let bench = Bench::with_files(&anns(port), &[("key", "good")]);
    collect(&bench, "ann");
    assert_eq!(count(&bench, "ben", "ann"), 2, "control");
    let Bench { brain, model, clock, folder } = bench;
    drop(brain);
    let text = CONFIG
        .replace("email = \"ben@acme.test\"", "email = \"ben.wood@acme.test\"\nformer = [\"ben@acme.test\"]");
    let cat = "[people.cat]\nemail = 'ben@acme.test'\nsince = '2026-01-04'\n";
    let config = Config::parse(&format!("{text}\n{cat}{}", anns(port)), folder.path()).unwrap();
    let brain = Brain::open(config, &modules(&model), clock.clone()).unwrap();
    let bench = Bench { brain, model, clock, folder };
    collect(&bench, "ann");
    let subjects = |who: &str| titles(&bench, who, "ann");
    assert!(
        subjects("ben").contains("2 Jan") && !subjects("ben").contains("4 Jan"),
        "ben: {}",
        subjects("ben")
    );
    assert!(
        subjects("cat").contains("4 Jan") && !subjects("cat").contains("2 Jan"),
        "cat: {}",
        subjects("cat")
    );
    assert!(told(&bench).is_empty(), "{:?}", told(&bench));
}

/// The app was taken out of a channel on purpose. The operator says so, and is not told of it any more.
#[test]
fn what_is_held_for_good_reason_can_be_let_go() {
    let channels = Arc::new(Mutex::new(
        json!([{ "id": "C1", "name": "office", "is_member": true, "is_private": false }]),
    ));
    let api = slack(channels.clone());
    let bench = Bench::with_files(&chat(&api, ""), &[("bot", "xoxb")]);
    collect(&bench, "chat");
    *channels.lock().unwrap() = json!([]);
    collect(&bench, "chat");
    assert_eq!(told(&bench).len(), 1);
    bench.brain.collect("chat", true, true, &Stop::default()).unwrap();
    assert_eq!((count(&bench, "ben", "chat"), told(&bench).len()), (0, 0), "{:?}", told(&bench));
}

/// The CRM shows `Investor` and gives `investor`.
#[test]
fn a_label_does_not_mind_capitals() {
    let settings = "[sources.crm]\nadapter = 'folder'\naudience = 'owners'\nconfig = { path = 'crm' }\n\
        [[visibility.rules]]\nwhen = { label = 'investor' }\naudience = 'owners'\n\
        [[modules.labels.rules]]\nlabel = 'investor'\nsource = 'crm'\nfield = 'kind'\nis = ['Investor']\n";
    let bench = Bench::with_files(settings, &[]);
    fs::create_dir(bench.folder.path().join("crm")).unwrap();
    let record = json!({ "kind": "record", "channel": "crm", "title": "Fund", "fields": { "kind": "investor" },
        "parties": [{ "organisation": { "name": "Fund", "keys": [{ "kind": "domain", "value": "fund.test" }] } }] });
    fs::write(bench.folder.path().join("crm/fund.json"), record.to_string()).unwrap();
    collect(&bench, "crm");
    bench.call("calls", "terms", "Vic Reed: Our terms are secret.");
    collect(&bench, "calls");
    assert_eq!((count(&bench, "ann", "calls"), count(&bench, "ben", "calls")), (1, 0));
}
