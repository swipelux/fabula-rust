# Design

Fabula is a company brain: it collects what a company knows, keeps it true, and hands it, prepared, to people and
agents. This page says what it is made of and why. [Decisions](decisions/) hold the choices that are hard to undo.

## What makes it different

Four promises, each kept by code and each with a test that fails when it breaks:

1. **Every claim has a receipt.** A model may only say what it can quote. Code looks for the quote in the stored source and
   drops the claim when it is not there, character for character.
2. **Everything can be taken back.** Make a channel private, delete a mail, move a client to a smaller audience: every
   fact, page line and search hit made from it is gone from the moment Fabula hears of it, with no clean-up job to wait for.
   What a source sends no word of, such as a deleted mail, it notices at the next full listing: `full_every`, a week unless you say.
3. **Nothing is lost.** What a source gave is kept whole. An edit adds a revision, a deletion is recorded. A better parser
   or a better prompt runs again on what is already held.
4. **Every feature is a switch.** A source, a step, a tool, a page or a check comes from a module. A module that is off runs
   nothing, asks no model and shows no tool.

One binary and one database file. No server to install, no key needed to start.

## The flow

```
 adapters        collect          steps, each with a recorded state           readers
┌──────────┐   ┌─────────┐   ┌──────────────────────────────────────┐   ┌──────────────┐
│ folder   │   │ items,  │   │ parse ─┬─▶ index                     │   │ MCP · HTTP   │
│ github   │──▶│ whole,  │──▶│ (who,  ├─▶ label                     │──▶│ CLI          │
│ http, sql│   │ with    │   │  whose,└─▶ read ──▶ pages            │   │              │
│ yours    │   │ history │   │  for whom) (claims + quotes)         │   │ one rule on  │
└──────────┘   └─────────┘   └──────────────────────────────────────┘   │ who sees what│
                                                                        └──────────────┘
```

## The words

| Word | Meaning |
|---|---|
| **Adapter** | What talks to one outside system. Built in, or any program that speaks the [protocol](adapter-protocol.md) |
| **Source** | One configured use of an adapter: `[sources.support-inbox]`. The same adapter can be used many times |
| **Item** | One thing a source holds: a mail, an issue, a channel's day, a CRM record. Kept whole, with its revisions |
| **Document** | An item in Fabula's one shape: title, date, parties, segments of text, fields. Everything after `parse` reads this |
| **Entity** | An organisation or a person, found by its keys (a domain, an address, an id in another system) |
| **Claim** | Something said, that happened or was decided, about an entity. It holds a value and at least one piece of evidence |
| **Evidence** | A range of characters in a named revision of an item, with the words that stand there |
| **Audience** | Who may read an item: a named set of people. An item has one, or it is held and nobody reads it |
| **Module** | The unit that is switched on and off |
| **Pack** | A folder of TOML files with a company's questions, labels and page outlines. No code |

## Crates

```
fabula-protocol   the adapter contract: messages and types. Small and stable; an adapter in Rust needs only this
fabula-core       the kernel: store, collect, steps, audiences, evidence, reader, scheduler, module registry
fabula-modules    everything that can be switched: adapters, reading, search, pages, tasks, ...
fabula-server     MCP and HTTP over the registry's tools
fabula-testkit    the conformance suite every adapter must pass, and a made-up company
fabula-cli        the `fabula` binary: picks the modules, reads the config, runs commands
```

`fabula-core` knows no source, no question and no page. It offers places to plug in, and modules fill them. A module never
imports another module: they meet through the store and the registry.

## One contract for every source

```rust
trait Adapter {
    fn check(&mut self) -> Result<Vec<Check>, AdapterError>;                   // can we get in, and what is missing
    fn streams(&mut self) -> Result<Vec<Stream>, AdapterError>;                // what there is to read
    fn read(&mut self, ask: &ReadRequest, out: &mut dyn Out) -> Result<Coverage, AdapterError>;
    fn normalize(&mut self, stream: &str, id: &str, raw: &[u8]) -> Result<Document, AdapterError>;  // no network
}
```

