# Changes

What a new version changes for whoever runs it. The format of versions is [semantic](https://semver.org); before 1.0 the config may
change with a minor version, and it says so here. The database always upgrades itself.

## 0.4.0

**Before you upgrade:** the database upgrades itself, and a program of before 0.4 opens it no more. At the first start all texts are indexed once more and, where rules go by labels, little shows
until the records that give them were looked at. Beside a large CRM that takes some minutes. No setting has to be changed.

### For people

- **The page opens with the account one has at work** (`[server.sign_in]`, OpenID Connect): nobody needs a key for it then. Agents and programs still do.
- **A person's word on what was read** (the tool `is_right`, and "Is this right?" on the page): a wrong claim is gone for everyone, also when the text is
  read again, and can be had back. The view `wrong_claims` holds them, with why.
- **Joins that can be seen and undone** (`[modules.joins]`, off by default): which records are held to be one company and why, which may be, and the tool
  `same` for a person's word on it. On the page too.
- **Questions, wherever they are asked:** a person says once how they want to be answered (the tool `prefer`), and it holds for them alone. With
  `[modules.ask.web]` a question may be answered from public pages too; the program lets out only words of the question and of the web itself.
- **Answers in Slack** read the files that come with a question, and go on in a thread without being named again (`follow_hours`).
- **What to know now** (`brief`, on by default): the tool `brief` puts together who waits, what is due, which calls come, what moved, what became of
  promises and what was decided in these days, for all of us, for one of ours (`who`), or shortly for `each`. For one it begins with their next
  call within a day and what to know of that company before it. Each module says its part, and one of your own can too (`registry.section`).
- **Who waits for an answer** (`waiting`, on by default): they for ours, or we for theirs, by mail and in messages. A thread of mails is one talk,
  thanks and a no ask for nothing, and whoever of ours has spoken with the company since, in a call or elsewhere, has answered. The tool
  `waiting`, the view `waits`, and a line where a company is opened. No model is asked. `channels`, `most_days` and `closing` (words that end a
  talk in your language) are yours to set. First letters of people nobody of ours ever answered stand apart.

### What a company knows

- **What became of promises and refusals** (`outcomes = true`, off unless you turn it on): a question of a pack says how its answers can end
  (`[questions.ends]`: kept, lifted, answered), and later talks with the same company are read for it. The tool `matters` lists what is open and
  what ended, with the words that show it; `settle` sets one right. A page no longer tells of what was kept. The pack `base` has it for next steps
  and open questions. It takes about one request for each new talk with a company that has something open.
- **Next steps** (module `tasks`): a task has an `owner`, and one `about` a company shows where that company is opened. With `until`, a stage of your
  ladder, it is done by itself when the company comes to that stage after the task was made, such as when the contract is signed, and names what
  shows it. It is done only by what everybody who sees the task may read. New: `change`, `reopen`, `list` for one owner or one company, and the view
  `stage_signs`, with every sign of a stage and not only the first. `due` takes a day and nothing else now.
- **What words mean here** (`glossary`, on by default): a pack can explain the company's own words (`[[terms]]`), and the tool `terms` finds a word among
  them, the topics, the stages, the measures and the views, with the query that gives it. A query that names a view or a column there is not
  is told which there are. `glossary = { gaps = "owners" }` counts what was asked for in vain, in the view `gaps`.
- **Search finds more of what you mean.** Each talk takes one place, with its best passage and how many more fit (`more_in_it`): a thread of mails, a
  day in a channel, a call. What a mail only copies from the one before counts after what was said. A word that stands in very many texts, such as
  `our`, is not asked for when there are others. Filters are applied before the best are chosen, and `entity` also takes what a company is only
  named in. All texts are indexed once more at the first start.
- **Hand in a document** that no source holds with the tool `add`: it is searched, cited and taken back like what is told.
- **Whose a talk is, on your word:** the tool `belongs` says which company a talk or a whole channel is of, when nothing in it shows that. It stands
  when the talk is read again, and like every such tie it only holds back. A name or a channel can no longer be joined to two companies, which
  would have made the two one.
- **More mails find their company:** where a CRM knows no domain of a company, but one of its contacts has an address at a domain that spells the
  company's name, the domain is the company's. Before, a person had to say so each time.
- **A channel's company:** a record of your CRM can name the channel of its company (`rooms`), and what is said there is then of that company, also
  when only your own people wrote. Whoever from outside writes there is the better proof, and such a tie only holds back. `fabula join
  room:chat/C0123 domain:lake.example` says it without a CRM.

### Who may read

- **Sort what is said before anyone reads it** (`sorting`, off by default): a model tells which of the matters you name a conversation holds, such as
  hiring, pay or a family, and rules say who may read those (`when = { matter = "pay" }`) and who may read what is not sorted yet (`when = { unsorted =
  true }`). The tool `sort` sets one right. It takes one request for each new talk of the sources you name.
  What only comes up, such as small talk, keeps nothing back.

### Sources

- **Telegram** (adapter `telegram`): the chats that each of you gives to a bot in their own Telegram, one item a day for each.
- **What changed on watched pages** (`changes`): the lines that came and went, in the brief and in the view `page_changes`. A page can be given a company
  (`companies` of the adapter `web`) and stands with it.
- **Numbers of a website** can be read: recipes for PostHog, Google Analytics and Google Search Console, counts by day and nothing of who came.
  For recipes of your own: `only_of_late`, and days as `{today-60}`.
- A stream of the `sql` adapter can take its query from a file (`query_file`), and Postgres stops a query after a minute (`most_seconds`).

### Packs

- A pack can add to a brief (`[[in_brief]]`) and to what is shown of a company (`[[of_company]]`), each with one query.
- A stage can ask for words in a record's title (`titled`, `not_titled`): a signed agreement, and not every paper that was signed.
  One that ends a climb can say which stage brings a company back (`back_at`), and that it holds for as long as the record says so (`now`).

### Fixed, and quicker

- **An address that nothing gave is taken out of an answer,** and Slack shows no page beside a link in one. Either could have carried out what a model
  had read, had a mail told it to.
- A task about a note and about something private no longer hides the note from those who could read it.
- **A new source or module hides nothing any more.** Where rules go by labels, all that names a company was held back at such a start until every record was
  looked at again, and its index was made anew. Now that happens only when what gives the labels has changed.
- A start is quick also while much waits for its labels, as on the first day beside a large CRM.
- A step that is new, such as reading, passes over at once what is not for it. Beside many records the talks it is for came late.
- **Opening a company is quicker** where many records name it, such as its payments: its stages and its people are looked up by what it took part in.

## 0.3.1

- **Fixed: every start took long** when many talks name a company, as on LinkedIn, beside a large CRM; each question on the command line starts the
  program, so each took that long. Since 0.3.0.

## 0.3.0

- **A talk that gives a company by its name alone finds it:** a profile on LinkedIn that says "Lake Pay" counts as a talk with the one company
  that your CRM calls so. Of two with the name it is neither's, and `fabula join` or `fabula part` settles it. Labels that come by a name only hold
  back. `company.no_company` takes words that name nobody. Every item is worked through once more at the first start, with no model asked.
- **A rule can ask for a person of yours:** `when = { source = "mail", person = "ann" }` fits what Ann wrote, got or was asked to. So a founder's
  mail can stay theirs, but for what is with a customer.
- **A label is told to nobody it keeps things from.** Who may not read an investor's calls does not learn elsewhere that they are one: the view
  `labels` and a stage that rests on the label leave it out for them.
- **Private Slack channels can show to all of the audience:** `read_by = "audience"` beside `private = true`, as mail and calendars have it. One
  shared with a customer was held before, as Slack does not tell who is on their side.
- **More automatic mail is told from what people write:** by more names of senders, and by the services that send for programs. `automatic` on a mail
  source names senders of your own. What is held is told anew at the first start, so such mails leave the search.
- **An answer can have parts** (`[questions.parts]` in a pack): what, who, by when; an amount, and per what. Each is checked by itself, and one
  that is `quoted` must stand in the quote just so. Packs without them are asked as before, and nothing is read again.
- **DocuSign** can be read: each envelope with who signs, how far it is, and the text of its papers.
- **A recipe can sign in** (`sign_in`: a token for a client's secret, or for a paper signed with a private key), ask for more about each of a list
  in an item (`more.each`), and turn a file into text (`more.file`). A source can ask a recipe's list for less (`query`).
- **What files say:** the text of PDF, Word, Excel, PowerPoint and plain files is searched and shown with the mail or the message they came with
  (Slack: `files = true`), and `folder` reads them too. No picture is read. Each file is read by a program of its own, with no key and with a
  limit of time and memory. New mails have it from now on; `files = false` turns it off. See
  [docs/sources.md](docs/sources.md#what-files-say).
- **Granola, Calendly and HeyReach** can be read: calls with their transcripts, bookings with the answers in the form, conversations on
  LinkedIn. Three built-in recipes, no code.
- **A recipe can ask for more about each item** (`more`), ask something once before it lists (`first`), and tell who said what (`said`). So
  most tools that record calls or hold messages need only a recipe. See [docs/recipes.md](docs/recipes.md).
- **Outreach that nobody answered costs no model:** in the channels of `reading.answered_only`, `linkedin` unless you say otherwise, a
  conversation is read once someone from outside has written in it.

## 0.2.0

- **Ask from elsewhere:** `fabula --at https://brain.acme.example search invoices` asks a Fabula on another computer, or in another account, with
  a key. `FABULA_AT` and `FABULA_KEY_FILE` say the same.
- **Views in a pack:** a question that is asked often gets a name (`[[views]]`), and answers each reader with what they may see.
- **Modules of your own:** `fabula-cli` is a library too, so a company builds a `fabula` with its own modules in its own repository. See
  [docs/modules.md](docs/modules.md).
- **Twenty** can be read: companies, people, deals, notes and tasks, by the built-in recipe `twenty`, in the cloud or on your own server.
- **A recipe takes fields of your own** beside it (`fields`), an address of your own in `base` (`vars`), a filter for what changed
  (`changes.value`), another date (`at`), amounts in millionths (`micros`) and a name that stands in two places (` + `).
- **A changed recipe reaches what is stored.** Before, only items that came in later were told by it. So at the first start with this version
  all that came by a recipe or a query is told anew once, which takes some minutes for a hundred thousand records.
- **Fixed:** the library that turns the HTML of mails into text let control characters for a terminal through (RUSTSEC-2026-0736).
- **Fixed:** a field that holds several values gave no label and showed no stage. So a rule that keeps what an investor says for the owners did
  not reach a company that is both customer and investor.
- **Fixed:** a server that sent the same record with its keys in another order made a new revision of it.

## 0.1.1

Three ways are closed by which something could get out:

- **A source's key** went along when a source sent Fabula on to another host: with the address of the next page (`link` paging and
  GitHub), and with a redirect when the key was in a header other than `Authorization`. Now a next page at another host is an error, and a
  redirect there is followed without the recipe's headers. `http` and `https` count as two: if your `base` begins with `http` and the API
  redirects to `https`, write `https`.
- **`fabula restore`** decrypted into a file that others on the same machine could open for a moment, and without `--to` it stood in the
  shared folder for passing files under a name that can be guessed. Files that hold the database are now closed to others from the start.
- **`ask`** gave its model the full text of an internal error. The model now gets the same words as everyone else, and the log has the rest.

A redirect at the same host now keeps the key. Before, it lost `Authorization` there too.

## 0.1.0

The first version.

- **Collects** from Gmail, any mail server, Google Calendar, iCal, Slack, GitHub, folders, Postgres, SQLite, web pages, any JSON API by a
  recipe (Attio, Stripe and GitHub releases are built in), and any program that speaks JSON lines.
- **Reads** conversations with a model of your choice and keeps only answers whose quote stands in the source.
- **Shows** each person what they may read: over MCP, HTTP, the command line, in Slack and on a page in the browser.
- **Writes** a page for each company, says how far it got, where two sources disagree, and what changed in a week.
- **Runs** as one program with one file: encrypted copies, alerts, and upgrades that copy the database first.
