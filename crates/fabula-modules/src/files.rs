//! The text of files as people send them: PDF, Word, Excel, PowerPoint and plain ones. No picture is read, so a scan has no text.
//!
//! Anyone can send a file, and one made to do harm, or only damaged, can take a reader down. So each is read by a program of its own, which
//! has no key and no place in our memory, and is stopped when it takes too much: see [`read_apart`].

use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use fabula_core::protocol::{Segment, SegmentRole};
use serde::{Deserialize, Serialize};

/// The command under which our own program reads one file.
pub const COMMAND: &str = "read-file";
/// A larger file is not read.
const MOST_BYTES: usize = 25 * 1024 * 1024;
/// Of a longer one the rest is left out, and that is said.
const MOST_TEXT: usize = 400_000;
/// How long one stretch of it may be, where it has no pages.
const PART: usize = 4_000;
const PATIENCE: Duration = Duration::from_secs(60);
const MOST_MEMORY: u64 = 1024 * 1024 * 1024;

static APART: OnceLock<PathBuf> = OnceLock::new();

/// From now on files are read by this program, which answers to [`COMMAND`] with [`answer`]. Until it is called they are read right here.
pub fn read_apart(program: PathBuf) {
    let _ = APART.set(program);
}

/// What a file says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileText {
    pub name: String,
    /// Page by page, or in stretches where it has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    /// Why there is no more of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

impl FileText {
    /// Its name, then what it says.
    pub fn segments(&self) -> Vec<Segment> {
        let name =
            self.why.as_ref().map_or_else(|| self.name.clone(), |why| format!("{} ({why})", self.name));
        let all = std::iter::once(name).chain(self.parts.iter().cloned());
        all.map(|text| Segment { role: SegmentRole::File, ..Segment::body(text) }).collect()
    }
}

/// What kinds of files are read, by the ending of their names.
pub const ENDINGS: &[&str] =
    &["pdf", "docx", "xlsx", "pptx", "doc", "xls", "ppt", "csv", "tsv", "txt", "md", "html", "htm"];

/// How a file is read, by its name and what its sender calls it. None for a picture, a sound, an archive.
pub fn ending(name: &str, mime: &str) -> Option<&'static str> {
    let by_name = name.rsplit_once('.').map(|(_, ending)| ending.to_lowercase());
    let known = |ending: &str| ENDINGS.iter().find(|one| **one == ending).copied();
    if let Some(found) = by_name.and_then(|ending| known(&ending)) {
        return Some(found);
    }
    let mime = mime.split(';').next().unwrap_or_default().trim().to_lowercase();
    Some(match &*mime {
        "application/pdf" => "pdf",
        "application/msword" => "doc",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.ms-powerpoint" => "ppt",
        "text/csv" => "csv",
        "text/html" => "html",
        "text/plain" | "text/markdown" => "txt",
        _ if mime.ends_with("wordprocessingml.document") => "docx",
        _ if mime.ends_with("spreadsheetml.sheet") => "xlsx",
        _ if mime.ends_with("presentationml.presentation") => "pptx",
        _ => return None,
    })
}

/// The text of a file. None when it is of a kind that has none.
pub fn read(name: &str, mime: &str, data: &[u8]) -> Option<FileText> {
    ending(name, mime).map(|ending| read_as(name, ending, data))
}

/// The text of a file of a known kind, whatever its name says.
pub fn read_as(name: &str, ending: &str, data: &[u8]) -> FileText {
    let found = if data.len() > MOST_BYTES {
        Err("not read: it is larger than 25 MB".to_owned())
    } else {
        match APART.get() {
            Some(program) => by_program(program, ending, data),
            None => here(ending, data),
        }
    };
    let name = name.trim().to_owned();
    match found {
        Ok(parts) if parts.is_empty() => {
            FileText { name, why: Some("it has no text: a picture or a scan".into()), parts }
        }
        Ok(parts) => shortened(name, parts),
        Err(why) => FileText { name, parts: Vec::new(), why: Some(why) },
    }
}

