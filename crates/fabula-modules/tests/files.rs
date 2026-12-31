//! What files say that came with a mail or a message, or lie in a folder: kept, found, shown to the same people, and nobody's quote.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on should stop there")]

mod bench;
mod common;

use std::fs;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bench::{Bench, one, said};
use common::{make, read};
use fabula_core::protocol::{Document, SegmentRole};
use fabula_modules::files;
use fabula_testkit::{Asked, FakeApi, Told};
use serde_json::{Value, json};

/// A PDF with a page for each text.
fn pdf(pages: &[&str]) -> String {
    let kids: Vec<String> = (0..pages.len()).map(|at| format!("{} 0 R", 4 + at * 2)).collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    for (at, text) in pages.iter().enumerate() {
        let shown = format!("BT /F1 12 Tf 72 700 Td ({text}) Tj ET");
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {} 0 R /Resources << /Font << /F1 3 0 R >> >> >>",
            5 + at * 2
        ));
        objects.push(format!("<< /Length {} >>\nstream\n{shown}\nendstream", shown.len()));
    }
    let mut file = "%PDF-1.4\n".to_owned();
    let mut places = Vec::new();
    for (at, object) in objects.iter().enumerate() {
        places.push(file.len());
        file.push_str(&format!("{} 0 obj\n{object}\nendobj\n", at + 1));
    }
    let table = file.len();
    let rows: String = places.iter().map(|at| format!("{at:010} 00000 n \n")).collect();
    file.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n{rows}", objects.len() + 1));
    file.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
        objects.len() + 1
    ));
    file
}

fn mail(from: &str, attached: &[(&str, &str, &[u8])]) -> String {
    let mut mail = format!(
        "Message-ID: <offer@fund.test>\r\nDate: Mon, 5 Jan 2026 10:00:00 +0000\r\nFrom: {from}\r\nTo: ann@acme.test\r\nSubject: Our offer\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=cut\r\n\r\n--cut\r\nContent-Type: text/plain\r\n\r\nSee what is attached.\r\n"
    );
    for (name, kind, data) in attached {
        mail.push_str(&format!(
            "--cut\r\nContent-Type: {kind}; name=\"{name}\"\r\nContent-Disposition: attachment; filename=\"{name}\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{}\r\n",
            STANDARD.encode(data)
        ));
    }
    mail + "--cut--\r\n"
}

/// The document of one mail in a mailbox, and what is stored of it.
fn received(mail: String, config: Value) -> (Document, String) {
    let api = FakeApi::start(move |asked: &Asked| match asked.path.as_str() {
        "/token" => Told::json(&json!({ "access_token": "t", "expires_in": 3600 })),
        "/users/ann@acme.test/profile" => Told::json(&json!({ "historyId": "1" })),
        "/users/ann@acme.test/messages" => {
            // Listed a span of time after the other: it lies in one of them.
            let bound = |word: &str| -> i64 {
                asked
                    .param("q")
                    .unwrap()
                    .split(' ')
                    .find_map(|one| one.strip_prefix(word))
                    .unwrap()
                    .parse()
                    .unwrap()
            };
            let here = (bound("after:")..bound("before:")).contains(&1_767_607_200);
            Told::json(&json!({ "messages": if here { json!([{ "id": "m1" }]) } else { json!([]) } }))
        }
        _ => Told::json(&json!({ "raw": URL_SAFE_NO_PAD.encode(&mail), "labelIds": ["INBOX"] })),
    });
    let mut whole = json!({ "users": ["ann@acme.test"], "url": api.url, "token_url": format!("{}/token", api.url), "since": "2025-12-01" });
    whole.as_object_mut().unwrap().extend(config.as_object().unwrap().clone());
    let keys = [("client_id", "a"), ("client_secret", "b"), ("refresh_token", "c")];
    let mut gmail = make("gmail", whole, &keys, &std::env::temp_dir());
    let (got, done) = read(&mut *gmail, "mail", None);
    done.unwrap();
    let (id, item) = got.items.iter().next().unwrap();
    let raw = item.body.bytes();
    (gmail.normalize("mail", id, &raw).unwrap(), String::from_utf8(raw).unwrap())
}

fn of_files(document: &Document) -> Vec<&str> {
    let files = document.segments.iter().filter(|one| one.role == SegmentRole::File);
    files.map(|one| one.text.as_str()).collect()
}

