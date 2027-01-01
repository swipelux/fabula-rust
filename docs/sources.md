# Sources

What each built-in adapter needs, who sees what comes in, and what it leaves out. `fabula adapters <kind>` tells every setting.
After you add one: `fabula check <source>`, then `fabula collect <source>`.

A secret is never written into `fabula.toml`: `"env:NAME"` reads it from the environment, `"file:path"` from a file.

## Mail

**One mailbox, on any mail server.** Nothing is marked as read, and nothing is written.

```toml
[sources.ann]
adapter = "imap"
every = "10m"
audience = "everyone"            # who may be shown anything at all; each mail still shows only to those who had it
config = { host = "imap.fastmail.com", user = "ann@acme.example", since = "2025-01-01" }
secrets = { password = "env:ANN_MAIL" }
```

Where two steps are asked for, make an app password. Microsoft 365 and most Google accounts take no password at all: set
`oauth_url` and give `client_id`, `client_secret` and `refresh_token` instead.

**A whole company on Google Workspace.** Make a service account, let it act for your domain ("domain-wide delegation") with the
scope `https://www.googleapis.com/auth/gmail.readonly`, and give its JSON key.

```toml
[sources.mail]
adapter = "gmail"
audience = "everyone"
config = { users = { all_as = "admin@acme.example" }, since = "2025-01-01" }   # or users = ["ann@acme.example"]
secrets = { service_account = "file:secrets/google.json" }
```

`all_as` lists your directory as that administrator, which needs `admin.directory.user.readonly` too. Accounts in it without a mailbox are
passed over; one that you list yourself and that has none is a trouble in `fabula status`.

- **Who sees a mail:** those who sent it, got it, or whose mailbox it was in, and of those only who is in `audience`. For a mailbox a
  team shares, such as support@, say `read_by = "audience"`.
- **The same mail** in three mailboxes or two folders is one item. Each in whose mailbox it lies may read it, so a mail to a group shows
  to those of the group whose mailboxes are read.
- **No model reads a mail** unless `lists` is among its `audiences`: `[models.reader] audiences = ["everyone", "lists"]`. The same goes
  for meetings and private channels.
