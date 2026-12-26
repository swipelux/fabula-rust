//! GitHub: issues and pull requests with their comments, and the Markdown files of a repository.

use std::collections::BTreeMap;

use fabula_core::http::{Http, Request};
use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, DocumentKind, GoneBy, Key, Mode,
    Out, Party, PartyKind, RawItem, ReadRequest, Readers, SecretSpec, Segment, Stream,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use serde::Deserialize;
use serde_json::{Value, json};

use super::http::next_link;
use super::shape::{date, text_at};

const PAGE: usize = 100;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    repos: Vec<String>,
    #[serde(default = "yes")]
    issues: bool,
    #[serde(default = "yes")]
    files: bool,
    #[serde(default = "address")]
    url: String,
}

const fn yes() -> bool {
    true
}

fn address() -> String {
    "https://api.github.com".into()
}

pub struct Github;

impl AdapterKind for Github {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "github".into(),
            title: "GitHub".into(),
            summary: "Issues and pull requests with their comments, and the Markdown files of each repository.".into(),
            document_version: 1,
            config_schema: json!({
                "type": "object", "required": ["repos"], "additionalProperties": false,
                "properties": {
                    "repos": { "type": "array", "items": { "type": "string" }, "description": "owner/name" },
                    "issues": { "type": "boolean", "default": true },
                    "files": { "type": "boolean", "default": true, "description": "Markdown files of the default branch" },
                    "url": { "type": "string", "default": address(), "description": "For GitHub Enterprise" }
                }
            }),
            secrets: vec![SecretSpec {
                name: "token".into(),
                help: "A fine-grained token with read access to Issues, Pull requests and Contents. Public repositories need \
                       none, but are read slowly without."
                    .into(),
                required: false,
            }],
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        let config: Config = source.config()?;
        let mut http = source
            .http
            .clone()
            .with_header("accept", "application/vnd.github+json")
            .with_header("x-github-api-version", "2022-11-28");
        if let Some(token) = source.secrets.get("token") {
            http = http.with_header("authorization", format!("Bearer {token}"));
        }
        Ok(Box::new(Reader { config, http }))
    }
}

struct Reader {
    config: Config,
    http: Http,
}

impl Reader {
    fn url(&self, repo: &str, rest: &str) -> String {
        format!("{}/repos/{repo}/{rest}", self.config.url.trim_end_matches('/'))
    }

    fn get(&self, request: &Request) -> Result<(Value, Option<String>), AdapterError> {
        let answer = self.http.send(request)?;
        if answer.is_missing() {
            // GitHub says "not found" for a repository the token may not see.
            return Err(AdapterError::auth(
                "GitHub answered 404: no such repository, or the token may not read it",
            ));
        }
        Ok((answer.json()?, answer.header("link").and_then(next_link)))
    }

    fn issues(&self, repo: &str, ask: &ReadRequest, out: &mut dyn Out) -> Result<(), AdapterError> {
        let mut first = Request::get(self.url(repo, "issues"))
            .query("state", "all")
            .query("sort", "updated")
            .query("direction", "asc")
            .query("per_page", PAGE);
        if let Some(since) = ask.cursor.as_ref().and_then(Value::as_str) {
            first = first.query("since", since);
        }
        let mut next = Some(first);
        while let Some(request) = next {
            let (page, more) = self.get(&request)?;
            let issues =
                page.as_array().ok_or_else(|| AdapterError::permanent("the list of issues is no list"))?;
            let mut newest = None;
            for issue in issues {
                newest = text_at(issue, "updated_at").or(newest);
                out.item(self.thread(repo, issue)?)?;
            }
            // Oldest change first, so all that changed before this was given.
            if let Some(newest) = newest {
                out.checkpoint(json!(newest))?;
            }
            next = more.map(|address| request.at(&address)).transpose()?;
        }
        Ok(())
    }

    fn thread(&self, repo: &str, issue: &Value) -> Result<RawItem, AdapterError> {
        let number =
            issue["number"].as_i64().ok_or_else(|| AdapterError::permanent("an issue has no number"))?;
        let mut comments = Vec::new();
        if issue["comments"].as_i64().unwrap_or_default() > 0 {
            let first =
                Request::get(self.url(repo, &format!("issues/{number}/comments"))).query("per_page", PAGE);
            let mut next = Some(first);
            while let Some(request) = next {
                let (page, more) = self.get(&request)?;
                comments.extend(page.as_array().cloned().unwrap_or_default());
                next = more.map(|address| request.at(&address)).transpose()?;
            }
        }
        // How many people pressed a thumb is no news about the thread.
        let mut issue = issue.clone();
        for one in std::iter::once(&mut issue).chain(&mut comments) {
            one.as_object_mut().and_then(|one| one.remove("reactions"));
        }
        Ok(RawItem {
            id: format!("{repo}#{number}"),
            changed_at: date(&issue["updated_at"]),
            body: Body::Json(json!({ "issue": issue, "comments": comments })),
            readers: Readers::AsConfigured,
        })
    }

