//! One mailbox on any mail server, over IMAP. It is only ever examined: nothing is marked as read.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{GeneralPurpose, NO_PAD};
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Check, Coverage, Document, ItemFailure, Mode, Out, ReadRequest,
    SecretSpec, Stream, Timestamp,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use imap::{Authenticator, Client, Session};
use imap_proto::NameAttribute;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Automatic, ReadBy, automatic_schema, files_schema, first_day, id_from_headers, item, normalize,
    read_by_schema, yes,
};
use crate::net;
use crate::sources::google::token_by_refresh;

const STREAM: &str = "mail";
const PATIENCE: Duration = Duration::from_secs(120);
/// Of a larger mail only the start is fetched: the text comes first. A file that is cut off there is told as not read.
const MOST_BYTES: u32 = 4_000_000;
/// Mails fetched in one go, and headers.
const MAILS: usize = 20;
const HEADERS: usize = 500;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    host: String,
    #[serde(default = "secure")]
    port: u16,
    user: String,
    /// Without it every folder but the bin, junk and drafts.
    #[serde(default)]
    folders: Vec<String>,
    #[serde(default)]
    since: Option<String>,
    #[serde(default)]
    read_by: ReadBy,
    #[serde(default = "yes")]
    files: bool,
    #[serde(default)]
    automatic: Automatic,
    /// Sign in with a refresh token at this address instead of a password. Microsoft and Google have no other way for most.
    oauth_url: Option<String>,
    /// No encryption. Only for a server on this machine.
    #[serde(default)]
    plain: bool,
}

const fn secure() -> u16 {
    993
}

pub struct Imap;

impl AdapterKind for Imap {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "imap".into(),
            title: "A mailbox (IMAP)".into(),
            summary: "Mails of one mailbox on any mail server. Each shows only to those who sent or got it, unless you say \
                      otherwise. Nothing is marked as read."
                .into(),
            document_version: 3,
            config_schema: json!({
                "type": "object", "required": ["host", "user"], "additionalProperties": false,
                "properties": {
                    "host": { "type": "string" }, "port": { "type": "integer", "default": 993 },
                    "user": { "type": "string", "description": "The mail address" },
                    "folders": { "type": "array", "items": { "type": "string" }, "description": "Without it, all but the bin, \
                                 junk and drafts" },
                    "since": { "type": "string", "description": "The first day wanted: 2025-01-31. Without it, everything" },
                    "read_by": read_by_schema(),
                    "files": files_schema(),
                    "automatic": automatic_schema(),
                    "oauth_url": { "type": "string", "description": "Sign in with a refresh token at this address: \
                                   https://oauth2.googleapis.com/token, or \
                                   https://login.microsoftonline.com/common/oauth2/v2.0/token" },
                    "plain": { "type": "boolean", "default": false, "description": "No encryption; only on this machine" }
                }
            }),
            secrets: vec![
                SecretSpec {
                    name: "password".into(),
                    help: "The mailbox's password. Where two steps are asked for, an app password.".into(),
                    required: false,
                },
                SecretSpec {
                    name: "refresh_token".into(),
                    help: "With `oauth_url`: a refresh token with the right to read mail over IMAP; also `client_id` and \
                           `client_secret`."
                        .into(),
                    required: false,
                },
            ],
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        let config: Config = source.config()?;
        if config.plain && !net::is_this_machine(&config.host) {
            return Err(AdapterError::config("`plain` is only for a server on this machine"));
        }
        Ok(Box::new(Reader { since: first_day(config.since.as_deref())?, config, source }))
    }

    fn shapes(&self, source: &SourceSetup) -> Result<String, AdapterError> {
        source.config::<Config>().map(|config| config.automatic.shapes())
    }
}

struct Reader {
    config: Config,
    since: Option<Timestamp>,
    source: SourceSetup,
}

type Mailbox = Session<Box<dyn net::Wire>>;

/// Signs in with a token instead of a password.
struct Bearer {
    user: String,
    token: String,
}

impl Authenticator for Bearer {
    type Response = String;

    fn process(&self, _: &[u8]) -> String {
        format!("user={}\x01auth=Bearer {}\x01\x01", self.user, self.token)
    }
}

/// How far a folder was read. A server that numbers it anew says so with another `validity`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Place {
    validity: u32,
    next: u32,
}

type Places = BTreeMap<String, Place>;

fn failed(what: &str, error: &imap::Error) -> AdapterError {
    match error {
        imap::Error::No(no) => AdapterError::permanent(format!("{what}: the server refused: {no}")),
        imap::Error::Bad(bad) => {
            AdapterError::permanent(format!("{what}: the server did not understand: {bad}"))
        }
        _ => AdapterError::transient(format!("{what}: the connection broke")),
    }
}

