use fabula_protocol::AdapterError;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The config is wrong. Says where, and what to write.
    #[error("{at}: {what}")]
    Config { at: String, what: String },
    /// Said to a reader as it stands: what was asked cannot be answered, and what to ask instead.
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Adapter(#[from] AdapterError),
    #[error("the database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Broken(String),
}

impl Error {
    /// What is said of an error that is ours.
    pub const OURS: &str = "this lookup did not complete, which says nothing about what is held; try again";

    /// What whoever asked may be told. Only a refusal is said as it stands: any other error may hold what they may not read, so it
    /// goes to the log.
    pub fn told(&self) -> &str {
        if let Self::Refused(words) = self { words } else { Self::OURS }
    }

    pub fn config(at: impl Into<String>, what: impl Into<String>) -> Self {
        Self::Config { at: at.into(), what: what.into() }
    }

    pub fn refused(what: impl Into<String>) -> Self {
        Self::Refused(what.into())
    }

    pub fn broken(what: impl Into<String>) -> Self {
        Self::Broken(what.into())
    }
}
