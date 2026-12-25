-- What waits is taken by the time of what it is about, newest first, and found by an index: with a hundred thousand items waiting,
-- sorting them for each one taken would take days.
alter table step_state add column newest text not null default '';
update step_state set newest = coalesce(
    (select coalesce(d.at, i.changed_at) from item i left join document d on d.item_id = i.id where i.id = step_state.item_id), '');
drop index step_waiting;
create index step_waiting on step_state (step, newest) where state in ('waiting', 'failed');
create index step_item on step_state (item_id);

-- Set when a step cannot go on through no fault of an item: a model is down, a budget is used up.
alter table step add column rests_until text;

-- Its result decides who may read an item: while it has not been through an item, a rule that asks for a label holds it.
alter table step add column decides_audience integer not null default 0 check (decides_audience in (0, 1));
-- JSON list of the sources whose records give such labels to other items' companies.
alter table step add column labels_from text not null default '[]';
create index step_failed on step_state (step, item_id) where state in ('failed', 'stuck');
create index item_unsettled on item (why) where why in ('not labelled yet', 'decided by an older config');

-- The parts of each source as it last named them, and what people call each when that is not its name.
create table stream (
    source text not null,
    name text not null,
    title text,
    -- 0 once the source no longer names it, or says that nothing new will come.
    listed integer not null default 1 check (listed in (0, 1)),
    -- The settings with which it was last listed to its end. What a listing with others leaves out is not asked for any more.
    whole_with text,
    primary key (source, name)
) strict, without rowid;

-- Who could read an item before its source stopped saying so. It counts again when the source names the stream as closed.
alter table item add column readers_before text;

-- Whose an address is by the config. When it goes to another, `since` says when: what a source shows to an address by its own list
-- shows to them only from then on.
create table address (
    email text primary key,
    name text not null,
    since text
) strict, without rowid;

-- Whom a key reads as: when the name goes to someone else, the key opens no more. One with nothing here is from before that was kept.
alter table access_key add column holder text;

-- 1 when a model wrote the thing: it is in words of its own over all it saw. When anything is taken out of the text it holds no
-- more, whatever became of its quote, until it is written again.
alter table evidence add column by_model integer not null default 0 check (by_model in (0, 1));

update evidence set by_model = 1 where thing_id in (select id from claim where kind = 'said');

-- 0 when the record that gave the label is deleted, or nobody keeps true any more who may read it. It then only holds back.
alter table entity_label add column sure integer not null default 1 check (sure in (0, 1));

-- To whom the item showed before its text changed. While a record of some company is worked through it goes on showing to them.
alter table item add column stays_for integer references audience (id);

-- The companies and people that something a person told is about: a note, a task. It goes from sight with any of them.
create table about (
    thing_id text not null,
    entity_id text not null references entity (id),
    primary key (thing_id, entity_id)
) strict, without rowid;
create index about_entity on about (entity_id);
insert or ignore into about (thing_id, entity_id)
    select v.item_id, c.entity_id from claim c join evidence v on v.thing_id = c.id and v.ord = 0
    where c.kind = 'decided' and c.entity_id is not null;

create index entity_link_b on entity_link (b);
create index entity_label_item on entity_label (item_id);

-- What a list or a name asks of an item and its document, without reading the whole of either. Both are in the order of the id, so
-- that going through all of them reads the disk in one direction.
create index item_view on item (id, shown, audience_id, first_seen_at, source, external_id);
create index item_source on item (source, shown, audience_id);
create index document_view on document (item_id, at, channel, title);
