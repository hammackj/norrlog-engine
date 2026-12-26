//! Item and creature names as the client writes them, and the forms they are
//! compared in.
//!
//! Drops arrive graded — `Woven Skull Cap +1` — and the grade is a bonus
//! rolled onto the same item, not a different item, so an item is keyed on
//! its ungraded name. Corpse names arrive with the client's article ("a fire
//! goblin"), which is grammar, not identity.

/// A creature's name without the article the client puts in front of it.
pub fn canonical_npc(name: &str) -> &str {
    let n = name.trim();
    for prefix in ["a ", "an ", "A ", "An "] {
        if let Some(rest) = n.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    n
}

/// The article the client put in front of this name, lowercased, or `""`.
///
/// Lowercased because a capital here is grammar rather than the name: the
/// same creature is "A lesser mummy" at the start of a line and "a lesser
/// mummy" in the middle of one. Read rather than derived: the client is the
/// authority on whether it wrote "a" or "an".
pub fn npc_article(name: &str) -> &'static str {
    let n = name.trim();
    for (prefix, article) in [("a ", "a"), ("an ", "an"), ("A ", "a"), ("An ", "an")] {
        if n.strip_prefix(prefix).is_some() {
            return article;
        }
    }
    ""
}

/// Split an item name into its base name and the `+N` grade rolled onto it.
///
/// Only a trailing `+` followed by digits counts, so a name that merely
/// contains a `+` keeps it whole.
pub fn split_grade(name: &str) -> (&str, Option<u32>) {
    let n = name.trim();
    if let Some((head, grade)) = n.rsplit_once('+') {
        let head = head.trim_end();
        if !head.is_empty() {
            if let Ok(g) = grade.parse::<u32>() {
                return (head, Some(g));
            }
        }
    }
    (n, None)
}

/// An item's name with any `+N` grade removed.
pub fn canonical_item(name: &str) -> &str {
    split_grade(name).0
}

/// The form two spellings of the same item are compared in: lowercase, the
/// grade removed and runs of whitespace collapsed.
pub fn match_key(name: &str) -> String {
    let base = canonical_item(name);
    let mut out = String::with_capacity(base.len());
    let mut gap = false;
    for c in base.trim().chars() {
        if c.is_whitespace() {
            gap = true;
            continue;
        }
        if gap && !out.is_empty() {
            out.push(' ');
        }
        gap = false;
        out.extend(c.to_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grade_is_split_off_and_an_article_dropped() {
        assert_eq!(split_grade("Silvery Ring +2"), ("Silvery Ring", Some(2)));
        assert_eq!(split_grade("C+ Notes"), ("C+ Notes", None));
        assert_eq!(canonical_npc("a fire goblin"), "fire goblin");
        assert_eq!(canonical_npc("Lord Nagafen"), "Lord Nagafen");
        assert_eq!(match_key("  Woven   Skull Cap +1"), "woven skull cap");
    }
}
