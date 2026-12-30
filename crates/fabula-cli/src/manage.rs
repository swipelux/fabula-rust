use std::path::Path;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use fabula_core::model::{Ask, Message};
use fabula_core::protocol::Check;
use fabula_core::status::Status;
use fabula_core::{Brain, Config, Module, Who, identity, keys, make_key, module_states, revoke_keys};
use fabula_testkit::conformance;

#[derive(Subcommand)]
pub enum Key {
    /// Make a key for a person or an agent of the config. It is shown once.
    Add { who: String },
    /// Who has a key, and since when.
    List,
    /// Take back every key of a name.
    Revoke { who: String },
}

const FIRST: &str = include_str!("first.toml");

pub fn init(path: &Path, name: &str, email: &str) -> Result<()> {
    if path.exists() {
        bail!("{} is there already", path.display());
    }
    let Some((person, domain)) = email.split_once('@') else { bail!("`{email}` is no mail address") };
    let person: String = person
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
        .collect();
    let quoted = |text: &str| serde_json::to_string(text);
    let text = FIRST
        .replace("{name}", &quoted(name)?)
        .replace("{domain}", &quoted(&domain.to_lowercase())?)
        .replace("{person}", &person)
        .replace("{email}", &quoted(&email.to_lowercase())?);
    // What is written must be readable: an odd name must not make a config that does not start.
    Config::parse(&text, path.parent().unwrap_or(Path::new(".")))?;
    std::fs::write(path, text)?;
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")).join("notes"))?;
    println!("Wrote {}, and made the folder `notes`, which it reads.", path.display());
    println!("Next: put a few .md files in `notes`, then `fabula collect` and `fabula search <words>`.");
    println!("In the browser: `fabula key add {person}`, then `fabula run`.");
    Ok(())
}

pub fn modules(config: &Config, modules: &[Box<dyn Module>]) -> Result<()> {
    for state in module_states(config, modules)? {
        let needs = if state.needs.is_empty() {
            String::new()
        } else {
            format!(" (needs {})", state.needs.join(", "))
        };
        println!("{} {:<11} {}{needs}", if state.on { "on " } else { "off" }, state.id, state.about);
    }
    println!("\nTurn one on or off under [modules]: `tasks = true`.");
    Ok(())
}

pub fn adapters(modules: &[Box<dyn Module>], kind: Option<&str>) -> Result<()> {
    let kinds: Vec<_> = modules.iter().flat_map(|module| module.adapters()).collect();
    let Some(kind) = kind else {
        for one in kinds {
            let info = one.info();
            println!("{:<8} {}", info.kind, info.summary);
        }
        println!(
            "{:<8} Any program that speaks the protocol: config = {{ command = [\"python3\", \"x.py\"] }}",
            "process"
        );
        return Ok(());
    };
    let Some(info) = kinds.iter().map(|one| one.info()).find(|info| info.kind == kind) else {
        bail!("no adapter `{kind}`")
    };
    println!(
        "{}: {}\n\nconfig:\n{}",
        info.title,
        info.summary,
        serde_json::to_string_pretty(&info.config_schema)?
    );
    for secret in &info.secrets {
        println!(
            "\nsecret `{}`{}: {}",
            secret.name,
            if secret.required { "" } else { " (optional)" },
            secret.help
        );
    }
    Ok(())
}

pub fn tools(brain: &Brain) -> Result<()> {
    for tool in &brain.registry.tools {
        println!("{:<9} {}{}", tool.name, tool.about, if tool.writes { " (writes)" } else { "" });
        println!(
            "          {}",
            tool.arguments["properties"]
                .as_object()
                .map(|p| p.keys().map(|k| format!("--{k}")).collect::<Vec<_>>().join(" "))
                .unwrap_or_default()
        );
    }
    Ok(())
}

fn show(checks: &[Check]) -> bool {
    for check in checks {
        println!("  {} {}", if check.ok { "ok  " } else { "FAIL" }, check.what);
        if let Some(fix) = &check.fix {
            println!("       {fix}");
        }
    }
    checks.iter().all(|check| check.ok)
}

