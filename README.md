# Fabula

**A company brain that can prove what it says.**

Fabula collects what your company knows from calls, mail, chat, issues, documents, CRM and databases. It keeps all of it whole, and hands it
to your people in the browser and to your AI agents over MCP. Every sentence it writes leads to the words it rests on.

![The page of a made-up company: where we stand, what is open, what was said, each with its source](docs/images/company.png)

- **Every claim has a receipt.** A model may only say what it can quote. Code looks for the quote in the stored source and drops the
  claim when it is not there.
- **Everyone sees what they may see.** A mail shows to those who had it, a private channel to its members. The database keeps that rule, not
  the tools, so no question gets around it.
- **Everything can be taken back.** Delete a mail or make a channel private, and as soon as Fabula hears of it every claim, page line and
  search hit made from it is gone.
- **Every feature is a switch.** Sources, reading, pages and tools are modules you turn on in one file. What is off runs nothing and costs
  nothing.

One program and one database file on your own machine. No server to install, and no model needed to start.

> **Status:** early. What stands here works and is tested; [Security](SECURITY.md) says how, and what was found on the way. The database
> upgrades itself; the config may still change before 1.0.

## Try it

Get the program for your system from [Releases](https://github.com/swipelux/fabula-rust/releases). In a terminal, for a Mac with an Apple chip:

```sh
curl -fsSL https://github.com/swipelux/fabula-rust/releases/latest/download/fabula-aarch64-apple-darwin.tar.gz | tar xz
cd fabula-aarch64-apple-darwin && export PATH="$PWD:$PATH"
```

For others put `x86_64-apple-darwin` (a Mac with an Intel chip), `x86_64-unknown-linux-gnu` or `aarch64-unknown-linux-gnu` in both places. Linux
has to be as new as Ubuntu 22.04 or Debian 12. The program is not signed with Apple, so macOS refuses one that a browser downloaded, until you run
`xattr -d com.apple.quarantine fabula` in its folder.

Or build it with [Rust](https://rustup.rs) and a C compiler:

```sh
git clone https://github.com/swipelux/fabula-rust && cd fabula-rust
cargo build --release && export PATH="$PWD/target/release:$PATH"
```

Then ask a made-up company that sells telescopes. The crm there is a small Python program, so it needs `python3`.

```sh
cd examples/acme
fabula collect                      # reads its calls, notes and crm
fabula search dome --as ben
fabula find harbour --as ann        # ann may read more than ben
fabula key add ben                  # prints a key
fabula run                          # now open http://127.0.0.1:7117 and paste it
```

## Your own company

```sh
mkdir brain && cd brain
fabula init "Acme" ann@acme.example     # writes fabula.toml, which reads the folder `notes`
fabula check                        # tries each source and says what is missing
fabula run                          # collects, works and answers until you stop it
fabula status                       # in another window: how it goes, and what needs you
```

Put a text into `notes`. One that begins with who took part is a call, and its companies are among those you talk with:

```
---
title: First call
date: 2026-01-31
participants: Ann Lee <ann@acme.example>, Vic Reed <vic@fund.example>
---
Vic: We need a telescope by May.
Ann: I will send you an offer.
```

Then [connect a source](#connect-your-sources). Fabula reads `fabula.toml` at its start: start it again when you changed it. `fabula modules` lists what else there is to turn on.

## Give it to your people

`fabula run` serves a page at http://127.0.0.1:7117. It opens with the companies you talk with. One box takes a name, words or a question. A
company opens with what it wants, what is open and what comes next, and every number behind a sentence opens the call or the mail at those
words. Who reads there can say what was read wrong, and it is gone for everyone. Each person signs in with a key of their own, from `fabula key add ann`,
or with the account they have at work.

People ask in Slack too: turn on `slack_answers`, and whoever writes to the app gets an answer made of what they may read.
[How to set up both](docs/where-people-are.md).

## Give it to your agents

```toml
[agents.helper]                     # in fabula.toml
acts_for = "ann"                    # reads what ann may read
```

```sh
fabula key add helper
claude mcp add --transport http fabula http://127.0.0.1:7117/mcp --header "Authorization: Bearer fab_…"
```

Any other MCP client takes the same address and header. One that starts programs itself needs no server: `fabula mcp --as helper`.

An agent with a shell can use the program itself, also from another computer or account, where it needs neither the config nor the database:

```sh
export FABULA_AT=https://brain.acme.example      # or --at; the key goes into ~/.config/fabula/key, or --key-file says where it is
fabula search invoices --limit 5
```

Agents get `about`, `find`, `companies`, `search`, `open` and `query` (one SELECT over what they may read), and whatever else you turn on.

## Connect your sources

| Adapter | Reads |
|---|---|
| `gmail`, `imap` | Mail: a whole company on Google Workspace, or one mailbox anywhere. A mail shows only to those who had it |
| `google_calendar`, `ics` | Meetings, past and ahead, shown only to those who were asked to them |
| `folder` | Notes, documents and call transcripts |
| `github` | Issues and pull requests with comments, Markdown files |
| `slack` | Channels; a private one shows only to its members |
| `sql` | Rows of your own Postgres or SQLite, by queries you write |
| `telegram` | The chats that each of you gives to a bot, in their own Telegram |
| `web` | Pages you watch, and every change of what they say |
| `http` | Any API that lists JSON, by a [recipe](docs/recipes.md). No code. Built in: Attio, Twenty, Stripe, Granola, Calendly, HeyReach, DocuSign, PostHog, Google Analytics, Search Console, GitHub releases |
| `process` | Whatever [your own program](docs/adapter-protocol.md) reads, in any language |

`fabula adapters slack` tells its settings and the least rights its key needs. [Sources](docs/sources.md) says how to get each key,
who sees what comes in, and what is left out.

## Decide who reads what

Every item has one audience. What no rule covers is held: nobody reads it, and no model does.

```toml
[sources.chat]
adapter = "slack"
audience = "everyone"

[[visibility.rules]]
when = { label = "investor" }
audience = "owners"
```

## Turn on reading

A model answers your questions about each conversation, and writes a page for each company. Questions are text files: use the built-in
packs `base` and `sales`, or [write your own](crates/fabula-modules/packs/base/pack.toml).

```toml
packs = ["sales"]

[models.reader]
provider = "anthropic"        # or "openai", and any service or local server that speaks its API
model = "claude-opus-5-6"
key = "env:ANTHROPIC_API_KEY"
audiences = ["everyone", "lists"]   # what may be sent to it. `lists`: mails, meetings and private channels too
calls_per_day = 200                 # 500 unless you say. What is left waits for the next day

[modules]
reading = { model = "reader" }
pages = { model = "reader" }
```

## See the week

```toml
[modules]
stages = true                                  # how far each company got, by your own ladder
outcomes = true                                # what became of promises, refusals and open questions, read from later talks
conflicts = true                               # where two sources disagree, of the fields your pack names
snapshot = { time_zone = "Europe/Berlin" }     # what changed since last week, and what shows it
```

What a company's stages are, and what is measured, stands in [your pack](docs/packs.md). `fabula changes`, `fabula conflicts`.

## Keep it for years

`fabula run` under systemd or launchd, encrypted copies each day that are tried, a message when something needs you, and an upgrade that
copies the database first: [running it](docs/running.md).

## What it is not

- **No search by meaning.** Words are matched in all their forms, in 17 languages. `ask` tries other words by itself: of ten questions put
  differently from the text, word search found 5 and `ask` 9, in [a small test](docs/measuring.md).
- **No writing back.** It reads your sources. What acts outside is a module of its own, off until you turn it on: answers in Slack, and tasks as
  GitHub issues.
- **No service.** One company, one machine, one file. It sends nothing home. A model you configure gets the texts of the audiences you name for
  it, and nothing else does.

## More

- [Design](docs/design.md): what it is made of, and why, with the [decisions](docs/decisions/) that are hard to undo
- [Sources](docs/sources.md): how to get each key, who sees what comes in, and what is left out
- [Security](SECURITY.md): what must never happen, and how to report it
- [Packs](docs/packs.md): your own questions, stages and measures
- [Writing an adapter](docs/adapter-protocol.md) in any language, and [recipes](docs/recipes.md) with no code
- [Modules of your own](docs/modules.md): tools, tables and jobs that only your company needs, in a repository of yours
- [Measuring it](docs/measuring.md): questions with known answers, for search and for a model that reads
- [Contributing](CONTRIBUTING.md), [how we treat each other](CODE_OF_CONDUCT.md), [changes](CHANGELOG.md)

[Apache-2.0](LICENSE)
