//! Files in a folder: notes, documents, call transcripts.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, DocumentKind, ItemFailure, Key, Out,
    Party, RawItem, ReadRequest, Readers, Segment, Stream, Timestamp,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use serde::Deserialize;
use serde_json::json;

use super::shape::date;
use super::talk::place_of;
use crate::files;

/// Kept as they are. Of any other the text is taken out first.
const TEXT: &[&str] = &["json", "md", "txt", "vtt"];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    path: PathBuf,
    /// What the files are, unless a file says otherwise in its header. Without it, one that names participants is a call.
    channel: Option<String>,
    #[serde(default = "readable")]
    extensions: Vec<String>,
}

fn readable() -> Vec<String> {
    let text = TEXT.iter().chain(files::ENDINGS).map(ToString::to_string);
    text.collect::<BTreeSet<_>>().into_iter().collect()
}

pub struct Folder;

impl AdapterKind for Folder {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "folder".into(),
            title: "Folder".into(),
            summary: "Text files in a folder: notes, documents, call transcripts (.md, .txt, .vtt), and documents already in \
                      Fabula's shape (.json)."
                .into(),
            document_version: 4,
            config_schema: json!({
                "type": "object", "required": ["path"], "additionalProperties": false,
                "properties": {
                    "path": { "type": "string", "description": "The folder, from the config's own" },
                    "channel": { "type": "string", "description": "doc, call, note, ...; without it, a file that names participants is a call and any \
                                 other a doc" },
                    "extensions": { "type": "array", "items": { "type": "string" }, "default": readable() }
                }
            }),
            secrets: vec![],
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        let config: Config = source.config()?;
        Ok(Box::new(Reader { folder: source.root.join(&config.path), config }))
    }
}

struct Reader {
    folder: PathBuf,
    config: Config,
}

impl Reader {
    fn files(&self) -> Result<Vec<PathBuf>, AdapterError> {
        let mut found = Vec::new();
        let mut open = vec![self.folder.clone()];
        while let Some(folder) = open.pop() {
            let entries = fs::read_dir(&folder).map_err(|error| {
                AdapterError::config(format!("{} cannot be read: {error}", folder.display()))
            })?;
            for entry in entries {
                // A name that goes missing between two calls must not look like a deletion.
                let entry = entry.map_err(|error| AdapterError::transient(error.to_string()))?;
                let kind = entry.file_type().map_err(|error| AdapterError::transient(error.to_string()))?;
                let hidden = entry.file_name().to_string_lossy().starts_with('.');
                if hidden {
                    continue;
                }
                if kind.is_dir() {
                    open.push(entry.path());
                } else if kind.is_file() && self.wanted(&entry.path()) {
                    found.push(entry.path());
                }
            }
        }
        found.sort();
        Ok(found)
    }

    fn wanted(&self, path: &Path) -> bool {
        let extension = path.extension().map(|extension| extension.to_string_lossy().to_lowercase());
        extension.is_some_and(|extension| self.config.extensions.contains(&extension))
    }
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let what = format!("read {}", self.folder.display());
        Ok(vec![match self.files() {
            Ok(files) => Check::ok(format!("{what}: {} files", files.len())),
            Err(error) => Check::failed(what, error.message),
        }])
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        Ok(vec![Stream { name: "files".into(), title: None, changes: false, closed: false }])
    }

    fn read(&mut self, _: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        for path in self.files()? {
            let id = path.strip_prefix(&self.folder).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let changed = fs::metadata(&path).and_then(|held| held.modified()).ok();
            let changed_at = changed.and_then(|at| Timestamp::try_from(at).ok());
            match text(&path) {
                Ok(text) => out.item(RawItem {
                    id,
                    body: Body::Text(text),
                    changed_at,
                    readers: Readers::AsConfigured,
                })?,
                Err(error) => {
                    out.failed(ItemFailure { id: Some(id), error })?;
                }
            }
        }
        Ok(Coverage { everything: true })
    }

    fn normalize(&mut self, _: &str, id: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        // Windows saves lines with \r\n and may put a byte order mark first. Either would hide the header, and with it
        // who took part and who may read the file.
        let text = String::from_utf8_lossy(raw).trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let extension = ending(Path::new(id));
        if extension.as_deref() == Some("json") {
            return serde_json::from_str(&text).map_err(|error| {
                AdapterError::permanent(format!("not a document in Fabula's shape: {error}"))
            });
        }
        // Only a text file has a header. What stands at the top of another is its writer's word, and must not say who may read it.
        let own = extension.as_deref().is_some_and(|ending| TEXT.contains(&ending));
        let (header, body) = if own { header(&text) } else { (BTreeMap::new(), &*text) };
        let name = Path::new(id).file_stem().map(|stem| stem.to_string_lossy().into_owned());
        let at = header
            .get("date")
            .map(|at| date(&json!(at)).ok_or("its header has a `date` that is none; write 2026-01-31"));
        let usual = if header.contains_key("participants") { "call" } else { "doc" };
        let channel = header.get("channel").or(self.config.channel.as_ref());
        let mut document = Document {
            channel: channel.map_or(usual, String::as_str).to_owned(),
            title: header.get("title").cloned().or_else(|| first_heading(body).filter(|_| own)).or(name),
            url: header.get("url").cloned(),
            at: at.transpose().map_err(AdapterError::permanent)?,
            parties: header.get("participants").map(|list| people(list)).unwrap_or_default(),
            ..Document::default()
        };
        let people_talk = ["call", "chat", "mail"].contains(&&*document.channel);
        if people_talk || extension.as_deref() == Some("vtt") {
            document.kind = DocumentKind::Conversation;
            talk(body, &mut document);
        } else {
            document.segments = paragraphs(body);
        }
        if document.segments.is_empty() {
            document.noise = Some("an empty file".into());
        }
        Ok(document)
    }
}

