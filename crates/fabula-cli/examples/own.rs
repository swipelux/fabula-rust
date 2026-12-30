//! A `fabula` with a module of its own beside the built-in ones: which companies nobody has talked with for a while.
//!
//! Try it in a folder with a config: `cargo run -p fabula-cli --example own -- quiet --days 30`.

use fabula_core::registry::{Answer, Asking, Tool};
use fabula_core::{Error, Manifest, Module, Registry, Result, Setup, stamp};
use jiff::SignedDuration;
use serde::Deserialize;
use serde_json::json;

fn main() -> std::process::ExitCode {
    fabula_cli::main(&modules())
}

/// The built-in modules and ours. Leave one out, or put another in its place, by the id in its manifest.
pub fn modules() -> Vec<Box<dyn Module>> {
    let mut modules = fabula_modules::all();
    modules.push(Box::new(Quiet));
    modules
}

struct Quiet;

/// What `quiet = { days = 60 }` may say under [modules].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default = "a_month")]
    days: u32,
}

const fn a_month() -> u32 {
    30
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    days: Option<u32>,
}

impl Module for Quiet {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "quiet",
            about: "Which companies nobody has talked with for a while; the tool quiet",
            needs: &["lookup"],
            default_on: false,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let usual = setup.settings::<Settings>()?.days;
        registry.tool(Tool::new(
            "quiet",
            "The companies nobody has talked with for a while, the one that went quiet last first.",
            json!({ "type": "object", "additionalProperties": false, "properties": {
                "days": { "type": "integer", "default": usual, "description": "For how long" }
            } }),
            move |asking: &Asking<'_>, ask: Ask| quiet(asking, ask.days.unwrap_or(usual)),
        ));
        Ok(())
    }
}

/// `asking.reader` shows only what whoever asks may see, whatever is asked of it.
fn quiet(asking: &Asking<'_>, days: u32) -> Result<Answer> {
    let since = asking.brain.store.clock.now().checked_sub(SignedDuration::from_hours(24 * i64::from(days)));
    let since = since.map_err(|_| Error::refused("that is longer than time goes back"))?;
    let sql = "select id, name, last_at from entities where kind = 'organisation' and last_at < ?1 order by last_at desc";
    let found = asking.reader.query(sql, &[&stamp(since)], 100)?;
    let answer = Answer::of(json!(found.rows));
    Ok(if found.more { answer.note("only the first 100; there are more") } else { answer })
}