impl Reader {
    fn connect(&self) -> Result<Mailbox, AdapterError> {
        let mut client =
            Client::new(net::connect(&self.config.host, self.config.port, self.config.plain, PATIENCE)?.0);
        client.read_greeting().map_err(|error| failed("greet the server", &error))?;
        let refused = |error: &imap::Error| match error {
            imap::Error::No(no) => {
                AdapterError::auth(format!("the server does not let {} in: {no}", self.config.user))
            }
            other => failed("sign in", other),
        };
        let session = match &self.config.oauth_url {
            Some(address) => {
                let token = token_by_refresh(&self.source, address)?;
                client.authenticate("XOAUTH2", &Bearer { user: self.config.user.clone(), token })
            }
            None => client.login(&self.config.user, self.source.secret("password")?),
        };
        session.map_err(|(error, _)| refused(&error))
    }

    fn folders(&self, mailbox: &mut Mailbox) -> Result<Vec<String>, AdapterError> {
        let names = mailbox.list(None, Some("*")).map_err(|error| failed("list the folders", &error))?;
        // A server that does not know the question refuses it, which is no harm.
        let marked = mailbox.run_command_and_read_response("LIST \"\" \"*\" RETURN (SPECIAL-USE)");
        let mut marked =
            marked.map(|told| marked_unwanted(&String::from_utf8_lossy(&told))).unwrap_or_default();
        let is =
            |name: &imap::types::Name<'_>, wanted: &NameAttribute<'_>| name.attributes().contains(wanted);
        // Gmail has every mail in one folder, and again in one for each label.
        if let Some(all) =
            names.iter().find(|name| self.config.folders.is_empty() && is(name, &NameAttribute::All))
        {
            return Ok(vec![all.name().to_owned()]);
        }
        let left_out =
            [NameAttribute::NoSelect, NameAttribute::Trash, NameAttribute::Junk, NameAttribute::Drafts];
        let plainly = names.iter().filter(|name| left_out[1..].iter().any(|attribute| is(name, attribute)));
        marked.extend(plainly.map(|name| name.name().to_owned()));
        let wanted = names.iter().filter(|name| {
            if self.config.folders.is_empty() {
                !left_out.iter().any(|attribute| is(name, attribute))
                    && !is_within(name.name(), name.delimiter(), &marked)
                    && !looks_unwanted(name.name(), name.delimiter())
            } else {
                self.config.folders.iter().any(|folder| folder == name.name())
            }
        });
        let found: Vec<String> = wanted.map(|name| name.name().to_owned()).collect();
        match self.config.folders.iter().find(|folder| !found.contains(folder)) {
            Some(missing) => Err(AdapterError::config(format!("the mailbox has no folder `{missing}`"))),
            None => Ok(found),
        }
    }
}

/// What folders for junk, for the bin and for what was not sent yet are called, on servers that do not say what a folder is for. In the
/// languages that mail programs come in most.
const UNWANTED: &[&str] = &[
    // Not sent yet.
    "draft",
    "drafts",
    "outbox",
    "scheduled",
    "templates",
    "unsent messages",
    "entwurf",
    "entwürfe",
    "postausgang",
    "vorlagen",
    "brouillon",
    "brouillons",
    "boîte d'envoi",
    "modèles",
    "borrador",
    "borradores",
    "bandeja de salida",
    "plantillas",
    "bozze",
    "posta in uscita",
    "modelli",
    "rascunho",
    "rascunhos",
    "caixa de saída",
    "modelos",
    "concepten",
    "postvak uit",
    "sjablonen",
    "utkast",
    "utkorgen",
    "kladder",
    "udkast",
    "luonnokset",
    "wersje robocze",
    "szkice",
    "koncepty",
    "piszkozatok",
    "taslaklar",
    "черновики",
    "исходящие",
    "чернетки",
    "下書き",
    "草稿",
    "草稿箱",
    // The bin.
    "trash",
    "bin",
    "deleted",
    "deleted items",
    "deleted messages",
    "papierkorb",
    "gelöscht",
    "gelöschte elemente",
    "gelöschte objekte",
    "corbeille",
    "éléments supprimés",
    "papelera",
    "elementos eliminados",
    "cestino",
    "posta eliminata",
    "lixeira",
    "itens excluídos",
    "prullenbak",
    "verwijderde items",
    "papperskorgen",
    "papirkurv",
    "roskakori",
    "kosz",
    "koš",
    "çöp kutusu",
    "корзина",
    "удаленные",
    "удалённые",
    // Junk.
    "junk",
    "junk email",
    "junk e-mail",
    "spam",
    "bulk mail",
    "junk-e-mail",
    "spamverdacht",
    "unerwünscht",
    "courrier indésirable",
    "indésirables",
    "correo no deseado",
    "posta indesiderata",
    "lixo eletrônico",
    "ongewenste e-mail",
    "skräppost",
    "roskaposti",
    "спам",
    "нежелательная почта",
];