fn shortened(name: String, parts: Vec<String>) -> FileText {
    let whole = parts.len();
    let mut left = MOST_TEXT;
    let fits = |part: &String| left.checked_sub(part.len()).map(|rest| left = rest).is_some();
    let parts: Vec<String> = parts.into_iter().take_while(fits).collect();
    let why = (parts.len() < whole).then(|| "only the first part of it: it is very long".to_owned());
    FileText { name, parts, why }
}

/// What the program of its own does: a file on standard input, its text on standard output.
pub fn answer(ending: &str) -> std::io::Result<()> {
    let mut data = Vec::new();
    std::io::stdin().lock().take(MOST_BYTES as u64 + 1).read_to_end(&mut data)?;
    let found = here(ending, &data);
    serde_json::to_writer(std::io::stdout().lock(), &found).map_err(std::io::Error::other)
}

const DAMAGED: &str = "not read: it may be damaged";

/// Reads a file in this very program.
fn here(ending: &str, data: &[u8]) -> Result<Vec<String>, String> {
    let read = || match ending {
        "pdf" => pdf(data),
        "docx" | "xlsx" | "pptx" | "doc" | "xls" | "ppt" => office(ending, data),
        "html" | "htm" => {
            html2text::from_read(data, 10_000).map(|text| stretches(&text)).map_err(|_| DAMAGED.to_owned())
        }
        _ => Ok(stretches(&plain(data))),
    };
    catch_unwind(AssertUnwindSafe(read)).unwrap_or_else(|_| Err(DAMAGED.to_owned()))
}

#[cfg(feature = "files")]
fn pdf(data: &[u8]) -> Result<Vec<String>, String> {
    let damaged = |_| DAMAGED.to_owned();
    let document = pdf_oxide::PdfDocument::from_bytes(data.to_vec()).map_err(damaged)?;
    if document.is_encrypted() && !document.authenticate(b"").unwrap_or(false) {
        return Err("not read: it is protected by a password".into());
    }
    let mut pages = Vec::new();
    for page in 0..document.page_count().map_err(damaged)? {
        let text = document.extract_text(page).map_err(damaged)?;
        pages.push(text.trim().to_owned());
    }
    pages.retain(|page| !page.is_empty());
    Ok(pages)
}

#[cfg(feature = "files")]
fn office(ending: &str, data: &[u8]) -> Result<Vec<String>, String> {
    use office_oxide::{Document, format::DocumentFormat};
    let format = DocumentFormat::from_extension(ending).ok_or(DAMAGED)?;
    let document = Document::from_reader(std::io::Cursor::new(data.to_vec()), format);
    Ok(stretches(
        &document.map_err(|_| "not read: it may be damaged or protected by a password")?.plain_text(),
    ))
}

#[cfg(not(feature = "files"))]
fn pdf(_: &[u8]) -> Result<Vec<String>, String> {
    Err("not read: this fabula is built without `files`".into())
}

#[cfg(not(feature = "files"))]
fn office(_: &str, data: &[u8]) -> Result<Vec<String>, String> {
    pdf(data)
}

/// Text as programs on Windows and elsewhere save it.
fn plain(data: &[u8]) -> String {
    let wide = |of: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = data[2..].as_chunks::<2>().0.iter().map(|two| of(*two)).collect();
        String::from_utf16_lossy(&units)
    };
    match data {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => String::from_utf8_lossy(data).trim_start_matches('\u{feff}').to_owned(),
    }
}

/// Cuts a text with no pages between its lines.
fn stretches(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim_end) {
        match parts.last_mut().filter(|last| last.len() + line.len() < PART) {
            Some(last) => {
                last.push('\n');
                last.push_str(line);
            }
            None => parts.push(line.to_owned()),
        }
    }
    let parts = parts.into_iter().map(|part| part.trim().to_owned());
    parts.filter(|part| !part.is_empty()).collect()
}

