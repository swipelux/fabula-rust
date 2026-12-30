//! A database of the company's own: each query is a stream, each row an item.

use std::collections::BTreeMap;

use fabula_core::protocol::{
    Adapter, AdapterError, AdapterInfo, Body, Check, Coverage, Document, Out, RawItem, ReadRequest, Readers,
    SecretSpec, Stream,
};
use fabula_core::registry::{AdapterKind, SourceSetup};
use fabula_core::rusqlite::{self, OpenFlags, types::ValueRef};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::shape::{Shape, fill};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    /// A SQLite file, from the config's own folder. For Postgres, the secret `url` instead.
    file: Option<std::path::PathBuf>,
    streams: Vec<Query>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    name: String,
    /// One SELECT. Name the columns: `select *` brings new ones, personal data among them, without a word.
    query: String,
    /// A template of the item's id.
    #[serde(default = "id")]
    id: String,
    document: Shape,
}

fn id() -> String {
    "{id}".into()
}

pub struct Sql;

impl AdapterKind for Sql {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            kind: "sql".into(),
            title: "SQL database".into(),
            summary: "Rows of your own database (Postgres or SQLite), by the queries you write. Each row is an item with its \
                      history."
                .into(),
            document_version: 1,
            config_schema: json!({
                "type": "object", "required": ["streams"], "additionalProperties": false,
                "properties": {
                    "file": { "type": "string", "description": "A SQLite file. For Postgres, give the secret `url`" },
                    "streams": { "type": "array", "items": {
                        "type": "object", "required": ["name", "query", "document"],
                        "properties": {
                            "name": { "type": "string" },
                            "query": { "type": "string", "description": "One SELECT" },
                            "id": { "type": "string", "default": "{id}" },
                            "document": { "type": "object", "description": "See docs/recipes.md" }
                        }
                    } }
                }
            }),
            secrets: vec![SecretSpec {
                name: "url".into(),
                help: "postgres://user:password@host/database, of a user that may only read the tables your queries name.".into(),
                required: false,
            }],
        }
    }

    fn build(&self, source: SourceSetup) -> Result<Box<dyn Adapter>, AdapterError> {
        let config: Config = source.config()?;
        let place = match (&config.file, source.secrets.get("url")) {
            (Some(file), _) => Place::File(source.root.join(file)),
            (None, Some(url)) => Place::Server(url.clone()),
            (None, None) => Place::Nowhere,
        };
        Ok(Box::new(Reader { config, place }))
    }

    fn shapes(&self, source: &SourceSetup) -> Result<String, AdapterError> {
        Ok(json!(super::shape::documents(&source.config["streams"])).to_string())
    }
}

enum Place {
    File(std::path::PathBuf),
    Server(String),
    Nowhere,
}

struct Reader {
    config: Config,
    place: Place,
}

impl Reader {
    fn stream(&self, name: &str) -> Result<&Query, AdapterError> {
        let found = self.config.streams.iter().find(|query| query.name == name);
        found.ok_or_else(|| AdapterError::config(format!("no stream `{name}`")))
    }

    fn rows(&self, query: &str, most: Option<usize>) -> Result<Vec<Value>, AdapterError> {
        match &self.place {
            Place::File(path) => sqlite(path, query, most),
            Place::Server(url) => postgres(url, query, most),
            Place::Nowhere => Err(AdapterError::config("give `file`, or the secret `url`")),
        }
    }
}

