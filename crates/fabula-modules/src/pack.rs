//! Packs: a company's questions, page outlines, stages and measures, as text files. No code, so anyone can write one.

use std::collections::BTreeMap;
use std::path::Path;

use fabula_core::{Error, Result};
use serde::{Deserialize, Serialize};

const BUILT_IN: &[(&str, &str)] =
    &[("base", include_str!("../packs/base/pack.toml")), ("sales", include_str!("../packs/sales/pack.toml"))];

/// Everything the packs in use hold together.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pack {
    #[serde(default)]
    pub about: String,
    /// Packs this one adds to.
    #[serde(default)]
    pub extends: Vec<String>,
    #[serde(default)]
    pub questions: Vec<Question>,
    #[serde(default)]
    pub sections: Vec<Section>,
    /// How far a company can get with us, from the first step to the last.
    #[serde(default)]
    pub stages: Vec<Stage>,
    /// Facts that several sources hold and that should agree.
    #[serde(default)]
    pub same: Vec<Same>,
    /// What is written down each week.
    #[serde(default)]
    pub measures: Vec<Measure>,
    /// Views for `query`, over those there are.
    #[serde(default)]
    pub views: Vec<OwnView>,
    /// What words mean here, for the tool `terms`.
    #[serde(default)]
    pub terms: Vec<Term>,
    /// What else to say in a brief of some days.
    #[serde(default)]
    pub in_brief: Vec<Shown>,
    /// What else to say wherever a company is shown.
    #[serde(default)]
    pub of_company: Vec<Shown>,
}

/// Something every conversation is asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    /// The topic its answers are claims of.
    pub id: String,
    pub ask: String,
    /// How to tell what counts from what does not.
    #[serde(default)]
    pub guide: String,
    /// The only answers there are. Without it, a short text.
    #[serde(default)]
    pub values: Vec<String>,
    /// There may be several answers in one text.
    #[serde(default)]
    pub many: bool,
    /// Whose words must say it: `us` or `them`.
    #[serde(default)]
    pub said_by: Option<Side>,
    /// Only texts of these channels. Without it, every conversation.
    #[serde(default)]
    pub channels: Vec<String>,
    /// The parts of an answer that is more than one word or sentence: what, who, by when. Not told apart from none in what was read before
    /// there were parts, so that nothing is read again for it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parts: BTreeMap<String, Part>,
    /// How what it finds can end later, each with what shows it: a promise is `kept`, a refusal is `lifted`. The module `outcomes` looks for it.
    /// It changes nothing in how the question is asked, so nothing is read again for it.
    #[serde(default, skip_serializing)]
    pub ends: BTreeMap<String, String>,
}

/// One part of an answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    /// What belongs in it.
    #[serde(default)]
    pub about: String,
    /// The only words there are for it. Without it, a short text.
    #[serde(default)]
    pub values: Vec<String>,
    /// Without it the answer is none.
    #[serde(default)]
    pub needed: bool,
    /// It must stand in the quote just so: a price, a name.
    #[serde(default)]
    pub quoted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Us,
    Them,
}

impl Side {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Us => "us",
            Self::Them => "them",
        }
    }
}

/// A part of an entity's page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub title: String,
    /// What belongs in it, for whoever writes it.
    pub about: String,
}

/// A step of the ladder. A company is as far as the last one it reached.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub id: String,
    pub title: String,
    /// It is reached when one of these is so.
    pub when: Vec<Sign>,
    /// It takes a company off the ladder: lost, closed. It counts until the company climbs again.
    #[serde(default)]
    pub ends: bool,
    /// Of one that ends: the lowest stage that brings a company back. Without it any does, a first letter too.
    #[serde(default)]
    pub back_at: Option<String>,
    /// Of one that ends: it holds for as long as something shows it, whatever came before or after. For a field that says how it is now, and not
    /// since when.
    #[serde(default)]
    pub now: bool,
}

