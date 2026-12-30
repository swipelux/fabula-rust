//! What people said, out of a JSON record: whose words each of them is.

use std::collections::BTreeMap;

use fabula_core::protocol::{Document, Key, Party, Segment, SegmentRole};
use serde::Deserialize;
use serde_json::Value;

use super::shape;

/// One turn for each of a list.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaidShape {
    /// The place of the list: `messages`, `invitees.*.answers`.
    list: String,
    /// A template of the words: `{body}`, `{question} {answer}`.
    text: String,
    #[serde(default)]
    at: Option<String>,
    /// The place of what says who spoke: a name, a mail address or a key of someone who takes part, or a word that `roles` explains.
    #[serde(default)]
    speaker: Option<String>,
    /// Whose words these are when no single one of them says so: the only one with this role.
    #[serde(default)]
    by: Option<String>,
    /// What the source calls a speaker, and the role of the one it means: `{ microphone = "host" }`.
    #[serde(default)]
    roles: BTreeMap<String, String>,
    /// The name of a speaker the source cannot tell from others. Where only one is left who has none of the `roles`, it was that one.
    #[serde(default)]
    others: Option<String>,
    /// Turns of one speaker that follow each other are one, up to this many characters: a recorder writes a turn for each breath.
    #[serde(default)]
    join: usize,
    #[serde(default)]
    role: SegmentRole,
}

impl SaidShape {
    pub fn add(&self, record: &Value, document: &mut Document) {
        for one in shape::each_at(record, &self.list) {
            let Some(text) = shape::fill(&self.text, one).filter(|text| !text.trim().is_empty()) else {
                continue;
            };
            let speaker = self.speaker(one, &mut document.parties);
            let last = document.segments.last_mut();
            match last.filter(|last| last.speaker == speaker && last.text.len() + text.len() < self.join) {
                Some(last) => {
                    last.text.push(' ');
                    last.text.push_str(&text);
                }
                None => {
                    let at = self.at.as_ref().and_then(|place| shape::date(shape::at(one, place)?));
                    document.segments.push(Segment { text, speaker, at, role: self.role });
                }
            }
        }
    }

    fn speaker(&self, one: &Value, parties: &mut Vec<Party>) -> Option<usize> {
        let Some(place) = &self.speaker else {
            return only(parties, |party| party.role.is_some() && party.role == self.by);
        };
        let word = shape::text_at(one, place);
        if let Some(role) = word.as_ref().and_then(|word| self.roles.get(word)) {
            return only(parties, |party| party.role.as_ref() == Some(role)).or_else(|| self.other(parties));
        }
        let named = word.as_ref().and_then(|word| parties.iter().position(|party| is_called(party, word)));
        named.or_else(|| self.other(parties)).or_else(|| Some(speaks(&word?, parties)))
    }

    /// The one who is left when those with a role are taken away, else someone nobody can name.
    fn other(&self, parties: &mut Vec<Party>) -> Option<usize> {
        let others = self.others.as_ref()?;
        let left = |party: &Party| {
            party.name.as_ref() != Some(others)
                && !self.roles.values().any(|role| party.role.as_ref() == Some(role))
        };
        Some(only(parties, left).unwrap_or_else(|| speaks(others, parties)))
    }
}

/// The party of this name. One who was not listed is there as a speaker only.
fn speaks(name: &str, parties: &mut Vec<Party>) -> usize {
    let place = place_of(name, parties);
    parties[place].role.get_or_insert_with(|| "speaker".into());
    place
}

fn only(parties: &[Party], fits: impl Fn(&Party) -> bool) -> Option<usize> {
    let mut found = (0..parties.len()).filter(|place| fits(&parties[*place]));
    found.next().filter(|_| found.next().is_none())
}

fn is_called(party: &Party, word: &str) -> bool {
    let name = party.name.as_ref().is_some_and(|name| name.eq_ignore_ascii_case(word));
    name || party.keys.iter().any(|key| key.value.eq_ignore_ascii_case(word))
}

/// Whether two are one: they share a key, or one of them has none and both are called the same.
pub fn same(a: &Party, b: &Party) -> bool {
    let shared = |key: &Key| {
        b.keys.iter().any(|one| one.kind == key.kind && one.value.eq_ignore_ascii_case(&key.value))
    };
    let named = || a.name.is_some() && a.name == b.name && a.organisation == b.organisation;
    a.keys.iter().any(shared) || (a.keys.is_empty() || b.keys.is_empty()) && named()
}

/// The party of this name: one listed already, by whole or first name, else a new one with no key.
pub fn place_of(name: &str, parties: &mut Vec<Party>) -> usize {
    let first = |full: &str| full.split_whitespace().next().unwrap_or_default().to_lowercase();
    let whole = parties
        .iter()
        .position(|party| party.name.as_deref().is_some_and(|held| held.eq_ignore_ascii_case(name)));
    let by_first =
        only(parties, |party| party.name.as_deref().is_some_and(|held| first(held) == name.to_lowercase()));
    whole.or(by_first).unwrap_or_else(|| {
        parties.push(Party { name: Some(name.to_owned()), ..Party::default() });
        parties.len() - 1
    })
}
