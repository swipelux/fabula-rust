-- From a company or a person to what they took part in, without going through everybody who took part in anything.
create index party_organisation on party (organisation_id) where organisation_id is not null;
create index party_person on party (person_id) where person_id is not null;
