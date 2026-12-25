//! A meeting in a calendar and the call that took place: two items from two sources that are one thing.

use fabula_core::{Manifest, Module, Registry, Result, Setup, View};
use serde::Deserialize;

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
        Ok(())
    }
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
