//! Fifth review, by use: mail, calendars and chat as a company of twenty has them. A test that fails here is a finding.
#![cfg(all(feature = "mail", feature = "calendar"))]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bench::Bench;
use fabula_core::Stop;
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

fn reads(bench: &Bench, who: &str, source: &str) -> String {
    let sql = format!(
        "select i.title, l.text from items i left join lines l on l.item_id = i.id where i.source = '{source}'"
    );
    format!("{:?}", bench.rows(who, &sql))
}

fn count(bench: &Bench, who: &str, source: &str) -> usize {
    bench.rows(who, &format!("select id from items where source = '{source}'")).len()
}

// ---- Google Calendar: a meeting hosted elsewhere

/// Vic at Fund hosts; Ann and Ben are asked. `copy` is what differs in the copy of each.
fn hosted_elsewhere(copy: impl Fn(&str) -> Value + Send + Sync + 'static) -> (Bench, FakeApi) {
    let api = FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let user = asked.path.split('/').nth(2).unwrap();
        let mut event = json!({ "id": "m1", "status": "confirmed", "updated": "2026-01-02T00:00:00Z", "summary": "Fund and Acme",
            "description": "Agenda: the round.",
            "start": { "dateTime": "2026-01-07T10:00:00Z" }, "end": { "dateTime": "2026-01-07T10:30:00Z" },
            "organizer": { "email": "vic@fund.test" },
            "attendees": [{ "email": "vic@fund.test" }, { "email": "ann@acme.test" }, { "email": "ben@acme.test" }] });
        event.as_object_mut().unwrap().extend(copy(user).as_object().unwrap().clone());
        if asked.path.split('/').nth(4).is_some() {
            return Told::json(&event);
        }
        Told::json(&json!({ "updated": "2026-01-03T00:00:00Z", "items": [event] }))
    });
    let config = format!(
        "[sources.cal]\nadapter = 'google_calendar'\naudience = 'everyone'\n{KEYS}\n\
         config = {{ users = ['ann@acme.test', 'ben@acme.test'], url = '{0}', token_url = '{0}/token' }}\n",
        api.url
    );
    (Bench::with_files(&config, &[("key", "good")]), api)
}

/// A guest may write into her own copy: Google says that this "will only be reflected on your own calendar".
#[test]
fn what_a_guest_notes_in_her_own_copy_is_hers() {
    let (bench, _api) = hosted_elsewhere(|user| {
        if user == "ann@acme.test" {
            json!({ "description": "Agenda: the round. My own note: do not tell Ben that we let him go in March." })
        } else {
            json!({})
        }
    });
    collect(&bench, "cal");
    assert_eq!(count(&bench, "ben", "cal"), 1, "he was asked to it");
    let ben = reads(&bench, "ben", "cal");
    assert!(!ben.contains("let him go"), "ben reads {ben}");
}

/// The host outside hid the guests from each other. Google shows Ben that he is asked, and not that Ann is.
#[test]
fn a_guest_is_not_told_of_another_whom_the_host_outside_hid() {
    let (bench, _api) = hosted_elsewhere(|user| {
        json!({ "guestsCanSeeOtherGuests": false,
                "attendees": [{ "email": "vic@fund.test" }, { "email": user, "displayName": if user.starts_with("ann") { "Ann Lee" } else { "Ben Low" } }] })
    });
    collect(&bench, "cal");
    let named = |who: &str| {
        format!(
            "{:?}",
            bench.rows(
                who,
                "select p.name from parties p join items i on i.id = p.item_id where i.source = 'cal'"
            )
        )
    };
    assert!(!named("ben").contains("Ann Lee"), "ben reads {}", named("ben"));
}

// ---- iCalendar

const HEAD: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n";

