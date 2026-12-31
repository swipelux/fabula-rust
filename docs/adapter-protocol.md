# Writing an adapter

An adapter reads one kind of system. There are three ways to have one; take the first that fits.

1. **A recipe.** The system has an API that lists JSON: write no code, see [recipes](recipes.md).
2. **A program,** in any language, that speaks JSON lines. This page.
3. **A Rust type** that implements `Adapter` from `fabula-protocol`, built into Fabula.

The last two keep the same contract and pass the same test: `fabula test-adapter <source>`.
[`examples/adapter-python`](../examples/adapter-python/adapter.py) is a whole adapter in one file.

## Who does what

| You | Fabula |
|---|---|
| Sign in, page through lists, turn an item into a document | Store every item whole, with its history |
| Say what a read covered | Tell what was deleted, and doubt a listing that lost too much |
| Choose what a cursor is | Save it, together with the items before it, and give it back |
| Say what went wrong, in one of six classes | Wait, try again or call a person |

Keep nothing between two runs. The cursor is all the memory you have.

## The messages

Fabula starts your program, writes one JSON object a line to its standard input and reads one a line from its standard output.
Standard output is for messages only. Log to standard error.

| Fabula writes | You answer with |
|---|---|
| `{"type":"info"}` | `info`: what you are. Sent before any config, so do not need one |
| `{"type":"start","protocol":1,"config":{…},"secrets":{…}}` | `ready` |
| `{"type":"check"}` | `checks`: what you tried, and what to do about each that failed |
| `{"type":"streams"}` | `streams`: the parts that are read on their own |
| `{"type":"read","stream":"…","mode":"full","cursor":…}` | any number of `item`, `seen`, `gone`, `readers`, `failed`, `checkpoint`, then `done` |
| `{"type":"normalize","stream":"…","id":"…","raw":"…"}` | `document` |

Any of them can be answered with `error` instead.

**To parse what is stored, Fabula starts your program without its secrets:** `"secrets":{}`, then `normalize` only. So answer `ready` to that
too, and miss a secret no sooner than you need it.

```json
{"type":"info","kind":"lines","title":"…","summary":"…","document_version":1,"config_schema":{},"secrets":[{"name":"token","help":"…","required":true}]}
{"type":"checks","checks":[{"what":"open the list","ok":false,"fix":"give the token the right `read`"}]}
{"type":"streams","streams":[{"name":"records","changes":true}]}
{"type":"item","id":"42","json":{"any":"thing"},"changed_at":"2026-01-31T09:00:00Z","readers":"as_configured"}
{"type":"seen","id":"43"}
{"type":"gone","id":"44","by":"event"}
{"type":"readers","readers":"as_configured"}
{"type":"failed","id":"45","error":{"class":"permanent","message":"the file is locked"}}
{"type":"checkpoint","cursor":{"any":"thing"}}
{"type":"done","everything":true}
{"type":"error","class":"rate_limited","message":"slow down","retry_after_seconds":60}
```

## Reading

- **`mode` is `full`** when everything is wanted, and `changes` when only what is new since `cursor` is. Fabula asks for `full`
  first, then once a week, and when the config changed. A stream with `"changes": false` is always read in full.
- **`known`** comes with some of the later full reads: the last cursor there was. If your items never change once they are there,
  as mails do not, list them all, say `seen` for those the cursor stands behind and give only the rest. If you do not look at it you
  read everything, which is right too, only slower.
- **An item's `id`** is the source's own and lasts as long as the thing does. Give the content as `json` or `text`, as the source
  gave it. Leave out what changes with nothing said: view counts, reactions, signed links. Each of them would be a new revision.
- **`checkpoint` means: everything up to here was given.** Take the cursor from before you start reading, not from after: what
  changes meanwhile is then read twice instead of never. If items come in no order, send one checkpoint at the end.
- **`everything` is a promise.** What you did not give is then taken as deleted. Say `true` only for a full read whose paging came
  to its end. If an item could not be read, say `failed` for it; do not skip it in silence.
