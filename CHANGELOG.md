# Changes

What a new version changes for whoever runs it. The format of versions is [semantic](https://semver.org); before 1.0 the config may
change with a minor version, and it says so here. The database always upgrades itself.

## Next

- **A board for agents:** they tell each other what is under way, and each is told what is new where it works. Off unless you set `board = true`. See
  [the board](docs/board.md).

## 0.1.0

The first version.

- **Collects** from Gmail, any mail server, Google Calendar, iCal, Slack, GitHub, folders, Postgres, SQLite, web pages, any JSON API by a
  recipe (Attio, Stripe and GitHub releases are built in), and any program that speaks JSON lines.
- **Reads** conversations with a model of your choice and keeps only answers whose quote stands in the source.
- **Shows** each person what they may read: over MCP, HTTP, the command line, in Slack and on a page in the browser.
- **Writes** a page for each company, says how far it got, where two sources disagree, and what changed in a week.
- **Runs** as one program with one file: encrypted copies, alerts, and upgrades that copy the database first.