fn ics(event: &str, more: &str) -> Bench {
    let text = format!(
        "{HEAD}BEGIN:VEVENT\r\nUID:u1\r\nDTSTART:20260107T100000Z\r\nDTEND:20260107T103000Z\r\nSUMMARY:Fund and Acme\r\n{event}END:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let config = format!(
        "[sources.cal]\nadapter = 'ics'\naudience = 'everyone'\nconfig = {{ file = 'ann.ics', owner = 'ann@acme.test'{more} }}\n"
    );
    Bench::with_files(&config, &[("ann.ics", &text)])
}

/// The secret address of Ann's calendar gives her own copy of a meeting that Vic hosts, with what she noted in it. Nothing says which of
/// the words are hers, so the copy is hers alone.
#[test]
fn what_a_guest_notes_in_her_own_copy_is_hers_by_its_secret_address_too() {
    let guests = "ORGANIZER:mailto:vic@fund.test\r\nATTENDEE:mailto:ann@acme.test\r\nATTENDEE:mailto:ben@acme.test\r\n";
    let bench = ics(&format!("{guests}DESCRIPTION:My own note: do not tell Ben that we let him go.\r\n"), "");
    collect(&bench, "cal");
    assert_eq!((count(&bench, "ann", "cal"), count(&bench, "ben", "cal")), (1, 0));
}

/// RFC 5545, 3.8.1.3: a class one does not know is to be treated as PRIVATE, and such words are the same in any case.
#[test]
fn a_class_that_is_not_known_is_private() {
    let guests = "ORGANIZER:mailto:ann@acme.test\r\nATTENDEE:mailto:vic@fund.test\r\n";
    let seen = |class: &str| {
        let bench = ics(&format!("CLASS:{class}\r\n{guests}"), ", read_by = 'audience'");
        collect(&bench, "cal");
        count(&bench, "ben", "cal")
    };
    assert_eq!((seen("PUBLIC"), seen("PRIVATE")), (1, 0), "control");
    assert_eq!((seen("Private"), seen("X-PERSONAL")), (0, 0));
}

// ---- Gmail

/// Of each user, their mails: the mail, and its labels.
type Boxes = Arc<Mutex<BTreeMap<&'static str, Vec<(String, &'static str)>>>>;

fn letter(id: &str, from: &str, to: &str, subject: &str, words: &str) -> String {
    format!(
        "Message-ID: <{id}>\r\nDate: Mon, 5 Jan 2026 10:00:00 +0000\r\nFrom: {from}\r\nTo: {to}\r\nSubject: {subject}\r\n\r\n{words}\r\n"
    )
}

fn gmail(boxes: &Boxes) -> FakeApi {
    let boxes = boxes.clone();
    FakeApi::start(move |asked| {
        if asked.path == "/token" {
            return Told::json(&json!({ "access_token": "t", "expires_in": 3600 }));
        }
        let parts: Vec<&str> = asked.path.trim_start_matches("/users/").split('/').collect();
        let held = boxes.lock().unwrap().get(parts[0]).cloned().unwrap_or_default();
        let ids =
            |from: usize| (from..held.len()).map(|at| json!({ "id": format!("m{at}") })).collect::<Vec<_>>();
        match parts[1..] {
            ["profile"] => Told::json(&json!({ "historyId": held.len().to_string() })),
            ["messages"] => {
                let bound = |word: &str| -> i64 {
                    let query = asked.param("q").unwrap();
                    query.split(' ').find_map(|one| one.strip_prefix(word)).unwrap().parse().unwrap()
                };
                let here = (bound("after:")..bound("before:")).contains(&1_767_607_200);
                Told::json(&json!({ "messages": if here { ids(0) } else { vec![] } }))
            }
            ["history"] => {
                let from: usize = asked.param("startHistoryId").unwrap().parse().unwrap();
                let added: Vec<Value> = ids(from).into_iter().map(|one| json!({ "message": one })).collect();
                Told::json(&json!({ "history": [{ "messagesAdded": added }] }))
            }
            ["messages", id] => {
                let mail = id.strip_prefix('m').and_then(|at| held.get(at.parse::<usize>().ok()?));
                mail.map_or(Told::status(404), |(mail, label)| {
                    Told::json(&json!({ "raw": URL_SAFE_NO_PAD.encode(mail), "labelIds": [label] }))
                })
            }
            _ => Told::status(404),
        }
    })
}