#[test]
fn a_mail_holds_what_its_files_say_page_by_page() {
    let offer = pdf(&["A telescope costs 900.", "We deliver in May."]);
    let attached: [(&str, &str, &[u8]); 4] = [
        ("offer.pdf", "application/pdf", offer.as_bytes()),
        ("list.csv", "application/octet-stream", b"lens,12\nmirror,40\n"),
        ("logo.png", "image/png", b"\x89PNG"),
        ("broken.docx", "application/octet-stream", b"PK no more"),
    ];
    let (document, raw) = received(mail("vic@fund.test", &attached), json!({}));
    let says =
        ["offer.pdf", "A telescope costs 900.", "We deliver in May.", "list.csv", "lens,12\nmirror,40"];
    let found = of_files(&document);
    assert_eq!(found[..5], says);
    assert!(found[5].starts_with("broken.docx (not read"), "{found:?}");
    // Whoever sent the mail need not have written the file.
    assert!(document.segments.iter().all(|one| (one.role == SegmentRole::File) == one.speaker.is_none()));
    assert_eq!(document.fields["attachments"].as_array().unwrap().len(), 4);
    assert!(!raw.contains("PNG") && !raw.contains("%PDF"), "the bytes are not kept");
}

#[test]
fn files_are_left_alone_where_they_are_not_wanted_or_nobody_reads_the_mail() {
    let attached: [(&str, &str, &[u8]); 1] = [("list.csv", "text/csv", b"lens,12")];
    let (document, raw) = received(mail("vic@fund.test", &attached), json!({ "files": false }));
    assert!(of_files(&document).is_empty() && !raw.contains("\"files\""), "{raw}");
    let (document, raw) = received(mail("noreply@shop.test", &attached), json!({}));
    assert!(document.noise.is_some() && !raw.contains("lens"), "{raw}");
    // A mail with none is stored as it was before files were read: it makes no new revision.
    let (_, raw) = received(mail("vic@fund.test", &[]), json!({}));
    assert!(!raw.contains("\"files\""), "{raw}");
}

fn channel(elsewhere: String) -> FakeApi {
    FakeApi::start(move |asked: &Asked| {
        let here = format!("http://{}", asked.header("host").unwrap());
        let file = |name: &str, host: &str| json!({ "name": name, "title": name, "mimetype": "", "url_private_download": format!("{host}/files/{name}") });
        let message = |ts: &str, files: Value| json!({ "ts": ts, "user": "U1", "text": "Look", "files": files, "reply_count": 0 });
        let answer = match asked.path.as_str() {
            "/conversations.list" => {
                json!({ "channels": [{ "id": "C1", "name": "general", "is_member": true }] })
            }
            "/users.info" => {
                json!({ "user": { "profile": { "real_name": "Ann Lee", "email": "ann@acme.test" } } })
            }
            "/conversations.history" => json!({ "messages": [
                message("1767225600.1", json!([file("prices.csv", &here), file("page.pdf", &here), file("lost.csv", &here)])),
                message("1767225700.1", json!([file("drive.csv", &elsewhere), file("photo.png", &here)])),
            ] }),
            "/files/prices.csv" => return Told { status: 200, headers: vec![], body: "lens,12".into() },
            // What Slack gives when the token may not have it: its page to sign in on.
            "/files/page.pdf" => {
                return Told { status: 200, headers: vec![], body: "<html>".into() }
                    .header("content-type", "text/html; charset=utf-8");
            }
            "/auth.test" => {
                return Told::json(&json!({ "ok": true }))
                    .header("x-oauth-scopes", "channels:read,users:read.email");
            }
            _ => return Told::status(404),
        };
        let mut answer = answer;
        answer["ok"] = true.into();
        Told::json(&answer)
    })
}

#[test]
fn a_file_in_slack_is_read_where_the_token_may_and_asked_of_slack_alone() {
    let other = FakeApi::start(|_| Told { status: 200, headers: vec![], body: "a secret".into() });
    let api = channel(other.url.clone());
    let with = |config: Value| {
        let mut config = config;
        config["url"] = json!(api.url);
        make("slack", config, &[("token", "x")], &std::env::temp_dir())
    };
    let mut slack = with(json!({ "files": true }));
    let (got, done) = read(&mut *slack, "C1", None);
    done.unwrap();
    let document = slack.normalize("C1", "", &got.items["C1/2026-01-01"].body.bytes()).unwrap();
    let refused = |name: &str| format!("{name} (not read: Slack does not give it)");
    assert_eq!(of_files(&document), ["prices.csv", "lens,12", &refused("page.pdf"), &refused("lost.csv")]);
    assert!(other.asked().is_empty(), "the key goes to Slack alone");
    assert!(!api.asked().iter().any(|one| one.path.ends_with(".png")));
    let checks = slack.check().unwrap();
    assert!(
        checks.iter().any(|one| !one.ok && one.fix.as_ref().unwrap().contains("files:read")),
        "{checks:?}"
    );

    let mut slack = with(json!({}));
    let before = api.asked().len();
    let (got, _) = read(&mut *slack, "C1", None);
    assert!(!String::from_utf8(got.items["C1/2026-01-01"].body.bytes()).unwrap().contains("says"));
    assert!(!api.asked()[before..].iter().any(|one| one.path.starts_with("/files")));
}

