# Recipes

Many tools have an API that lists JSON. The `http` adapter reads any of them by a recipe: where the lists are, how they page, and
which value is what. No code.

```toml
[sources.releases]
adapter = "http"
audience = "everyone"
config = { recipe = "recipes/releases.toml" }
secrets = { token = "env:EXAMPLE_TOKEN" }
```

```toml
# recipes/releases.toml
base = "https://api.example.com/v1"
headers = { authorization = "Bearer {token}" }   # any secret of the source, by its name
pause_ms = 200                                   # the least time between two requests

[[streams]]
name = "deals"
path = "/deals"
query = { limit = "100" }
items = "data"                 # where the list is in an answer; leave it out when the answer is the list
id = "{id}"                    # what makes an item's id
paging = { kind = "cursor", next = "paging.next", param = "after" }
changes = { param = "updated_since", field = "updated_at" }

[streams.document]
kind = "record"
channel = "crm"
title = "{name} ({stage.title})"
url = "https://app.example.com/deals/{id}"
at = "updated_at"
text = ["description"]
fields = { stage = "stage.title", amount = "amount" }

[[streams.document.parties]]
list = "contacts"              # one party for each; leave it out when the record is about one
name = "name"
email = "emails.*"
role = "contact"

[[streams.document.parties]]
organisation = "company.name"
domain = "company.domain"
```

**Built-in recipes** need no file: `config = { recipe = "attio" }`. There are `attio`, `calendly`, `docusign`, `github-releases`, `google-analytics`,
`granola`, `heyreach`, `posthog`, `search-console`, `stripe` and `twenty`. Each was run against the real service, and a new one is taken only when it was. To add fields you made yourself, name
them by stream: `config = { recipe = "twenty", fields = { opportunities = { region = "region" } } }`. `at = { opportunities = "inStageSince" }` takes the
date of a stream's records from another place, and `query = { opportunities = { filter = "…" } }` asks its list for less. `rooms = { companies = { chat =
"slackChannelId" } }` says that a company's record names its channel of the source `chat`, by the id or the address ([how that ties what is said
there](sources.md#a-crm)). To change more, copy
[its file](../crates/fabula-modules/recipes) beside your config: your own comes first.

- **A place** is a dotted path: `company.domain`, `emails.0`. For the addresses, domains and keys of one party `*` takes every one of a
  list: `domains.*.domain`. **A template** holds places in braces. When one of them is empty the
  whole template is left out, so no half-made name is shown. Places joined with ` + ` are one text, without those that are empty:
  `name.first + name.last`. `title` and `at` take several too, and the first that the record has counts:
  `at = ["starts_at", "created_at"]`.
- **A field** is a place too. Where the number alone would mislead, say what it is: `due = { date = "due_date" }` for seconds since 1970, and
  `total = { cents = "total", currency = "currency" }` for an amount in the smallest unit, so that 1250 of eur becomes 12.5, and
  `total = { micros = "total" }` for one in millionths.
- **Paging:**

  | `kind` | For an API that | Settings |
  |---|---|---|
  | `none` | answers everything at once | |
  | `cursor` | gives a cursor to send back | `next` (its place), `param`, and `more` where the last answer gives a cursor too: the place that says whether anything follows |
  | `page` | counts pages | `param`, `first` (1), `size` |
  | `offset` | counts items | `param`, `size` |
  | `last` | goes on after the last item's id | `param`, `more` (`has_more`), `id` (its place, `id`) |
  | `link` | gives the next address, at the same host as `base` | `next` (its place), or none for the `Link` header |

- **`changes`** is for an API that can list what changed since a time: the parameter that takes it, and where an item says when it
  changed. Without it everything is read each time, which is also how a deletion is noticed. Where the parameter takes more than the
  time, say so: `changes = { param = "filter", value = "updated_at>{since}", field = "updated_at" }`. `back = "2d"` begins that much
  before the last read, for what comes in late. Where `param` goes by when a thing takes place and not by when it changed, as with
  bookings, add `ahead = true`: the next read then goes on from the time of this one, less `back`.
- **`body`** makes the request a POST with that JSON, for APIs that list so. The paging then goes into the body too.
- **`leave_out`** names what changes with nothing said: a signed link, a counter, "last seen". It is not kept, so it makes no new
  revision each time. It is also for what nobody should have here, such as a link that calls a meeting off: `guests.*.cancel_url`.
- **`deleted`** is a place that holds something only when the item is marked as deleted: `deleted = "deleted_at"`.
- **`noise`** is what is kept and not shown: `noise = [{ without = "transcript", why = "no transcript yet" }]`, or by a value:
  `noise = [{ at = "status", is = ["draft"], why = "a draft" }]`.
- **`vars`** fill what `base`, a path, a query or a link leaves open, so one recipe serves many: `path = "/repos/{repo}/releases"` with
  `config = { recipe = "github-releases", vars = { repo = "owner/name" } }`. What the recipe itself says under `vars` counts where the
  source says nothing.
- **`first`** asks something once before anything is listed, such as which organisation a key belongs to:
  `first = { me = { path = "/users/me" } }`, and then `query = { organisation = "{me.organisation.id}" }`.

- **When you change what a recipe says of a document,** what is stored is told anew at the next start, with nothing asked again. That needs
  what you name to be stored: take it out of `leave_out` and it comes with the next full read.

## What a list does not say

Many lists name their items and little more. `more` asks for the rest of each:

```toml
[[streams.more]]
path = "/calls/{id}"           # without `into`, the answer takes the place of what the list gave
query = { include = "transcript" }

