//! Fabula's kernel.
//!
//! It keeps what adapters give, takes each item through its steps, decides who may read it and answers readers. It knows no
//! source, no question and no page: modules bring those, through the [`Registry`].

mod brain;
mod clock;
mod error;
mod names;
mod parse;
mod who;
mod workshop;

pub mod audience;
pub mod claim;
pub mod collect;
pub mod config;
pub mod document;
pub mod evidence;
pub mod http;
pub mod id;
pub mod identity;
pub mod mask;
pub mod model;
pub mod process;
pub mod reader;
pub mod registry;
pub mod sorted;
pub mod status;
pub mod steps;
pub mod store;

pub use brain::{Brain, ModuleState, module_states};
pub use clock::{Clock, stamp};
pub use collect::Stop;
pub use config::Config;
pub use error::{Error, Result};
pub use fabula_protocol as protocol;
pub use reader::{Reader, View};
pub use registry::{Answer, Asking, Manifest, Module, Registry, Setup, Tool};
pub use rusqlite;
pub use steps::{Done, ItemRef, Step};
pub use store::Store;
pub use who::{SIGNED_IN, Who, by_key, end_key, keys, make_key, make_session, revoke_all_keys, revoke_keys};
