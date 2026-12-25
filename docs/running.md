# Running it for years

One program, one file `fabula.db`, one config. `fabula run` collects, works, answers and never needs a second process.

## Start it with the machine

[A systemd unit](../examples/run/fabula.service) for Linux, [a launchd file](../examples/run/com.example.fabula.plist) for macOS. Stop it
with the usual signal: what is under way is finished first, and what is not is taken up again at the next start.

**Start it again after you change `fabula.toml`.** It reads the file at its start only. Someone you took out keeps their key's rights until
then.

`fabula status` says how it goes and what needs you. It ends with an error code when something does, so any monitor can ask it. It needs
none of your secrets, and neither does `fabula key`.

## When someone leaves

Take them out of `fabula.toml`, run `fabula key revoke <name>`, and start Fabula again. `fabula key list` says who has one. Let an agent that acted for them act for someone
else: its old keys then open no more, and it needs a new one.

**Someone gets another address:** `[people.ben] email = "ben.wood@acme.example", former = ["ben@acme.example"]`. Else the mails and meetings for the
old one do not show to them. `fabula status` asks for it.

If the mail address of someone who left goes to someone new, write since when: `[people.sam] email = "sam@acme.example", since = "2026-03-01"`. What was sent to
the address before is not for the new Sam.

## Be told when something needs you

```toml
[modules.alerts]
webhook = "env:ALERTS_WEBHOOK"     # takes {"text": …}: Slack, Mattermost, Google Chat
# command = ["mail", "-s", "Fabula", "you@acme.example"]       # or a program, with the text on its input
alive = "env:HEALTHCHECK_URL"      # asked every 5 minutes; a watcher elsewhere tells you when it stops
after_minutes = 30
```

It tells what `status` does: a source that cannot be read, a listing that lost too much, a step that is stuck, a model that does not
answer, a job that failed. Once when it has lasted `after_minutes`, again each day, and once when it is over. Messages hold names of
sources, ids and counts. A channel's name and the words of an error stay in `fabula status`.

**Set `alive`.** A program that is down cannot tell you so itself.

## What a model costs

`calls_per_day` of each model is a limit for one UTC day, 500 unless you say otherwise. When it is reached nothing fails: what is left waits for the
next day, the newest first. `fabula status` says how many calls there were and of how many. When you raise the limit, start Fabula again.

What was read is not sent again when only Fabula or its config changed. Only another text, another question or another model is new work, and
with `reading.on_change = "keep"` the last two wait until you ask for them.

## Copies

```sh
fabula backup-key > secret.key     # writes backup.pub, and shows the secret key once
```

Put the secret key into a password manager and delete the file. Without it no copy opens.

```toml
[modules.backup]
key = "file:backup.pub"
folder = "/mnt/other-disk/fabula"
keep = 14
then = ["rclone", "copy", "{file}", "remote:fabula"]       # take it to another place
# try_with = "file:secret.key"     # really restore each copy after it is made
```

Each day Fabula copies the database while everything goes on, checks that the copy is sound, packs and encrypts it, and only then
removes the oldest. A copy that could not be made or taken elsewhere is a trouble in `status` and an alert.

With `try_with` each copy is restored and compared. The secret key then lies on this machine, where the database is too; what it still
protects is the place the copies go to. **Keep the key somewhere else as well.**

**Get it back:** stop Fabula, and move `fabula.db` away together with `fabula.db-wal` and `fabula.db-shm` if they are there. What is left of
the old database would be mixed into the copy, so `restore` refuses while they are.

```sh
fabula restore fabula-2026-….db.zst.age --key secret.key                  # only try it
fabula restore fabula-2026-….db.zst.age --key secret.key --to fabula.db   # nothing may be there yet
```

The files are plain [age](https://age-encryption.org) and zstd, so they open without Fabula too:
`age -d -i secret.key FILE | zstd -d > fabula.db`. Post-quantum keys need age 1.3 or newer.

A copy holds what was collected and what was made from it. It does not hold `fabula.toml`, your packs and your secrets: keep the first
two in a repository of your own. **Access keys do not come back:** one that you took back since would open again. Make new ones with
`fabula key add <name>`.

## Changing a source

- **Ask for less,** by another folder, a narrower query, fewer channels: after the next read what is left out shows to nobody.
- **Take a source out:** it shows to nobody. If one of the same name comes back, what the old one gave waits until it is given again.
- **Give a source another name:** it is another source. All is read again, and what was told about the old items goes with them.
- **Stop reading one and go on showing it:** `enabled = false`.

`fabula status` names what is held because its source no longer says who may read it.

## Upgrades

Stop it, put the new program in place, start it. When tables change, the database is first copied to `fabula.db.before-…` beside
itself; remove that file once all is well. To go back, stop, move `fabula.db`, `fabula.db-wal` and `fabula.db-shm` away, put the old
program and that file in place, and start. Keys that you took back since open again: take them back once more.

**To copy the database by hand,** stop Fabula first. All of it is then in `fabula.db`; while it runs, a part is in `fabula.db-wal`.

A newer version may parse or read items again. Work that costs money is only done again by itself when `reading.on_change` is
`rerun`; with `keep`, `fabula rerun read` first says how many it would be.

An older Fabula refuses a database a newer one has changed.

## How large

Tried on a Mac that had much else to do, with 120,000 made-up records whose stage says who may read: 19 minutes to work through all of them,
0.5 GB on disk. Items show once all records are worked through. Most questions took under a second or two; one that joined all people to all
items 7.

After that, only what changed is worked through. The first question after a start
waits for the disk.
