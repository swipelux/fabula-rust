//! Who answers when a module asks a model.

#[cfg(feature = "anthropic")]
mod anthropic;
mod openai;

use std::sync::Arc;

use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, config};
use serde::de::DeserializeOwned;

pub struct Providers;

impl Module for Providers {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "providers",
            about: "Model providers: anthropic, and openai for every service that speaks its API, local ones too",
            needs: &[],
            default_on: true,
        }
    }

    fn install(&self, _: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        registry.provider("openai", Arc::new(|model, key| Ok(Arc::new(openai::OpenAi::new(model, key)?))));
        #[cfg(feature = "anthropic")]
        registry.provider(
            "anthropic",
            Arc::new(|model, key| Ok(Arc::new(anthropic::Anthropic::new(model, key)?))),
        );
        Ok(())
    }
}

/// A provider's own settings, from `options`.
fn options<T: DeserializeOwned>(model: &config::Model) -> Result<T> {
    let options = serde_json::to_value(&model.options)?;
    serde_json::from_value(options).map_err(|error| Error::config("models.*.options", error.to_string()))
}
