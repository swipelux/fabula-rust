# fabula-rust

An open-source company brain in Rust. Read [docs/design.md](docs/design.md) before changing the kernel and
[CONTRIBUTING.md](CONTRIBUTING.md) before any change.

- `fabula-core` knows no source, no question and no page. What is particular to a source or a feature is a module.
- Nothing of any real company belongs in this repository: no names, rules, schemas or screenshots. That holds for issues and pull requests.
- `cargo test --workspace` takes seconds once built. Run it, clippy with `-D warnings`, and `scripts/break_it.py` after a change of
  the kernel.
- After a change of the page run `node --test crates/fabula-modules/src/web/words.test.js`, then `cargo build -p fabula-cli` and
  `node --test scripts/page/test.mjs`, which drives a real Chrome. `PICTURES=folder` keeps a picture of each step: look at them.
- Adapters must pass `fabula_testkit::conformance`. Say what was tried against a real system and what only against a stand-in.
- A list of table changes (`schema_2.sql`, a module's `TABLES`) only grows once it is on `main`: a database that has them does not run
  them again.
