use anyhow::{Result, anyhow, bail};
use fabula_core::{Brain, Who};
use serde_json::{Map, Value};

/// Who asks on the command line: `--as`, else the only person there is.
pub fn who(brain: &Brain, name: Option<&str>) -> Result<Who> {
    let people = &brain.config.people;
    let name = match (name, people.len()) {
        (Some(name), _) => name.to_owned(),
        (None, 1) => people.keys().next().cloned().unwrap_or_default(),
        (None, 0) => bail!("the config has no person; add [people.<name>] with an email"),
        (None, _) => {
            let names = people.keys().cloned().collect::<Vec<_>>().join(", ");
            bail!("say who asks: --as <name>, or set FABULA_AS. There are {names}");
        }
    };
    Ok(Who::named(&brain.config, &name)?)
}

/// Calls a tool as it is written on a command line: `search big telescope --channel call --limit 5`.
pub fn ask(brain: &Brain, words: &[String]) -> Result<()> {
    let (name, words) = words.split_first().ok_or_else(|| anyhow!("name a tool"))?;
    let known = || brain.registry.tools.iter().map(|tool| tool.name).collect::<Vec<_>>().join(", ");
    let tool = brain
        .tool(name)
        .ok_or_else(|| anyhow!("no command and no tool `{name}`; the tools are {}", known()))?;
    let (named, arguments) = arguments(name, &tool.arguments, words)?;
    let from_environment = std::env::var("FABULA_AS").ok();
    let who = who(brain, named.as_deref().or(from_environment.as_deref()))?;
    let answer = brain.call(&who, name, arguments)?;
    print(answer.notes.iter().map(String::as_str), &answer.result)
}

/// The notes come first: they say what the answer leaves out.
pub fn print<'a>(notes: impl Iterator<Item = &'a str>, result: &Value) -> Result<()> {
    for note in notes {
        println!("note: {note}");
    }
    println!("{}", serde_json::to_string_pretty(result)?);
    Ok(())
}

/// Tells of a tool and what it takes.
pub fn show(name: &Value, about: &Value, arguments: &Value, writes: bool) {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    println!("{:<9} {}{}", text(name), text(about), if writes { " (writes)" } else { "" });
    let flags =
        arguments["properties"].as_object().map(|p| p.keys().map(|k| format!("--{k}")).collect::<Vec<_>>());
    println!("          {}", flags.unwrap_or_default().join(" "));
}

/// Words with no flag are the tool's first required argument. Gives whom to ask as, too.
pub fn arguments(tool: &str, schema: &Value, words: &[String]) -> Result<(Option<String>, Value)> {
    let properties = schema["properties"].as_object().cloned().unwrap_or_default();
    let mut arguments = Map::new();
    let mut who = None;
    let mut plain = Vec::new();
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let Some(flag) = word.strip_prefix("--") else {
            plain.push(word.as_str());
            continue;
        };
        let (flag, joined) =
            flag.split_once('=').map_or((flag, None), |(flag, value)| (flag, Some(value.to_owned())));
        if flag == "as" {
            who = joined.or_else(|| words.next().cloned());
            continue;
        }
        let Some(property) = properties.get(flag) else {
            if ["at", "key-file", "config"].contains(&flag) {
                bail!("--{flag} goes before the tool: fabula --{flag} … {tool}");
            }
            let known = properties.keys().map(|name| format!("--{name}")).collect::<Vec<_>>().join(", ");
            bail!("{tool} takes {known}, not --{flag}");
        };
        let is_switch = property["type"] == "boolean" && joined.is_none();
        let value =
            if is_switch { Some("true".to_owned()) } else { joined.or_else(|| words.next().cloned()) };
        let value = value.ok_or_else(|| anyhow!("--{flag} needs a value"))?;
        set(&mut arguments, flag, property, &value)?;
    }
    if !plain.is_empty() {
        let first = schema["required"][0].as_str().or_else(|| properties.keys().next().map(String::as_str));
        let first = first.ok_or_else(|| anyhow!("{tool} takes no words"))?;
        set(&mut arguments, first, &properties[first], &plain.join(" "))?;
    }
    Ok((who, Value::Object(arguments)))
}

/// A list grows with each time its flag is given.
fn set(arguments: &mut Map<String, Value>, name: &str, property: &Value, text: &str) -> Result<()> {
    let value = match property["type"].as_str() {
        Some("integer" | "boolean") => serde_json::from_str(text)
            .map_err(|_| anyhow!("--{name} takes a {}, not `{text}`", property["type"]))?,
        Some("array") => {
            let list = arguments.entry(name).or_insert_with(|| Value::Array(Vec::new()));
            if let Some(list) = list.as_array_mut() {
                list.push(text.into());
            }
            return Ok(());
        }
        _ => Value::from(text),
    };
    arguments.insert(name.to_owned(), value);
    Ok(())
}