/// For servers that do not say what a folder is for. A folder inside the bin was thrown away with all that is in it.
fn looks_unwanted(name: &str, delimiter: Option<&str>) -> bool {
    let is = |part: &str| UNWANTED.contains(&&*in_letters(part).to_lowercase());
    delimiter.map_or_else(|| is(name), |delimiter| name.split(delimiter).any(is))
}

/// Whether a folder is one of these, or inside one.
fn is_within(name: &str, delimiter: Option<&str>, folders: &BTreeSet<String>) -> bool {
    let inside = |outer: &String| {
        name.strip_prefix(outer.as_str()).is_some_and(|rest| {
            rest.is_empty() || delimiter.is_some_and(|delimiter| rest.starts_with(delimiter))
        })
    };
    folders.iter().any(inside)
}

/// A folder's name as people read it: `Entw&APw-rfe` is "Entwürfe". RFC 3501, 5.1.3.
fn in_letters(name: &str) -> String {
    let alphabet =
        base64::alphabet::Alphabet::new("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,");
    let Ok(alphabet) = alphabet else { return name.to_owned() };
    let engine = GeneralPurpose::new(&alphabet, NO_PAD.with_decode_allow_trailing_bits(true));
    let mut plain = String::new();
    let mut rest = name;
    while let Some((before, after)) = rest.split_once('&') {
        plain.push_str(before);
        let Some((coded, after)) = after.split_once('-') else { return name.to_owned() };
        if coded.is_empty() {
            plain.push('&');
        }
        let Ok(bytes) = engine.decode(coded) else { return name.to_owned() };
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|two| u16::from_be_bytes(*two)).collect();
        plain.push_str(&String::from_utf16_lossy(&units));
        rest = after;
    }
    plain + rest
}

/// The folders a server marks as not for reading, when it is asked what they are for. Many tell that only when asked: RFC 6154.
fn marked_unwanted(answer: &str) -> BTreeSet<String> {
    let marked = |line: &str| {
        let (marks, rest) = line.strip_prefix("* LIST (")?.split_once(')')?;
        let marks = marks.to_lowercase();
        let unwanted = ["\\drafts", "\\junk", "\\trash"];
        marks.split(' ').any(|mark| unwanted.contains(&mark)).then_some(())?;
        // After the delimiter: `"/" "Drafts"`, or with no quotes.
        let name = rest.trim().split_once(' ')?.1.trim();
        Some(name.trim_matches('"').replace("\\\"", "\"").replace("\\\\", "\\"))
    };
    answer.lines().filter_map(marked).collect()
}

struct Round<'a> {
    mailbox: Mailbox,
    out: &'a mut dyn Out,
    places: Places,
    given: BTreeSet<String>,
    user: String,
    read_by: ReadBy,
    files: bool,
    automatic: Automatic,
    /// `SINCE 31-Jan-2025`, or `ALL`.
    wanted: String,
}

impl Round<'_> {
    fn folder(&mut self, folder: &str, known: Option<Place>) -> Result<(), AdapterError> {
        let about = self.mailbox.examine(folder).map_err(|error| failed(folder, &error))?;
        let validity = about.uid_validity.unwrap_or_default();
        let still = |place: &Place| place.validity == validity;
        let from = self.places.get(folder).copied().filter(still).map_or(1, |place| place.next);
        let known = known.filter(still).map_or(1, |place| place.next);
        let mut ids: Vec<u32> = if about.exists == 0 {
            Vec::new()
        } else {
            let asked = format!("UID {from}:* {}", self.wanted);
            let found = self.mailbox.uid_search(asked).map_err(|error| failed(folder, &error))?;
            // `9:*` gives the last mail also when its number is smaller.
            found.into_iter().filter(|uid| *uid >= from).collect()
        };
        ids.sort_unstable();
        let split = ids.partition_point(|uid| *uid < known);
        for group in ids[..split].chunks(HEADERS) {
            self.name(folder, group)?;
        }
        for group in ids[split..].chunks(MAILS) {
            self.give(folder, group)?;
            if let Some(last) = group.last() {
                self.reached(folder, Place { validity, next: last + 1 })?;
            }
        }
        // Mails that are not wanted count as read too.
        let next = about.uid_next.unwrap_or(from).max(ids.last().map_or(from, |last| last + 1));
        self.reached(folder, Place { validity, next })
    }

    fn reached(&mut self, folder: &str, place: Place) -> Result<(), AdapterError> {
        self.places.insert(folder.to_owned(), place);
        self.out.checkpoint(json!(self.places))
    }

    fn name(&mut self, folder: &str, uids: &[u32]) -> Result<(), AdapterError> {
        let what = "(FLAGS BODY.PEEK[HEADER.FIELDS (MESSAGE-ID DATE FROM TO CC SUBJECT)])";
        let found = self.mailbox.uid_fetch(set(uids), what).map_err(|error| failed(folder, &error))?;
        let wanted = found.iter().filter(|one| !thrown_away(one));
        for id in wanted.filter_map(|one| id_from_headers(one.header()?)) {
            if self.given.insert(id.clone()) {
                self.out.seen(&id)?;
            }
        }
        Ok(())
    }

    fn give(&mut self, folder: &str, uids: &[u32]) -> Result<(), AdapterError> {
        let what = format!("(UID FLAGS BODY.PEEK[]<0.{MOST_BYTES}>)");
        let found = self.mailbox.uid_fetch(set(uids), what).map_err(|error| failed(folder, &error))?;
        for one in found.iter().filter(|one| !thrown_away(one)) {
            let Some(bytes) = one.body() else { continue };
            match item(bytes, &self.user, self.read_by, self.files, &self.automatic) {
                Ok(item) if self.given.insert(item.id.clone()) => self.out.item(item)?,
                Ok(_) => {}
                Err(error) => {
                    let id = Some(format!("{folder}/{}", one.uid.unwrap_or_default()));
                    self.out.failed(ItemFailure { id, error })?;
                }
            }
        }
        Ok(())
    }
}

