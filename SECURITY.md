# Security

Fabula holds a company's mail, calls and decisions. What must never happen: **someone learns something from an item they may not
read.** A way to do that is the most serious bug there is here, however small what it shows.

## Report one

Use **"Report a vulnerability"** under this repository's Security tab. Do not open an issue. Say which version, what the reader was
allowed to read, and what they saw; a test like those in `crates/fabula-core/tests/reader_attacks.rs` is best.

You get an answer within three working days and, when it is real, a fix or a plan within fourteen. We name you in the notes of the release
unless you would rather not be named.

## What counts

- Getting past an audience: through `query`, any other tool, a page, a claim, a count, a name, an error, or an id that answers
  differently when it exists.
- Text sent to a model whose `audiences` do not include it.
- An answer in Slack that someone in the channel may not have.
- Using a key as someone else, or making the server read or write what it should not.
- An adapter's program that gets another source's secret, or a secret that reaches a log, an error or a message.

## What does not

- Whoever has the database file, the config or the machine. The file is not encrypted on disk; encrypt the disk. Backups are encrypted.
- `fabula status` and `fabula check`. They are the operator's, and show names of sources and counts on purpose.
- How long a question takes, which grows with how much there is, hidden or not.
- That two records are one person or company is the same for all readers, also when only a private item shows it:
  [identity](docs/design.md#identity). What the item says is not shown.
- A plain count of a week that is over. It says how many calls there were for this audience then, also when one was taken back since. What
  names a company goes with its source, from last week too.
- What someone searched for, in the history of their own browser. The page puts no words of a source into an address, and all its tabs forget
  what they showed when one signs out.
- A model that answers wrongly. Tools give evidence so that people can check. A made-up quote that passes the check is a bug, and one
  we want to hear of.
- An adapter you wrote or installed. It runs with your rights: see [the protocol](docs/adapter-protocol.md).

## How it is kept

- The database keeps the rule and not each tool: [decision 2](docs/decisions/0002-the-database-keeps-the-rule.md).
- Six independent reviews on 24 December 2026, by AI agents. Four read the code and found twelve, fifteen, sixteen and ten ways round
  it. The fifth went through every source as a company of twenty has it, and the sixth set Fabula up from this documentation and lived
  through a year with it: each found seventeen more things, some of them likely in ordinary use. A
  seventh, a day later, came as a stranger, used the page, and found three small ones and things that were left out in silence. All are closed
  and have a test, but for one that is named above on purpose. Expect others: put Fabula in front of people you would trust with a mistake, and tell us what you find.
- Much of what they found was something that changed and that nobody decided again for. `crates/fabula-modules/tests/settled.rs` makes
  things happen at random and holds every decision against what would be decided now: 20,000 states before this was written, and some
  each time the tests run.
- `crates/fabula-modules/tests/year.rs` lets a company live through a year by chance: people join, leave and change addresses, channels
  close, sources are renamed, a copy is put back. Each person is asked what they see, and that is held against what this documentation
  says, worked out without the code that decides.
- `scripts/break_it.py` breaks each promise on purpose and expects a test to notice. GitHub runs it each week.
- What a source says is data. The tools write in Fabula only, so an instruction hidden in a mail has little to use. One thing goes
  outside, when you turn it on: [tasks and GitHub issues](docs/where-people-are.md#tasks-and-github-issues). Agents cannot use it unless
  you say so. Give an assistant the key of an agent: with a person's key it may do what that person may.
- On [the board](docs/board.md), when you turn it on, agents reach each other. A post is one line, in quotes, under the name of whoever's key made it,
  and each agent is told that it is information. A rule is told as a person's only when a person's key made it. That is no lock: give a key only to
  agents you would let speak to all others.

- The page in the browser gets everything from the same tools with its reader's key. It puts texts in as text, and its rules for the
  browser (`crates/fabula-server/src/http.rs`) let nothing run or be sent elsewhere, should that ever fail.

Only the newest version gets fixes for now.