`read` hands over raw items and says at the end what it covered. Everything that is easy to get wrong is the host's work,
written once:

- **History.** Same content, no change. New content, a new revision. Gone, a mark. Nothing is overwritten.
- **The cursor** is saved in the same transaction as the items before it. A crash repeats work; it never skips any.
- **What never changes** need not be fetched again: a later full read hands the adapter its last cursor, and it only names the
  mails from before it. If it names one we do not hold, the next read starts from nothing.
- **Deletions.** An item is taken as gone only after a full listing the adapter calls complete. If a listing would remove
  more than 5% of what is held (and more than 10 items), nothing is removed and a person is asked.
- **Unknown is not empty.** An adapter that could not read who may see an item says so, and the item is held.
- **Time.** Rate limits, retries, timeouts and secrets are the host's. An adapter never sees another adapter's secret.

`normalize` is apart from `read` on purpose: when it gets better, every stored item is parsed again with no call to the
source.

The same contract has a second transport. A program that reads and writes JSON lines on stdin and stdout is an adapter in
any language, and passes the same conformance suite. See [the protocol](adapter-protocol.md).

Many tools need no program at all: the `http` adapter is driven by a recipe file that names the address, the paging and the
fields.

## Steps

A step takes one item one stage further. It returns what it wants written, and the engine writes that and the step's new
state in one transaction, so a crash can leave a step undone, never half done.

- **The kernel has one step, `parse`:** what the item says, who took part and who may read it, written together. There is no
  moment at which an item shows and it is not yet known whom it is with. Every other step comes from a module.
- **States:** `waiting`, `done`, `skipped` (with why), `failed` (with the error; tried again, later each time), `stuck` (after
  three failures; shown by `fabula status`).
- **A step has a fingerprint** of all that shapes its output: its version, and for a reading its questions, prompt and model.
  When it changes, the step's finished rows wait again. For reading, which costs money, `on_change = "keep"` leaves them as they
  are instead, and `fabula rerun read` says how many there are before it does them again.
- **Lanes.** Work runs side by side by what it uses: the machine, a source, a model. A slow source does not hold up reading, and a
  spent model budget does not hold up collecting.
- **Newest first.** What waits is taken by when it was said, so that a small model budget goes to what matters now.
- **Many at once.** Steps that run on the machine write a hundred results in one transaction. A first read of a hundred thousand
  records takes minutes this way, where one at a time takes days.
- **The guard.** The last thing before a text goes to a model is to ask again whether the item is current, shown, and of an
  audience this model may read (`models.<name>.audiences`). An item that moved while the model read it is not written; it is read
  again. Mails, meetings and private channels have a list of readers from their source, and so no audience of the config. They go to a
  model only when `lists` is among its audiences.
- **A model that is down or out of budget** is not the item's fault: the step rests for a while, and no try is used up.

## Audiences

Each item has one audience, chosen by code from ordered rules in the config: by source, stream (its id, or what people call it), entity label, person of yours who took part, or word.
Where the source itself says who may read an item, that list is its audience. What no rule covers is **held**: counted,
never shown, never sent to a model.

**What is derived has no audience of its own.** A claim, a page line or a statement shows when its reader may read every
item it was made from. That is asked as it is read, so there is nothing to update when something is withdrawn, and nothing
that can lag.

- **The database keeps the rule, not the tools.** Readers' SQL runs on a read-only connection that can reach the tables only
  through views that ask the rule. A new tool cannot forget it. SQL that a reader wrote sees only the finished answer of each view, so
  that its own conditions never touch a hidden row. See [decision 2](decisions/0002-the-database-keeps-the-rule.md).
