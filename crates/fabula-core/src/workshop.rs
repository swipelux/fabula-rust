//! Makes a source's adapter, built in or a program of its own.

use std::collections::BTreeMap;
use std::sync::Arc;

use fabula_protocol::{Adapter, AdapterInfo};

use crate::http::Http;
use crate::process::ProcessAdapter;
use crate::registry::{AdapterKind, SourceSetup};
use crate::{Config, Error, Result, config};

/// The adapter that starts a program: `adapter = "process"`, `config = { command = [...], config = {...} }`.
pub(crate) const PROCESS: &str = "process";

#[derive(Clone)]
pub struct Workshop {
    config: Arc<Config>,
    kinds: BTreeMap<String, Arc<dyn AdapterKind>>,
}

impl Workshop {
    pub(crate) const fn new(config: Arc<Config>, kinds: BTreeMap<String, Arc<dyn AdapterKind>>) -> Self {
        Self { config, kinds }
    }

    pub fn source(&self, name: &str) -> Result<&config::Source> {
        self.config
            .sources
            .get(name)
            .ok_or_else(|| Error::refused(format!("the config has no source `{name}`")))
    }

    /// Whether the source's adapter is a program, which must be started to be asked anything.
    pub fn is_program(&self, name: &str) -> bool {
        self.config.sources.get(name).is_some_and(|source| source.adapter == PROCESS)
    }

    /// Finds what is wrong with a source's config that can be told without starting anything.
    pub(crate) fn check(&self) -> Result<()> {
        for (name, source) in &self.config.sources {
            if source.adapter == PROCESS {
                command(name, source)?;
            } else {
                self.kind(name, source)?;
            }
        }
        Ok(())
    }

    pub fn info(&self, name: &str) -> Result<AdapterInfo> {
        let source = self.source(name)?;
        if source.adapter == PROCESS {
            return Ok(ProcessAdapter::info(&command(name, source)?, &self.config.root)?);
        }
        Ok(self.kind(name, source)?.info())
    }

    fn kind(&self, name: &str, source: &config::Source) -> Result<&Arc<dyn AdapterKind>> {
        self.kinds.get(&source.adapter).ok_or_else(|| {
            let known: Vec<&str> = self.kinds.keys().map(String::as_str).chain([PROCESS]).collect();
            let what = format!("no adapter `{}`; there are {}", source.adapter, known.join(", "));
            Error::config(format!("sources.{name}.adapter"), what)
        })
    }

    /// An adapter that can read its source.
    pub fn with_secrets(&self, name: &str) -> Result<Box<dyn Adapter>> {
        let secrets = self.source(name)?.secrets.iter().map(|(key, reference)| {
            Ok((key.clone(), self.config.secret(&format!("sources.{name}.secrets.{key}"), reference)?))
        });
        self.build(name, secrets.collect::<Result<_>>()?)
    }

    /// One that can only parse what is stored, which needs no secret.
    pub fn without_secrets(&self, name: &str) -> Result<Box<dyn Adapter>> {
        self.build(name, BTreeMap::new())
    }

    fn build(&self, name: &str, secrets: BTreeMap<String, String>) -> Result<Box<dyn Adapter>> {
        let source = self.source(name)?;
        if source.adapter == PROCESS {
            let settings = source.config.get("config").cloned().unwrap_or_default();
            let program = command(name, source)?;
            return Ok(Box::new(ProcessAdapter::start(&program, &self.config.root, settings, secrets)?));
        }
        let setup = SourceSetup {
            name: name.to_owned(),
            config: source.config.clone(),
            secrets,
            http: Http::new(),
            root: self.config.root.clone(),
        };
        Ok(self.kind(name, source)?.build(setup)?)
    }
}

fn command(name: &str, source: &config::Source) -> Result<Vec<String>> {
    let command = source.config.get("command").cloned().unwrap_or_default();
    serde_json::from_value(command).map_err(|_| {
        let what = "write the program and its arguments: [\"python3\", \"x.py\"]";
        Error::config(format!("sources.{name}.config.command"), what)
    })
}
