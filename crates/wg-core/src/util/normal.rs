//! Port of `com.sk89q.worldguard.util.Normal`.
//!
//! A "normal" name is the NFC-normalised, lowercased form of a name. Region ids
//! and therefore the keys of every region-keyed map go through this, so that
//! `__GLOBAL__` and `__global__` resolve to the same region.

use std::fmt;

use unicode_normalization::UnicodeNormalization;

/// Normalise a string: lowercase, then NFC.
///
/// ASCII is already NFC (no ASCII character decomposes or composes), and lowercasing it
/// is a byte-local operation, so the whole normalisation machinery is skipped for the
/// region ids and flag names that are almost always ASCII.
pub fn normalize(name: &str) -> String {
    if name.is_ascii() {
        return name.to_ascii_lowercase();
    }
    name.to_lowercase().nfc().collect()
}

/// A name paired with its normalised form.
#[derive(Clone, Debug)]
pub struct Normal {
    name: String,
    normal: Option<String>,
}

impl Normal {
    /// Create a normal from `name`, retaining the original for display.
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        let normalized = normalize(&name);
        let normal = if normalized != name {
            Some(normalized)
        } else {
            None
        };
        Self { name, normal }
    }

    /// The original, un-normalised name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The normalised name (falls back to the original when identical).
    pub fn normal(&self) -> &str {
        self.normal.as_deref().unwrap_or(&self.name)
    }
}

impl PartialEq for Normal {
    fn eq(&self, other: &Self) -> bool {
        self.normal() == other.normal()
    }
}

impl Eq for Normal {}

impl std::hash::Hash for Normal {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.normal().hash(state);
    }
}

impl fmt::Display for Normal {
    /// Java's `toString` deliberately returns the *original* name.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_lowercases() {
        assert_eq!(normalize("__GLOBAL__"), "__global__");
        assert_eq!(normalize("MyRegion"), "myregion");
    }

    #[test]
    fn normalize_composes_nfc() {
        // "e" + COMBINING ACUTE ACCENT composes to the precomposed form.
        assert_eq!(normalize("Cafe\u{0301}"), "caf\u{00e9}");
    }

    /// The ASCII shortcut has to answer exactly what the NFC path answers.
    #[test]
    fn ascii_fast_path_agrees_with_nfc() {
        use unicode_normalization::UnicodeNormalization;

        for text in [
            "",
            "__GLOBAL__",
            "MyRegion-1_2",
            "abcXYZ0123",
            " !\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~",
        ] {
            assert!(text.is_ascii());
            let nfc: String = text.to_lowercase().nfc().collect();
            assert_eq!(normalize(text), nfc, "{text:?}");
        }
    }

    #[test]
    fn normal_keeps_original_for_display() {
        let n = Normal::new("MixedCase");
        assert_eq!(n.name(), "MixedCase");
        assert_eq!(n.normal(), "mixedcase");
        assert_eq!(n.to_string(), "MixedCase");
    }

    #[test]
    fn normals_compare_on_normalized_form() {
        assert_eq!(Normal::new("ABC"), Normal::new("abc"));
        assert_ne!(Normal::new("ABC"), Normal::new("abd"));
    }
}
