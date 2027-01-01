//! Web pages that are watched: a competitor's prices, a provider's terms. Each change of what a page says is a revision.

use std::collections::{BTreeMap, BTreeSet};

use fabula_core::http::{Http, Request};
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, ErrorClass, GoneBy, ItemFailure,
    Key, Organisation, Out, Party, RawItem, ReadRequest, Readers, Segment, Stream,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use serde::Deserialize;
use serde_json::json;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    pages: Vec<String>,
    /// Pages of a company, by its domain: `"bank.example" = ["https://docs.bank.example/fees"]`. They stand with what else is known of it.
    #[serde(default)]
    companies: BTreeMap<String, Vec<String>>,
}

impl Config {
    fn all(&self) -> impl Iterator<Item = &String> {
        self.pages.iter().chain(self.companies.values().flatten())
    }

    fn company(&self, url: &str) -> Option<&String> {
        self.companies
            .iter()
            .find(|(_, pages)| pages.iter().any(|page| page == url))
            .map(|(domain, _)| domain)
    }
}

pub struct Web;

impl AdapterKind for Web {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "web".into(),
            title: "Web pages".into(),
            summary: "Pages you list, and every change of what they say. Pages a script writes are not read."
                .into(),
            document_version: 1,
            config_schema: json!({
                "type": "object", "additionalProperties": false,
                "properties": {
                    "pages": { "type": "array", "items": { "type": "string", "format": "uri" } },
                    "companies": {
                        "type": "object", "description": "Pages of a company, by its domain",
                        "additionalProperties": { "type": "array", "items": { "type": "string", "format": "uri" } }
                    }
                }
            }),
            secrets: vec![],
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        let http = source.http.clone().with_pause(std::time::Duration::from_secs(1));
        let config: Config = source.config()?;
        let mut seen = BTreeSet::new();
        if let Some(twice) = config.all().find(|page| !seen.insert(*page)) {
            return Err(AdapterError::config(format!("the page {twice} is named twice")));
        }
        if seen.is_empty() {
            return Err(AdapterError::config("name the pages to watch, in `pages` or under `companies`"));
        }
        Ok(Box::new(Reader { config, http }))
    }

    /// Whose a page is stands in no page.
    fn shapes(&self, source: &SourceSetup) -> Result<String, AdapterError> {
        let config: Config = source.config()?;
        Ok(if config.companies.is_empty() { String::new() } else { json!(config.companies).to_string() })
    }
}

struct Reader {
    config: Config,
    http: Http,
}

impl Reader {
    /// What a page says. None when it is no longer there.
    ///
    /// The words are kept, not the page's code: that changes at every visit with nothing said anew.
    fn page(&self, url: &str) -> Result<Option<String>, AdapterError> {
        let answer = self.http.send(&Request::get(url))?;
        if answer.is_missing() {
            return Ok(None);
        }
        let title = between(&answer.text, "<title", "</title>").and_then(|title| title.split_once('>'));
        let title = title.map(|(_, title)| title.trim().to_owned()).unwrap_or_default();
        let text = html2text::from_read(answer.text.as_bytes(), 1_000)
            .map_err(|error| AdapterError::permanent(format!("not readable as a page: {error}")))?;
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
        if lines.is_empty() {
            return Err(AdapterError::permanent("the page has no text; a script may write it"));
        }
        Ok(Some(format!("{title}\n\n{}", lines.join("\n"))))
    }
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = text.find(start)? + start.len();
    let to = text[from..].find(end)?;
    Some(&text[from..from + to])
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let pages = self.config.all().map(|url| match self.page(url) {
            Ok(Some(_)) => Check::ok(format!("read {url}")),
            Ok(None) => Check::failed(format!("read {url}"), "the page is not there"),
            Err(error) => Check::failed(format!("read {url}"), error.message),
        });
        Ok(pages.collect())
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        Ok(vec![Stream { name: "pages".into(), title: None, changes: false, closed: false }])
    }

    fn read(&mut self, _: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        for url in self.config.all() {
            match self.page(url) {
                Ok(Some(text)) => {
                    let (id, body) = (url.clone(), Body::Text(text));
                    out.item(RawItem { id, body, changed_at: None, readers: Readers::AsConfigured })?;
                }
                Ok(None) => out.gone(url, GoneBy::Lookup)?,
                // One site that is down says nothing of the others.
                Err(error) if error.class != ErrorClass::Stopped => {
                    out.failed(ItemFailure { id: Some(url.clone()), error })?;
                }
                Err(error) => return Err(error),
            }
        }
        // A page taken off the list is gone; `gone = "keep"` on the source keeps it in sight.
        Ok(Coverage { everything: true })
    }

    fn normalize(&mut self, _: &str, id: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let text = String::from_utf8_lossy(raw);
        let (title, body) = text.split_once("\n\n").unwrap_or(("", &text));
        let company = self.config.company(id).map(|domain| Party {
            organisation: Some(Organisation { name: None, keys: vec![Key::domain(domain)] }),
            ..Party::default()
        });
        Ok(Document {
            channel: "web".into(),
            title: Some(title.trim()).filter(|title| !title.is_empty()).or(Some(id)).map(ToOwned::to_owned),
            url: Some(id.to_owned()),
            parties: company.into_iter().collect(),
            segments: body.lines().filter(|line| !line.trim().is_empty()).map(Segment::body).collect(),
            ..Document::default()
        })
    }
}