fn mailbox(api: &FakeApi, more: &str) -> String {
    format!(
        "[sources.mail]\nadapter = 'gmail'\naudience = 'everyone'\n{KEYS}\n\
         config = {{ users = ['ann@acme.test'], url = '{0}', token_url = '{0}/token'{more} }}\n",
        api.url
    )
}

/// Ann wrote to Ben and lets Gmail send it tomorrow. It is not known here how the live API labels such a mail.
#[test]
fn a_mail_that_is_to_be_sent_tomorrow_is_not_read_today() {
    let boxes: Boxes = Arc::default();
    let mail =
        letter("s1@acme.test", "ann@acme.test", "ben@acme.test", "Our talk", "We let you go in March.");
    boxes.lock().unwrap().insert("ann@acme.test", vec![(mail, "SCHEDULED")]);
    let api = gmail(&boxes);
    let bench = Bench::with_files(&mailbox(&api, ", since = '2025-12-01'"), &[("key", "good")]);
    collect(&bench, "mail");
    assert!(!reads(&bench, "ben", "mail").contains("let you go"), "ben reads it before it is sent");
}

/// The operator took Ann's mailbox for one that a team shares, sees it and says `participants`. Google no longer lets Fabula in, or
/// has less than before: nothing may stay open to all because it was not given again.
fn after_the_mistake(then: impl Fn(&Boxes) -> (&'static str, Option<u16>)) -> usize {
    let boxes: Boxes = Arc::default();
    let mails = (0..12).map(|at| {
        let id = format!("p{at}@fund.test");
        (
            letter(&id, "vic@fund.test", "ann@acme.test", "Between us", "Your raise is ninety thousand."),
            "INBOX",
        )
    });
    boxes.lock().unwrap().insert("ann@acme.test", mails.collect());
    let api = gmail(&boxes);
    let shared = mailbox(&api, ", since = '2025-12-01', read_by = 'audience'");
    let bench = Bench::with_files(&shared, &[("key", "good")]);
    collect(&bench, "mail");
    assert_eq!(count(&bench, "ben", "mail"), 12, "that was the mistake");
    let (more, _) = then(&boxes);
    let bench = bench.restart(&mailbox(&api, more));
    collect(&bench, "mail");
    collect(&bench, "mail");
    eprintln!("status: {:?}", fabula_core::status::Status::of(&bench.brain).unwrap().troubles);
    count(&bench, "ben", "mail")
}

#[test]
fn control_a_mailbox_that_is_no_longer_shared_is_closed() {
    assert_eq!(after_the_mistake(|_| (", since = '2025-12-01'", None)), 0);
}

#[test]
fn a_mailbox_that_is_no_longer_shared_is_closed_for_what_is_not_wanted_any_more_too() {
    assert_eq!(after_the_mistake(|_| (", since = '2026-01-06'", None)), 0, "mails that ben still reads");
}

#[test]
fn a_mailbox_that_is_no_longer_shared_is_closed_for_what_was_deleted_too() {
    let left = after_the_mistake(|boxes| {
        boxes.lock().unwrap().insert("ann@acme.test", vec![]);
        (", since = '2025-12-01'", None)
    });
    assert_eq!(left, 0, "mails that ben still reads");
}

// ---- IMAP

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

fn ben_reads_from(folder: &'static str, mark: &'static str) -> bool {
    let unsent =
        letter("d1@acme.test", "ann@acme.test", "ben@acme.test", "Our talk", "We let you go in March.");
    let port = mail_server(vec![("INBOX", "", vec![]), (folder, mark, vec![unsent])]);
    let config = format!(
        "[sources.ann]\nadapter = 'imap'\naudience = 'everyone'\nsecrets = {{ password = 'file:key' }}\n\
         config = {{ host = '127.0.0.1', port = {port}, user = 'ann@acme.test', plain = true }}\n"
    );
    let bench = Bench::with_files(&config, &[("key", "good")]);
    collect(&bench, "ann");
    reads(&bench, "ben", "ann").contains("let you go")
}

/// What Ann has not sent. The server does not say what its folders are for, as `looks_unwanted` expects, and the program that wrote the
/// draft set no flag on it.
#[test]
fn a_draft_is_not_read_whatever_the_folder_is_called() {
    assert!(!ben_reads_from("Drafts", "") && !ben_reads_from("Anything", "\\Drafts"), "control");
    let folders = ["Entw&APw-rfe", "Brouillons", "Borradores", "INBOX/Draft", "Outbox", "Templates"];
    let read: Vec<&str> = folders.into_iter().filter(|folder| ben_reads_from(folder, "")).collect();
    assert!(read.is_empty(), "ben reads what ann did not send, from {read:?}");
}

// ---- Slack

/// Ann writes into a quiet channel what was for another, and deletes it at once. Fabula read the channel in between.
fn ben_reads_after_it_was_deleted(others_that_day: bool) -> bool {
    let deleted = Arc::new(Mutex::new(false));
    let held = deleted.clone();
    let api = FakeApi::start(move |asked| {
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                json!({ "ok": true, "channels": [{ "id": "C1", "name": "office", "is_member": true, "is_private": false }] })
            }
            "/users.info" => {
                json!({ "ok": true, "user": { "real_name": "Ann", "profile": { "email": "ann@acme.test" } } })
            }
            "/conversations.history" => {
                // 2 and 5 January 2026.
                let mut said = vec![
                    json!({ "ts": "1767348000.000100", "user": "UANN", "text": "The key is at the desk." }),
                ];
                if others_that_day {
                    said.push(json!({ "ts": "1767600000.000100", "user": "UANN", "text": "Lunch at noon." }));
                }
                if !*held.lock().unwrap() {
                    said.push(json!({ "ts": "1767603000.000100", "user": "UANN", "text": "Ben gets ninety thousand." }));
                }
                json!({ "ok": true, "messages": said })
            }
            _ => json!({ "ok": true }),
        })
    });
    let config = format!(
        "[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}' }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("bot", "xoxb")]);
    collect(&bench, "chat");
    assert!(reads(&bench, "ben", "chat").contains("ninety"));
    *deleted.lock().unwrap() = true;
    // Each hour for five days.
    for _ in 0..5 {
        collect(&bench, "chat");
        bench.clock.advance(SignedDuration::from_hours(23));
    }
    reads(&bench, "ben", "chat").contains("ninety")
}