- **What is attached** is searched and shown with its mail, to the same people: see [files](#what-files-say). `files = false` keeps only its name.
- **Kept and not shown:** newsletters, what no person wrote, and the notices a calendar sends of its meetings. **Not kept:** junk, the bin,
  drafts and mails that wait to be sent. On a mail server that does not say what its folders are for, they are known by their names;
  if yours are called otherwise, name in `folders` those to read.
- **What no person wrote** is told by its sender (`noreply@`, `alerts@`), by its marks as an automatic answer or a mailing list, and by the
  service that sends for programs. Name what else you know: `automatic = ["@bank.example", "billing@", "bot@shop.example"]`.
- **A mail that is deleted** goes at the next full listing, once a week: `full_every = "1d"` makes it a day.
- **What a mail copies** from the one before is marked as copied. It is searched, and never counts as said by the one who sent it.

## Calendars

```toml
[sources.meetings]
adapter = "google_calendar"      # the scope: https://www.googleapis.com/auth/calendar.readonly
audience = "everyone"
config = { users = { all_as = "admin@acme.example" }, since = "2025-01-01" }
secrets = { service_account = "file:secrets/google.json" }

[sources.my-calendar]
adapter = "ics"                  # any calendar that gives a secret iCal address
audience = "everyone"
config = { owner = "ann@acme.example" }
secrets = { url = "env:ANN_CALENDAR" }
```

- **Who sees a meeting:** of one that is hosted by someone whose calendar is read, all who were asked. Of any other, those of you in whose
  calendars it is, and only what these calendars all say: a guest can write into her own copy what is not for the others. With `ics`
  that is the owner alone. `read_by = "audience"` shows meetings to all, but for those that anyone of you marked as private.
- **A meeting that repeats** is one item for each time it takes place, up to `days_ahead` (60).
- **Kept and not shown:** time blocked for oneself, birthdays, places of work.
- **The view `meetings`** says which recorded call took place for a meeting.

## Slack

An app with a bot token, invited to the channels it should read. A channel is read a day at a time, with the replies to that day's
messages. A private channel (`private = true`) shows to its own members only. Direct messages are never read.

With `read_by = "audience"` private channels show to all of the audience, as public ones do. A channel you share with a customer needs it: Slack
does not tell the addresses of the people on their side, so its members cannot be named, and without it nobody is shown such a channel.

`since = "2025-01-01"` leaves out what is older. Slack allows about 50 requests a minute for each kind and app. If another program reads
with the same app, `pause_ms = 2000` leaves it room.

A public channel that is archived is read once more like any other, and then stays as it is. A channel that the app was taken out of is held: nobody says any more who may
read it. What was said keeps the name the channel had then. A message that is deleted within a week (`look_back_days`) goes at the next
read, an older one at the next full listing.

`files = true` reads what is put into a channel, too: see [files](#what-files-say). It takes the right `files:read`. A file that lies elsewhere,
such as in a shared drive, is told by its name only.

A member of a private channel is known by their mail address in Slack, or by `keys = ["slack:U0123"]` in your `fabula.toml`.

`audience = "everyone"` is everyone in your `fabula.toml`. A guest of your workspace whom you list there reads every public channel.

A rule can name a channel by its name or by its id: `when = { source = "chat", stream = "C0123ABC" }`. **To hold a channel back, use
the id:** it stays when the channel is renamed. `fabula collect` prints the names, Slack shows the id under "About".

## GitHub

Issues and pull requests with their comments, and Markdown files. A fine-grained token with Read on Contents, Issues and Pull
requests is enough.

A private repository beside public ones needs a rule: `when = { source = "code", stream = "acme/secret" }` fits all of it,
`stream = "acme/secret issues"` and `"acme/secret files"` one part. `fabula status` tells of a rule that names a stream there is not.

## A CRM

**Twenty**, in the cloud or on a server of your own: companies, people, deals, notes and tasks, each tied to the company it is about. In
Settings, APIs & Webhooks, make a key with a role that may only read.

```toml
[sources.crm]
adapter = "http"
every = "1h"
audience = "everyone"
secrets = { token = "env:TWENTY_KEY" }

[sources.crm.config]
recipe = "twenty"
vars = { api = "https://api.twenty.com/rest", app = "https://acme.twenty.com" }   # your own server: https://crm.acme.example/rest
fields = { opportunities = { region = "region" } }                               # fields you made, by their name in Twenty's API
```

- **What the key's role may see, everyone in `audience` sees.** Fabula does not know who may see which record in Twenty.
- **A deleted record** goes at the next full listing, once a week: `full_every = "1d"` makes it a day.
- **A stage's date** is the day the deal was made, as Twenty keeps no other. If you have a field for the day it came to its stage, name it:
  `at = { opportunities = "inStageSince" }`.
- **A company's channel:** when your CRM has a field with the channel of each customer, `rooms = { companies = { chat = "slackChannelId" } }` ties all
  that is said there to the company, also on days when only your own people wrote. `chat` is the name of your Slack source, and the field holds the
  channel's id or its address. When people from outside write there and none is of that company, or two companies name one channel, it is
  tied to none. A person can say it too: `fabula join room:chat/C0123 domain:lake.example`, or
  the tool `belongs`, which takes a single talk too. A tie like this only holds back: it never opens a channel.
- **Whoever owns a deal or a task** is told as `owner`. Mails and meetings that Twenty syncs are not read: read the mailboxes themselves.

**Attio:** `recipe = "attio"` reads companies, people and deals, all of them each time, so `every = "6h"` is enough.

## Calls, bookings and outreach

Three built-in recipes. Each takes `vars = { since = "2026-01-01" }` for the first day to read.

```toml
[sources.calls]
adapter = "http"
every = "1h"
audience = "everyone"
config = { recipe = "granola" }
secrets = { token = "env:GRANOLA_KEY" }

[sources.bookings]
adapter = "http"
every = "1h"
audience = "everyone"
config = { recipe = "calendly" }
secrets = { token = "env:CALENDLY_TOKEN" }

[sources.outreach]
adapter = "http"
every = "1h"
audience = "everyone"
config = { recipe = "heyreach" }
secrets = { token = "env:HEYREACH_KEY" }
```

- **Granola** gives the notes that the key may read, each with its transcript. It tells the microphone of whoever recorded from everyone
  else: with one other on the call that is who spoke, with more it is "Someone else on the call". A note with no transcript is kept and not
  shown. What someone wrote for themselves during a call is not kept.
- **Calendly** gives each booking with everyone invited, the answers in the form and the `utm` words of the link. A booking is read again
  until 14 days after it took place, so that one who did not come is known. Its first read takes a second and a half for each booking.
- **HeyReach** gives the LinkedIn inboxes of everyone who sends with it, whole: also what no campaign wrote. Tell them, or give the source an
  audience of its own. A colleague whose account there has a private mail address needs `keys = ["linkedin:in/ann-lee"]` in your
  `fabula.toml`, or their words count as those of someone from outside.
- **Outreach that nobody answered** is searched like all else, and no model reads it: `reading = { answered_only = ["linkedin"] }` names the
  channels where that is so. Add your own, or say `[]`.

## Agreements

**DocuSign:** each envelope with who sent it, who signs, how far it is, and the text of its papers. It needs an app of your own (Settings, Apps and
Keys) with an RSA key pair, and once the consent of the person it reads for. [The recipe](../crates/fabula-modules/recipes/docusign.toml) says how.

```toml
[sources.agreements]
adapter = "http"
every = "1h"
audience = "owners"
secrets = { private_key = "file:secrets/docusign.pem" }

[sources.agreements.config]
recipe = "docusign"
vars = { integration_key = "…", user = "…", account = "…", host = "https://eu.docusign.net" }   # all from Apps and Keys
query = { envelopes = { user_id = "…" } }                                                       # only what this user sends
```

- **Everyone in `audience` sees all of it,** also what is signed with an employee or an investor. So give it an audience that may, or name a sender
  whose envelopes are all of one kind.
- **DocuSign has no right that only reads.** The recipe asks for lists and papers and sends nothing, but the key could do more: keep it as you
  keep a password.
- **An envelope is read again when its status changes.** One that was taken back stays, with `voided` as its status and why.

## Telegram

The chats that each of you gives to a bot, in their own Telegram. Groups are not read, and nothing from before the bot was connected.

1. Make a bot with @BotFather, turn on **Business Mode** for it, and use it for nothing else. Its token goes into `secrets`.
2. Whoever wants their chats here connects the bot themselves: Settings, Telegram Business, Chatbots. There they choose which chats it gets, and there they take
   it back. This takes Telegram Premium. The bot needs no right to answer, so leave that off.
3. `fabula check` tells the number of each account that connected the bot. Put those of yours into `accounts`, and as a key with the person.

```toml
[people.ann]
email = "ann@acme.example"
keys = ["telegram:123456789"]

[sources.telegram]
adapter = "telegram"
every = "10m"
audience = "everyone"
secrets = { token = "env:TELEGRAM_BOT_TOKEN" }
config = { accounts = ["123456789"] }      # read_by = "audience" shows the chats to all of the audience
```

- **A chat shows to the one of you who had it,** unless you say `read_by = "audience"`. Choose before you begin: what came in before a change of it stays
  hidden, as Telegram does not give it again. Tell those on the other side what you keep, where the law asks for it.
- **Of an account that is not in `accounts` nothing is kept.** Anyone in the world can connect a bot.
- **Telegram keeps a message for a day.** If Fabula stands still for longer, what was said meanwhile is not read. Two programs cannot read one bot.
- An edit and a deletion are followed for three days. A picture, a voice message or a file is named and not read. Chats with bots, and the one in which
  Telegram sends login codes, are left out.
- Tried against a stand-in, not yet against the live service.

## Pages that are watched

A competitor's prices, a provider's terms. `web` reads each page you list and keeps every version of what it says; what only a script writes it does not see.

```toml
[sources.rivals]
adapter = "web"
every = "1d"
audience = "everyone"

[sources.rivals.config]
pages = ["https://news.example/payments"]

[sources.rivals.config.companies]          # pages that belong to a company, by its domain
"bank.example" = ["https://bank.example/fees", "https://docs.bank.example/changelog"]
```

The module `changes` (on by default) says what came and what went, line by line: as `changed_pages` in the [brief](design.md), and in the view
`page_changes`. A line that only moved is no change.

## A website

Counts by day, and nothing of who came: `posthog` (visits by site and by where they came from), `google-analytics` (reads of each page, visits by kind of place)
and `search-console` (how often Google showed a page and somebody chose it). Each recipe says at its top which key it takes and what goes into `vars`.

```toml
[sources.site]
adapter = "http"
every = "1d"
audience = "everyone"
secrets = { token = "env:POSTHOG_KEY" }
config = { recipe = "posthog", vars = { project = "12345" } }
```

Each asks for the last sixty days, as late counts change a day for a while. What is older stays as it was.

## Databases

`sql` runs queries you write on Postgres or SQLite, read-only. See [recipes](recipes.md). Give it a user that may read only what the
queries name.

## Files

`folder` reads `.md`, `.txt`, `.vtt` and `.json` files, and the text of PDF, Word, Excel, PowerPoint, HTML and CSV ones. It looks for new ones at
the pace of `every`; `extensions` names those you want.

A `.md`, `.txt` or `.vtt` file may begin with a header between two lines of `---`. All of it is optional:

| Word | Meaning |
|---|---|
| `title` | Else the first heading, else the file's name |
| `date` | A day or a time: `2026-01-31`, `2026-01-31T09:00:00Z` |
| `participants` | Who took part: `Ann Lee <ann@acme.example>, Vic Reed <vic@fund.example>`. An address ties them to their company |
| `channel` | `call`, `mail`, `chat`, `doc` or a word of your own. Without it, a file with participants is a call and any other a doc |
| `url` | Where it is elsewhere |

In a call, a mail or a chat each line is `Name: words`, and a first name is enough. A `.vtt` file gives the speakers itself. A `.json` file is
[a document](adapter-protocol.md#the-document) as an adapter gives it.

## What files say

Mail, Slack and folders give the text of PDF, Word, Excel, PowerPoint, HTML, CSV and plain files, old `.doc`, `.xls` and `.ppt` ones too.

- **No picture is read.** A scan has no text, and Fabula says so in its place, as it does of a file with a password or one that is damaged.
- **The text is kept, not the file.** Of one with more than 400,000 characters the first part is kept; one larger than 25 MB is not read, and with
  `imap` only the first 4 MB of a mail are fetched.
- **Nobody's word.** What a file says is found and shown. No model reads it with the mail, and it is never a quote for a claim: whoever sent
  it need not have written it.
- **Each file is read by a program of its own,** which has none of your keys and is stopped after a minute or at 1 GB of memory. So a file made
  to do harm, or only damaged, takes nothing else down.
- **Mails that are held already** get the text of their files when all are fetched again: `fabula collect mail --full`.

## Anything else

A [recipe](recipes.md) for an API that lists JSON, or [a program of your own](adapter-protocol.md).

## What was tried against the real thing

| Adapter | Tried against |
|---|---|
| `imap` | Dovecot 2.4, with a password. Not yet: signing in with a token |
| `gmail`, `google_calendar` | Google Workspace, with a service account |
| `ics` | Made-up calendars only |
| `github`, `web`, `sql` (Postgres) | The live services |
| `http` with `attio`, `calendly`, `docusign`, `github-releases`, `granola`, `heyreach`, `stripe` | The live services |
| `http` with `twenty` | Twenty 2 on a server of its own. Not yet: its cloud |
| `slack` | Public channels of a live workspace. Private ones: a stand-in only |