fn sqlite(path: &std::path::Path, query: &str, most: Option<usize>) -> Result<Vec<Value>, AdapterError> {
    let wrong = |error: rusqlite::Error| AdapterError::config(error.to_string());
    let database =
        rusqlite::Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(wrong)?;
    let mut statement = database.prepare(query).map_err(wrong)?;
    let columns: Vec<String> = statement.column_names().map(ToOwned::to_owned).collect();
    let rows = statement.query_map([], |row| {
        let cells = columns.iter().enumerate().map(|(place, name)| {
            let value = match row.get_ref(place)? {
                ValueRef::Integer(number) => number.into(),
                ValueRef::Real(number) => number.into(),
                ValueRef::Text(text) => String::from_utf8_lossy(text).into(),
                ValueRef::Null | ValueRef::Blob(_) => Value::Null,
            };
            Ok((name.clone(), value))
        });
        Ok(Value::Object(cells.collect::<rusqlite::Result<Map<_, _>>>()?))
    });
    rows.map_err(wrong)?.take(most.unwrap_or(usize::MAX)).collect::<rusqlite::Result<_>>().map_err(wrong)
}

/// Rows come as JSON made by Postgres itself, so every type it has comes through.
#[cfg(feature = "postgres")]
fn postgres(url: &str, query: &str, most: Option<usize>) -> Result<Vec<Value>, AdapterError> {
    use fabula_core::protocol::ErrorClass;

    let failed = |error: &::postgres::Error| match error.as_db_error() {
        // What the database says of a query names tables and columns, never the address or its password.
        Some(told) if told.code().code().starts_with("28") => AdapterError::auth(told.message()),
        Some(told) => AdapterError::config(told.message()),
        None => AdapterError::new(ErrorClass::Transient, "the database did not answer"),
    };
    let tls = tokio_postgres_rustls::MakeRustlsConnect::new(crate::net::tls()?);
    let mut client = ::postgres::Client::connect(url, tls).map_err(|error| failed(&error))?;
    let mut reading = client.build_transaction().read_only(true).start().map_err(|error| failed(&error))?;
    let limit = most.map(|most| format!(" limit {most}")).unwrap_or_default();
    let query = query.trim().trim_end_matches(';');
    let sql = format!("select to_jsonb(one)::text from (\n{query}\n) one{limit}");
    let rows = reading.query(&sql, &[]).map_err(|error| failed(&error))?;
    rows.iter()
        .map(|row| {
            let text: String = row.try_get(0).map_err(|error| failed(&error))?;
            serde_json::from_str(&text).map_err(|error| AdapterError::permanent(error.to_string()))
        })
        .collect()
}

#[cfg(not(feature = "postgres"))]
fn postgres(_: &str, _: &str, _: Option<usize>) -> Result<Vec<Value>, AdapterError> {
    Err(AdapterError::config("this Fabula was built without Postgres"))
}

impl Adapter for Reader {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError> {
        let checks = self.config.streams.iter().map(|stream| {
            let what = format!("run the query of {}", stream.name);
            match self.rows(&stream.query, Some(1)) {
                Ok(_) => Check::ok(what),
                Err(error) => Check::failed(what, error.message),
            }
        });
        Ok(checks.collect())
    }

    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError> {
        Ok(self
            .config
            .streams
            .iter()
            .map(|query| Stream { name: query.name.clone(), title: None, changes: false, closed: false })
            .collect())
    }

    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError> {
        let stream = self.stream(&ask.stream)?;
        let mut seen: BTreeMap<String, ()> = BTreeMap::new();
        for row in self.rows(&stream.query, None)? {
            let id = fill(&stream.id, &row).ok_or_else(|| {
                AdapterError::config(format!("a row has nothing at `id = \"{}\"`", stream.id))
            })?;
            if seen.insert(id.clone(), ()).is_some() {
                return Err(AdapterError::config(format!("two rows of {} have the id {id}", stream.name)));
            }
            out.item(RawItem {
                id,
                body: Body::Json(row),
                changed_at: None,
                readers: Readers::AsConfigured,
            })?;
        }
        Ok(Coverage { everything: true })
    }

    fn normalize(&mut self, stream: &str, _: &str, raw: &[u8]) -> Result<Document, AdapterError> {
        let row = serde_json::from_slice(raw).map_err(|error| AdapterError::permanent(error.to_string()))?;
        self.stream(stream)?.document.document(&row)
    }
}