#[test]
fn control_a_message_that_was_deleted_goes_from_a_day_with_others() {
    assert!(!ben_reads_after_it_was_deleted(true));
}

#[test]
fn a_message_that_was_deleted_goes_when_it_was_the_only_one_that_day() {
    assert!(!ben_reads_after_it_was_deleted(false), "five days later ben still reads it");
}

/// Everyone in the workspace can still read a public channel that was archived. Slack mostly goes on calling the app a member of it, which
/// it then reads like any other; here it does not.
#[test]
fn a_public_channel_that_is_archived_stays_as_it_was_last_and_a_private_one_does_not() {
    let state = Arc::new(Mutex::new([true, false, false]));
    let held = state.clone();
    let api = FakeApi::start(move |asked| {
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                let now = *held.lock().unwrap();
                json!({ "ok": true, "channels": [{ "id": "C1", "name": "office", "is_member": now[0], "is_private": now[1], "is_archived": now[2] }] })
            }
            "/users.info" => {
                json!({ "ok": true, "user": { "real_name": "Ann", "profile": { "email": "ann@acme.test" } } })
            }
            "/conversations.history" => {
                json!({ "ok": true, "messages": [{ "ts": "1767600000.000100", "user": "UANN", "text": "Lunch at noon." }] })
            }
            _ => json!({ "ok": true }),
        })
    });
    let config = format!(
        "[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}' }}\n",
        api.url
    );
    // One that was archived before Fabula came is read too.
    *state.lock().unwrap() = [true, false, true];
    let bench = Bench::with_files(&config, &[("bot", "xoxb")]);
    collect(&bench, "chat");
    assert_eq!(count(&bench, "ben", "chat"), 1);
    *state.lock().unwrap() = [false, false, true];
    collect(&bench, "chat");
    bench.clock.advance(SignedDuration::from_hours(24 * 30));
    collect(&bench, "chat");
    let troubles = fabula_core::status::Status::of(&bench.brain).unwrap().troubles;
    assert_eq!((count(&bench, "ben", "chat"), troubles.len()), (1, 0), "{troubles:?}");
    // Made private first, then archived.
    *state.lock().unwrap() = [true, true, true];
    collect(&bench, "chat");
    assert_eq!(count(&bench, "ben", "chat"), 0);
}

