//! Port of `com.sk89q.worldguard.util.Enums`.
//!
//! Java resolves enum constants from user input; the two lookup modes here
//! preserve its case sensitivity exactly, because several flag parsers rely on
//! the difference (`EnumFlag` is case sensitive on load, `RegistryFlag` is not).

/// Exact lookup: each candidate must equal a variant name exactly, in order.
pub fn find_by_value<'a, T: AsRef<str>>(variants: &'a [T], candidates: &[&str]) -> Option<&'a T> {
    for candidate in candidates {
        if let Some(found) = variants.iter().find(|v| v.as_ref() == *candidate) {
            return Some(found);
        }
    }
    None
}

/// Fuzzy lookup: `_` is stripped from both sides and the comparison is
/// case-insensitive.
pub fn find_fuzzy_by_value<'a, T: AsRef<str>>(
    variants: &'a [T],
    candidates: &[&str],
) -> Option<&'a T> {
    for candidate in candidates {
        let wanted = candidate.replace('_', "").to_lowercase();
        if let Some(found) = variants
            .iter()
            .find(|v| v.as_ref().replace('_', "").to_lowercase() == wanted)
        {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &["MEMBERS", "NON_OWNERS", "NON_MEMBERS", "ALL", "NONE"];

    #[test]
    fn exact_lookup_is_case_sensitive() {
        assert_eq!(find_by_value(NAMES, &["OWNERS"]).map(|s| *s), None);
        assert_eq!(
            find_by_value(NAMES, &["MEMBERS"]).map(|s| *s),
            Some("MEMBERS")
        );
    }

    #[test]
    fn fuzzy_lookup_ignores_case_and_underscores() {
        assert_eq!(
            find_fuzzy_by_value(NAMES, &["non_members"]).map(|s| *s),
            Some("NON_MEMBERS")
        );
        assert_eq!(
            find_fuzzy_by_value(NAMES, &["NONOWNERS"]).map(|s| *s),
            Some("NON_OWNERS")
        );
    }

    #[test]
    fn first_candidate_wins() {
        assert_eq!(
            find_by_value(NAMES, &["ALL", "MEMBERS"]).map(|s| *s),
            Some("ALL")
        );
    }
}
