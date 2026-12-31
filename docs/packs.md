# Packs

A pack is a folder of text files that says what your company wants to know. It holds no code but SQL. Built in are `base` (for anyone) and
`sales` (adds to `base`). Yours goes beside `fabula.toml`:

```
fabula.toml            packs = ["ours"]
packs/ours/pack.toml   any number of .toml files
```

A pack can start from another: `extends = ["sales"]`. What has the same `id` as something there replaces it.

The examples below name the sources `crm` and `billing`. Write the names your own `fabula.toml` has: one that is not there is a
mistake, and Fabula says so at its start.

## Questions, for `reading`

```toml
[[questions]]
id = "budget"                      # the topic of the claims it makes
ask = "What budget does the other party name?"
guide = "As they said it, with the currency."
values = []                        # the only answers there are; leave out for a short text
many = false                       # several answers in one text
said_by = "them"                   # whose words count: them, us; leave out for either
channels = ["call", "mail"]        # leave out for every conversation
```

An answer of more than one word or sentence has parts:

```toml
[[questions]]
id = "price"
ask = "What does the other party pay today?"
many = true

[questions.parts]
amount = { needed = true, quoted = true }              # no answer without it, and it must stand in the quote just so
per = { values = ["month", "year", "once"] }           # the only words there are for it
what = { about = "What it is for, in a few words." }
```

Its claim holds them together: `select value ->> 'amount', value ->> 'per' from claims where topic = 'price'`. One part that cannot be so, a word
that is none of its `values` or an amount that nobody said, and the whole answer is refused. A part that was not said is left out.

What it finds can end later: a promise is kept, a refusal is lifted. Say how, and what shows it:

```toml
[[questions]]
id = "promise"
ask = "What did someone promise to do?"
many = true

[questions.ends]
kept = "It was done or delivered, and not only promised once more."
withdrawn = "One side says that it no longer stands."
```

With `[modules] outcomes = true` later talks with the same company are read for it, and the view `matters` and the tool of that name tell what is
`open`, what ended, and by which words. `ends` changes nothing in how the question is asked, so nothing is read again for it.

An answer counts only with a quote that stands in the text. When you change a question, what was read is read again; with
`reading = { on_change = "keep" }` it waits until you run `fabula rerun read`.

## Sections, for `pages`

```toml
[[sections]]
title = "Where we stand"
about = "What they want from us and what was last agreed. Two to five lines."
```

## Stages, for `stages`

A ladder from the first step to the last. A company is as far as the last step it reached, and each step says what shows it.

```toml
[[stages]]
id = "talked"
title = "They talked with us"
when = [{ channels = ["call", "mail"], spoke = true }]        # someone of theirs said something

[[stages]]
id = "agreed"
title = "They accepted the price"
when = [{ topic = "price_reaction", is = ["accepted"] }]       # a claim, with one of these values

[[stages]]
id = "customer"
title = "Customer"
when = [{ source = "crm", field = "stage", is = ["won"] }, { label = "customer" }]   # any one of them is enough

[[stages]]
id = "lost"
title = "Lost"
ends = true                                                    # off the ladder, until they climb again
when = [{ source = "crm", field = "stage", is = ["lost"] }]
back_at = "agreed"                                             # the lowest stage that brings them back; without it any does
```

`now = true` on a stage that ends something is for a field that says how it is now and not since when, such as "left us" on the company's record: it
holds for as long as the record says so, whatever came before or after.

Where many records fit and only some of them mean it, ask for words in the title: `{ source = "papers", field = "status", is = ["completed"], titled =
["master services agreement", "msa"], not_titled = ["amendment"] }`. They are whole words, however they are written: `Lake_MSA-v2.pdf` has `msa`.

A field that holds several values, such as customer and partner, shows a stage when one of them is named. The same goes for labels.

A pack with stages replaces the ladder of the packs before it as a whole.

## Facts that should agree, for `conflicts`

```toml
[[same]]
id = "country"
ask = "In which country is the company registered?"
places = ["crm.country", "billing.country"]                   # source.field; claims of the topic `country` count too
```

When two places differ, the tool `conflicts` gives the question, both values and where each stands. A person settles it with
`correct`. It is asked again only when something new is said.

## Views, for `query`

A question that people and agents ask often gets a name, and is then asked like any other view:

```toml
[[views]]
id = "quiet_customers"
about = "Customers nobody has talked with for a month, the one that went quiet last first."
query = """
select e.id, e.name, e.last_at from entities e join labels l on l.entity_id = e.id
where l.label = 'customer' and e.last_at < datetime('now', '-30 days') order by e.last_at desc
"""
needs = "labels"                                               # left out while there is no such view
```

One SELECT (SQLite) over the views that `fabula about` lists, your own among them. It reads no table, so nobody gets more from it than they may
see: the same view gives two people two answers. `about` is what an agent goes by, so say what a row is. What is wrong with a view is told when
Fabula starts.

## What to show, in a brief and of a company

```toml
[[in_brief]]
id = "payments"                    # the name of the section in `brief`
query = "select company, sum(amount) as paid from payments where at >= ?1 group by 1 order by 2 desc"

[[of_company]]
id = "paid"                        # shown wherever a company is opened, and before a call with it
one = true                         # one row, shown as it is; without it, a list
query = "select count(*) as payments, sum(amount) as paid from payments where company_id = ?1"
```

Each is one SELECT over the readers' views, so everyone gets the answer from what they may see. In a brief `?1` is the moment it begins with and `?2` now;
it is told of all of us, and not of one. Of a company `?1` is its id. `needs = "payments"` leaves one out while there is no such view.

## Terms, for `terms`

```toml
[[terms]]
id = "take_rate"
name = "Take rate"
also = ["our margin"]              # what else people call it
means = "What we keep of each payment, in percent of its amount."
views = ["payments"]               # where it is
query = "select week, take_rate from payments"   # one SELECT that gives it; may be left out
```

An agent asks `terms` for a word before it writes SQL, and gets the term, a topic, a measure or a view that fits. A query that names a view or
a column there is not is told which there are. `[modules] glossary = { gaps = "owners" }` counts what was asked for in vain, for that audience alone, in the
view `gaps`: what is asked for often belongs into a pack. A name that somebody asked for may be among it.

## Measures, for `snapshot`

```toml
[[measures]]
id = "stage"
about = "How far each company is"
query = "select entity_id as key, stage as value, rests_on from stages"
needs = "stages"                                               # left out while there is no such view
```

One SELECT over the views that `fabula about` lists. It gives `value`, and may give `key` (what it is of) and `rests_on` (the item or
claim that shows it). `?1` is where the week begins and `?2` where it ends. A row about a company must have `rests_on`, so that it
can be taken back.

The tool `changes` then tells what changed in a week against the one before, and what shows each change.

The first week is written down once every source was read to its end and worked through, or a week after the first reading at the latest.
Before that it would make all of the next week look new.