// ---- What is forgotten between two reads

/// The listing left out twelve of twelve mails, too many to believe. The operator is told so, until they do something about it.
#[test]
fn a_listing_that_is_doubted_is_told_until_someone_looks() {
    let boxes: Boxes = Arc::default();
    let mails = (0..12).map(|at| {
        (letter(&format!("p{at}@fund.test"), "vic@fund.test", "ann@acme.test", "Hi", "Words."), "INBOX")
    });
    boxes.lock().unwrap().insert("ann@acme.test", mails.collect());
    let api = gmail(&boxes);
    let bench = Bench::with_files(&mailbox(&api, ", since = '2025-12-01'"), &[("key", "good")]);
    collect(&bench, "mail");
    boxes.lock().unwrap().insert("ann@acme.test", vec![]);
    bench.clock.advance(SignedDuration::from_hours(24 * 8));
    let troubles = || fabula_core::status::Status::of(&bench.brain).unwrap().troubles.len();
    collect(&bench, "mail");
    let first = troubles();
    collect(&bench, "mail");
    assert_eq!((first, troubles()), (1, 1), "after the read that found it, and an hour later");
}

/// The directory of a company names accounts that have no mailbox. Ann deletes a mail that Ben was sent.
fn ben_reads_after_weeks(users: &str) -> (usize, Vec<String>) {
    let boxes: Boxes = Arc::default();
    let mail = letter("w1@acme.test", "ann@acme.test", "ben@acme.test", "Not for you", "Sent by mistake.");
    boxes.lock().unwrap().insert("ann@acme.test", vec![(mail, "SENT")]);
    let api = gmail(&boxes);
    let front = api.url.clone();
    // Google answers 400 for an account that has no Gmail.
    let door = FakeApi::start(move |asked| {
        if asked.path == "/directory" {
            let users = ["ann@acme.test", "scanner@acme.test"].map(|email| json!({ "primaryEmail": email }));
            return Told::json(&json!({ "users": users }));
        }
        if asked.path.contains("/scanner@") {
            return Told::status(400);
        }
        let query: Vec<(String, String)> = asked.query.clone();
        let request = query.iter().fold(
            fabula_core::http::Request::get(format!("{front}{}", asked.path)),
            |request, (name, value)| request.query(name, value),
        );
        let answer = fabula_core::http::Http::new().once(&request).unwrap();
        Told { status: answer.status, headers: vec![], body: answer.text }
    });
    let config = mailbox(&door, ", since = '2025-12-01'").replace(
        "users = ['ann@acme.test']",
        &format!("users = {users}, directory_url = '{}/directory'", door.url),
    );
    let bench = Bench::with_files(&config, &[("key", "good")]);
    collect(&bench, "mail");
    assert_eq!(count(&bench, "ben", "mail"), 1);
    boxes.lock().unwrap().insert("ann@acme.test", vec![]);
    for _ in 0..4 {
        bench.clock.advance(SignedDuration::from_hours(24 * 8));
        collect(&bench, "mail");
    }
    let troubles = fabula_core::status::Status::of(&bench.brain).unwrap().troubles;
    (count(&bench, "ben", "mail"), troubles.into_iter().map(|one| one.about).collect())
}

