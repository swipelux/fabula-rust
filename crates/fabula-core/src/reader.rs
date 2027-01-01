//! What one reader may see. The database itself keeps the rule: see `docs/decisions/0002-the-database-keeps-the-rule.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, Statement, ToSql};
use serde_json::{Map, Value};

use crate::{Error, Result, Store, Who, audience};

/// A question that runs longer is stopped. Most take well under a second; the first one after a start waits for the disk.
const PATIENCE: Duration = Duration::from_secs(30);
/// Rows of an answer that are read at all.
const MOST_ROWS: usize = 500;

/// A view readers may ask. Its SQL reads the tables, and says who may see a row with four marks:
///
/// - `{shown i}`: the row `i` of `item` shows to this reader.
/// - `{mine t.audience_id}`: this reader is in the audience the row itself names.
/// - `{told l}`: the label of the row `l` of `entity_label` is one this reader may know: no rule keeps anything from them by it.
/// - `{backed c.id}`: the thing with this id was made from items that all show to this reader, and its quotes still stand.
#[derive(Clone, Debug)]
pub struct View {
    pub name: String,
    /// One line for whoever writes a query: what a row is.
    pub about: String,
    pub sql: String,
    /// It stands on other views and reads no table: a pack wrote it, and it can show nothing they do not.
    over_views: bool,
    /// The view it cannot do without. It is left out while there is no such view, as when a module is off.
    needs: Option<String>,
}

impl View {
    pub fn new(name: &str, about: &str, sql: &str) -> Self {
        Self { name: name.into(), about: about.into(), sql: sql.into(), over_views: false, needs: None }
    }

    /// One SELECT over the other views, with no marks: what it reads has its rule already.
    pub fn over_views(name: &str, about: &str, sql: &str, needs: Option<String>) -> Self {
        Self { over_views: true, needs, ..Self::new(name, about, sql) }
    }

    fn make(&self, connection: &Connection, secret: &str, fenced: bool) -> Result<()> {
        let name = &self.name;
        // With a limit, though it is none, SQLite keeps what is inside apart from what is outside.
        let fence = if fenced { " limit -1" } else { "" };
        let outer =
            format!("create temp view {name} as select * from (select * from temp.{name}_{secret}{fence})");
        if self.over_views {
            // One statement, whatever a pack holds, and inside brackets nothing but a SELECT is grammatical.
            let sql = self.sql.trim().trim_end_matches(';');
            let made = connection
                .execute(&format!("create temp view {name}_{secret} as select * from (\n{sql}\n)"), []);
            made.and_then(|_| connection.execute(&outer, [])).map_err(|error| {
                let what = error.to_string().replace(&format!("_{secret}"), "");
                Error::config(format!("packs: the view `{name}`"), what)
            })?;
        } else {
            let body = self.body()?;
            connection.execute_batch(&format!("create temp view {name}_{secret} as {body}; {outer}"))?;
        }
        Ok(())
    }

    fn body(&self) -> Result<String> {
        let mut sql = String::new();
        let mut rest = self.sql.as_str();
        while let Some((before, mark)) = rest.split_once('{') {
            let (mark, after) = mark
                .split_once('}')
                .ok_or_else(|| Error::broken(format!("view {}: a mark has no end", self.name)))?;
            sql.push_str(before);
            match mark.split_once(' ') {
                Some(("shown", item)) => sql.push_str(&shown(item)),
                Some(("mine", audience)) => sql.push_str(&mine(audience)),
                Some(("backed", thing)) => sql.push_str(&backed(thing)),
                Some(("told", label)) => sql.push_str(&told(label)),
                _ => return Err(Error::broken(format!("view {}: no mark `{mark}`", self.name))),
            }
            rest = after;
        }
        sql.push_str(rest);
        Ok(sql)
    }
}

fn mine(audience: &str) -> String {
    format!("({audience} in (select id from temp.my_audience))")
}

fn shown(item: &str) -> String {
    format!("({item}.shown = 1 and {})", mine(&format!("{item}.audience_id")))
}

fn told(label: &str) -> String {
    format!("({label}.label not in (select label from temp.kept_label))")
}

fn backed(thing: &str) -> String {
    format!(
        "(exists (select 1 from main.evidence backing where backing.thing_id = {thing})
          and not exists (
              select 1 from main.evidence backing join main.item behind on behind.id = backing.item_id
              where backing.thing_id = {thing} and (backing.holds = 0 or not {})))",
        shown("behind")
    )
}