- **Until its labels are on, an item is held,** when a rule asks for a label. If records of a CRM give the label, items that name a
  company also wait until every part of the CRM was read to its end once and all it gave is worked through. When a record comes
  later, what is shown stays so while the record is worked through; what is new, or would show to others than before, waits.
- **A label in doubt counts the way that lets fewer read:** one that only a deleted record gave, or one of a record that may be the
  same. Fabula works out each answer and takes the narrowest.
- **A rule that can fit nothing is a mistake,** or a trouble in `fabula status`: one for a source, a stream, a channel or a label that is not
  there, and a label whose records name no company. `title_words` takes words and several words in a row: `["confidential", "term sheet"]`.
- **A label is a company's.** What someone of it sends from a private address does not get it. List such an address:
  `[modules.labels] list = { investor = ["email:vic@home.example"] }`.
- **A label is not told to whom it keeps things from.** With `when = { label = "investor" }` and `audience = "owners"`, others who meet the
  company, as in a channel all may read, do not see the label, nor a stage that rests on it.
- **What a person of yours took part in** can go by a rule of its own: `when = { source = "mail", person = "ann" }`, by the name under
  `[people]`. They wrote it, got it or were asked to it, by an address or a key of theirs; an address counts for whoever had it at the time.
  Rules above it make the exceptions: `when = { source = "mail", label = "customer" }` with `audience = "everyone"`.
- **What a talk holds can decide too.** A standup in which ten minutes go to somebody's pay looks like any other by who was in it. With the module
  `sorting` a model reads each conversation before anyone else may and says which of the matters you name it holds (`hiring`, `pay`, `family`). A rule
  then asks for one, `when = { matter = "pay" }`, or for any, `matter = "*"`; and `when = { unsorted = true }` says who may read it until it is
  sorted. When its text changes it is unsorted again. A person's word stands against the model's, and that something holds nothing private
  only a person can say.
- **A stream its source no longer names is held,** and so is a source that is no longer in the config: nobody keeps true any more what it
  said of its readers. To stop reading a source and go on showing it, set `enabled = false`; it then stays as it was last.
- **A source's own list names addresses, and an address can go to another person.** When the config gives one to another name, what was
  for it before shows to them only once `people.<name>.since` says since when the address is theirs. `fabula status` asks for it.
- **When a source's settings say otherwise who may read,** as `read_by` does, all it gave is held until it is given again. What was
  deleted there in the meantime stays held.
- **Who told something chose who reads it.** A rule can hold that back; it cannot give it to others. What is told about something is
  for people who may read that something, and goes from sight with it. So does a task. That holds for each item and each company it is
  about; its readers must know of the company from something else.
- **What a model wrote goes when anything is taken out of its text,** until the text is read again. Its words may tell of more than its
  quote does. What a person wrote about the item stays.
- **A Fabula that still runs with an older config** decides nothing: what comes in through it is held until it is started again.
- **Search cannot leak through its order.** Each audience has its own word index, so a hidden text cannot move a result.
- **A hidden id and an unknown id get the same answer.**
- **A page is written for one audience,** from what that audience may read.
- **An answer several people will see** is made with the rights they all have: `who.beside(others)`. A model that may not see
  everything gets a reader that shows less: `who.within(audiences)`. Each of the two only ever narrows.

## Claims

One table for what was said, what happened and what was decided, so that a question a company adds tomorrow needs no new
code. `kind` says which it is, and with it who may write it:

| Kind | Written by | Example |
|---|---|---|
| `said` | A model, with a quote that code checked | "They asked for invoices in euros" |
| `happened` | Code, from a system of record | A deal moved to won on 3 March |
| `decided` | A person or an agent, with a source that opens | "We do not take on resellers" |

- A question is an entry in a pack: its wording, the allowed values, whose words count. Adding one needs no code.
- **Empty says why** (`readings`): answered, not said, not read yet, or refused because the quote was not found.
- **One value per topic** (`facts`): what a person decided before what was read, and the latest of either.
- **A person's correction** is a claim of its own that survives every new reading. The other value is kept.
- **A model never writes a number that code can count.**

