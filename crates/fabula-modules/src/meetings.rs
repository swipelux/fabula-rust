//! A meeting in a calendar and the call that took place: two items from two sources that are one thing.

use fabula_core::registry::{Asking, Span};
use fabula_core::rusqlite::ToSql;
use fabula_core::{Manifest, Module, Registry, Result, Setup, View};
use serde::Deserialize;
use serde_json::Value;

use crate::brief::{WITH, rows};

/// ```toml
/// [modules]
/// meetings = { minutes_apart = 30 }
/// ```
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// How far a call may begin from its meeting's time.
    #[serde(default = "half_an_hour")]
    minutes_apart: u32,
}

const fn half_an_hour() -> u32 {
    30
}

pub struct Meetings;

impl Module for Meetings {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "meetings",
            about: "The view meetings: what is in the calendars, with the call that took place",
            needs: &["lookup"],
            default_on: true,
        }
    }

    fn install(&self, setup: &Setup<'_>, registry: &mut Registry) -> Result<()> {
        let settings: Settings = setup.settings()?;
        registry.view(View::new(
            "meetings",
            "A meeting from a calendar, past or ahead. `outside` is 1 when someone from outside was asked to it. `call_id` is the \
             recorded call that took place at that time with one of the same people; none means that no call is held, not that \
             nobody came.",
            &sql(settings.minutes_apart),
        ));
        registry.section("meetings", section);
        Ok(())
    }
}

/// That someone from outside comes to the meeting `i`, and so does the one of ours whose id is in `?{of}`, when one is named. Who said no does not.
pub fn both_come(of: u8) -> String {
    let comes = "p.item_id = i.id and coalesce(p.role, '') <> 'declined'";
    format!(
        "exists (select 1 from parties p where {comes} and p.side = 'them')
         and (?{of} is null or exists (select 1 from parties p where {comes} and p.person_id = ?{of}))"
    )
}

/// The meetings with others that come, as many days ahead as are asked for back.
fn section(asking: &Asking<'_>, span: &Span) -> Result<Option<Value>> {
    let entity = span.of.as_ref().map(|of| of.entity.clone().unwrap_or_default());
    let until =
        asking.brain.store.clock.stamp_in(jiff::SignedDuration::from_hours(24 * i64::from(span.days)));
    let sql = format!(
        "select i.id, i.starts_at, i.title, {WITH} as with_whom from meetings i
         where i.starts_at > ?1 and i.starts_at <= ?2 and {}
         order by i.starts_at, i.id",
        both_come(3)
    );
    let given: [&dyn ToSql; 3] = [&span.now, &until, &entity];
    let ahead = rows(asking, &sql, &given, span.most)?;
    Ok((!ahead.is_empty()).then(|| ahead.into()))
}

/// The nearest call in time that someone from the meeting's other side took part in: the same person or the same company. Where
/// all are colleagues, the same colleague.
fn sql(minutes: u32) -> String {
    let near = |sign: char| format!("strftime('%Y-%m-%dT%H:%M:%SZ', d.at, '{sign}{minutes} minutes')");
    format!(
        "select i.id, d.title, d.at as starts_at, d.fields ->> 'ends_at' as ends_at, d.fields ->> 'link' as link,
                exists (select 1 from main.party p where p.item_id = i.id and p.side = 'them') as outside,
                (select c.item_id from main.document c join main.item call on call.id = c.item_id
                 where c.channel = 'call' and c.at between {} and {} and {{shown call}}
                     and exists (
                         select 1 from main.party a join main.party b on b.item_id = c.item_id
                         left join main.entity pa on pa.id = a.person_id left join main.entity pb on pb.id = b.person_id
                         left join main.entity oa on oa.id = a.organisation_id
                         left join main.entity ob on ob.id = b.organisation_id
                         where a.item_id = i.id
                             and (oa.canonical_id = ob.canonical_id or pa.canonical_id = pb.canonical_id)
                             and (a.side = 'them' or not exists (
                                 select 1 from main.party p where p.item_id = i.id and p.side = 'them')))
                 order by abs(julianday(c.at) - julianday(d.at)), c.item_id limit 1) as call_id
         from main.item i join main.document d on d.item_id = i.id
         where d.channel = 'meeting' and {{shown i}}",
        near('-'),
        near('+'),
    )
}
