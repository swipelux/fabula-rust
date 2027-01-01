//! The registry's tools over MCP and HTTP. This crate adds no rule of its own: it finds out who asks, and hands the call to the
//! brain.

mod http;
mod mcp;
mod sign_in;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use fabula_core::{Brain, Error, Who};
use serde_json::Value;
use tokio::sync::Semaphore;

pub use http::serve;
pub use mcp::serve_stdio;

/// Calls answered at the same time. More would only make each of them slower.
const AT_ONCE: usize = 16;
/// Of these, for one person or agent. Whoever asks for more waits for their own answers and not for those of others.
const FOR_ONE: usize = 4;

/// Hands calls to the brain, each on a thread of its own as the database answers no faster than it can.
#[derive(Clone)]
struct Desk {
    brain: Arc<Brain>,
    places: Arc<Semaphore>,
    /// The places of each who asked. There are as many as people and agents in the config.
    theirs: Arc<Mutex<HashMap<String, Arc<Semaphore>>>>,
    sign_in: sign_in::Shared,
}

/// Why a call has no answer.
enum NoAnswer {
    /// To be told as it stands.
    Refused(String),
    /// Ours. The words go to the log, as they may hold what the caller may not read.
    Broken,
}

impl NoAnswer {
    fn words(&self) -> &str {
        match self {
            Self::Refused(words) => words,
            Self::Broken => Error::OURS,
        }
    }
}

impl Desk {
    fn new(brain: Arc<Brain>) -> Self {
        Self {
            brain,
            places: Arc::new(Semaphore::new(AT_ONCE)),
            theirs: Arc::default(),
            sign_in: Arc::default(),
        }
    }

    fn places_of(&self, who: &str) -> Arc<Semaphore> {
        let mut theirs = self.theirs.lock().unwrap_or_else(PoisonError::into_inner);
        theirs.entry(who.to_owned()).or_insert_with(|| Arc::new(Semaphore::new(FOR_ONE))).clone()
    }

    async fn call(&self, who: Who, tool: String, arguments: Value) -> Result<Value, NoAnswer> {
        // Their own first, so that who waits for that holds no place of the others.
        let Ok(own) = self.places_of(&who.name).acquire_owned().await else { return Err(NoAnswer::Broken) };
        let Ok(place) = self.places.clone().acquire_owned().await else { return Err(NoAnswer::Broken) };
        let brain = self.brain.clone();
        let name = tool.clone();
        let done = tokio::task::spawn_blocking(move || {
            let _places = (own, place);
            brain.call(&who, &tool, arguments)
        });
        match done.await {
            Ok(Ok(answer)) => Ok(answer.to_json()),
            Ok(Err(Error::Refused(words))) => Err(NoAnswer::Refused(words)),
            Ok(Err(error)) => {
                tracing::error!(tool = name, %error, "a call failed");
                Err(NoAnswer::Broken)
            }
            Err(error) => {
                tracing::error!(tool = name, %error, "a call ended early");
                Err(NoAnswer::Broken)
            }
        }
    }
}
