//! Mailboxes and calendars against the conformance suite, and what is particular to each. The servers are stood in for: nothing
//! here shows that a live one answers so.
#![cfg(all(feature = "mail", feature = "calendar"))]
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod common;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::{ask, make, read};
use fabula_core::protocol::{Adapter, DocumentKind, ErrorClass, Mode, ReadRequest, Readers};
use fabula_testkit::{Asked, FakeApi, Told, conformance};
use serde_json::{Value, json};

fn mail(id: &str, from: &str, to: &str, words: &str) -> String {
    format!(
        "Message-ID: <{id}>\r\nDate: Mon, 5 Jan 2026 10:00:00 +0000\r\nFrom: {from}\r\nTo: {to}\r\nSubject: About {id}\r\n\r\n{words}\r\n"
    )
}

// ---- Gmail

/// A mail of a mailbox: Google's id for it, the second it came in, and the mail itself.
type Held = (&'static str, i64, String);

fn token(asked: &Asked) -> Option<Told> {
    (asked.path == "/token").then(|| {
        if asked.body.contains("good") {
            Told::json(&json!({ "access_token": "t", "expires_in": 3600 }))
        } else {
            let mut told = Told::json(
                &json!({ "error": "invalid_grant", "error_description": "Token has been revoked" }),
            );
            told.status = 400;
            told
        }
    })
}

fn gmail(boxes: impl Fn(&str) -> Vec<Held> + Send + Sync + 'static) -> FakeApi {
    FakeApi::start(move |asked| {
        if let Some(told) = token(asked) {
            return told;
        }
        assert_eq!(asked.header("authorization"), Some("Bearer t"));
        let parts: Vec<&str> = asked.path.trim_start_matches("/users/").split('/').collect();
        let held = boxes(parts[0]);
        match parts[1..] {
            ["profile"] if held.is_empty() => Told::status(404),
            ["profile"] => Told::json(&json!({ "historyId": held.len().to_string() })),
            ["messages"] => {
                let bound = |word: &str| -> i64 {
                    let query = asked.param("q").unwrap();
                    query.split(' ').find_map(|one| one.strip_prefix(word)).unwrap().parse().unwrap()
                };
                let (from, to) = (bound("after:"), bound("before:"));
                let found = held.iter().filter(|(_, at, _)| (from..to).contains(at));
                Told::json(
                    &json!({ "messages": found.map(|(id, ..)| json!({ "id": id })).collect::<Vec<_>>() }),
                )
            }
            ["history"] => {
                let since: usize = asked.param("startHistoryId").unwrap().parse().unwrap();
                let added = held
                    .iter()
                    .skip(since)
                    .map(|(id, ..)| json!({ "messagesAdded": [{ "message": { "id": id } }] }));
                Told::json(&json!({ "history": added.collect::<Vec<_>>() }))
            }
            ["messages", id] => {
                let Some((_, _, mail)) = held.iter().find(|(held, ..)| *held == id) else {
                    return Told::status(404);
                };
                if asked.param("format") == Some("raw") {
                    return Told::json(
                        &json!({ "raw": URL_SAFE_NO_PAD.encode(mail), "labelIds": ["INBOX"] }),
                    );
                }
                let headers =
                    mail.split("\r\n\r\n").next().unwrap().lines().filter_map(|line| line.split_once(": "));
                let headers =
                    headers.map(|(name, value)| json!({ "name": name, "value": value })).collect::<Vec<_>>();
                Told::json(&json!({ "payload": { "headers": headers }, "labelIds": ["INBOX"] }))
            }
            _ => Told::status(404),
        }
    })
}

const GOOD: &[(&str, &str)] = &[("client_id", "a"), ("client_secret", "b"), ("refresh_token", "good")];

fn gmail_reader(api: &FakeApi, users: &[&str]) -> Box<dyn Adapter> {
    let config = json!({ "users": users, "url": api.url, "token_url": format!("{}/token", api.url), "since": "2025-06-01" });
    make("gmail", config, GOOD, Path::new("."))
}

fn two_boxes(user: &str) -> Vec<Held> {
    let both = mail("both@fund.test", "vic@fund.test", "ann@acme.test, ben@acme.test", "To you two.");
    match user {
        "ann@acme.test" => vec![
            ("a1", 1_760_000_000, mail("one@fund.test", "vic@fund.test", "ann@acme.test", "To Ann.")),
            ("a2", 1_767_607_200, both),
        ],
        "ben@acme.test" => vec![("b1", 1_767_607_200, both)],
        _ => vec![],
    }
}

/// The ids mails were sent with: an item's is made of more.
fn sent_with<T>(items: &BTreeMap<String, T>) -> Vec<&str> {
    items.keys().map(|id| id.rsplit_once('/').unwrap().0).collect()
}

#[test]
fn gmail_keeps_the_contract() {
    let api = gmail(two_boxes);
    let found = conformance::problems(&mut || gmail_reader(&api, &["ann@acme.test", "ben@acme.test"]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_mail_two_colleagues_have_is_one_item_and_each_copy_names_its_owner() {
    let api = gmail(two_boxes);
    let (got, done) = read(&mut *gmail_reader(&api, &["ann@acme.test", "ben@acme.test"]), "mail", None);
    assert!(done.unwrap().everything);
    assert_eq!(sent_with(&got.items), ["both@fund.test", "one@fund.test"]);
    let item = |id: &str| got.items.iter().find(|(item, _)| item.starts_with(id)).unwrap().1;
    let readers = |id: &str| match &item(id).readers {
        Readers::Also(list) => list.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(readers("both@fund.test"), ["ann@acme.test", "ben@acme.test", "vic@fund.test"]);
    assert_eq!(readers("one@fund.test"), ["ann@acme.test", "vic@fund.test"]);
}

#[test]
fn a_later_full_read_of_gmail_fetches_only_what_is_new() {
    let more = Arc::new(Mutex::new(false));
    let held = more.clone();
    let api = gmail(move |user| {
        let mut all = two_boxes(user);
        if *held.lock().unwrap() && user == "ann@acme.test" {
            all.push(("a3", 1_767_700_000, mail("new@fund.test", "vic@fund.test", "ann@acme.test", "More.")));
        }
        all
    });
    let users = ["ann@acme.test"];
    let cursor = read(&mut *gmail_reader(&api, &users), "mail", None).0.cursor;
    *more.lock().unwrap() = true;
    let known = ReadRequest { stream: "mail".into(), mode: Mode::Full, cursor: None, known: cursor.clone() };
    let (got, done) = ask(&mut *gmail_reader(&api, &users), &known);
    assert!(done.unwrap().everything);
    assert_eq!(sent_with(&got.items), ["new@fund.test"]);
    assert_eq!(got.seen.len(), 2);
    let (got, _) = read(&mut *gmail_reader(&api, &users), "mail", cursor);
    assert_eq!(sent_with(&got.items), ["new@fund.test"]);
}

#[test]
fn one_mailbox_that_is_not_there_does_not_hide_the_others_nor_the_fault() {
    let api = gmail(two_boxes);
    let (got, done) = read(&mut *gmail_reader(&api, &["ann@acme.test", "gone@acme.test"]), "mail", None);
    assert_eq!(got.items.len(), 2);
    let error = done.unwrap_err();
    assert!(error.message.contains("gone@acme.test"), "{error}");
}

#[test]
fn a_key_google_took_back_is_told_as_such() {
    let api = gmail(two_boxes);
    let config =
        json!({ "users": ["ann@acme.test"], "url": api.url, "token_url": format!("{}/token", api.url) });
    let secrets = [("client_id", "a"), ("client_secret", "b"), ("refresh_token", "bad")];
    let error = read(&mut *make("gmail", config, &secrets, Path::new(".")), "mail", None).1.unwrap_err();
    assert_eq!(error.class, ErrorClass::Auth);
    assert!(error.message.contains("revoked"), "{error}");
}

// ---- IMAP

/// Folders of mails, each with its number. Enough of a mail server for one client at a time.
type Folders = Vec<(&'static str, &'static str, Vec<(u32, String)>)>;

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
    let mut open: &[(u32, String)] = &[];
    write!(output, "* OK ready\r\n")?;
    let mut line = String::new();
    while input.read_line(&mut line)? > 0 {
        let mut words = line.trim_end().splitn(3, ' ');
        let (tag, command) = (words.next().unwrap(), words.next().unwrap().to_uppercase());
        let rest = words.next().unwrap_or_default();
        let mut end = "OK done";
        match &*command {
            "LOGIN" if !rest.contains("right") => end = "NO [AUTHENTICATIONFAILED] wrong password",
            "LIST" => {
                for (name, mark, _) in folders {
                    write!(output, "* LIST ({mark}) \"/\" \"{name}\"\r\n")?;
                }
            }
            "EXAMINE" => {
                open = &folders.iter().find(|(name, ..)| rest.trim_matches('"') == *name).unwrap().2;
                let next = open.last().map_or(1, |(uid, _)| uid + 1);
                write!(
                    output,
                    "* {} EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n* OK [UIDNEXT {next}] ok\r\n",
                    open.len()
                )?;
            }
            "UID" => answer(rest, open, &mut output)?,
            _ => {}
        }
        write!(output, "{tag} {end}\r\n")?;
        line.clear();
    }
    Ok(())
}

fn answer(rest: &str, open: &[(u32, String)], output: &mut &TcpStream) -> std::io::Result<()> {
    let (command, rest) = rest.split_once(' ').unwrap();
    if command == "SEARCH" {
        let from: u32 = rest.trim_start_matches("UID ").split(':').next().unwrap().parse().unwrap();
        let last = open.last().map(|(uid, _)| *uid);
        // As a real server does, the last mail is always among the found.
        let found = open.iter().map(|(uid, _)| *uid).filter(|uid| *uid >= from || Some(*uid) == last);
        return write!(
            output,
            "* SEARCH {}\r\n",
            found.map(|uid| uid.to_string()).collect::<Vec<_>>().join(" ")
        );
    }
    let (set, what) = rest.split_once(' ').unwrap();
    for uid in set.split(',').map(|uid| uid.parse::<u32>().unwrap()) {
        let place = open.iter().position(|(held, _)| *held == uid).unwrap();
        let mail = &open[place].1;
        let (name, body) = if what.contains("HEADER") {
            let headers = format!("{}\r\n\r\n", mail.split("\r\n\r\n").next().unwrap());
            ("BODY[HEADER.FIELDS (MESSAGE-ID DATE FROM SUBJECT)]", headers)
        } else {
            ("BODY[]<0>", mail.clone())
        };
        write!(output, "* {} FETCH (UID {uid} FLAGS () {name} {{{}}}\r\n{body})\r\n", place + 1, body.len())?;
    }
    Ok(())
}

fn mailbox(port: u16, password: &str) -> Box<dyn Adapter> {
    let config = json!({ "host": "127.0.0.1", "port": port, "user": "ann@acme.test", "plain": true });
    make("imap", config, &[("password", password)], Path::new("."))
}

fn some_folders() -> Folders {
    let one = mail("one@fund.test", "vic@fund.test", "ann@acme.test", "One.");
    vec![
        (
            "INBOX",
            "\\HasNoChildren",
            vec![(3, one.clone()), (8, mail("two@fund.test", "vic@fund.test", "ann@acme.test", "Two."))],
        ),
        ("Archive", "\\Archive", vec![(1, one)]),
        ("Sent", "\\Sent", vec![(1, mail("three@acme.test", "ann@acme.test", "vic@fund.test", "Three."))]),
        ("Bin", "\\Trash", vec![(1, mail("bad@fund.test", "vic@fund.test", "ann@acme.test", "Away."))]),
        ("Spam", "", vec![(1, mail("worse@fund.test", "vic@fund.test", "ann@acme.test", "Win."))]),
        ("Empty", "", vec![]),
    ]
}

#[test]
fn a_mailbox_keeps_the_contract() {
    let port = mail_server(some_folders());
    let found = conformance::problems(&mut || mailbox(port, "right"));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_mail_in_two_folders_is_one_and_the_bin_is_not_read() {
    let port = mail_server(some_folders());
    let (got, done) = read(&mut *mailbox(port, "right"), "mail", None);
    assert!(done.unwrap().everything);
    assert_eq!(sent_with(&got.items), ["one@fund.test", "three@acme.test", "two@fund.test"]);
    assert_eq!(got.cursor.unwrap()["INBOX"], json!({ "validity": 7, "next": 9 }));
}

#[test]
fn a_mailbox_numbered_anew_is_read_from_its_start() {
    let port = mail_server(some_folders());
    let old = json!({ "INBOX": { "validity": 6, "next": 9 }, "Sent": { "validity": 7, "next": 2 } });
    let (got, _) = read(&mut *mailbox(port, "right"), "mail", Some(old));
    assert_eq!(sent_with(&got.items), ["one@fund.test", "two@fund.test"]);
}

#[test]
fn a_wrong_password_is_not_tried_again() {
    let port = mail_server(some_folders());
    let error = read(&mut *mailbox(port, "wrong"), "mail", None).1.unwrap_err();
    assert_eq!(error.class, ErrorClass::Auth);
    assert!(!error.message.contains("wrong\""));
}

// ---- Google Calendar

fn event(id: &str, updated: &str, status: &str) -> Value {
    json!({ "id": id, "status": status, "updated": updated, "summary": format!("Talk {id}"), "etag": updated,
            "start": { "dateTime": "2026-01-07T10:00:00+01:00" }, "end": { "dateTime": "2026-01-07T10:30:00+01:00" },
            "organizer": { "email": "ann@acme.test" }, "hangoutLink": "https://meet.google.com/abc",
            "attendees": [{ "email": "ann@acme.test", "self": true }, { "email": "vic@fund.test", "displayName": "Vic Reed" },
                          { "email": "room@resource.test", "resource": true }] })
}

fn google_calendar(cancelled_for: &'static str) -> FakeApi {
    FakeApi::start(move |asked| {
        if let Some(told) = token(asked) {
            return told;
        }
        let user = asked.path.split('/').nth(2).unwrap().to_owned();
        let status = if cancelled_for == user { "cancelled" } else { "confirmed" };
        // When one guest takes it off, only his own copy changes.
        let changed = if ["", &*user].contains(&cancelled_for) { "2026-01-03" } else { "2026-01-02" };
        let events = [
            event("m1", "2026-01-02T00:00:00Z", "confirmed"),
            event("m2", &format!("{changed}T00:00:00Z"), status),
        ];
        let wanted = |event: &&Value| {
            asked.param("updatedMin").is_none_or(|since| event["updated"].as_str().unwrap() >= since)
                && (event["status"] != "cancelled" || asked.param("showDeleted") == Some("true"))
        };
        let items: Vec<&Value> = events.iter().filter(wanted).collect();
        Told::json(&json!({ "updated": "2026-01-03T00:00:00Z", "items": items }))
    })
}

fn calendar_reader(api: &FakeApi, users: &[&str]) -> Box<dyn Adapter> {
    let config = json!({ "users": users, "url": api.url, "token_url": format!("{}/token", api.url) });
    make("google_calendar", config, GOOD, Path::new("."))
}

#[test]
fn a_google_calendar_keeps_the_contract() {
    let api = google_calendar("");
    let found = conformance::problems(&mut || calendar_reader(&api, &["ann@acme.test", "ben@acme.test"]));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_guest_who_takes_a_meeting_off_his_calendar_does_not_cancel_it() {
    let since =
        Some(json!({ "ann@acme.test": "2026-01-03T00:00:00Z", "ben@acme.test": "2026-01-03T00:00:00Z" }));
    let users = ["ann@acme.test", "ben@acme.test"];
    let by_guest = google_calendar("ben@acme.test");
    let (got, _) = read(&mut *calendar_reader(&by_guest, &users), "meetings", since.clone());
    assert_eq!((got.items.len(), got.gone.len()), (0, 0));
    let by_host = google_calendar("ann@acme.test");
    let (got, _) = read(&mut *calendar_reader(&by_host, &["ann@acme.test"]), "meetings", since);
    assert_eq!((got.items.len(), got.gone), (0, vec!["m2".to_owned()]));
}

#[test]
fn a_meeting_has_its_guests_its_time_and_its_call() {
    let api = google_calendar("");
    let mut reader = calendar_reader(&api, &["ann@acme.test"]);
    let (got, _) = read(&mut *reader, "meetings", None);
    let raw = got.items["m1"].body.bytes();
    let document = reader.normalize("meetings", "m1", &raw).unwrap();
    assert_eq!((document.kind, document.channel.as_str()), (DocumentKind::Event, "meeting"));
    assert_eq!(document.at.unwrap().to_string(), "2026-01-07T09:00:00Z");
    assert_eq!(document.fields["link"], "https://meet.google.com/abc");
    let guests: Vec<_> = document.parties.iter().map(|one| one.role.as_deref().unwrap()).collect();
    assert_eq!(guests, ["host", "guest"]);
    assert_eq!(document.noise, None);
}

// ---- iCalendar

const CALENDAR: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:Our own time\r\nBEGIN:STANDARD\r\n\
DTSTART:16010101T000000\r\nTZOFFSETFROM:+0300\r\nTZOFFSETTO:+0300\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
BEGIN:VEVENT\r\nUID:week\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;TZID=W. Europe Standard Time:20250324T090000\r\n\
DTEND;TZID=W. Europe Standard Time:20250324T093000\r\nRRULE:FREQ=WEEKLY;UNTIL=20250421\r\n\
EXDATE;TZID=W. Europe Standard Time:20250407T090000\r\nSUMMARY:Weekly\\, with Vic\r\n\
ORGANIZER;CN=Ann Lee:mailto:Ann@acme.test\r\nATTENDEE;CN=\"Reed; Vic\";PARTSTAT=ACCEPTED:mailto:vic@fund.te\r\n st\r\n\
DESCRIPTION:Join: https://acme.zoom.us/j/1\\nBring numbers.\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:week\r\nRECURRENCE-ID;TZID=W. Europe Standard Time:20250414T090000\r\nDTSTART:20250415T140000Z\r\n\
SUMMARY:Moved\r\nATTENDEE:mailto:vic@fund.test\r\nATTENDEE:mailto:ann@acme.test\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:off\r\nSTATUS:CANCELLED\r\nDTSTART:20250301T090000Z\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:day\r\nDTSTART;VALUE=DATE:20250501\r\nSUMMARY:Holiday\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:own\r\nDTSTART;TZID=Our own time:20250502T120000\r\nSUMMARY:Lunch\r\nATTENDEE:mailto:ann@acme.test\r\n\
ATTENDEE:mailto:vic@fund.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

fn ics(folder: &Path, text: &str) -> Box<dyn Adapter> {
    std::fs::write(folder.join("a.ics"), text).unwrap();
    make("ics", json!({ "file": "a.ics", "owner": "ann@acme.test" }), &[], folder)
}

#[test]
fn a_calendar_file_keeps_the_contract() {
    let folder = tempfile::tempdir().unwrap();
    let found = conformance::problems(&mut || ics(folder.path(), CALENDAR));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_meeting_that_repeats_is_one_item_each_time_at_the_same_hour() {
    let folder = tempfile::tempdir().unwrap();
    let mut reader = ics(folder.path(), CALENDAR);
    let (got, _) = read(&mut *reader, "meetings", None);
    // 24 March at nine in Berlin, 31 March after the clocks changed, 7 April called off, 14 April moved, 21 April.
    let ids: Vec<&str> = got.items.keys().map(String::as_str).collect();
    let weeks = [
        "week/2025-03-24T08:00:00Z",
        "week/2025-03-31T07:00:00Z",
        "week/2025-04-14T07:00:00Z",
        "week/2025-04-21T07:00:00Z",
    ];
    assert_eq!(ids, [&["day", "own"], &weeks[..]].concat());
    let mut open = |id: &str| reader.normalize("meetings", id, &got.items[id].body.bytes()).unwrap();
    let first = open(weeks[0]);
    assert_eq!(first.title.as_deref(), Some("Weekly, with Vic"));
    assert_eq!(first.fields["ends_at"], "2025-03-24T08:30:00Z");
    assert_eq!(first.fields["link"], "https://acme.zoom.us/j/1");
    assert_eq!(first.parties[1].keys[0].value, "vic@fund.test");
    let moved = open(weeks[2]);
    assert_eq!(
        (moved.title.as_deref(), moved.at.unwrap().to_string().as_str()),
        (Some("Moved"), "2025-04-15T14:00:00Z")
    );
    assert_eq!(open("own").at.unwrap().to_string(), "2025-05-02T09:00:00Z");
    assert!(open("day").noise.is_some());
    assert_eq!(got.items["day"].readers, Readers::Only(vec!["ann@acme.test".into()]));
}

#[test]
fn half_a_calendar_is_an_error_and_an_unknown_zone_is_told() {
    let folder = tempfile::tempdir().unwrap();
    let half = &CALENDAR[..CALENDAR.len() / 2];
    let error = read(&mut *ics(folder.path(), half), "meetings", None).1.unwrap_err();
    assert_eq!(error.class, ErrorClass::Transient);
    let error = read(&mut *ics(folder.path(), "<html>Sign in</html>"), "meetings", None).1.unwrap_err();
    assert_eq!(error.class, ErrorClass::Config);
    let odd = CALENDAR.replace("TZID=Our own time", "TZID=Moon");
    let (got, _) = read(&mut *ics(folder.path(), &odd), "meetings", None);
    assert_eq!(got.failed.len(), 1);
}