[[streams.more]]
path = "/calls/{id}/guests"
items = "data"                 # a list in the answer, with `paging` as above: every page of it is read
into = "guests"                # where it is put in the item
```

```toml
[[streams.more]]
each = "documents"             # asked once for each of a list in the item, which the templates know as `each`
only = { at = "type", is = ["content"] }
path = "/envelopes/{id}/documents/{each.id}"
file = "{each.name}"           # the answer is a file with this name
into = "says"                  # a place in that one of the list
```

- **A file becomes text:** PDF, Word, Excel, PowerPoint and plain ones, [as from a mail](sources.md#what-files-say). At `into` stand its `name`, its
  `parts` (pages) and, where it could not be read, `why`. `said = [{ list = "documents.*.says.parts", text = "{}" }]` makes them the text of
  the document.
- **Each item costs a request.** So a full read passes over an item that lies before the last read by its `changes.field`: it is held as
  it is.
- **`path` may be an address that the item gives,** `"{url}/guests"`. It must be at the host of `base`: the key goes nowhere else.
- **An item that is not there when it is asked for** is gone. One of which a part is missing is told as failed, and holds up no other.

## Signing in

Where a key is not what is sent with each request but is changed for a token first:

```toml
[sign_in]
url = "https://accounts.example.com/oauth/token"
form = { grant_type = "client_credentials", client_id = "{client_id}", client_secret = "{client_secret}" }
```

The names in braces are secrets of the source, and the token is `{token}` in `headers`. It is asked for anew before it runs out. A service that wants a
signed paper (a JWT) gets one: what `jwt` says, with the times, signed with the secret `private_key`.

```toml
[sign_in]
url = "https://accounts.example.com/oauth/token"
form = { grant_type = "urn:ietf:params:oauth:grant-type:jwt-bearer", assertion = "{jwt}" }
jwt = { iss = "{app}", sub = "{user}", aud = "accounts.example.com", scope = "read" }      # `app` and `user` from `vars`
```

## Numbers by day

A service that counts gives a list that goes back only so far. `only_of_late = true` on the stream says so: what is older and no longer in the list is kept, and not
taken for deleted. `{today}` and `{today-60}` in a path, a query or a body are days, for a service that takes no other word for one. A row that is itself a list
has its places by number: `views = "8"`.

## Who said what

A list of messages or of turns in a call becomes a conversation:

```toml
[streams.document]
kind = "conversation"
channel = "call"
title = "{title}"

[[streams.document.parties]]
name = "owner.name"
email = "owner.email"
role = "host"

[[streams.document.parties]]
list = "guests"
name = "name"
email = "email"
role = "guest"

[[streams.document.said]]
list = "turns"                 # or `days.*.turns`
text = "{text}"
at = "started_at"
speaker = "speaker"            # a name, an address or a key of a party, or a word that `roles` explains
roles = { mic = "host" }       # what the source calls them, and their role above
others = "Someone else"        # who it was when nobody can say
join = 1500                    # turns of one speaker that follow each other are one, up to so many characters
```

- **Someone in two lists is told once,** as what they were called first.
- **Nobody is guessed.** Where `roles` and names do not say who spoke, and one party alone is left, it was that one. With more of them the
  words are those of `others`, or of nobody.
- **`by = "guest"`** in place of `speaker` is for words that are all one party's, such as the answers in a form.
- **`keys = { linkedin = "profile_url" }`** ties a person to the same one in another source, however each writes the address of their page.

Try it: `fabula check <source>`, then `fabula test-adapter <source>`.

The `sql` adapter describes its rows in the same way:

```toml
[sources.shop]
adapter = "sql"
audience = "everyone"
secrets = { url = "env:SHOP_DATABASE_URL" }      # Postgres; for SQLite: config.file

[[sources.shop.config.streams]]
name = "accounts"
query = "select id, name, domain, plan, created_at from account"
document = { channel = "product", title = "{name}", at = "created_at", fields = { plan = "plan" }, parties = [{ organisation = "name", domain = "domain" }] }
```

A long query may stand in a file beside the config: `query_file = "queries/accounts.sql"` in place of `query`. Postgres stops one that runs longer
than a minute; `most_seconds` in the config changes that.

Name the columns. `select *` would bring a new one, personal data among them, without a word. And give Fabula a database user that
may only read what the queries name.