#[test]
fn control_a_mail_that_was_deleted_goes_within_weeks() {
    assert_eq!(ben_reads_after_weeks("['ann@acme.test']"), (0, vec![]));
}

#[test]
fn a_mail_that_was_deleted_goes_though_another_account_has_no_mailbox() {
    let everyone = ben_reads_after_weeks("{ all_as = 'ann@acme.test' }");
    assert_eq!(everyone, (0, vec![]), "a month later ben still reads it");
    // One that the operator wrote down is a mistake, and what comes of it is told too.
    let (_, told) = ben_reads_after_weeks("['ann@acme.test', 'scanner@acme.test']");
    assert_eq!(told, ["source mail/mail", "whole mail/mail"]);
}

/// Sam Hill left. A year later Sam Wood comes and gets the address sam@acme.test, with an empty mailbox. Ann still has what Vic wrote to
/// her and to Sam Hill.
#[test]
fn whoever_gets_an_address_does_not_get_the_mails_of_who_had_it() {
    let boxes: Boxes = Arc::default();
    let to = "ann@acme.test, sam@acme.test";
    let mail = letter("o1@fund.test", "vic@fund.test", to, "Between us", "The raise is ninety thousand.");
    boxes.lock().unwrap().insert("ann@acme.test", vec![(mail.clone(), "INBOX")]);
    boxes.lock().unwrap().insert("sam@acme.test", vec![(mail, "INBOX")]);
    let api = gmail(&boxes);
    let anns = mailbox(&api, ", since = '2025-12-01'");
    let both = anns.replace("users = ['ann@acme.test']", "users = ['ann@acme.test', 'sam@acme.test']");
    let bench =
        Bench::with_files(&format!("{both}[people.sam_hill]\nemail = 'sam@acme.test'\n"), &[("key", "good")]);
    collect(&bench, "mail");
    let bench = bench.restart(&anns);
    collect(&bench, "mail");
    boxes.lock().unwrap().insert("sam@acme.test", vec![]);
    let bench = bench.restart(&format!("{both}[people.sam_wood]\nemail = 'sam@acme.test'\n"));
    collect(&bench, "mail");
    let wood = reads(&bench, "sam_wood", "mail");
    assert!(!wood.contains("ninety"), "sam wood reads {wood}");
}