/// A connection that can see only what its reader may.
pub struct Reader {
    connection: Connection,
    audiences: Vec<i64>,
    secret: String,
    /// When the query that runs now is stopped.
    deadline: Arc<Mutex<Instant>>,
    patience: Duration,
    most: usize,
}

impl Reader {
    pub fn open(store: &Store, who: &Who, views: &[View]) -> Result<Self> {
        let audiences = store.read(|db| who.audiences(db))?;
        Self::with_audiences(store, audiences, views)
    }

    /// A reader of these audiences, whoever is in them. For what is written for one audience, such as a page.
    pub fn with_audiences(store: &Store, audiences: Vec<i64>, views: &[View]) -> Result<Self> {
        Self::build(store, audiences, views, false)
    }

    /// The same reader for SQL that somebody else wrote. SQLite works a view into the question that asks it, and may then try
    /// the question's own conditions on a row before the view's rule has turned it away: an error, or only the time it took,
    /// would tell what stands there. Here each view is answered first, and the question sees nothing but the answer. That is
    /// slower, as no index reaches through, so our own SQL goes without.
    pub fn fenced(&self, store: &Store, views: &[View]) -> Result<Self> {
        Self::build(store, self.audiences.clone(), views, true)
    }

    fn build(store: &Store, audiences: Vec<i64>, views: &[View], fenced: bool) -> Result<Self> {
        let mut connection = store.connect()?;
        let secret: String =
            connection.query_row("select lower(hex(randomblob(16)))", [], |row| row.get(0))?;
        connection.execute_batch("create temp table my_audience (id integer primary key) strict")?;
        for audience in &audiences {
            connection.execute("insert into temp.my_audience (id) values (?1)", [audience])?;
        }
        // A label that keeps a company's talks from someone would tell them why, wherever else they meet the company.
        connection.execute(
            "create temp table kept_label as select distinct kept.key as label
             from main.meta m, json_each(m.value) kept, json_each(kept.value) reads
             where m.key = ?1 and not exists (select 1 from main.audience a join temp.my_audience mine on mine.id = a.id
                                              where a.from_source = 0 and a.name = reads.value)",
            [audience::LABELS_KEPT],
        )?;
        for view in views {
            view.make(&connection, &secret, fenced)?;
        }
        connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, 16 * 1024 * 1024)?;
        connection.set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, 64 * 1024)?;
        connection.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
        lock(&mut connection, views, &secret)?;
        let deadline = Arc::new(Mutex::new(Instant::now() + PATIENCE));
        let held = deadline.clone();
        connection.progress_handler(
            1_000,
            Some(move || Instant::now() > *held.lock().unwrap_or_else(PoisonError::into_inner)),
        )?;
        Ok(Self { connection, audiences, secret, deadline, patience: PATIENCE, most: MOST_ROWS })
    }

    /// Stops a query after this long instead of half a minute.
    #[must_use]
    pub const fn with_patience(mut self, patience: Duration) -> Self {
        self.patience = patience;
        self
    }

    /// Reads up to this many rows instead of 500: for a job that keeps them, never for an answer.
    #[must_use]
    pub const fn with_most(mut self, most: usize) -> Self {
        self.most = most;
        self
    }

    pub fn audiences(&self) -> &[i64] {
        &self.audiences
    }

    /// Runs one SELECT over the views. Used for the reader's own SQL and for the tools' alike.
    pub fn query(&self, sql: &str, values: &[&dyn ToSql], most: usize) -> Result<Rows> {
        *self.deadline.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now() + self.patience;
        // Inside brackets nothing but one SELECT is grammatical.
        let statement = self.connection.prepare(&format!("select * from (\n{sql}\n)"));
        let mut statement = statement.map_err(|error| self.explain(&error))?;
        self.rows(&mut statement, values, most.min(self.most)).map_err(|error| self.explain_a_run(&error))
    }

    fn rows(
        &self,
        statement: &mut Statement<'_>,
        values: &[&dyn ToSql],
        most: usize,
    ) -> rusqlite::Result<Rows> {
        let columns: Vec<String> = statement.column_names().map(ToOwned::to_owned).collect();
        let mut found = statement.query(values)?;
        let mut rows = Vec::new();
        let mut more = false;
        while let Some(row) = found.next()? {
            if rows.len() == most {
                more = true;
                break;
            }
            let cells = columns.iter().enumerate();
            let cells = cells.map(|(place, name)| Ok((name.clone(), json(row.get_ref(place)?))));
            rows.push(cells.collect::<rusqlite::Result<Map<String, Value>>>()?);
        }
        Ok(Rows { rows, more })
    }

    /// What went wrong while a question was being answered. SQLite's own words may hold a value it stumbled over, so they go
    /// nowhere.
    fn explain_a_run(&self, error: &rusqlite::Error) -> Error {
        if error.to_string().contains("interrupted") {
            return Error::refused(format!(
                "the query ran longer than {} seconds and was stopped; ask for less, or by an id",
                self.patience.as_secs()
            ));
        }
        Error::refused("the query failed while it ran: a function was given a value it does not take")
    }

    /// What is wrong with a question before it is asked, in the reader's own terms. The secret never leaves this module, and a
    /// table that is there and one that is not get the same answer.
    fn explain(&self, error: &rusqlite::Error) -> Error {
        let text = error.to_string();
        let words = ["prohibited", "not authorized", "vtable constructor", "no such table"];
        let refused = words.iter().any(|word| text.contains(word));
        if refused {
            return Error::refused("only the views `about` lists can be read, with one SELECT");
        }
        Error::refused(text.replace(&format!("_{}", self.secret), ""))
    }
}