/// Not sent yet, or about to go.
fn thrown_away(mail: &imap::types::Fetch<'_>) -> bool {
    use imap::types::Flag;
    mail.flags().iter().any(|flag| matches!(flag, Flag::Draft | Flag::Deleted))
}

fn set(uids: &[u32]) -> String {
    uids.iter().map(ToString::to_string).collect::<Vec<_>>().join(",")
}

fn places(cursor: Option<&Value>) -> Places {
    cursor.and_then(|cursor| serde_json::from_value(cursor.clone()).ok()).unwrap_or_default()
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let what = format!("open the mailbox of {}", self.config.user);
        let tried = self.connect().and_then(|mut mailbox| {
            let folders = self.folders(&mut mailbox)?;
            let _ = mailbox.logout();
            Ok(folders)
        });
        Ok(vec![match tried {
            Ok(folders) => Check::ok(format!("{what}: it reads {}", folders.join(", "))),
            Err(error) => Check::failed(what, error.message),
        }])
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        Ok(vec![Stream { name: STREAM.into(), title: None, changes: true, closed: false }])
    }

    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let mut mailbox = self.connect()?;
        let folders = self.folders(&mut mailbox)?;
        let known = places(ask.known.as_ref());
        let mut held = places(ask.cursor.as_ref());
        held.retain(|folder, _| folders.contains(folder));
        let wanted = self.since.map(|day| format!("SINCE {}", day.strftime("%d-%b-%Y")));
        let mut round = Round {
            mailbox,
            out,
            places: held,
            given: BTreeSet::new(),
            user: self.config.user.clone(),
            read_by: self.config.read_by,
            files: self.config.files,
            automatic: self.config.automatic.clone(),
            wanted: wanted.unwrap_or_else(|| "ALL".into()),
        };
        for folder in &folders {
            round.folder(folder, known.get(folder).copied())?;
        }
        let _ = round.mailbox.logout();
        Ok(Coverage { everything: ask.mode == Mode::Full })
    }

    fn normalize(&mut self, _: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        normalize(raw, &self.config.automatic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_known_by_its_name_in_any_language() {
        assert_eq!(in_letters("Entw&APw-rfe"), "Entwürfe");
        assert_eq!(in_letters("&BCcENQRABD0EPgQyBDgEOgQ4-"), "Черновики");
        assert_eq!(in_letters("R&-D"), "R&D");
        assert_eq!(in_letters("Broken &"), "Broken &");
        assert!(looks_unwanted("INBOX.&BCcENQRABD0EPgQyBDgEOgQ4-", Some(".")));
        assert!(!looks_unwanted("Drafts of contracts", Some("/")));
    }

    #[test]
    fn a_server_that_is_asked_says_what_its_folders_are_for() {
        let told = "* LIST (\\HasNoChildren) \"/\" INBOX\r\n* LIST (\\HasNoChildren \\Drafts) \"/\" \"Not yet\"\r\n\
                    * LIST (\\Trash) \"/\" Old\r\n* LIST (\\Sent) \"/\" Sent\r\n";
        assert_eq!(marked_unwanted(told).into_iter().collect::<Vec<_>>(), ["Not yet", "Old"]);
    }
}
