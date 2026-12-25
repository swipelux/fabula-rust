//! The page for people: one box that takes a name, words or a question.
//!
//! These files hold nothing of the company, so a browser gets them without a key. All they show they ask of the tools, with the key of
//! whoever reads, as any other client does. They come as they are written here: no build, nothing from another server.

use fabula_core::registry::WebFile;
use fabula_core::{Manifest, Module, Registry, Result, Setup};
use serde::Deserialize;

const FILES: &[WebFile] = &[
    WebFile { path: "/", kind: "text/html; charset=utf-8", text: include_str!("page.html") },
    WebFile { path: "/page.css", kind: "text/css; charset=utf-8", text: include_str!("page.css") },
    WebFile { path: "/page.js", kind: "text/javascript; charset=utf-8", text: include_str!("page.js") },
    WebFile { path: "/words.js", kind: "text/javascript; charset=utf-8", text: include_str!("words.js") },
];

/// It has none. A word here is a mistake.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {}

pub struct Web;

impl Module for Web {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "web",
            about: "A page in the browser for people: the companies you talk with, and one box for a name, words or a question",
            // It shows what the tools that are on give. As it is on by default, to need one would stop whoever turns that off.
            needs: &[],
            default_on: true,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let Settings {} = setup.settings()?;
        for file in FILES {
            registry.web_file(*file);
        }
        Ok(())
    }
}