/// Rows of an answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub rows: Vec<Map<String, Value>>,
    /// There were more than were asked for.
    pub more: bool,
}

fn json(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(number) => number.into(),
        ValueRef::Real(number) => number.into(),
        ValueRef::Text(text) => String::from_utf8_lossy(text).into(),
        ValueRef::Blob(bytes) => format!("{} bytes", bytes.len()).into(),
    }
}

/// Names the lock goes by. All in lower case, as SQLite does not tell cases apart.
struct Names {
    /// The views a reader may name.
    public: BTreeSet<String>,
    /// The views that may read the tables. Nobody else knows these names.
    inner: BTreeSet<String>,
    /// What stands behind the views that packs wrote. They may read what a reader may, and no table.
    over: BTreeSet<String>,
    /// Every table, view and built-in virtual table there is.
    real: BTreeSet<String>,
}

impl Names {
    fn gather(connection: &Connection, views: &[View], secret: &str) -> Result<Self> {
        let public: BTreeSet<String> = views.iter().map(|view| view.name.to_lowercase()).collect();
        let behind = |over: bool| {
            let these = views.iter().filter(move |view| view.over_views == over);
            these.map(|view| format!("{}_{secret}", view.name.to_lowercase())).collect()
        };
        let (inner, over) = (behind(false), behind(true));
        let mut statement = connection.prepare(
            "select lower(name) from main.sqlite_schema union select lower(name) from temp.sqlite_schema
             union select lower(name) from pragma_module_list",
        )?;
        let real = statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(Self { public, inner, over, real })
    }

    fn may_read(&self, table: &str, column: &str, accessor: Option<&str>, database: Option<&str>) -> bool {
        if accessor.is_some_and(|accessor| self.inner.contains(accessor)) {
            return true;
        }
        let table = table.to_lowercase();
        // Every view is a temporary one: a table of the same name in the database is none of them.
        let ours = database != Some("main")
            && [&self.public, &self.inner, &self.over].iter().any(|names| names.contains(&table));
        // With no column named (`count(*)`) SQLite gives only what the reader wrote. A name that is nothing real is the
        // reader's own, from a `with`: what that reads is asked about on its own.
        let readers_own = column.is_empty() && !self.real.contains(&table) && !table.starts_with("sqlite_");
        ours || readers_own || matches!(&*table, "json_each" | "json_tree")
    }
}

/// From here on the connection reads what the views show, and nothing else.
fn lock(connection: &mut Connection, views: &[View], secret: &str) -> Result<()> {
    let names = Names::gather(connection, views, secret)?;
    connection.authorizer(Some(move |ask: AuthContext<'_>| {
        let allowed = match ask.action {
            AuthAction::Select | AuthAction::Recursive => true,
            AuthAction::Function { function_name } => harmless(function_name),
            AuthAction::Read { table_name, column_name } => {
                names.may_read(table_name, column_name, ask.accessor, ask.database_name)
            }
            _ => false,
        };
        if allowed { Authorization::Allow } else { Authorization::Deny }
    }))?;
    Ok(())
}

