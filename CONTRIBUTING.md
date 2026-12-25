# Contributing

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all

# After a change of the page. The second drives the Chrome you have installed.
node --test crates/fabula-modules/src/web/words.test.js
cargo build -p fabula-cli && node --test scripts/page/test.mjs
```

- **A new source** is a recipe if its API lists JSON, else a program or an adapter: see [the contract](docs/adapter-protocol.md). It
  must pass `fabula test-adapter`. Test it against a stand-in (`fabula_testkit::FakeApi`), and say in the pull request whether you
  also ran it against the real system.
- **A new feature** is a module in `crates/fabula-modules`. It puts what it gives into the registry, is off unless it costs nothing
  and shows nothing new, and never imports another module.
- **A new view** says who may see a row with `{shown i}`, `{backed c.id}` or `{mine t.audience_id}`.
- **A change of search or reading** is measured: `fabula eval` on [`examples/eval`](examples/eval) before and after, with both results
  in the pull request.
- **A change of the kernel** keeps the four promises in [the design](docs/design.md). Run `scripts/break_it.py`: it breaks each
  promise on purpose and expects a test to notice. If you add a promise, add a break.
- **Tests are named by what they show,** and run on a real database.
- **No real data,** not in a fixture and not in an issue: no names, addresses or texts of real people or companies. Use `.test` and
  `.example`.
- **Words:** short sentences, no jargon, in code comments too. A comment says why, not what.
