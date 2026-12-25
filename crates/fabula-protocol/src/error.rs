use serde::{Deserialize, Serialize};

/// What went wrong, in the only terms the host acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorClass {
    /// The key is missing, wrong, expired or lacks a right. A person must act; the host does not retry.
    Auth,
    /// The config names something that is not there. A person must act; the host does not retry.
    Config,
    /// The system asked us to slow down. The host waits.
    RateLimited,
    /// A timeout, a dropped connection, a 5xx. The host tries again.
    Transient,
    /// This will fail the same way next time, for a reason that is not the key or the config.
    Permanent,
    /// The host asked the adapter to stop. Not a failure.
    Stopped,
}

/// An error of a whole operation. A single item that failed is an [`crate::ItemFailure`] instead.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[error("{message}")]
pub struct AdapterError {
    pub class: ErrorClass,
    /// For a person. Never a secret, and never the text of an item.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

impl AdapterError {
    pub fn new(class: ErrorClass, message: impl Into<String>) -> Self {
        Self { class, message: message.into(), retry_after_seconds: None }
    }

    pub fn auth(message: impl Into<String>) -> Self {
        Self::new(ErrorClass::Auth, message)
    }

    pub fn config(message: impl Into<String>) -> Self {
        Self::new(ErrorClass::Config, message)
    }

    pub fn transient(message: impl Into<String>) -> Self {
        Self::new(ErrorClass::Transient, message)
    }

    pub fn permanent(message: impl Into<String>) -> Self {
        Self::new(ErrorClass::Permanent, message)
    }

    pub fn stopped() -> Self {
        Self::new(ErrorClass::Stopped, "stopped by the host")
    }

    pub fn is_stopped(&self) -> bool {
        self.class == ErrorClass::Stopped
    }
}
