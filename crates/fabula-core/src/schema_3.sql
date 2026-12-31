-- What the records call the companies, in the one form names are compared in. A talk that gives a company's name and nothing else finds
-- it by this.
create table company_name (
    name text not null,
    entity_id text not null references entity (id),
    item_id text not null references item (id),
    primary key (name, entity_id, item_id)
) strict, without rowid;
create index company_name_item on company_name (item_id);
