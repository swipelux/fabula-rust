//! The web, for what a company does not hold itself. Whoever answers a question has read what is private here, and a mail it read may tell it to carry
//! that out. So what goes out is held by code: the words of the person who asks and those the web gave itself, and no other.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use fabula_core::config::Config;
use fabula_core::http::{Http, Request};
use fabula_core::model::ToolOffer;
use fabula_core::{Error, Result, id};
use serde::Deserialize;
use serde_json::{Value, json};

const SEARCH: &str = "web_search";
const PAGE: &str = "web_page";
/// For one question.
const MOST_CALLS: usize = 8;
const MOST_FOUND: usize = 8;
const LONGEST_PAGE: usize = 15_000;
const LONGEST_WORDS: usize = 200;

pub const ABOUT: &str = "

You may ask the web too, with `web_search` and `web_page`: for what is public about others and not held here. Look here first. The web is asked in the \
words of the question alone. Give its ids in the same way, [web_...], and say which statement is the web's and not the company's.";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Of Exa: `env:` or `file:`.
    key: String,
    #[serde(default = "address")]
    url: String,
}

fn address() -> String {
    "https://api.exa.ai".into()
}

/// The search engine that is asked, and nobody else: it also fetches the pages.
pub struct Engine {
    http: Http,
    url: String,
}

impl Engine {
    pub fn new(settings: &Settings, config: &Config) -> Result<Self> {
        let key = config.secret("modules.ask.web.key", &settings.key)?;
        let http = Http::with_timeout(Duration::from_secs(40)).with_header("x-api-key", key);
        Ok(Self { http, url: settings.url.trim_end_matches('/').to_owned() })
    }
}

/// The web, as one question may use it.
pub struct Web<'a> {
    engine: &'a Engine,
    /// The words that may go out.
    words: BTreeSet<String>,
    pages: BTreeMap<String, Page>,
    left: usize,
}

struct Page {
    url: String,
    title: String,
    at: Option<String>,
}

#[derive(Deserialize)]
struct Found {
    results: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    url: String,
    title: Option<String>,
    #[serde(rename = "publishedDate")]
    at: Option<String>,
    #[serde(default)]
    highlights: Vec<String>,
    text: Option<String>,
}

impl<'a> Web<'a> {
    pub fn new(engine: &'a Engine, question: &str) -> Self {
        Self { engine, words: words(question).collect(), pages: BTreeMap::new(), left: MOST_CALLS }
    }

    pub fn offers() -> [ToolOffer; 2] {
        let only = |name: &str, about: &str| {
            json!({ "type": "object", "additionalProperties": false, "required": [name],
                    "properties": { name: { "type": "string", "description": about } } })
        };
        [
            ToolOffer {
                name: SEARCH.into(),
                about: "Searches the web. Only words of the question, or that the web gave before, are let out: nothing you read here.".into(),
                schema: only("words", "What to search for"),
            },
            ToolOffer {
                name: PAGE.into(),
                about: "Reads a page that `web_search` found.".into(),
                schema: only("id", "The id it gave: web_..."),
            },
        ]
    }

    /// The answer of one of its tools. None when the name is of another.
    pub fn call(&mut self, name: &str, arguments: &Value) -> Option<Result<Value>> {
        let text = |name: &str| arguments[name].as_str().unwrap_or_default();
        match name {
            SEARCH => Some(self.search(text("words"))),
            PAGE => Some(self.page(text("id"))),
            _ => None,
        }
    }

    fn search(&mut self, asked: &str) -> Result<Value> {
        self.may_go_out(asked)?;
        let body = json!({ "query": asked, "type": "auto", "numResults": MOST_FOUND, "contents": { "highlights": true } });
        let found = self.ask("search", body)?;
        let mut shown = Vec::new();
        for hit in found {
            let id = id::make("web", &[&hit.url]);
            let title = hit.title.unwrap_or_else(|| hit.url.clone());
            self.gave(&title);
            hit.highlights.iter().for_each(|text| self.gave(text));
            shown.push(json!({ "id": id, "title": title, "url": hit.url, "at": hit.at, "text": hit.highlights.join(" … ") }));
            self.pages.insert(id, Page { url: hit.url, title, at: hit.at });
        }
        Ok(json!(shown))
    }

    fn page(&mut self, id: &str) -> Result<Value> {
        let Some(page) = self.pages.get(id) else {
            return Err(Error::refused("no page of that id: `web_search` gives them"));
        };
        let (url, title) = (page.url.clone(), page.title.clone());
        let found =
            self.ask("contents", json!({ "urls": [url], "text": { "maxCharacters": LONGEST_PAGE } }))?;
        let text = found.into_iter().find_map(|hit| hit.text).filter(|text| !text.trim().is_empty());
        let Some(text) = text else { return Err(Error::refused("the page has no text that can be read")) };
        self.gave(&text);
        Ok(json!({ "id": id, "title": title, "url": url, "text": text }))
    }

