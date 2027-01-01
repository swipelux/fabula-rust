//! The built-in adapters. A source of the config turns one on by naming it.

#[cfg(feature = "calendar")]
mod calendar;
mod folder;
mod github;
#[cfg(feature = "google")]
mod google;
mod http;
#[cfg(feature = "mail")]
mod mail;
mod recipe;
pub(crate) mod shape;
mod slack;
mod sql;
mod talk;
mod telegram;
mod token;
mod web;

use fabula_core::registry::AdapterKind;
use fabula_core::{Manifest, Module, Registry, Result, Setup};

pub struct Sources;

impl Module for Sources {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "sources",
            about: "The built-in adapters: mail, calendars, chat, code, files, databases and any JSON API",
            needs: &[],
            default_on: true,
        }
    }

    fn adapters(&self) -> Vec<Box<dyn AdapterKind>> {
        kinds()
    }

    fn install(&self, _: &Setup<'_>, _: &mut Registry) -> Result<()> {
        Ok(())
    }
}

/// Every built-in adapter, for whoever lists them.
pub fn kinds() -> Vec<Box<dyn AdapterKind>> {
    vec![
        Box::new(folder::Folder),
        Box::new(github::Github),
        #[cfg(feature = "mail")]
        Box::new(mail::gmail::Gmail),
        #[cfg(feature = "calendar")]
        Box::new(calendar::google::GoogleCalendar),
        Box::new(http::Http),
        #[cfg(feature = "calendar")]
        Box::new(calendar::ics::Ics),
        #[cfg(feature = "mail")]
        Box::new(mail::imap::Imap),
        Box::new(slack::Slack),
        Box::new(sql::Sql),
        Box::new(telegram::Telegram),
        Box::new(web::Web),
    ]
}
