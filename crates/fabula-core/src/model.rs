//! Asking a model: one interface over the providers, a daily budget, and a record of every call.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Instant;

use jiff::SignedDuration;
use rusqlite::params;
use serde_json::Value;

use crate::{Error, Result, Store, audience, clock, config};

/// Who a message is from.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    User(String),
    /// The model's own earlier answer. `kept` is what the provider needs back unchanged, such as its reasoning.
    Model {
        text: String,
        calls: Vec<ToolCall>,
        kept: Value,
    },
    /// What a tool answered.
    Tool {
        call: String,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// A tool the model may call.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolOffer {
    pub name: String,
    pub about: String,
    pub schema: Value,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub system: String,
    pub messages: Vec<Message>,
    /// JSON Schema the answer must have. The caller still checks what comes back.
    pub schema: Option<Value>,
    pub tools: Vec<ToolOffer>,
    pub most_tokens: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub text: String,
    pub calls: Vec<ToolCall>,
    /// For [`Message::Model`], when the talk goes on.
    pub kept: Value,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    /// The model stopped because it ran out of tokens: the text is not whole.
    pub cut: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    /// Down, busy or out of allowance: not the fault of what was asked.
    #[error("the model cannot be reached: {0}")]
    Down(String),
    /// What was to be sent was hidden while the call waited for its turn. Nothing was sent.
    #[error("the text may no longer be sent")]
    NoLonger,
    /// Today's calls are used up.
    #[error("today's {0} calls are used up")]
    Spent(u32),
    #[error("the model refused the request: {0}")]
    Refused(String),
}

/// A provider's client.
pub trait ModelClient: Send + Sync {
    fn ask(&self, ask: &Ask) -> Result<Reply, ModelError>;
}

/// Makes a client from a config entry. A module registers one per provider name.
pub type Provider = Arc<dyn Fn(&config::Model, Option<String>) -> Result<Arc<dyn ModelClient>> + Send + Sync>;

/// A model of the config, ready to be asked.
pub struct Model {
    pub name: String,
    settings: config::Model,
    client: Arc<dyn ModelClient>,
    store: Arc<Store>,
    busy: Mutex<usize>,
    freed: Condvar,
}

impl Model {
    /// What a step names in `made_with`: another model reads otherwise.
    pub fn identity(&self) -> String {
        format!("{}/{}", self.settings.provider, self.settings.model)
    }

    /// The audiences whose text may be sent to it.
    pub fn may_read(&self) -> &[String] {
        &self.settings.audiences
    }

    /// Whether text of this audience may be sent to it.
    pub fn may_read_audience(&self, name: &str) -> bool {
        let name = if audience::is_list(name) { audience::LISTS } else { name };
        self.may_read().iter().any(|one| one == name)
    }

    /// Asks, within the day's budget and the number of calls at once. `purpose` and `item` say in the record what it was for.
    pub fn ask(&self, ask: &Ask, purpose: &str, item: Option<&str>) -> Result<Reply, ModelError> {
        self.ask_if(ask, purpose, item, || true)
    }

    /// The same, but looks once more whether it still may: as the very last thing, as a call can wait long for its turn.
    pub fn ask_if(
        &self,
        ask: &Ask,
        purpose: &str,
        item: Option<&str>,
        still: impl FnOnce() -> bool,
    ) -> Result<Reply, ModelError> {
        self.within_budget()?;
        let _place = self.place();
        if !still() {
            return Err(ModelError::NoLonger);
        }
        let started = Instant::now();
        let reply = self.client.ask(ask);
        self.record(&reply, purpose, item, started.elapsed().as_secs_f64())
            .map_err(|error| ModelError::Down(format!("the call could not be recorded: {error}")))?;
        reply
    }

    fn within_budget(&self) -> Result<(), ModelError> {
        let today = &clock::stamp(self.store.clock.now())[..10];
        let calls = self.store.read(|db| {
            Ok(db.query_row(
                "select count(*) from model_call where model = ?1 and at >= ?2",
                [&*self.name, today],
                |row| row.get::<_, u32>(0),
            )?)
        });
        let calls = calls.map_err(|error| ModelError::Down(error.to_string()))?;
        if calls >= self.settings.calls_per_day {
            Err(ModelError::Spent(self.settings.calls_per_day))
        } else {
            Ok(())
        }
    }

    fn place(&self) -> Place<'_> {
        let mut busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        while *busy >= self.settings.at_once.max(1) {
            busy = self.freed.wait(busy).unwrap_or_else(PoisonError::into_inner);
        }
        *busy += 1;
        Place(self)
    }

    fn record(
        &self,
        reply: &Result<Reply, ModelError>,
        purpose: &str,
        item: Option<&str>,
        seconds: f64,
    ) -> Result<()> {
        let tokens =
            reply.as_ref().ok().map(|reply| (reply.input_tokens, reply.output_tokens)).unwrap_or_default();
        let error = reply.as_ref().err().map(ToString::to_string);
        self.store.write(|tx| {
            tx.execute(
                "insert into model_call (model, purpose, item_id, at, seconds, input_tokens, output_tokens, error)
                 values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![self.name, purpose, item, self.store.clock.stamp(), seconds, tokens.0, tokens.1, error],
            )?;
            Ok(())
        })
    }
}

/// One of the calls at once. Given back when dropped.
struct Place<'a>(&'a Model);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.0.freed.notify_one();
    }
}

/// How long work waits after a model could not answer.
pub fn wait_after(error: &ModelError) -> Option<SignedDuration> {
    match error {
        ModelError::Down(_) => Some(SignedDuration::from_mins(5)),
        ModelError::Spent(_) => Some(SignedDuration::from_hours(1)),
        ModelError::Refused(_) | ModelError::NoLonger => None,
    }
}

/// The models of the config.
#[derive(Clone, Default)]
pub struct Models(BTreeMap<String, Arc<Model>>);

impl Models {
    pub(crate) fn build(
        store: &Arc<Store>,
        config: &config::Config,
        providers: &BTreeMap<String, Provider>,
    ) -> Result<Self> {
        let mut models = BTreeMap::new();
        for (name, settings) in &config.models {
            let at = format!("models.{name}");
            let provider = providers.get(&settings.provider).ok_or_else(|| {
                let known: Vec<_> = providers.keys().cloned().collect();
                Error::config(
                    format!("{at}.provider"),
                    format!("no provider `{}`; there are {known:?}", settings.provider),
                )
            })?;
            let key =
                settings.key.as_ref().map(|key| config.secret(&format!("{at}.key"), key)).transpose()?;
            let model = Model {
                name: name.clone(),
                settings: settings.clone(),
                client: provider(settings, key)?,
                store: store.clone(),
                busy: Mutex::default(),
                freed: Condvar::new(),
            };
            models.insert(name.clone(), Arc::new(model));
        }
        Ok(Self(models))
    }

    /// The model a module's setting names.
    pub fn named(&self, at: &str, name: &str) -> Result<Arc<Model>> {
        self.0.get(name).cloned().ok_or_else(|| {
            Error::config(
                at,
                format!("needs the model `{name}`; add [models.{name}] with a provider and a model"),
            )
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<Model>> {
        self.0.values()
    }
}
