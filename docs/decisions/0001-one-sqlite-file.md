# 1. One SQLite file

**Decided:** 2026-12-23

Everything is in one SQLite database: raw items, claims, queue, word index. There is no storage interface to swap it.

**Why**
- Setup is the first thing a new user meets. One file needs no server, and a backup is a copy.
- A company's text is small. Tens of thousands of conversations are a few gigabytes. One process writes; many read.
- SQLite's FTS5 ranks by BM25. Postgres's own ranking does not, and the extensions that do are not on every host.
- Tests run on a real database in milliseconds, so there is no mock to be wrong.
- Projects that kept several databases behind an interface paid for it in thousands of lines and in features missing on some.

**What it costs**
- One machine writes. A second host for the same brain is not possible.
- Large joins are slower than in Postgres. Heavy numbers are worked out by jobs and stored.

**Look again when** one company passes about five million passages, or needs two hosts to write.
