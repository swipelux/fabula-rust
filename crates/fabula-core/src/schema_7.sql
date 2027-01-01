-- A key that ends by itself: that of a browser in which somebody signed in.
alter table access_key add column ends_at text;
