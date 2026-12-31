-- A record may say of a room too, such as a channel of a chat, whose it is: `name` is then `source/stream`, and `kind` is `room`.
alter table company_name add column kind text not null default 'name' check (kind in ('name', 'room'));