/// Reads a file by a program that holds nothing of ours.
fn by_program(program: &PathBuf, ending: &str, data: &[u8]) -> Result<Vec<String>, String> {
    let failed =
        |error: std::io::Error| format!("not read: its reader could not be started ({})", error.kind());
    let mut child = Command::new(program)
        .args([COMMAND, ending])
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
    let told = thread::scope(|scope| {
        // One that ends early closes its end of the pipe: what it said, if anything, tells why.
        scope.spawn(move || stdin.map(|mut pipe| pipe.write_all(data)));
        let said = scope.spawn(move || {
            let mut said = Vec::new();
            stdout.map(|mut pipe| pipe.read_to_end(&mut said));
            said
        });
        let ended = watch(&mut child, PATIENCE);
        let said = said.join().unwrap_or_default();
        ended.map(|()| said)
    })?;
    serde_json::from_slice(&told).unwrap_or_else(|_| Err(DAMAGED.to_owned()))
}

/// Waits until the reader ends, and stops one that takes too long or too much.
fn watch(child: &mut Child, patience: Duration) -> Result<(), String> {
    let begun = Instant::now();
    let mut looked = begun;
    let too_much = loop {
        match child.try_wait() {
            Ok(None) => {}
            Ok(Some(_)) | Err(_) => return Ok(()),
        }
        if begun.elapsed() > patience {
            break "it takes too long";
        }
        if looked.elapsed() > Duration::from_millis(250) {
            looked = Instant::now();
            if memory(child.id()).is_some_and(|held| held > MOST_MEMORY) {
                break "it takes more than 1 GB of memory";
            }
        }
        thread::sleep(Duration::from_millis(5));
    };
    let _ = child.kill();
    let _ = child.wait();
    Err(format!("not read: {too_much}"))
}

/// The bytes a program holds now, where `ps` can say so.
fn memory(process: u32) -> Option<u64> {
    let told = Command::new("ps").args(["-o", "rss=", "-p", &process.to_string()]).output().ok()?;
    let kilobytes: u64 = String::from_utf8(told.stdout).ok()?.trim().parse().ok()?;
    Some(kilobytes * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_known_by_its_name_or_by_what_its_sender_calls_it() {
        assert_eq!(ending("Offer.PDF", "application/octet-stream"), Some("pdf"));
        assert_eq!(ending("offer", "application/pdf; name=offer"), Some("pdf"));
        assert_eq!(ending("invite.ics", "text/calendar"), None);
        assert_eq!(ending("image001.png", "image/png"), None);
    }

    #[test]
    fn plain_text_is_read_however_it_was_saved() {
        let text = |data: &[u8]| read("a.txt", "", data).unwrap().parts;
        assert_eq!(text("\u{feff}Zoë\r\npays".as_bytes()), ["Zoë\npays"]);
        let wide: Vec<u8> = "\u{feff}Zoë".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(text(&wide), ["Zoë"]);
        let long = "a line of words\n".repeat(1_000);
        let parts = text(long.as_bytes());
        assert!(parts.len() > 3 && parts.iter().all(|part| part.len() <= PART), "{}", parts.len());
    }

    #[cfg(unix)]
    #[test]
    fn a_reader_that_does_not_end_is_stopped() {
        let mut slow = Command::new("sleep").arg("60").spawn().unwrap();
        let ended = watch(&mut slow, Duration::from_millis(100));
        assert_eq!(ended.unwrap_err(), "not read: it takes too long");
        assert!(slow.try_wait().unwrap().is_some());
    }

    #[test]
    fn what_cannot_be_read_says_so_and_what_is_too_long_is_cut() {
        for name in ["a.pdf", "a.docx", "a.xls"] {
            let file = read(name, "", b"%PDF-1.7 no more than that").unwrap();
            assert!(file.parts.is_empty() && file.why.as_ref().unwrap().starts_with("not read"), "{file:?}");
            assert_eq!(file.segments().len(), 1);
        }
        assert_eq!(read("a.txt", "", b" \n").unwrap().why.unwrap(), "it has no text: a picture or a scan");
        let file = read("a.txt", "", "a line of words\n".repeat(30_000).as_bytes()).unwrap();
        assert!(file.why.is_some() && file.parts.iter().map(String::len).sum::<usize>() <= MOST_TEXT);
    }
}