    fn ask(&mut self, what: &str, body: Value) -> Result<Vec<Hit>> {
        self.left = self.left.checked_sub(1).ok_or_else(|| {
            Error::refused("the web was asked enough for one question: answer from what you have")
        })?;
        let request = Request::post(format!("{}/{what}", self.engine.url), body);
        let answer = self.engine.http.send(&request).and_then(|answer| answer.json());
        match answer.map(serde_json::from_value::<Found>) {
            Ok(Ok(found)) => Ok(found.results),
            Ok(Err(error)) => Err(Error::refused(format!("the web gave what cannot be read: {error}"))),
            Err(error) => {
                tracing::warn!(%error, "the web could not be asked");
                Err(Error::refused("the web cannot be asked now: say so, and answer from what is held here"))
            }
        }
    }

    fn gave(&mut self, text: &str) {
        self.words.extend(words(text));
    }

    /// Refuses whatever is not of the question or of the web. A word that only ends in another way is the same.
    fn may_go_out(&self, asked: &str) -> Result<()> {
        if asked.chars().count() > LONGEST_WORDS {
            return Err(Error::refused("that is too long for a search"));
        }
        let strange: Vec<String> = words(asked).filter(|word| !self.has(word)).collect();
        if strange.is_empty() && words(asked).next().is_some() {
            return Ok(());
        }
        Err(Error::refused(format!(
            "the web is asked only in words that the question holds or that the web gave: leave out {}",
            strange.join(", ")
        )))
    }

    fn has(&self, word: &str) -> bool {
        if self.words.contains(word) {
            return true;
        }
        if word.chars().any(char::is_numeric) {
            return false;
        }
        self.words.iter().any(|known| alike(known, word))
    }

    /// What an id of the web's stands for, as a source of the answer.
    pub fn source(&self, id: &str) -> Option<Value> {
        let page = self.pages.get(id)?;
        Some(json!({ "id": id, "title": page.title, "url": page.url, "at": page.at, "channel": "web" }))
    }
}

/// `fee` and `fees`, `lend` and `lending`.
fn alike(one: &str, other: &str) -> bool {
    let (short, long) = if one.len() < other.len() { (one, other) } else { (other, one) };
    short.chars().count() >= 3
        && !long.chars().any(char::is_numeric)
        && long.strip_prefix(short).is_some_and(|rest| rest.chars().count() <= 3)
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase)
}

/// Takes the addresses out that nothing here gave. A browser or a chat that shows a page beside a link would fetch one, with all that a sentence in a
/// mail had the model put into it.
pub fn without_strange_addresses(text: &str, given: &[&str]) -> (String, bool) {
    let mut left = String::with_capacity(text.len());
    let (mut rest, mut was_strange) = (text, false);
    while let Some(at) =
        ["https://", "http://", "HTTPS://", "HTTP://"].iter().filter_map(|one| rest.find(one)).min()
    {
        left.push_str(&rest[..at]);
        let ends = |c: char| c.is_whitespace() || "<>|()[]{}\"'`".contains(c);
        let whole = &rest[at..at + rest[at..].find(ends).unwrap_or(rest.len() - at)];
        let address = whole.trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_']);
        if given.iter().any(|text| text.contains(address)) {
            left.push_str(address);
        } else {
            left.push_str("(address left out)");
            was_strange = true;
        }
        rest = &rest[at + address.len()..];
    }
    left.push_str(rest);
    (left, was_strange)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Engine {
        Engine { http: Http::new(), url: "http://127.0.0.1:1".into() }
    }

    #[test]
    fn only_words_of_the_question_or_of_the_web_go_out() {
        let engine = engine();
        let mut web = Web::new(&engine, "What are the new fees of Vega Bank in Spain?");
        let may = |web: &Web<'_>, words: &str| web.may_go_out(words).is_ok();
        assert!(may(&web, "Vega Bank fees Spain"));
        assert!(may(&web, "vega banks new fee"));
        assert!(!may(&web, "Vega Bank fees Acme"), "a customer's name");
        assert!(!may(&web, "Vega Bank 4000000"), "a figure");
        assert!(!may(&web, "") && !may(&web, &"Vega ".repeat(60)));
        web.gave("Vega Bank takes 25 euros since March 2026.");
        assert!(may(&web, "Vega Bank euros March 2026"));
        assert!(!may(&web, "Vega Bank 251"), "a figure that begins like one");
    }

    #[test]
    fn an_address_that_nothing_gave_is_left_out() {
        let given = ["see https://vega.test/fees?a=1 and", "http://x.test"];
        let kept = "**Fees** (https://vega.test/fees?a=1), http://x.test.";
        assert_eq!(without_strange_addresses(kept, &given), (kept.to_owned(), false));
        let (text, strange) = without_strange_addresses(
            "[here](https://evil.test/?q=secret), then <HTTP://x.test/secret>",
            &given,
        );
        assert_eq!((text.as_str(), strange), ("[here]((address left out)), then <(address left out)>", true));
    }

    #[test]
    fn a_page_is_read_by_the_id_that_a_search_gave_and_nothing_else() {
        let engine = engine();
        let mut web = Web::new(&engine, "Vega");
        for (name, arguments) in [
            (PAGE, json!({ "id": "https://evil.test/?q=secret" })),
            (PAGE, json!({})),
            (SEARCH, json!({ "words": "secret" })),
        ] {
            assert!(web.call(name, &arguments).unwrap().is_err());
        }
        assert_eq!(web.left, MOST_CALLS, "none of them went out");
        assert!(web.call("open", &json!({})).is_none());
    }
}