fn ending(path: &Path) -> Option<String> {
    path.extension().map(|ending| ending.to_string_lossy().to_lowercase())
}

/// What a file says.
fn text(path: &Path) -> Result<String, AdapterError> {
    let unreadable =
        |error: &dyn std::fmt::Display| AdapterError::permanent(format!("not readable as text: {error}"));
    if ending(path)
        .is_none_or(|ending| TEXT.contains(&&*ending) || files::ending(&format!("a.{ending}"), "").is_none())
    {
        return fs::read_to_string(path).map_err(|error| unreadable(&error));
    }
    let data = fs::read(path).map_err(|error| unreadable(&error))?;
    let found = files::read(&path.to_string_lossy(), "", &data).unwrap_or_default();
    match found.why {
        Some(why) if found.parts.is_empty() => Err(unreadable(&why)),
        Some(why) => Ok(format!("{}\n\n({why})", found.parts.join("\n\n"))),
        None => Ok(found.parts.join("\n\n")),
    }
}

/// `key: value` lines between two lines of `---` at the top of a file. A blank line before it or a space after it hides nothing: who may
/// read the file hangs on the header.
fn header(text: &str) -> (BTreeMap<String, String>, &str) {
    let none = (BTreeMap::new(), text);
    let Some((first, rest)) = text.trim_start().split_once('\n') else { return none };
    if first.trim_end() != "---" {
        return none;
    }
    let Some((head, body)) = rest.split_once("\n---") else { return none };
    let pairs = head.lines().filter_map(|line| line.split_once(':'));
    let pairs =
        pairs.map(|(key, value)| (key.trim().to_lowercase(), value.trim().trim_matches('"').to_owned()));
    (pairs.filter(|(_, value)| !value.is_empty()).collect(), body.trim_start_matches('-'))
}

fn first_heading(body: &str) -> Option<String> {
    let heading = body.lines().find_map(|line| line.strip_prefix("# "))?;
    Some(heading.trim().to_owned())
}

/// `Ann Lee <ann@acme.test>, Vic Reed <vic@fund.test>`.
fn people(list: &str) -> Vec<Party> {
    let people = list.split(',').map(str::trim).filter(|one| !one.is_empty());
    let people = people.map(|one| match one.split_once('<') {
        Some((name, email)) => Party {
            name: Some(name.trim().to_owned()).filter(|name| !name.is_empty()),
            keys: vec![Key::email(email.trim_end_matches('>').trim())],
            ..Party::default()
        },
        None => Party { name: Some(one.to_owned()), ..Party::default() },
    });
    people.collect()
}

fn paragraphs(body: &str) -> Vec<Segment> {
    body.split("\n\n").map(str::trim).filter(|part| !part.is_empty()).map(Segment::body).collect()
}

/// Lines of `Name: words`, or WebVTT with `<v Name>`. A line with no name goes on with the last speaker.
fn talk(body: &str, document: &mut Document) {
    let mut last: Option<(Option<usize>, String)> = None;
    for line in body.lines().map(str::trim) {
        let counter = !line.is_empty() && line.chars().all(|c| c.is_ascii_digit());
        if line.is_empty() || line == "WEBVTT" || line.contains("-->") || counter {
            continue;
        }
        let (name, words) = speaker(line);
        let speaker = name.map(|name| place_of(name, &mut document.parties));
        match &mut last {
            Some((held, text)) if speaker.is_none() || speaker == *held => {
                text.push(' ');
                text.push_str(words);
            }
            _ => {
                document.segments.extend(last.take().map(turn));
                last = Some((speaker, words.to_owned()));
            }
        }
    }
    document.segments.extend(last.map(turn));
    document.segments.retain(|segment| !segment.text.trim().is_empty());
}

fn turn((speaker, text): (Option<usize>, String)) -> Segment {
    Segment { speaker, ..Segment::body(text) }
}

