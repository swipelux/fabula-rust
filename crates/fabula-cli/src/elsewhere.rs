//! The tools of a Fabula that runs elsewhere: on another computer, or in another account of this one. It needs an address and a key, and
//! neither a config nor the database.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;
use fabula_core::http::{Http, Request, Response};
use serde_json::Value;

use crate::ask;

/// An answer may be worked out by a model that looks things up first.
const PATIENCE: Duration = Duration::from_secs(300);

#[derive(Args)]
pub struct Elsewhere {
    /// Ask the tools of a Fabula that runs elsewhere: https://brain.acme.example.
    #[arg(long, global = true, env = "FABULA_AT", value_name = "ADDRESS")]
    pub at: Option<String>,
    /// The file with your key there, from `fabula key add`. ~/.config/fabula/key unless you say.
    #[arg(long, global = true, env = "FABULA_KEY_FILE", value_name = "FILE")]
    key_file: Option<PathBuf>,
}

/// Another Fabula, and who asks it.
pub struct Desk {
    at: String,
    key_file: PathBuf,
    key: String,
    http: Http,
}

impl Elsewhere {
    pub fn desk(&self) -> Result<Option<Desk>> {
        let Some(at) = self.at.as_deref().map(str::trim).filter(|at| !at.is_empty()) else { return Ok(None) };
        let home = || std::env::home_dir().filter(|home| !home.as_os_str().is_empty());
        let usual = || Some(home()?.join(".config/fabula/key"));
        let key_file = self.key_file.clone().or_else(usual);
        let key_file = key_file.ok_or_else(|| anyhow!("say where your key is: --key-file"))?;
        let key = fs::read_to_string(&key_file).with_context(|| {
            format!("your key cannot be read from {}; `fabula key add` makes one there", key_file.display())
        })?;
        let at = at.trim_end_matches('/').to_owned();
        Ok(Some(Desk { at, key: key.trim().to_owned(), key_file, http: Http::with_timeout(PATIENCE) }))
    }
}

impl Desk {
    pub fn tools(&self) -> Result<()> {
        for tool in self.known()? {
            ask::show(&tool["name"], &tool["about"], &tool["arguments"], tool["writes"] == true);
        }
        Ok(())
    }

    /// Calls a tool as it is written on a command line, and prints its answer as it would be printed there.
    pub fn ask(&self, words: &[String]) -> Result<()> {
        let (name, words) = words.split_first().ok_or_else(|| anyhow!("name a tool"))?;
        let known = self.known()?;
        let found = known.iter().find(|tool| tool["name"] == **name);
        let tool = found.ok_or_else(|| {
            let names: Vec<_> = known.iter().filter_map(|tool| tool["name"].as_str()).collect();
            anyhow!("no tool `{name}` at {}; the tools are {}", self.at, names.join(", "))
        })?;
        let (who, arguments) = ask::arguments(name, &tool["arguments"], words)?;
        if who.is_some() {
            bail!("the key in {} says who asks; leave out --as", self.key_file.display());
        }
        // Once: what it keeps must not be kept twice.
        let answer = self.answer(&Request::post(format!("{}/tools/{name}", self.at), arguments))?;
        let notes = answer["notes"].as_array().into_iter().flatten();
        ask::print(notes.filter_map(Value::as_str), &answer["result"])
    }

    fn known(&self) -> Result<Vec<Value>> {
        let known = self.answer(&Request::get(format!("{}/tools", self.at)))?;
        known.as_array().cloned().ok_or_else(|| self.is_no_fabula())
    }

    fn answer(&self, request: &Request) -> Result<Value> {
        let request = request.clone().header("authorization", format!("Bearer {}", self.key));
        let answer = self.http.once(&request).with_context(|| format!("{} does not answer", self.at))?;
        let said = |answer: &Response| answer.json().map_err(|_| self.is_no_fabula());
        match answer.status {
            200 => said(&answer),
            401 => bail!("{} does not know the key in {}", self.at, self.key_file.display()),
            _ => match said(&answer)?["error"].as_str() {
                Some(error) => bail!("{error}"),
                None => Err(self.is_no_fabula()),
            },
        }
    }

    fn is_no_fabula(&self) -> anyhow::Error {
        anyhow!("{} is no Fabula: it answers something else", self.at)
    }
}