## Identity

A key (a domain, an address, an id) belongs to one entity. A name is no key of a person, and a weak one of a company.

Each key has a record of its own. A join is a **link between two records**, not a rewrite of them. Everything stays tied to the record
it came with, and the canonical entity is worked out from the links. So undoing a join is removing a link, and is exact, whatever
happened since.

**What joins two records is one item that gives both keys as one party's.** An address does not: a contact in the CRM may be an adviser
with an address elsewhere. Only when no domain of a company is known is the domain of its people proposed. It is joined when it spells the
company's name, as `lakepay.io` does of Lake Pay: two things show it then, each on its own. Else a person decides.
Nor does a page at a place where many have one: Facebook, Yelp, a shop at a marketplace. Add others to `company.shared_domains`.

**A company that an item gives by its name alone,** as a profile on LinkedIn does, is a record of its own: `name:lake pay`, without the
legal form, however it is written. While the records of one company alone, in a CRM or a billing system, call it so, the talk counts as that
company's. When two go by the name it is neither's. Either way the labels of all that go by it only hold the talk back and never open it, and
no second company of that name, nor the end of a record, opens what was held. `fabula join name:lake domain:lake.example` says whose the name is,
`fabula part` whose it is not. Words such as `Freelance` or `Stealth` name nobody; add those of your trade to `company.no_company`.

**A join by keys stays until a person parts it** (`fabula part`), also when the item that showed it is deleted. Fabula never undoes one by
itself, because that opens something: a label no longer reaches what it held. What a person said of two records stands
against every item. If items then show something that goes against it by way of a third record, Fabula does not join them, and a label
on either counts for both wherever that makes fewer people read. `fabula status` names such a pair.

**One thing is the same for all readers: which records are one.** If only a private mail shows that "nightowl" is Vic, everyone sees the
two as one person from then on, though not why. Working this out for each reader would cost more than it protects; what does not fit
that, do not collect.

## Modules

```rust
trait Module {
    fn manifest(&self) -> Manifest;                                      // id, what it does, what it needs
    fn adapters(&self) -> Vec<Box<dyn AdapterKind>>;                     // the sources it can read, if any
    fn install(&self, setup: &Setup, registry: &mut Registry) -> Result<()>;
}
```

