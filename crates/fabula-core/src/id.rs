//! Ids are made from what a thing is, so the same thing gets the same id on every run and every machine.

/// `item_3f0c…`: the kind, then a hash of the parts. Each part is hashed with its length, so `["ab", "c"]` and `["a", "bc"]`
/// are different things.
pub fn make(kind: &str, parts: &[&str]) -> String {
    format!("{kind}_{}", &hash_parts(parts)[..24])
}

/// The kind an id says it is of.
pub fn kind(id: &str) -> Option<&str> {
    id.split_once('_').map(|(kind, _)| kind)
}

pub fn hash_parts(parts: &[&str]) -> String {
    let mut hasher = blake3::Hasher::new();
    for part in parts {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_do_not_run_together() {
        assert_ne!(make("item", &["ab", "c"]), make("item", &["a", "bc"]));
        assert_eq!(kind(&make("item", &["a"])), Some("item"));
    }
}