/// The functions a reader may call: those that work out something from what they are given and from nothing else. SQLite has others that
/// load code, fill the memory, or tell of this connection, as `last_insert_rowid` does. A new one of a new SQLite is refused until it is
/// put here.
fn harmless(function: &str) -> bool {
    let name = function.to_lowercase();
    name.starts_with("json") || HARMLESS.contains(&name.as_str())
}

const HARMLESS: &[&str] = &[
    "->",
    "->>",
    "abs",
    "acos",
    "acosh",
    "asin",
    "asinh",
    "atan",
    "atan2",
    "atanh",
    "avg",
    "ceil",
    "ceiling",
    "char",
    "coalesce",
    "concat",
    "concat_ws",
    "cos",
    "cosh",
    "count",
    "cume_dist",
    "current_date",
    "current_time",
    "current_timestamp",
    "date",
    "datetime",
    "degrees",
    "dense_rank",
    "exp",
    "first_value",
    "floor",
    "format",
    "glob",
    "group_concat",
    "hex",
    "if",
    "ifnull",
    "iif",
    "instr",
    "julianday",
    "lag",
    "last_value",
    "lead",
    "length",
    "like",
    "likelihood",
    "likely",
    "ln",
    "log",
    "log10",
    "log2",
    "lower",
    "ltrim",
    "max",
    "median",
    "min",
    "mod",
    "nth_value",
    "ntile",
    "nullif",
    "octet_length",
    "percent_rank",
    "percentile",
    "percentile_cont",
    "percentile_disc",
    "pi",
    "pow",
    "power",
    "printf",
    "quote",
    "radians",
    "random",
    "rank",
    "replace",
    "round",
    "row_number",
    "rtrim",
    "sign",
    "sin",
    "sinh",
    "soundex",
    "sqrt",
    "strftime",
    "string_agg",
    "subtype",
    "substr",
    "substring",
    "sum",
    "tan",
    "tanh",
    "time",
    "timediff",
    "total",
    "trim",
    "trunc",
    "typeof",
    "unhex",
    "unicode",
    "unistr",
    "unistr_quote",
    "unixepoch",
    "unlikely",
    "upper",
];

