use std::collections::BTreeSet;
use std::sync::Arc;

use fabula_core::{Error, Result};
use rust_stemmers::{Algorithm, Stemmer};
use unicode_segmentation::UnicodeSegmentation;

/// Turns a text into the words it is searched by: each in its stem, in every language of the company.
#[derive(Clone)]
pub struct Words {
    languages: Vec<String>,
    stemmers: Arc<Vec<(bool, Stemmer)>>,
}

impl Words {
    pub fn new(languages: &[String]) -> Result<Self> {
        let stemmers = languages.iter().filter_map(|language| algorithm(language).transpose());
        let stemmers = stemmers.collect::<Result<Vec<_>>>()?;
        Ok(Self { languages: languages.to_vec(), stemmers: Arc::new(stemmers) })
    }

    pub fn languages(&self) -> String {
        self.languages.join(" ")
    }

    /// The forms one word is held in. A word of one script is not put through the stemmer of another.
    fn forms(&self, word: &str) -> BTreeSet<String> {
        let word = word.to_lowercase();
        let cyrillic = word.chars().any(|c| ('\u{400}'..='\u{4ff}').contains(&c));
        let fitting = self.stemmers.iter().filter(|(script, _)| *script == cyrillic);
        let mut forms: BTreeSet<String> =
            fitting.map(|(_, stemmer)| stemmer.stem(&word).into_owned()).collect();
        if forms.is_empty() || word.chars().any(|c| c.is_ascii_digit()) {
            forms.insert(word);
        }
        forms
    }

    /// The words to hold for a text.
    pub fn of(&self, text: &str) -> String {
        let words = text.unicode_words().flat_map(|word| self.forms(word));
        words.collect::<Vec<_>>().join(" ")
    }

    /// What to ask the index: with every word, and with any. Common words are left out, unless there are no others. None when there is no word.
    pub fn question(
        &self,
        text: &str,
        is_common: impl Fn(&BTreeSet<String>) -> Result<bool>,
    ) -> Result<Option<(String, String)>> {
        let words: Vec<BTreeSet<String>> = text.unicode_words().map(|word| self.forms(word)).collect();
        let mut telling = Vec::new();
        for forms in &words {
            if !is_common(forms)? {
                telling.push(forms);
            }
        }
        let asked = if telling.is_empty() { words.iter().collect() } else { telling };
        let asked: Vec<String> = asked
            .into_iter()
            .map(|forms| {
                // In quotes a word is only a word: none of the index's own signs can be written.
                let forms: Vec<String> =
                    forms.iter().map(|form| format!("\"{}\"", form.replace('"', ""))).collect();
                format!("({})", forms.join(" OR "))
            })
            .collect();
        Ok((!asked.is_empty()).then(|| (asked.join(" AND "), asked.join(" OR "))))
    }
}

/// The stemmer of a language, and whether it is for Cyrillic. None for a language whose words are searched as they are.
fn algorithm(language: &str) -> Result<Option<(bool, Stemmer)>> {
    let algorithm = match language {
        "ar" => Algorithm::Arabic,
        "da" => Algorithm::Danish,
        "de" => Algorithm::German,
        "el" => Algorithm::Greek,
        "en" => Algorithm::English,
        "es" => Algorithm::Spanish,
        "fi" => Algorithm::Finnish,
        "fr" => Algorithm::French,
        "hu" => Algorithm::Hungarian,
        "it" => Algorithm::Italian,
        "nl" => Algorithm::Dutch,
        "no" => Algorithm::Norwegian,
        "pt" => Algorithm::Portuguese,
        "ro" => Algorithm::Romanian,
        "ru" => Algorithm::Russian,
        "sv" => Algorithm::Swedish,
        "tr" => Algorithm::Turkish,
        other if other.len() == 2 && other.chars().all(|c| c.is_ascii_lowercase()) => return Ok(None),
        other => {
            return Err(Error::config(
                "company.languages",
                format!("`{other}` is no two-letter language code"),
            ));
        }
    };
    Ok(Some((language == "ru", Stemmer::create(algorithm))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_found_in_its_other_forms_in_each_language() {
        let words = Words::new(&["en".into(), "ru".into()]).unwrap();
        assert_eq!(words.of("Invoices"), words.of("invoice"));
        assert_eq!(words.of("договоры"), words.of("договор"));
    }

    #[test]
    fn signs_of_the_index_are_only_words() {
        let words = Words::new(&["en".into()]).unwrap();
        let none = |_: &BTreeSet<String>| Ok(false);
        let (all, _) = words.question("title:x\" OR * NEAR(", none).unwrap().unwrap();
        assert!(!all.contains('*') && all.contains("(\"near\")"), "{all}");
        assert!(words.question("  ... ", none).unwrap().is_none());
        let our = |forms: &BTreeSet<String>| Ok(forms.contains("our"));
        assert_eq!(words.question("our rates", our).unwrap().unwrap().0, "(\"rate\")");
        assert_eq!(words.question("our", our).unwrap().unwrap().0, "(\"our\")", "there is no other word");
    }
}