/// What shows that a stage was reached.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Sign {
    /// A claim of a topic, with one of these values when any are given.
    Claim(ClaimSign),
    /// A record of a source, tied to the company, whose field has one of these values.
    Record(RecordSign),
    /// The company has a label.
    Label(LabelSign),
    /// Someone from the company took part in something of these channels.
    Talk(TalkSign),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimSign {
    pub topic: String,
    #[serde(default)]
    pub is: Vec<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordSign {
    pub source: String,
    pub field: String,
    pub is: Vec<serde_json::Value>,
    /// Only records whose title has one of these words, or phrases: an agreement and not every paper that was signed.
    #[serde(default)]
    pub titled: Vec<String>,
    /// And none with one of these.
    #[serde(default)]
    pub not_titled: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelSign {
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TalkSign {
    pub channels: Vec<String>,
    /// They said something themselves, and were not only asked or written to.
    #[serde(default)]
    pub spoke: bool,
}

/// One fact that several places hold.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Same {
    /// The topic under which a person settles it, and of the claims that are held against the records.
    pub id: String,
    /// What to ask a person when the places differ.
    pub ask: String,
    /// `source.field`.
    pub places: Vec<String>,
}

/// Something written down each week, to see what changed.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measure {
    pub id: String,
    pub about: String,
    /// One SELECT over the readers' views that gives `value`, and may give `key` (what it is of) and `rests_on` (the item or
    /// claim that shows it). `?1` is where the week begins and `?2` where it ends.
    pub query: String,
    /// Left out while there is no such view, as when its module is off.
    #[serde(default)]
    pub needs: Option<String>,
}

/// A view of the company's own: a question its people and agents ask often, under a name.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnView {
    /// Its name in a query.
    pub id: String,
    /// What a row is.
    pub about: String,
    /// One SELECT over the readers' views. Each reader gets the answer from what they may see.
    pub query: String,
    /// Left out while there is no such view, as when its module is off.
    #[serde(default)]
    pub needs: Option<String>,
}

/// The answer to a query, shown under a name of its own.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    pub id: String,
    /// One SELECT over the readers' views. In a brief `?1` is the moment it begins with and `?2` now; of a company `?1` is its id.
    pub query: String,
    /// It gives one row, which is shown as it is and not as a list.
    #[serde(default)]
    pub one: bool,
    /// Left out while there is no such view, as when its module is off.
    #[serde(default)]
    pub needs: Option<String>,
}

/// A word of the company's own, and where what it means can be read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Term {
    pub id: String,
    pub name: String,
    /// What else people call it.
    #[serde(default)]
    pub also: Vec<String>,
    pub means: String,
    /// The views that hold it.
    #[serde(default)]
    pub views: Vec<String>,
    /// One SELECT that gives it.
    #[serde(default)]
    pub query: Option<String>,
}

impl Pack {
    /// Puts the named packs together. A later one replaces a question or a section of an earlier one that has its name.
    pub fn load(root: &Path, names: &[String]) -> Result<Self> {
        let mut whole = Self::default();
        let mut done = Vec::new();
        for name in names {
            whole.add(root, name, &mut done, &mut Vec::new())?;
        }
        Ok(whole)
    }

    fn add(&mut self, root: &Path, name: &str, done: &mut Vec<String>, open: &mut Vec<String>) -> Result<()> {
        if done.iter().any(|one| one == name) {
            return Ok(());
        }
        if open.iter().any(|one| one == name) {
            return Err(Error::config("packs", format!("{} extend each other", open.join(" and "))));
        }
        open.push(name.to_owned());
        let pack = Self::read(root, name)?;
        for other in &pack.extends {
            self.add(root, other, done, open)?;
        }
        for question in pack.questions {
            self.questions.retain(|held| held.id != question.id);
            self.questions.push(question);
        }
        for section in pack.sections {
            self.sections.retain(|held| held.title != section.title);
            self.sections.push(section);
        }
        // Stages are a ladder: another pack's rungs in between would make no sense, so a later ladder replaces the whole.
        if !pack.stages.is_empty() {
            self.stages = pack.stages;
        }
        for same in pack.same {
            self.same.retain(|held| held.id != same.id);
            self.same.push(same);
        }
        for measure in pack.measures {
            self.measures.retain(|held| held.id != measure.id);
            self.measures.push(measure);
        }
        for view in pack.views {
            self.views.retain(|held| held.id != view.id);
            self.views.push(view);
        }
        for term in pack.terms {
            self.terms.retain(|held| held.id != term.id);
            self.terms.push(term);
        }
        for shown in pack.in_brief {
            self.in_brief.retain(|held| held.id != shown.id);
            self.in_brief.push(shown);
        }
        for shown in pack.of_company {
            self.of_company.retain(|held| held.id != shown.id);
            self.of_company.push(shown);
        }
        open.pop();
        done.push(name.to_owned());
        Ok(())
    }