/// The views of the kernel's own tables.
#[allow(clippy::too_many_lines, reason = "it is a list")]
pub fn kernel_views() -> Vec<View> {
    vec![
        View::new(
            "items",
            "One thing a source holds: a mail, an issue, a record. `at` is when it was said or happened, `gone_at` when its \
             source deleted it, `fields` the values of a record as JSON.",
            "select i.id, i.source, coalesce((select t.title from main.stream t
                        where t.source = i.source and t.name = i.stream), i.stream) as stream, i.external_id, i.rev, d.kind, d.channel, d.title, d.url, d.at, d.fields,
                    i.first_seen_at, i.changed_at, i.gone_at
             from main.item i join main.document d on d.item_id = i.id where {shown i}",
        ),
        View::new(
            "parties",
            "Who took part in an item. `side` is `us`, `them`, `bot` or `unknown`; `person_id` and `organisation_id` are entities.",
            "select p.item_id, p.ord, p.name, p.role, p.side, person.canonical_id as person_id,
                    organisation.canonical_id as organisation_id
             from main.party p join main.item i on i.id = p.item_id
             left join main.entity person on person.id = p.person_id
             left join main.entity organisation on organisation.id = p.organisation_id
             where {shown i}",
        ),
        View::new(
            "lines",
            "An item's text, stretch by stretch. `role` is `body`, `quoted` (copied from elsewhere), `file` (what a file says that came with it) or `system`.",
            "select s.item_id, s.ord, p.name as speaker, coalesce(p.side, 'unknown') as side, s.role, s.at,
                    cast(substr(cast(d.text as blob), s.start + 1, s.stop - s.start) as text) as text
             from main.segment s join main.item i on i.id = s.item_id join main.document d on d.item_id = s.item_id
             left join main.party p on p.item_id = s.item_id and p.ord = s.speaker where {shown i}",
        ),
        View::new(
            "entities",
            "A person or an organisation, under the name most items give it. `items` counts the items it took part in.",
            // One row for each record that stands for others, and what is said of it looked up beside it: so asking for one, or
            // for a few by their names, does not first work out all of them.
            "select e.id, e.kind,
                    coalesce(
                        (select s.name from main.entity_seen s join main.entity same on same.id = s.entity_id
                         join main.item i on i.id = s.item_id
                         where same.canonical_id = e.id and s.name <> '' and {shown i}
                         group by s.name order by count(*) desc, s.name limit 1),
                        (select min(s.key_value) from main.entity_seen s join main.entity same on same.id = s.entity_id
                         join main.item i on i.id = s.item_id
                         where same.canonical_id = e.id and s.key_kind = 'domain' and {shown i}),
                        'no name') as name,
                    (select count(distinct s.item_id) from main.entity same
                     join main.entity_seen s on s.entity_id = same.id join main.item i on i.id = s.item_id
                     where same.canonical_id = e.id and {shown i}) as items,
                    (select max(coalesce(d.at, i.first_seen_at)) from main.entity same
                     join main.entity_seen s on s.entity_id = same.id join main.item i on i.id = s.item_id
                     join main.document d on d.item_id = i.id
                     where same.canonical_id = e.id and {shown i}) as last_at
             from main.entity e where e.canonical_id = e.id and exists (
                 select 1 from main.entity same join main.entity_seen s on s.entity_id = same.id
                 join main.item i on i.id = s.item_id where same.canonical_id = e.id and {shown i})",
        ),
        View::new(
            "entity_names",
            "Every name and key an entity goes by. `kind` is `name`, `domain`, `github` and so on. Mail addresses and phone \
             numbers are left out.",
            "select distinct e.canonical_id as entity_id, case when s.key_kind = '' then 'name' else s.key_kind end as kind,
                    case when s.key_kind = '' then s.name else s.key_value end as value
             from main.entity_seen s join main.entity e on e.id = s.entity_id join main.item i on i.id = s.item_id
             where {shown i} and s.key_kind not in ('email', 'phone') and (s.name <> '' or s.key_kind <> '')",
        ),
        // For looking up a name: a condition reaches through to it, which it does not where doubles are taken out first.
        View::new(
            "names_seen",
            "Which name or key an item gives an entity, one row for each item. For the names alone read `entity_names`.",
            "select e.canonical_id as entity_id, s.item_id, case when s.key_kind = '' then 'name' else s.key_kind end as kind,
                    case when s.key_kind = '' then s.name else s.key_value end as value
             from main.entity_seen s join main.entity e on e.id = +s.entity_id
             where s.key_kind not in ('email', 'phone') and (s.name <> '' or s.key_kind <> '')
                 and (select {shown i} from main.item i where i.id = s.item_id)",
        ),
        View::new(
            "entity_items",
            "Which items an entity took part in or is named in, one row for each. The quick way from a company or a person to its items.",
            "select distinct e.canonical_id as entity_id, s.item_id from main.entity_seen s
             join main.entity e on e.id = s.entity_id join main.item i on i.id = s.item_id where {shown i}",
        ),
        View::new(
            "entity_ids",
            "Every id an entity goes by: when two were found to be one, both ids lead to the same `entity_id`.",
            "select distinct s.entity_id as id, e.canonical_id as entity_id from main.entity_seen s
             join main.entity e on e.id = s.entity_id join main.item i on i.id = s.item_id where {shown i}",
        ),
        View::new(
            "claims",
            "Something said, that happened or was decided, about an entity. `kind` says which, `topic` what it answers, `value` \
             is JSON, `side` whose words it rests on. `right_by` is who read it and said that it is right.",
            "select c.id, c.kind, c.topic, e.canonical_id as entity_id, c.value, c.side, c.at, c.by, c.made_at,
                    (select w.by from main.claim_word w where w.claim_id = c.id and w.holds = 1) as right_by
             from main.claim c left join main.entity e on e.id = c.entity_id
             where c.state = 'current' and {backed c.id}",
        ),
        View::new(
            "wrong_claims",
            "What was read and a person said to be wrong, who said so and why. It counts nowhere else.",
            "select c.id, c.topic, e.canonical_id as entity_id, c.value, c.at, w.by as told_by, w.why, w.at as told_at
             from main.claim_word w join main.claim c on c.id = w.claim_id left join main.entity e on e.id = c.entity_id
             where w.holds = 0 and {backed c.id}",
        ),
        View::new(
            "facts",
            "The one value of each entity and topic: what a person decided before what was read, and the latest of either. For \
             topics with several answers read `claims`.",
            "select id, topic, entity_id, value, kind, side, at, by from (
                 select c.id, c.topic, e.canonical_id as entity_id, c.value, c.kind, c.side, c.at, c.by,
                        row_number() over (
                            partition by e.canonical_id, c.topic
                            order by c.kind = 'decided' desc, coalesce(c.at, c.made_at) desc, c.id) as place
                 from main.claim c join main.entity e on e.id = c.entity_id
                 where c.state = 'current' and {backed c.id})
             where place = 1",
        ),
        View::new(
            "labels",
            "What an entity is to the company: `customer`, `investor`. From the config, a person or a record.",
            "select distinct e.canonical_id as entity_id, l.label from main.entity_label l
             join main.entity e on e.id = l.entity_id left join main.item i on i.id = l.item_id
             where {told l} and (l.item_id is null or {shown i}) and exists (
                 select 1 from main.entity_seen s join main.entity same on same.id = s.entity_id
                 join main.item i on i.id = s.item_id where same.canonical_id = e.canonical_id and {shown i})",
        ),
        View::new(
            "evidence",
            "What a claim rests on: the item, and the words that stand in it.",
            "select v.thing_id, v.ord, v.item_id, v.quote, v.start, v.stop from main.evidence v
             join main.item i on i.id = v.item_id where v.holds = 1 and {shown i} and {backed v.thing_id}
                 and exists (select 1 from main.claim c where c.id = v.thing_id and c.state = 'current')",
        ),
        View::new(
            "sources",
            "How fresh each source is. `last_ok_at` is the last read that ended well.",
            "select r.source, max(case when r.state = 'ok' then r.finished_at end) as last_ok_at,
                    max(r.finished_at) as last_run_at,
                    (select count(*) from main.item i where i.source = r.source and {shown i}) as items
             from main.collect_run r
             where exists (select 1 from main.item i where i.source = r.source and {shown i}) group by r.source",
        ),
    ]
}