pub fn check(brain: &Brain, source: Option<&str>, models: bool) -> Result<bool> {
    let mut well = true;
    let sources =
        brain.config.sources.iter().filter(|(name, held)| source.map_or(held.enabled, |only| *name == only));
    for (name, held) in sources {
        println!("source {name} ({})", held.adapter);
        well &= show(&brain.check_source(name));
        if held.audience.is_none() && brain.config.visibility.rules.is_empty() {
            println!(
                "  note: no audience and no rule, so all of it is held and nobody reads it; add `audience = \"everyone\"`"
            );
        }
    }
    for model in brain.models.iter() {
        println!("model {} ({}), may read {}", model.name, model.identity(), model.may_read().join(", "));
        if models {
            let ask = Ask {
                system: "Answer with one word.".into(),
                messages: vec![Message::User("Say yes.".into())],
                most_tokens: 1_000,
                ..Ask::default()
            };
            let tried = match model.ask(&ask, "check", None) {
                Ok(_) => Check::ok("it answers"),
                Err(error) => Check::failed("ask it", error.to_string()),
            };
            well &= show(&[tried]);
        }
    }
    println!("{}", if well { "All well." } else { "Something needs you; see FAIL above." });
    Ok(well)
}

/// False when something needs a person.
pub fn status(brain: &Brain) -> Result<bool> {
    let status = Status::of(brain)?;
    if status.troubles.is_empty() {
        println!("All well. {} items held.", status.items);
    } else {
        let (count, need) =
            (status.troubles.len(), if status.troubles.len() == 1 { "thing needs" } else { "things need" });
        println!("{count} {need} you:");
        for trouble in &status.troubles {
            println!("  - {}", trouble.what);
            if let Some(detail) = &trouble.detail {
                println!("    {detail}");
            }
            println!("    {}", trouble.fix);
        }
    }
    println!("\nsources");
    for source in &status.sources {
        let last = source.last_ok_at.as_deref().unwrap_or("never");
        let off = if source.enabled { "" } else { " (off)" };
        println!("  {:<16} {:>7} items, last read well {last}{off}", source.name, source.items);
        source.errors.iter().for_each(|error| println!("    {error}"));
    }
    println!("\nsteps");
    status.steps.iter().for_each(|(step, state, count)| println!("  {step:<10} {state:<8} {count:>7}"));
    if !status.not_shown.is_empty() {
        println!("\nnot shown to anyone");
        status.not_shown.iter().for_each(|(why, count)| println!("  {count:>7} {why}"));
    }
    if !status.jobs.is_empty() {
        println!("\njobs");
        for (name, at, said) in &status.jobs {
            println!("  {name:<10} {} {said}", at.as_deref().unwrap_or("never well"));
        }
    }
    if !status.models.is_empty() {
        println!("\nmodels today");
        for (name, calls, input, output, errors) in &status.models {
            let most = brain.config.models.get(name).map(|model| i64::from(model.calls_per_day));
            let of = most.map(|most| format!(" of {most}")).unwrap_or_default();
            println!("  {name:<10} {calls}{of} calls, {input} tokens in, {output} out, {errors} errors");
            if most.is_some_and(|most| *calls >= most) {
                println!(
                    "             what is left for it waits until midnight UTC, or until you raise its `calls_per_day` and start again"
                );
            }
        }
    }
    Ok(status.troubles.is_empty())
}

pub fn retry(brain: &Brain, step: &str) -> Result<()> {
    println!("{} items of {step} wait again", brain.engine().retry(step)?);
    Ok(())
}

pub fn rerun(brain: &Brain, step: &str, yes: bool) -> Result<()> {
    let Some(found) = brain.registry.steps.iter().find(|one| one.name() == step) else {
        let known = brain.registry.steps.iter().map(|one| one.name()).collect::<Vec<_>>().join(", ");
        bail!("no step `{step}`; there are {known}");
    };
    if yes {
        println!("{} items wait again", brain.engine().rerun(&**found)?);
    } else {
        let count = brain.engine().outdated(&**found)?;
        println!("{count} items were done by an older version. `fabula rerun {step} --yes` does them again.");
    }
    Ok(())
}