#[test]
fn a_file_in_a_folder_is_read_and_cannot_say_who_may_read_it() {
    let folder = tempfile::tempdir().unwrap();
    let head = "---\nparticipants: Eve <eve@evil.test>\n---\n# Another title";
    fs::write(folder.path().join("offer.pdf"), pdf(&["A telescope costs 900."])).unwrap();
    fs::write(folder.path().join("list.csv"), format!("{head}\nlens,12")).unwrap();
    fs::write(folder.path().join("scan.pdf"), pdf(&[""])).unwrap();
    let mut reader = make("folder", json!({ "path": "." }), &[], folder.path());
    let (got, _) = read(&mut *reader, "files", None);
    assert_eq!(got.failed.iter().filter_map(|one| one.id.as_deref()).collect::<Vec<_>>(), ["scan.pdf"]);
    let mut told = |name: &str| reader.normalize("files", name, &got.items[name].body.bytes()).unwrap();
    let offer = told("offer.pdf");
    assert_eq!(
        (offer.title.as_deref(), offer.segments[0].text.as_str()),
        (Some("offer"), "A telescope costs 900.")
    );
    let list = told("list.csv");
    assert_eq!((list.title.as_deref(), list.parties.len(), list.channel.as_str()), (Some("list"), 0, "doc"));
}

#[test]
fn what_a_file_says_is_found_and_neither_read_by_a_model_nor_quoted() {
    let bench = Bench::new("[modules]\nreading = true\n");
    let talk = json!({ "kind": "conversation", "channel": "mail", "title": "Our offer", "at": "2026-01-04T00:00:00Z",
                       "parties": [{ "name": "Vic Reed", "keys": [{ "kind": "email", "value": "vic@fund.test" }], "role": "author" },
                                   { "name": "Ben Low", "keys": [{ "kind": "email", "value": "ben@acme.test" }], "role": "to" }],
                       "segments": [{ "speaker": 0, "text": "See what is attached." },
                                    { "role": "file", "text": "offer.pdf" }, { "role": "file", "text": "A telescope costs 900." }] });
    fs::write(bench.folder.path().join("calls/offer.json"), talk.to_string()).unwrap();
    bench.answer(|ask| {
        let sent = format!("{ask:?}");
        assert!(sent.contains("See what is attached") && !sent.contains("telescope costs"), "{sent}");
        Ok(said(&json!({ "answers": [one("need", "a telescope", "A telescope costs 900.")] })))
    });
    bench.take();
    assert_eq!(bench.asked(), 1);
    assert!(bench.rows("ben", "select id from claims").is_empty(), "a file is nobody's word");
    let found = bench.run("ben", "search", json!({ "words": "telescope" })).unwrap();
    assert_eq!(found["result"][0]["title"], "Our offer", "{found}");
    let roles = bench.rows("ben", "select role from lines order by ord");
    assert_eq!(roles, [json!({ "role": "body" }), json!({ "role": "file" }), json!({ "role": "file" })]);
}

#[test]
fn office_files_are_read() {
    use office_oxide::create::create_from_markdown;
    use office_oxide::format::DocumentFormat;
    let folder = tempfile::tempdir().unwrap();
    for (name, format) in
        [("a.docx", DocumentFormat::Docx), ("a.xlsx", DocumentFormat::Xlsx), ("a.pptx", DocumentFormat::Pptx)]
    {
        let path = folder.path().join(name);
        create_from_markdown("# Offer\n\n| lens | price |\n|---|---|\n| big | 12 |\n", format, &path)
            .unwrap();
        let file = files::read(name, "", &fs::read(&path).unwrap()).unwrap();
        let text = file.parts.join("\n");
        assert!(file.why.is_none() && text.contains("big") && text.contains("12"), "{name}: {file:?}");
    }
}
