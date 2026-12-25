-- The kernel's tables. A module adds its own; it never changes these.

create table audience (
    id integer primary key,
    name text not null unique,
    -- JSON list. A named audience lists people and agents of the config; one from a source lists mail addresses.
    members text not null,
    from_source integer not null default 0
) strict;

create table access_key (
    hash text primary key,
    who text not null,
    made_at text not null
) strict;

create table raw (
    hash text primary key,
    size integer not null,
    zstd blob not null
) strict;

create table item (
    id text primary key,
    source text not null,
    stream text not null,
    external_id text not null,
    rev integer not null,
    -- Who may read it by the source's own list. JSON of the protocol's `Readers`.
    readers text not null,
    -- Null while held. `shown` is the one column every reader's rule asks: 1 only when the item has an audience, was
    -- parsed at this revision, is not noise, and is not gone (unless its source keeps what is gone).
    audience_id integer references audience (id),
    shown integer not null default 0 check (shown in (0, 1)),
    why text not null default 'not parsed yet',
    first_seen_at text not null,
    changed_at text not null,
    gone_at text,
    gone_by text,
    unique (source, stream, external_id)
) strict;
create index item_changed on item (changed_at);

create table revision (
    item_id text not null references item (id),
    rev integer not null,
    raw_hash text not null references raw (hash),
    source_changed_at text,
    collected_at text not null,
    primary key (item_id, rev)
) strict, without rowid;

create table document (
    item_id text primary key references item (id),
    rev integer not null,
    kind text not null,
    channel text not null,
    title text,
    url text,
    at text,
    noise text,
    fields text not null,
    text text not null
) strict;
create index document_at on document (at);

create table party (
    item_id text not null references item (id),
    ord integer not null,
    kind text not null,
    name text,
    role text,
    keys text not null,
    organisation text,
    side text not null default 'unknown' check (side in ('us', 'them', 'bot', 'unknown')),
    person_id text,
    organisation_id text,
    primary key (item_id, ord)
) strict, without rowid;

create table segment (
    item_id text not null references item (id),
    ord integer not null,
    start integer not null,
    stop integer not null,
    speaker integer,
    role text not null,
    at text,
    primary key (item_id, ord)
) strict, without rowid;

create table entity (
    id text primary key,
    kind text not null check (kind in ('person', 'organisation')),
    -- Worked out from entity_link: the record that stands for all the records joined to it.
    canonical_id text not null,
    made_at text not null
) strict;
create index entity_canonical on entity (canonical_id);

create table entity_key (
    kind text not null,
    value text not null,
    entity_id text not null references entity (id),
    primary key (kind, value)
) strict, without rowid;
create index entity_key_entity on entity_key (entity_id);

-- What each item says about who is who. A name or a key shows to those who may read an item that gives it.
create table entity_seen (
    item_id text not null references item (id),
    entity_id text not null references entity (id),
    name text not null default '',
    key_kind text not null default '',
    key_value text not null default '',
    primary key (item_id, entity_id, name, key_kind, key_value)
) strict, without rowid;
create index entity_seen_entity on entity_seen (entity_id);

-- Two records that are one. Undoing it is setting its state; nothing else was changed.
create table entity_link (
    a text not null references entity (id),
    b text not null references entity (id),
    state text not null check (state in ('joined', 'proposed', 'apart')),
    rule text not null,
    by text not null,
    item_id text,
    at text not null,
    primary key (a, b)
) strict, without rowid;

create table entity_label (
    entity_id text not null references entity (id),
    label text not null,
    by text not null,
    -- The item that says so; null when the config or a person does.
    item_id text,
    at text not null,
    primary key (entity_id, label, by)
) strict, without rowid;

create table claim (
    id text primary key,
    kind text not null check (kind in ('said', 'happened', 'decided')),
    topic text not null,
    entity_id text references entity (id),
    value text not null,
    -- Whose words: us, them, unknown. Null when nobody said it.
    side text,
    at text,
    by text not null,
    state text not null check (state in ('current', 'replaced', 'withdrawn')),
    why text,
    made_at text not null
) strict;
create index claim_entity on claim (entity_id, topic);
create index claim_topic on claim (topic, state);

-- What a claim, or anything else that was derived, was made from. A thing with no evidence shows to nobody.
create table evidence (
    thing_id text not null,
    ord integer not null,
    item_id text not null references item (id),
    rev integer not null,
    start integer,
    stop integer,
    quote text,
    -- 0 once the words no longer stand in the item. Whatever rests on it is hidden.
    holds integer not null default 1 check (holds in (0, 1)),
    primary key (thing_id, ord)
) strict, without rowid;
create index evidence_item on evidence (item_id);

create table cursor (
    source text not null,
    stream text not null,
    value text not null,
    made_with text not null,
    full_at text,
    primary key (source, stream)
) strict, without rowid;

create table item_failure (
    source text not null,
    stream text not null,
    external_id text not null,
    runs integer not null,
    error text not null,
    at text not null,
    primary key (source, stream, external_id)
) strict, without rowid;

create table collect_run (
    id integer primary key,
    source text not null,
    stream text not null,
    mode text not null,
    started_at text not null,
    finished_at text not null,
    state text not null check (state in ('ok', 'stopped', 'failed')),
    new integer not null,
    changed integer not null,
    same integer not null,
    gone integer not null,
    failed integer not null,
    -- Items a full listing left out, when there were too many to believe. Nothing was marked.
    doubted integer not null default 0,
    error_class text,
    error text
) strict;
create index collect_run_source on collect_run (source, stream, id);

-- The steps there are now, written at each start.
create table step (
    name text primary key,
    after text not null,
    -- Its result depends on who may read the item, so it runs again when that changes.
    minds_audience integer not null check (minds_audience in (0, 1)),
    -- The settings that decide which items it passes over. When they change, those items are looked at again.
    passes_over text not null
) strict, without rowid;

create table step_state (
    step text not null,
    item_id text not null references item (id),
    rev integer not null,
    made_with text not null,
    state text not null check (state in ('waiting', 'done', 'skipped', 'failed', 'stuck')),
    tries integer not null default 0,
    why text,
    due_at text not null,
    at text not null,
    primary key (step, item_id)
) strict, without rowid;
create index step_waiting on step_state (step, due_at) where state in ('waiting', 'failed');

create table job_state (
    name text primary key,
    started_at text not null,
    finished_at text,
    ok_at text,
    said text,
    error text
) strict;

create table model_call (
    id integer primary key,
    model text not null,
    purpose text not null,
    item_id text,
    at text not null,
    seconds real not null,
    input_tokens integer,
    output_tokens integer,
    error text
) strict;
create index model_call_at on model_call (model, at);