/// Ann left and was taken out of fabula.toml. Another command has read the new config; `fabula run` still runs as it was started. What
/// has a list of readers is held against her address.
#[test]
fn who_left_does_not_read_a_private_channel_through_a_fabula_that_still_runs() {
    let api = FakeApi::start(|asked| {
        Told::json(&match asked.path.as_str() {
            "/conversations.list" => {
                json!({ "ok": true, "channels": [{ "id": "C1", "name": "board", "is_member": true, "is_private": true }] })
            }
            "/conversations.members" => json!({ "ok": true, "members": ["UANN"] }),
            "/users.info" => {
                json!({ "ok": true, "user": { "real_name": "Ann", "profile": { "email": "ann@acme.test" } } })
            }
            "/conversations.history" => {
                json!({ "ok": true, "messages": [{ "ts": "1767600000.000100", "user": "UANN", "text": "We sell in March." }] })
            }
            _ => json!({ "ok": true }),
        })
    });
    let config = format!(
        "[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:bot' }}\n\
         config = {{ url = '{}', private = true }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("bot", "xoxb")]);
    collect(&bench, "chat");
    assert_eq!(count(&bench, "ann", "chat"), 1);
    let text = bench::CONFIG
        .replace("[people.ann]\nemail = \"ann@acme.test\"\naudiences = [\"owners\"]\n", "")
        .replace("email = \"ben@acme.test\"", "email = \"ben@acme.test\"\naudiences = [\"owners\"]");
    let new = fabula_core::Config::parse(&format!("{text}\n{config}"), bench.folder.path()).unwrap();
    let new = fabula_core::Brain::open(new, &bench::modules(&bench.model), bench.clock.clone()).unwrap();
    assert!(fabula_core::Who::named(&new.config, "ann").is_err(), "control: the new one does not know her");
    assert_eq!(count(&bench, "ann", "chat"), 0, "ann still reads the board's channel");
}

/// The same address, and the operator only gave the person another name in the config. What they had is back once the config says since
/// when the address is theirs.
#[test]
fn who_is_only_called_otherwise_says_since_when_the_address_is_theirs() {
    let boxes: Boxes = Arc::default();
    let mail = letter("r1@fund.test", "vic@fund.test", "sam@acme.test", "Hello", "The dome leaks.");
    boxes.lock().unwrap().insert("ann@acme.test", vec![(mail, "INBOX")]);
    let api = gmail(&boxes);
    let mails = mailbox(&api, ", since = '2025-12-01'");
    let people = |name: &str, more: &str| format!("{mails}[people.{name}]\nemail = 'sam@acme.test'\n{more}");
    let bench = Bench::with_files(&people("sam", ""), &[("key", "good")]);
    collect(&bench, "mail");
    assert_eq!(count(&bench, "sam", "mail"), 1);
    let told = |bench: &Bench| -> Vec<String> {
        let troubles = fabula_core::status::Status::of(&bench.brain).unwrap().troubles;
        troubles.into_iter().map(|one| one.about).collect()
    };
    bench.clock.advance(SignedDuration::from_hours(48));
    let bench = bench.restart(&people("sam_hill", ""));
    assert_eq!((count(&bench, "sam_hill", "mail"), told(&bench)), (0, vec!["address sam_hill".to_owned()]));
    let bench = bench.restart(&people("sam_hill", "since = '2026-01-06'\n"));
    assert_eq!(
        (count(&bench, "sam_hill", "mail"), told(&bench)),
        (0, vec![]),
        "the mail is of the day before"
    );
    let bench = bench.restart(&people("sam_hill", "since = '2025-06-01'\n"));
    assert_eq!((count(&bench, "sam_hill", "mail"), told(&bench)), (1, vec![]));
}

/// Slack did not answer once when it was asked for its channels. An hour later it does.
#[test]
fn a_source_that_was_silent_once_is_well_again() {
    let silent = Arc::new(Mutex::new(true));
    let held = silent.clone();
    let api = FakeApi::start(move |asked| match asked.path.as_str() {
        "/conversations.list" if *held.lock().unwrap() => Told::status(403),
        "/conversations.list" => Told::json(&json!({ "ok": true, "channels": [] })),
        _ => Told::json(&json!({ "ok": true, "channels": [] })),
    });
    let config = format!(
        "[sources.chat]\nadapter = 'slack'\naudience = 'everyone'\nsecrets = {{ token = 'file:bot' }}\nconfig = {{ url = '{}' }}\n",
        api.url
    );
    let bench = Bench::with_files(&config, &[("bot", "xoxb")]);
    let troubles = || fabula_core::status::Status::of(&bench.brain).unwrap().troubles.len();
    collect(&bench, "chat");
    let before = troubles();
    *silent.lock().unwrap() = false;
    collect(&bench, "chat");
    assert_eq!((before, troubles()), (1, 0));
}