`install` puts things in the registry: adapters, steps, jobs, services (what runs all the time), tools, tables, reader views,
facets (more to say of a company), checks. That is the whole
extension surface, and the built-in features use nothing else. [A company's own modules](modules.md) are built in the same way.

```toml
[modules]
search = true
tasks = false
reading = { packs = ["sales"], model = "reader" }
```

- `fabula modules` lists each with its state and, for one that is off, what turning it on needs.
- A module that needs another, or a model that is not configured, stops the start with the line to add. It is never
  silently off.
- Turning a module off keeps its tables. Turning it on again carries on.
- What brings a large library is a cargo feature too (`postgres`, `anthropic`, `mail`, `calendar`, `chat`, `backup`), for a smaller binary.

| Module | Gives | Default |
|---|---|---|
| `sources` | The built-in adapters: mail, calendars, chat, code, files, databases and any JSON API | on |
| `providers` | Models: anthropic, and openai for every service that speaks its API, local ones too | on |
| `lookup` | The tools `about`, `find`, `companies`, `open` and `query` | on |
| `glossary` | What words mean here and where to read it, from your packs' terms, topics, measures and the views; the tool `terms` | on |
| `search` | Passages, word search in 17 languages, the tool `search` | on |
| `meetings` | Which recorded call took place for which meeting of a calendar | on |
| `brief` | What to know now, for all of us or for one: who waits, what is due, what moved, and the next call with what to know before it | on |
| `waiting` | Who waits for an answer, they for ours or we for theirs, by mail and in messages | on |
| `labels` | Labels on people and companies, from a list or a record's field | on |
| `sorting` | Which private matters a conversation holds, told by a model before anyone else may read it, for the rules of who may | off, needs a model |
| `statements` | `tell`, `add`, `correct`, `belongs` and `retract`: decisions, lessons and corrections with their author, and whose a talk is | on |
| `tasks` | Tasks that people and agents claim, hand over and finish, and next steps with a company: with an owner, a day and what makes them done; in step with GitHub issues if you like | off |
| `reading` | Claims a model reads by your packs' questions, each with a quote that code found | off, needs a model |
| `outcomes` | What became of promises, refusals and open questions, read from later talks, each with the words that show it | off, needs `reading` |
| `pages` | A page per company, each line with its evidence | off, needs `reading` |
| `ask` | A question answered by a model that looks it up with your rights | off, needs a model |
| `stages` | How far each company got, by your pack's ladder, each step with what shows it | off |
| `conflicts` | Where two sources disagree of one company, as a question to a person | off |
| `snapshot` | What your pack's measures say at the end of each week, and what changed since and why | off |
| `web` | A page in the browser for people: one box for a name, words or a question | on |
| `changes` | What came and what went on the pages that are watched | on, where a source is `web` |
| `joins` | Which records are held to be one company or person, and why; a person says so or takes it back | off, needs who may |
| `slack_answers` | Answers in Slack, with the rights of whoever asks | off, needs `ask` |
| `alerts` | Tells the operator when something needs them, and when it is over | off |
| `backup` | An encrypted, checked copy of everything each day | off |

## What is worked out as it is read

Stages, conflicts, meetings and who waits for whom are views and not tables. Nothing computes them ahead, so there is no job that can be late, two
readers get two answers from the same words, and a call that is taken back takes the stage it showed with it.

A **snapshot** is the exception, as last week is over: it is written down once, for one audience, from what that audience could see
then. A row about a company keeps what showed it as evidence, and goes from sight with it. A plain count stays.

## Reading it

Few tools, the same over MCP, HTTP and the CLI: `find` (a name to its entity), `companies` (whom we talk with), `search` (words to passages), `open` (any id
to the thing and its evidence), `query` (one SELECT over the reader's views), `about` (what there is and how fresh it is),
`page`, `tell`, `retract`. Modules that are on add their own.

- **What an answer leaves out comes first:** more rows, a late source, a stale page. Agents read the top of an answer.
- **An answer is never cut in silence.** Too large is an error that says how to ask for less.
- **Text from a source is data.** Every client and every model is told so, and no tool a reader has can act outside Fabula.
- **Keys pasted into a conversation** are masked before anything reads the text. Only the raw item, which no reader can open, keeps
  them.

**The page for people is one more client.** Its files hold nothing and come without a key; all it shows it asks of the same tools, with
its reader's key. So it cannot show more than they do, and a module that is off is missing there too. Words from a source go in as text,
never as HTML, and the server tells the browser to run nothing and call nobody but Fabula. It is plain files with no build.

## What it does not do

- **No graph database, no vector database.** Links are a table. Search by meaning is planned as an addition to word search,
  in the same file, and will be off until it is measured to help.
- **No writes to a source** by an adapter. What acts outside is a module with a key of its own, off until you turn it on, and it can
  do one thing: `slack_answers` answers who asked, `tasks.github` opens and closes the issues of its own label. `ask.web` sends words of a question to a
  search engine, and no word that was read here.
- **No multi-company server.** One company, one file. Run two for two.

## Prior art

Ideas taken, with thanks: component registry and config from Vector; state that follows durable writes from Airbyte;
coverage and the deletion valve from PipesHub; fingerprints of logic from CocoIndex; quote location and small tool sets
from GBrain; audiences on every claim from Ankole; standing human decisions on conflicts from Cognee.