    /// The cursor is every file's hash: what differs is fetched, and what is no longer there is gone.
    fn files(&self, repo: &str, ask: &ReadRequest, out: &mut dyn Out) -> Result<(), AdapterError> {
        let held: BTreeMap<String, String> = match &ask.cursor {
            Some(cursor) => serde_json::from_value(cursor.clone()).unwrap_or_default(),
            None => BTreeMap::new(),
        };
        let (about, _) = self.get(&Request::get(self.url(repo, "").trim_end_matches('/')))?;
        let branch = text_at(&about, "default_branch").unwrap_or_else(|| "main".into());
        let answer = self
            .http
            .send(&Request::get(self.url(repo, &format!("git/trees/{branch}"))).query("recursive", 1))?;
        if answer.is_missing() {
            return Ok(()); // An empty repository has no tree.
        }
        let tree = answer.json()?;
        if tree["truncated"] == true {
            return Err(AdapterError::permanent("the repository has more files than GitHub lists at once"));
        }
        let files = tree["tree"].as_array().into_iter().flatten().filter(|file| file["type"] == "blob");
        let files = files.filter_map(|file| Some((text_at(file, "path")?, text_at(file, "sha")?)));
        let now: BTreeMap<String, String> =
            files.filter(|(path, _)| path.to_lowercase().ends_with(".md")).collect();
        for (path, sha) in &now {
            if held.get(path) == Some(sha) {
                continue;
            }
            let raw = self.http.clone().with_header("accept", "application/vnd.github.raw+json");
            let text = raw.send(&Request::get(self.url(repo, &format!("git/blobs/{sha}"))))?;
            let url = format!("{}/blob/{branch}/{path}", text_at(&about, "html_url").unwrap_or_default());
            out.item(RawItem {
                id: format!("{repo}/{path}"),
                body: Body::Json(json!({ "path": path, "repo": repo, "url": url, "text": text.text })),
                changed_at: None,
                readers: Readers::AsConfigured,
            })?;
        }
        for path in held.keys().filter(|path| !now.contains_key(*path)) {
            out.gone(&format!("{repo}/{path}"), GoneBy::Lookup)?;
        }
        out.checkpoint(json!(now))
    }
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let repos = self.config.repos.iter().map(|repo| {
            let what = format!("read {repo}");
            match self.get(&Request::get(self.url(repo, "").trim_end_matches('/'))) {
                Ok(_) => Check::ok(what),
                Err(error) => Check::failed(what, error.message),
            }
        });
        Ok(repos.collect())
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        let kinds = [("issues", self.config.issues), ("files", self.config.files)];
        let kinds: Vec<&str> = kinds.into_iter().filter(|(_, on)| *on).map(|(kind, _)| kind).collect();
        // A rule may name the repository, or one of the two.
        let named = |repo: &String| -> Vec<Stream> {
            let of = |kind: &&str| Stream {
                name: format!("{repo} {kind}"),
                title: Some(repo.clone()),
                changes: true,
                closed: false,
            };
            kinds.iter().map(of).collect()
        };
        Ok(self.config.repos.iter().flat_map(named).collect())
    }

    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        match ask.stream.split_once(' ') {
            Some((repo, "issues")) => self.issues(repo, ask, out)?,
            Some((repo, "files")) => self.files(repo, ask, out)?,
            _ => return Err(AdapterError::config(format!("no stream `{}`", ask.stream))),
        }
        Ok(Coverage { everything: ask.mode == Mode::Full })
    }

    fn normalize(&mut self, stream: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let raw: Value =
            serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))?;
        Ok(if stream.ends_with(" files") { file(&raw) } else { thread(&raw) })
    }
}

fn file(raw: &Value) -> Document {
    let text = text_at(raw, "text").unwrap_or_default().replace("\r\n", "\n");
    let heading = text.lines().find_map(|line| line.strip_prefix("# ")).map(|line| line.trim().to_owned());
    let segments = text.split("\n\n").map(str::trim).filter(|part| !part.is_empty()).map(Segment::body);
    Document {
        channel: "doc".into(),
        title: heading.or_else(|| text_at(raw, "path")),
        url: text_at(raw, "url"),
        segments: segments.collect(),
        fields: ["repo", "path"]
            .iter()
            .filter_map(|name| Some(((*name).into(), text_at(raw, name)?.into())))
            .collect(),
        ..Document::default()
    }
}

fn thread(raw: &Value) -> Document {
    let issue = &raw["issue"];
    let mut document = Document {
        kind: DocumentKind::Conversation,
        channel: "issue".into(),
        title: text_at(issue, "title"),
        url: text_at(issue, "html_url"),
        at: date(&issue["created_at"]),
        ..Document::default()
    };
    let labels: Vec<Value> =
        issue["labels"].as_array().into_iter().flatten().map(|label| label["name"].clone()).collect();
    document.fields = [
        ("number".to_owned(), issue["number"].clone()),
        ("state".to_owned(), issue["state"].clone()),
        ("pull_request".to_owned(), issue["pull_request"].is_object().into()),
        ("labels".to_owned(), labels.into()),
    ]
    .into();
    for one in std::iter::once(issue).chain(raw["comments"].as_array().into_iter().flatten()) {
        let speaker = author(&one["user"], &mut document.parties);
        if let Some(text) = text_at(one, "body") {
            let segment = Segment { speaker, at: date(&one["created_at"]), ..Segment::body(text) };
            document.segments.push(segment);
        }
    }
    document
}

fn author(user: &Value, parties: &mut Vec<Party>) -> Option<usize> {
    let login = text_at(user, "login")?;
    let key = Key::new("github", login.to_lowercase());
    if let Some(place) = parties.iter().position(|party| party.keys.contains(&key)) {
        return Some(place);
    }
    let kind = if user["type"] == "Bot" { PartyKind::Bot } else { PartyKind::Person };
    let role = Some(if parties.is_empty() { "author" } else { "commenter" }.to_owned());
    parties.push(Party { kind, name: Some(login), keys: vec![key], role, organisation: None });
    Some(parties.len() - 1)
}