    /// A pack of the company's own comes before a built-in one of the same name.
    fn read(root: &Path, name: &str) -> Result<Self> {
        let folder = root.join("packs").join(name);
        if !folder.is_dir() {
            let built_in = BUILT_IN.iter().find(|(held, _)| *held == name);
            let known: Vec<&str> = BUILT_IN.iter().map(|(name, _)| *name).collect();
            let (_, text) = built_in.ok_or_else(|| {
                let what = format!(
                    "no folder {} and no built-in pack `{name}`; there are {}",
                    folder.display(),
                    known.join(", ")
                );
                Error::config("packs", what)
            })?;
            return parse(name, text);
        }
        let mut files: Vec<_> = std::fs::read_dir(&folder)?.collect::<std::io::Result<Vec<_>>>()?;
        files.sort_by_key(std::fs::DirEntry::file_name);
        let mut pack = Self::default();
        for file in files
            .iter()
            .map(std::fs::DirEntry::path)
            .filter(|path| path.extension().is_some_and(|e| e == "toml"))
        {
            let part = parse(&file.display().to_string(), &std::fs::read_to_string(&file)?)?;
            pack.extends.extend(part.extends);
            pack.questions.extend(part.questions);
            pack.sections.extend(part.sections);
            pack.stages.extend(part.stages);
            pack.same.extend(part.same);
            pack.measures.extend(part.measures);
            pack.views.extend(part.views);
            pack.terms.extend(part.terms);
            pack.in_brief.extend(part.in_brief);
            pack.of_company.extend(part.of_company);
        }
        Ok(pack)
    }
}

fn parse(name: &str, text: &str) -> Result<Pack> {
    let pack: Pack =
        toml::from_str(text).map_err(|error| Error::config(format!("pack {name}"), error.to_string()))?;
    let odd = |id: &str| {
        id.is_empty() || !id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    let questions = pack.questions.iter().map(|one| &one.id);
    let others = pack.stages.iter().map(|one| &one.id).chain(pack.same.iter().map(|one| &one.id));
    let measures = pack
        .measures
        .iter()
        .map(|one| &one.id)
        .chain(pack.views.iter().map(|one| &one.id))
        .chain(pack.terms.iter().map(|one| &one.id))
        .chain(pack.in_brief.iter().chain(&pack.of_company).map(|one| &one.id));
    let parts = pack.questions.iter().flat_map(|one| one.parts.keys());
    if let Some(id) = questions.chain(others).chain(measures).chain(parts).find(|id| odd(id)) {
        let what = format!("the id `{id}` must be small letters, digits and _");
        return Err(Error::config(format!("pack {name}"), what));
    }
    if let Some(end) =
        pack.questions.iter().flat_map(|one| one.ends.keys()).find(|end| odd(end) || *end == "open")
    {
        let what =
            format!("an answer cannot end as `{end}`; use small letters, digits and _, and not `open`");
        return Err(Error::config(format!("pack {name}"), what));
    }
    if let Some(both) = pack.questions.iter().find(|one| !one.parts.is_empty() && !one.values.is_empty()) {
        let what =
            format!("the question `{}` has `values` and `parts`; give each part its own `values`", both.id);
        return Err(Error::config(format!("pack {name}"), what));
    }
    Ok(pack)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_brings_what_it_extends_and_a_companys_own_wins() {
        let folder = tempfile::tempdir().unwrap();
        let own = folder.path().join("packs/ours");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("a.toml"), "extends = ['sales']\n[[questions]]\nid = 'mood'\nask = 'Ours?'")
            .unwrap();
        let pack = Pack::load(folder.path(), &["ours".into()]).unwrap();
        let mood: Vec<_> = pack.questions.iter().filter(|question| question.id == "mood").collect();
        assert_eq!((mood.len(), mood[0].ask.as_str()), (1, "Ours?"));
        assert!(pack.questions.iter().any(|question| question.id == "budget"));
        assert!(!pack.sections.is_empty());
    }

    #[test]
    fn a_name_nobody_knows_is_a_mistake() {
        assert!(
            Pack::load(Path::new("/nowhere"), &["slaes".into()])
                .unwrap_err()
                .to_string()
                .contains("base, sales")
        );
    }
}
