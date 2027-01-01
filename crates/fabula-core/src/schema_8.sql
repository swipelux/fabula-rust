-- What a person says of a claim that was read: whether it is right. It stands when the text is read again and says the same.
create table claim_word (
    claim_id text primary key references claim (id),
    holds integer not null check (holds in (0, 1)),
    why text,
    by text not null,
    at text not null
) strict, without rowid;

-- How Fabula held two records before a person said whether they are one, so that the word can be taken back. None when it held nothing of them.
create table link_before (
    a text not null,
    b text not null,
    state text,
    rule text,
    item_id text,
    at text,
    primary key (a, b)
) strict, without rowid;
