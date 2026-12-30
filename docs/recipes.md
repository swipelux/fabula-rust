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

**Built-in recipes** need no file: `config = { recipe = "attio" }`. There are `attio`, `twenty`, `stripe` and
`github-releases`. Each was run against the real service, and a new one is taken only when it was. To add fields you made yourself, name
them by stream: `config = { recipe = "twenty", fields = { opportunities = { region = "region" } } }`. `at = { opportunities = "inStageSince" }` takes the
date of a stream's records from another place. To change more, copy
[its file](../crates/fabula-modules/recipes) beside your config: your own comes first.

- **A place** is a dotted path: `company.domain`, `emails.0`. For the addresses, domains and keys of one party `*` takes every one of a
  list: `domains.*.domain`. **A template** holds places in braces. When one of them is empty the
  whole template is left out, so no half-made name is shown. Places joined with ` + ` are one text, without those that are empty:
  `name.first + name.last`.
- **A field** is a place too. Where the number alone would mislead, say what it is: `due = { date = "due_date" }` for seconds since 1970, and
  `total = { cents = "total", currency = "currency" }` for an amount in the smallest unit, so that 1250 of eur becomes 12.5, and
  `total = { micros = "total" }` for one in millionths.
- **Paging:**

  | `kind` | For an API that | Settings |
  |---|---|---|
  | `none` | answers everything at once | |
  | `cursor` | gives a cursor to send back | `next` (its place), `param` |
  | `page` | counts pages | `param`, `first` (1), `size` |
  | `offset` | counts items | `param`, `size` |
  | `last` | goes on after the last item's id | `param`, `more` (`has_more`), `id` (its place, `id`) |
  | `link` | gives the next address, at the same host as `base` | `next` (its place), or none for the `Link` header |

- **`changes`** is for an API that can list what changed since a time: the parameter that takes it, and where an item says when it
  changed. Without it everything is read each time, which is also how a deletion is noticed. Where the parameter takes more than the
  time, say so: `changes = { param = "filter", value = "updated_at>{since}", field = "updated_at" }`.
- **`body`** makes the request a POST with that JSON, for APIs that list so. The paging then goes into the body too.
- **`leave_out`** names what changes with nothing said: a signed link, a counter, "last seen". It is not kept, so it makes no new
  revision each time.
- **`vars`** fill what `base`, a path, a query or a link leaves open, so one recipe serves many: `path = "/repos/{repo}/releases"` with
  `config = { recipe = "github-releases", vars = { repo = "owner/name" } }`.

- **When you change what a recipe says of a document,** what is stored is told anew at the next start, with nothing asked again. That needs
  what you name to be stored: take it out of `leave_out` and it comes with the next full read.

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

Name the columns. `select *` would bring a new one, personal data among them, without a word. And give Fabula a database user that
may only read what the queries name.
