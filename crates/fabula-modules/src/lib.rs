//! Fabula's built-in modules. Each is on or off by the config, and none knows of another.

pub mod sources;

mod alerts;
#[cfg(feature = "chat")]
mod answers;
mod ask;
#[cfg(feature = "backup")]
pub mod backup;
mod brief;
mod changes;
mod command;
mod conflicts;
pub mod files;
mod glossary;
mod joins;
mod labels;
mod lookup;
mod meetings;
#[cfg(feature = "net")]
mod net;
mod outcomes;
mod pack;
mod pages;
mod providers;
mod reading;
mod search;
mod slack;
mod snapshot;
mod sorting;
mod stages;
mod statements;
mod tasks;
mod waiting;
mod web;

use fabula_core::Module;

/// Every module of this build, in the order they are set up.
pub fn all() -> Vec<Box<dyn Module>> {
    vec![
        Box::new(providers::Providers),
        Box::new(sources::Sources),
        Box::new(labels::Labels),
        Box::new(lookup::Lookup),
        Box::new(glossary::Glossary),
        Box::new(search::Search),
        Box::new(meetings::Meetings),
        Box::new(waiting::Waiting),
        Box::new(statements::Statements),
        Box::new(joins::Joins),
        Box::new(tasks::Tasks),
        Box::new(sorting::Sorting),
        Box::new(reading::Reading),
        Box::new(outcomes::Outcomes),
        Box::new(pages::Pages),
        Box::new(stages::Stages),
        Box::new(conflicts::Conflicts),
        Box::new(snapshot::Snapshots),
        Box::new(changes::Changes),
        Box::new(brief::Briefs),
        Box::new(alerts::Alerts),
        #[cfg(feature = "backup")]
        Box::new(backup::Backups),
        #[cfg(feature = "chat")]
        Box::new(answers::SlackAnswers),
        Box::new(ask::Asks),
        Box::new(web::Web),
    ]
}