/// Leaves out what needs a view there is not.
pub(crate) fn settle(views: &mut Vec<View>) {
    loop {
        let (before, names) =
            (views.len(), views.iter().map(|view| view.name.clone()).collect::<BTreeSet<_>>());
        views.retain(|view| view.needs.as_ref().is_none_or(|need| names.contains(need)));
        if views.len() == before {
            return;
        }
    }
}

/// Finds what is wrong with the views that packs wrote, before anyone asks them.
pub(crate) fn check(store: &Store, views: &[View]) -> Result<()> {
    let (over, ours): (Vec<&View>, Vec<&View>) = views.iter().partition(|view| view.over_views);
    if over.is_empty() {
        return Ok(());
    }
    // A view with the name of a table would take its place in the SQL of others.
    let taken: BTreeSet<String> = store.read(|db| {
        let mut statement = db.prepare(
            "select lower(name) from sqlite_schema union select lower(name) from pragma_module_list",
        )?;
        let names = statement.query_map([], |row| row.get(0))?;
        Ok(names.collect::<rusqlite::Result<_>>()?)
    })?;
    let mut seen: BTreeSet<&str> = ours.iter().map(|view| &*view.name).collect();
    for view in &over {
        // SQLite makes these when they are first asked, so no list has them.
        let built_in = ["json_", "sqlite_", "pragma_"].iter().any(|start| view.name.starts_with(start));
        if built_in || taken.contains(&view.name) || !seen.insert(&view.name) {
            let what = "there is something of that name in Fabula already; take another";
            return Err(Error::config(format!("packs: the view `{}`", view.name), what));
        }
    }
    let reader = Reader::with_audiences(store, Vec::new(), views)?;
    for view in over {
        reader.query(&format!("select * from {}", view.name), &[], 0).map_err(|error| {
            let hint = "; where a module gives that view, write `needs = \"its name\"`";
            let what = error.to_string();
            let hint = if what.contains("only the views") { hint } else { "" };
            Error::config(format!("packs: the view `{}`", view.name), format!("{what}{hint}"))
        })?;
    }
    Ok(())
}

/// What a query may read, by view: its columns and what a row is.
pub fn describe(reader: &Reader, views: &[View]) -> Result<BTreeMap<String, (String, Vec<String>)>> {
    let mut all = BTreeMap::new();
    for view in views {
        let statement = reader
            .connection
            .prepare(&format!("select * from {}", view.name))
            .map_err(|e| reader.explain(&e))?;
        let columns = statement.column_names().map(ToOwned::to_owned).collect();
        all.insert(view.name.clone(), (view.about.clone(), columns));
    }
    Ok(all)
}