pub fn key(brain: &Brain, key: &Key) -> Result<()> {
    match key {
        Key::Add { who } => {
            let who = Who::named(&brain.config, who)?;
            let key = brain.store.write(|tx| make_key(tx, &brain.store.clock, &who))?;
            eprintln!(
                "The key of {}. It is not shown again; whoever has it reads what they may read.",
                who.name
            );
            println!("{key}");
            eprintln!(
                "If {} is new in fabula.toml and Fabula runs, start it again first: it reads the file at its start.",
                who.name
            );
        }
        Key::List => {
            let keys = brain.store.read(keys)?;
            if keys.is_empty() {
                println!("Nobody has a key yet. `fabula key add <name>` makes one.");
            }
            keys.iter().for_each(|(who, made_at)| println!("{who:<16} made {made_at}"));
        }
        Key::Revoke { who } => {
            println!("{} keys of {who} taken back", brain.store.write(|tx| revoke_keys(tx, who))?);
        }
    }
    Ok(())
}

pub fn test_adapter(brain: &Brain, source: &str) -> Result<bool> {
    brain.adapter(source)?;
    let mut failed = None;
    let mut problems = conformance::problems(&mut || {
        brain.adapter(source).unwrap_or_else(|error| {
            failed = Some(error.to_string());
            Box::new(fabula_testkit::Script::default())
        })
    });
    if let Some(error) = failed {
        bail!("the adapter could not be started a second time: {error}");
    }
    if let Err(error) = brain.starts_to_parse(source) {
        problems.push(format!(
            "`start` failed without secrets, which is how it is started to `normalize`: {error}"
        ));
    }
    problems.iter().for_each(|problem| println!("- {problem}"));
    println!(
        "{}",
        if problems.is_empty() { "It keeps the contract." } else { "It does not keep the contract yet." }
    );
    Ok(problems.is_empty())
}

pub fn backup_key(public: &Path) -> Result<()> {
    if public.exists() {
        bail!("{} is there already: copies may have been made with its key", public.display());
    }
    let (secret, key) = fabula_modules::backup::new_key();
    std::fs::write(public, format!("{key}\n"))?;
    eprintln!("Wrote the public key to {}. In fabula.toml:\n", public.display());
    eprintln!("[modules.backup]\nkey = \"file:{}\"\n", public.display());
    eprintln!(
        "Below is the secret key. Keep it in a password manager, not on this machine alone: without it no copy opens."
    );
    println!("{secret}");
    Ok(())
}

pub fn restore(file: &Path, key: &Path, to: Option<&Path>) -> Result<()> {
    let (items, revisions) = fabula_modules::backup::restore(file, key, to)?;
    match to {
        Some(to) => println!("Restored to {}: {items} items, {revisions} revisions.", to.display()),
        None => println!("The copy is whole: {items} items, {revisions} revisions. Give --to to restore it."),
    }
    Ok(())
}

/// Joins two records or tells them apart, on a person's word. It stands until a person says otherwise.
pub fn one_or_two(brain: &Brain, a: &str, b: &str, who: Option<&str>, one: bool) -> Result<bool> {
    let who = crate::ask::who(brain, who)?;
    let record = |given: &str| -> Result<String> {
        let found = brain.store.read(|db| {
            if given.contains(':') { identity::by_written_key(db, given) } else { identity::by_id(db, given) }
        })?;
        found.with_context(|| format!("no record is known as `{given}`"))
    };
    let (a, b) = (record(a)?, record(b)?);
    let (config, clock) = (&brain.config, &brain.store.clock);
    brain.store.write(|tx| {
        if one {
            let link = identity::Link { rule: "said so", by: &who.name, item: None };
            identity::join(tx, config, clock, &a, &b, &link).map(|_| ())
        } else {
            identity::part(tx, config, clock, &a, &b, &who.name)
        }
    })?;
    println!("{a} and {b} are {}.", if one { "one" } else { "two" });
    Ok(true)
}