fn speaker(line: &str) -> (Option<&str>, &str) {
    if let Some((name, words)) = line.strip_prefix("<v ").and_then(|rest| rest.split_once('>')) {
        return (Some(name.trim()), words.trim_end_matches("</v>").trim());
    }
    match line.split_once(": ") {
        // A name is short and has no full stop: "Ann Lee: yes", not "One thing is clear: ...".
        Some((name, words))
            if name.split_whitespace().count() <= 4 && !name.contains(['.', '?', '!', ',']) =>
        {
            (Some(name.trim()), words.trim())
        }
        _ => (None, line),
    }
}

#[cfg(test)]
mod tests {
    use fabula_testkit::conformance;

    use super::*;

    fn reader(files: &[(&str, &str)]) -> (tempfile::TempDir, Reader) {
        let folder = tempfile::tempdir().unwrap();
        for (name, text) in files {
            fs::write(folder.path().join(name), text).unwrap();
        }
        let config = Config { path: ".".into(), channel: None, extensions: readable() };
        (folder.path().join(".").canonicalize().map(|path| (folder, Reader { folder: path, config })))
            .unwrap()
    }

    #[test]
    fn keeps_the_contract() {
        let (folder, _) =
            reader(&[("a.md", "# A\n\nOne.\n\nTwo."), ("b.txt", "Plain."), (".hidden.md", "no")]);
        let make = || Reader {
            folder: folder.path().to_owned(),
            config: Config { path: ".".into(), channel: None, extensions: readable() },
        };
        let found = conformance::problems(&mut || Box::new(make()));
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn a_mail_kept_as_a_file_is_a_conversation() {
        let text =
            "---\nchannel: mail\nparticipants: Vic Reed <vic@fund.test>\n---\nVic Reed: We need euros.";
        let document = reader(&[]).1.normalize("files", "x.md", text.as_bytes()).unwrap();
        assert_eq!((document.kind, document.segments[0].speaker), (DocumentKind::Conversation, Some(0)));
    }

    #[test]
    fn a_file_that_names_who_took_part_is_a_call_unless_told_otherwise() {
        let text = "---\ndate: 2026-01-02\nparticipants: Vic Reed <vic@fund.test>\n---\nVic: Hello.";
        let mut reader = reader(&[]).1;
        assert_eq!(reader.normalize("files", "x.md", text.as_bytes()).unwrap().channel, "call");
        assert_eq!(reader.normalize("files", "x.md", b"# Notes").unwrap().channel, "doc");
        reader.config.channel = Some("note".into());
        assert_eq!(reader.normalize("files", "x.md", text.as_bytes()).unwrap().channel, "note");
        let wrong = text.replace("2026-01-02", "2026-02-31");
        assert!(reader.normalize("files", "x.md", wrong.as_bytes()).unwrap_err().message.contains("`date`"));
    }

    #[test]
    fn a_header_is_seen_however_the_file_was_saved() {
        let text = "---\ntitle: Intro\nchannel: call\ndate: 2026-01-02\n\
                    participants: Ann Lee <ann@acme.test>, Vic Reed <vic@fund.test>\n---\nAnn: Hello.\nVic: Hi.\n";
        let (_folder, mut reader) = reader(&[]);
        let expected = reader.normalize("files", "x.md", text.as_bytes()).unwrap();
        assert_eq!((expected.channel.as_str(), expected.parties.len()), ("call", 2));
        let windows = text.replace('\n', "\r\n");
        let spaced = text.replacen("---\n", "--- \n", 1);
        for saved in [
            windows.clone(),
            format!("\u{feff}{windows}"),
            format!("\u{feff}{text}"),
            spaced,
            format!("\n{text}"),
        ] {
            assert_eq!(reader.normalize("files", "x.md", saved.as_bytes()).unwrap(), expected);
        }
        let two = reader.normalize("files", "x.md", b"# Plan\r\n\r\nWe open in May.\r\n").unwrap();
        assert_eq!(two.segments.len(), 2, "its paragraphs too");
    }

    #[test]
    fn a_transcript_has_its_speakers() {
        let text = "---\ntitle: Intro\nchannel: call\ndate: 2026-01-02\n\
                    participants: Ann Lee <ann@acme.test>, Vic Reed <vic@fund.test>\n---\n\
                    Ann: Hello there.\nHow are you?\nVic Reed: Fine. One thing is clear: we need euros.\n";
        let (_folder, mut reader) = reader(&[]);
        let document = reader.normalize("files", "x.md", text.as_bytes()).unwrap();
        assert_eq!(document.kind, DocumentKind::Conversation);
        assert_eq!(document.parties.len(), 2);
        let turns: Vec<_> = document.segments.iter().map(|one| (one.speaker, one.text.as_str())).collect();
        assert_eq!(
            turns,
            [(Some(0), "Hello there. How are you?"), (Some(1), "Fine. One thing is clear: we need euros.")]
        );
    }
}
