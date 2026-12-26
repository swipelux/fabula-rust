//! Where a post matters: a repository, by the name everyone who has a copy of it knows.

/// The place of what every agent must know.
pub const EVERYWHERE: &str = "everywhere";

/// `owner/name` in small letters, of whatever names a repository: `Acme/Dome`, `https://git.example/acme/dome.git`,
/// `git@git.example:acme/dome.git`. A folder that nothing else knows of is its last name. None for what is no name.
pub fn place(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('/');
    let text = text.strip_suffix(".git").unwrap_or(text);
    let path = if let Some((_, rest)) = text.split_once("://") {
        rest.split_once('/')?.1
    } else if text.starts_with(['/', '.', '~']) || text.contains('\\') {
        text.rsplit(['/', '\\']).next()?
    } else if let Some((_, rest)) = text.split_once(':') {
        rest
    } else {
        text
    };
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    // `git.example/acme/dome`, as people copy it from an address.
    let parts = if parts.len() > 2 && parts[0].contains('.') { &parts[1..] } else { &parts[..] };
    let name = parts.join("/").to_lowercase();
    let fits = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/');
    (!name.is_empty() && name.len() <= 200 && name.chars().all(fits)).then_some(name)
}

/// Whether two names are of one repository. One without its owner is any that is called so.
pub(super) fn is_same(one: &str, other: &str) -> bool {
    let ends = |long: &str, short: &str| {
        !short.contains('/') && long.strip_suffix(short).is_some_and(|rest| rest.ends_with('/'))
    };
    one == other || ends(one, other) || ends(other, one)
}

/// The same in SQL, for two JSON lists of names: whether what is posted in `posted` matters to whoever works in `here`.
pub(super) fn matches(posted: &str, here: &str) -> String {
    let ends = |long: &str, short: &str| {
        format!("(instr({short}, '/') = 0 and substr({long}, -length({short}) - 1) = '/' || {short})")
    };
    format!(
        "exists (select 1 from json_each({posted}) w where w.value = '{EVERYWHERE}' or exists (
             select 1 from json_each({here}) h where h.value = w.value or {} or {}))",
        ends("h.value", "w.value"),
        ends("w.value", "h.value")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn however_a_repository_is_written_it_is_one_place() {
        for written in [
            "acme/dome",
            "Acme/Dome",
            " acme/dome/ ",
            "https://git.example/acme/dome",
            "https://git.example/acme/dome.git",
            "https://user@git.example:8443/acme/dome.git/",
            // The key in it stays where it is.
            "https://user:secret@git.example/acme/dome.git",
            "ssh://git@git.example:22/acme/dome.git",
            "git@git.example:acme/dome.git",
            "git.example/acme/dome",
        ] {
            assert_eq!(place(written).as_deref(), Some("acme/dome"), "{written}");
        }
        assert_eq!(place("/srv/git/dome.git").as_deref(), Some("dome"));
        assert_eq!(place("../dome").as_deref(), Some("dome"));
        assert_eq!(place("group/part/dome").as_deref(), Some("group/part/dome"));
        for no_name in ["", "/", "a b", "acme/do'me", "https://git.example"] {
            assert_eq!(place(no_name), None, "{no_name}");
        }
    }

    #[test]
    fn a_name_without_its_owner_is_any_that_is_called_so() {
        assert!(is_same("dome", "acme/dome") && is_same("acme/dome", "dome") && is_same("a/b", "a/b"));
        assert!(
            !is_same("dome", "acme/bigdome")
                && !is_same("ann/dome", "acme/dome")
                && !is_same("me", "acme/dome")
        );
    }
}
