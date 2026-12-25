//! Keys people paste into a conversation. They are masked before anything reads the text; only the raw item keeps them.

use std::sync::LazyLock;

use regex::Regex;

/// Shapes of well-known secrets. Each is specific enough that ordinary words never fit.
const SHAPES: &[&str] = &[
    r"\bgh[pousr]_[A-Za-z0-9]{30,}",
    r"\bgithub_pat_[A-Za-z0-9_]{40,}",
    r"\bglpat-[A-Za-z0-9_-]{20,}",
    r"\bxox[abeoprs]-[A-Za-z0-9-]{10,}",
    r"\bsk-[A-Za-z0-9_-]{20,}",
    r"\b[rs]k_(?:live|test)_[A-Za-z0-9]{16,}",
    r"\bAKIA[0-9A-Z]{16}\b",
    r"\bAIza[0-9A-Za-z_-]{35}",
    r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
    r"\bfab_[0-9a-f]{48}\b",
    r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)",
];

static SECRETS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(&SHAPES.join("|")).ok());

/// Puts `*` over every secret, as many bytes as it had, so that no range in the text moves.
pub fn mask(text: &str) -> String {
    let Some(secrets) = &*SECRETS else { return "*".repeat(text.len()) };
    secrets.replace_all(text, |found: &regex::Captures<'_>| "*".repeat(found[0].len())).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_masked_and_nothing_moves() {
        let key = format!("ghp_{}", "a1".repeat(18));
        let text = format!("use {key} for now");
        let masked = mask(&text);
        assert!(!masked.contains("ghp_"));
        assert_eq!((masked.len(), masked.find("for now")), (text.len(), text.find("for now")));
    }

    #[test]
    fn a_key_cut_off_in_the_middle_is_masked_to_the_end() {
        assert!(!mask("-----BEGIN PRIVATE KEY-----\nMIIabc").contains("MII"));
    }

    #[test]
    fn ordinary_words_stay() {
        let text = "ask-me-anything about the sk-8 board, eyJ is a prefix";
        assert_eq!(mask(text), text);
    }
}
