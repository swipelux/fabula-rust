# 2. The database keeps the rule on who reads what

**Decided:** 2026-12-23

A reader may send SQL of their own (`query`), so the rule on who sees what cannot live in the tools.

**How it works**
- A reader's connection is read-only. SQLite asks our authorizer about every table a statement touches.
- For each reader view there are two: `claims`, which readers name, over `claims_<secret>`, which holds the rule. The secret
  is random and made for that connection. The authorizer lets base tables be read only from inside a view with the secret.
- SQLite's catalog, pragmas, `attach`, writes and extensions are refused.

**Why the secret.** SQLite tells the authorizer the name of the view that reads a table, and it gives the name of a CTE in the
same way. `with claims as (select * from claim) select * from claims` therefore looks like our own view and read hidden rows
when we tried it. A name nobody can guess closes this without parsing SQL ourselves.

**Why the fence** (added 2026-12-24, after a review broke it). A rule inside a view is not asked first: SQLite works the view into the
question and may try the question's own conditions on a row before the rule turns it away. `select id from claims where
json_extract('{}', value) is null` then failed with the hidden value in its error. Hiding the words is not enough, as a condition that
takes long tells as much by the time it needs. So SQL that a reader wrote runs on views with `limit -1` between the rule and the
question, which SQLite keeps apart: each view is answered first. What goes wrong while a question runs is told with one fixed sentence.
No index reaches through the fence, so our own tools' SQL, which holds no condition of a reader's making, runs without it.

**Also considered**
- *Checking the SQL with a parser.* Two parsers never agree on everything, and each difference is a hole.
- *A database per audience.* Safe, but claims made from two audiences have no home.
- *Rules in each tool.* Every new tool can forget one.

`crates/fabula-core/tests/reader_attacks.rs` holds the attacks. Add to it; never remove one.
