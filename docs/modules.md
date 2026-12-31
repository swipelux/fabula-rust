# Modules of your own

Most of what is particular to a company needs no code: [packs](packs.md) hold its questions, ladder and measures, [recipes](recipes.md)
and [programs](adapter-protocol.md) read its systems. What is left, such as a tool that knows your prices, is a module. It lives in a
repository of your own, and `fabula` is built with it.

```toml
# Cargo.toml
[package]
name = "acme-fabula"
edition = "2024"

[[bin]]
name = "fabula"
path = "src/main.rs"

[dependencies]
fabula-cli = { git = "https://github.com/swipelux/fabula-rust", tag = "v0.3.0" }
fabula-core = { git = "https://github.com/swipelux/fabula-rust", tag = "v0.3.0" }
fabula-modules = { git = "https://github.com/swipelux/fabula-rust", tag = "v0.3.0" }
```

```rust
// src/main.rs
fn main() -> std::process::ExitCode {
    let mut modules = fabula_modules::all();
    modules.push(Box::new(quiet::Quiet));
    fabula_cli::main(&modules)
}
```

It is the same program with one more module: `fabula modules` lists it, and `[modules] quiet = true` turns it on.
[examples/own.rs](../crates/fabula-cli/examples/own.rs) is a whole one, with a tool and a setting.

A module puts what it gives into the registry. The built-in ones do nothing else, so each of them is an example:

| To give | Call | Look at |
|---|---|---|
| A tool, for agents, people and the command line | `registry.tool` | `lookup/companies.rs` |
| Tables, and views of them for readers | `registry.tables`, `registry.view` | `snapshot.rs` |
| Work on each item | `registry.step` | `reading/mod.rs` |
| Work at a pace | `registry.job` | `alerts.rs` |
| A line more wherever a company is shown | `registry.facet` | `stages.rs` |
| A part of the brief of these days | `registry.section` | `waiting.rs` |
| An adapter | the method `adapters` | `sources/mod.rs` |

- **Who may see what:** ask through `asking.reader`, and a tool shows nobody more than they may see. A view of your own tables says who may see a
  row with `{shown i}`, `{mine t.audience_id}` or `{backed c.id}`.
- **Tables:** the list in `registry.tables` only grows. A database that has the first change does not run it again.
- **To leave out or replace a built-in module,** take it out of the list by the id in its manifest. An adapter with the name of a built-in one takes its
  place.
- **Name one version** of Fabula, as above, and move to the next when you like. Before 1.0 what a module calls may change with a minor version; the
  [changelog](../CHANGELOG.md) says so.