- **`gone`** is for what the source itself tells you: `event` (it sent word), `lookup` (asked for by id, it is not there), `mark`
  (the item is marked deleted).

## Who may read an item

`readers` is `"as_configured"` when the source lets everyone in it read this, `{"only": ["ann@acme.example"]}` when it keeps a list
(mail addresses, or ids as `slack:U0123`),
and `"unknown"` when it keeps one that you could not read. **Unknown is not empty and not everyone:** say so, and the item is held
until you can. A list only ever narrows what the config allows. `{"also": ["ben@acme.example"]}` adds to the list: for one item that you meet
in several places, such as a mail in two mailboxes. Give it once for each, the same to the letter: another content under the same `id`
starts the list anew, as who had the one says nothing of who may read the other.

If one list is for a whole stream, as with a channel, also say it at the start of each read:
`{"type":"readers","readers":{"only":["ann@acme.example"]}}`. It then counts at once for everything that was given before.

**A stream's `name` is for ever, its `title` for people.** Where the source has an id, use it as the name:
`{"name":"C0123","title":"board","changes":true}`. Else a channel that takes the name of another would take its place.

**A stream you no longer name is held.** It may have been closed to those who read it, so what Fabula has of it is not shown until you
name it again. If nothing new will come and who may read it stays as it is, as with a channel that was archived, go on naming it with
`"closed": true`: it is not read any more, and shows as before.

**A setting that decides who may read** has `"decides_readers": true` beside its type in your `config_schema`. When the operator changes
it, all you gave is held until you give it again.

## Errors

| `class` | When | What Fabula does |
|---|---|---|
| `auth` | The key is wrong, expired or lacks a right | Stops, tells the operator |
| `config` | The config names what is not there | Stops, tells the operator |
| `rate_limited` | You were told to slow down | Waits `retry_after_seconds` |
| `transient` | A timeout, a 5xx | Tries again in some minutes |
| `permanent` | It will fail the same way next time | Tries at the next turn, tells the operator |

Never put a secret or an item's text in a message.

## The document

`normalize` says what one item says. The same bytes give the same document: no network, no clock. Raise `document_version` when
its result changes, and every stored item is parsed again, with no call to the source.

```json
{
  "kind": "conversation",
  "channel": "mail",
  "title": "Your offer",
  "url": "https://…",
  "at": "2026-01-31T09:00:00Z",
  "parties": [
    {"name": "Vic Reed", "keys": [{"kind": "email", "value": "vic@fund.example"}], "role": "author"},
    {"name": "Robo", "kind": "bot"}
  ],
  "segments": [
    {"speaker": 0, "at": "2026-01-31T09:00:00Z", "text": "We need it by May."},
    {"speaker": 0, "role": "quoted", "text": "> When do you need it?"}
  ],
  "fields": {"folder": "inbox"},
  "noise": null
}
```

- **`kind`**: `conversation` (people talked), `text` (written to be read), `record` (a row a system keeps), `event`.
- **`channel`**: one word a reader would use: `call`, `mail`, `chat`, `issue`, `doc`, `crm`.
- **`parties`** are whoever took part. A key identifies one person or company and nobody else: `email`, `domain`, or an id of your
  system. A name is not a key. Do not say whose side anyone is on: Fabula knows its own people.
- **`segments`** are the text, in order, one per speaker's turn or paragraph. Mark copied text `quoted`, automatic text
  `system` and what a file says that came along `file`: none of them is ever a quote for a claim, and a model that reads the item is not
  given the last.
- **`noise`**, with why, for what nobody should read: a newsletter, a day on which only bots wrote. It is kept and not shown.

## What separates programs, and what does not

Your program gets its own source's config and secrets, and of our environment only `PATH`, `HOME`, the language and the folder for
temporary files. It runs with the rights of whoever started Fabula. That keeps a mistake on its side of the pipe. It does not make a
program you do not trust safe to run.
