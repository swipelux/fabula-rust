//! Fabula's built-in modules. Each is on or off by the config, and none knows of another.

pub mod sources;

mod alerts;
#[cfg(feature = "chat")]
mod answers;
mod ask;
#[cfg(feature = "backup")]
pub mod backup;
pub mod board;
mod command;
mod conflicts;
mod labels;
mod lookup;
mod meetings;
#[cfg(feature = "net")]
mod net;
mod pack;
mod pages;
mod providers;
mod reading;
mod search;
mod slack;
mod snapshot;
mod stages;
mod statements;
mod tasks;
mod web;

use fabula_core::Module;

/// Every module of this build, in the order they are set up.
pub fn all() -> Vec<Box<dyn Module>> {
    vec![
        Box::new(providers::Providers),
        Box::new(sources::Sources),
        Box::new(labels::Labels),
        Box::new(lookup::Lookup),
        Box::new(search::Search),
        Box::new(meetings::Meetings),
        Box::new(statements::Statements),
        Box::new(tasks::Tasks),
        Box::new(board::Board),
        Box::new(reading::Reading),
        Box::new(pages::Pages),
        Box::new(stages::Stages),
        Box::new(conflicts::Conflicts),
        Box::new(snapshot::Snapshots),
        Box::new(alerts::Alerts),
        #[cfg(feature = "backup")]
        Box::new(backup::Backups),
        #[cfg(feature = "chat")]
        Box::new(answers::SlackAnswers),
        Box::new(ask::Asks),
        Box::new(web::Web),
    ]
}
