-- What was looked through for matters that are not for everyone, at which revision and by whom, and which it holds. No word of the text: that a talk is of
-- somebody's pay is told to those alone who may read it.
create table item_sorted (
    item_id text primary key references item (id),
    rev integer not null,
    -- `fabula`, or the person whose word it is.
    by text not null,
    at text not null
) strict, without rowid;
create table item_matter (
    item_id text not null references item (id),
    matter text not null,
    primary key (item_id, matter)
) strict, without rowid;
