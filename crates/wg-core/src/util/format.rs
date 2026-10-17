//! Message and number formatting shared by commands and session handlers.
//!
//! Port of `com.sk89q.worldguard.commands.CommandUtils` plus the number
//! formatting helpers WorldGuard uses in its output.

/// The `&`-prefixed colour macros WorldGuard writes into user-facing strings,
/// in the exact replacement order of `CommandUtils.replaceColorMacros`.
///
/// Each entry is `` (backtick macro, legacy `&` code) ``. Order matters:
/// Java performs sequential `String#replace` calls and the mappings are not
/// prefix-ambiguous, but keeping the order documents the original.
const COLOR_MACROS: &[(&str, &str)] = &[
    ("`r", "&c"),
    ("`R", "&4"),
    ("`y", "&e"),
    ("`Y", "&6"),
    ("`g", "&a"),
    ("`G", "&2"),
    ("`c", "&b"),
    ("`C", "&3"),
    ("`b", "&9"),
    ("`B", "&1"),
    ("`p", "&d"),
    ("`P", "&5"),
    ("`0", "&0"),
    ("`1", "&8"),
    ("`2", "&7"),
    ("`w", "&F"),
    ("`k", "&k"),
    ("`l", "&l"),
    ("`m", "&m"),
    ("`n", "&n"),
    ("`o", "&o"),
    ("`x", "&r"),
];

/// The characters that legacy Minecraft accepts as a formatting code.
fn is_legacy_code(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, 'a'..='f' | 'k'..='o' | 'r')
}

/// Replace colour macros in a string.
///
/// This mirrors `CommandUtils.replaceColorMacros`, including its final
/// legacy-deserialise/serialise round trip. Because the round trip only treats
/// `&` as a code symbol, an input that already contains section-sign codes has
/// them re-escaped (`§` becomes `§§`) — a quirk of the Java implementation
/// that this port preserves deliberately.
pub fn replace_color_macros(input: &str) -> String {
    let mut replaced = input.to_string();
    for (macro_, code) in COLOR_MACROS {
        replaced = replaced.replace(macro_, code);
    }

    replaced
        .split('\n')
        .map(legacy_round_trip)
        .collect::<Vec<_>>()
        .join("\n")
}

/// `LegacyComponentSerializer.deserialize(line, '&')` followed by
/// `serialize`: `&x` becomes `§x`, a pre-existing `§` becomes a literal `§`
/// which the serializer then escapes as `§§`, and everything else is copied.
fn legacy_round_trip(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '&' if chars.get(i + 1).copied().is_some_and(is_legacy_code) => {
                out.push('§');
                out.push(chars[i + 1]);
                i += 2;
            }
            '§' => {
                out.push_str("§§");
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Render a double the way WorldGuard prints coordinates: two decimal places
/// with trailing zeros trimmed, but at least one digit after the point.
pub fn format_number(value: f64) -> String {
    let formatted = format!("{value:.2}");
    let trimmed = formatted.trim_end_matches('0');
    let trimmed = trimmed.strip_suffix('.').unwrap_or(trimmed);
    // WorldEdit's number format always keeps at least one decimal digit.
    if trimmed.is_empty() {
        "0.0".to_string()
    } else if trimmed.contains('.') {
        trimmed.to_string()
    } else {
        format!("{trimmed}.0")
    }
}

/// Java's `String#format("%s", x)` for the string-ish values WorldGuard passes
/// through: non-finite doubles render as Java spells them.
pub fn format_f64(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value.is_infinite() {
        if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string()
    } else {
        format!("{value}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macros_expand_to_legacy_codes() {
        assert_eq!(replace_color_macros("`gHello"), "§aHello");
        assert_eq!(replace_color_macros("`cBlue"), "§bBlue");
        assert_eq!(replace_color_macros("`rRed"), "§cRed");
        assert_eq!(replace_color_macros("`YGold"), "§6Gold");
    }

    #[test]
    fn literal_ampersand_codes_are_consumed() {
        assert_eq!(replace_color_macros("&aHello"), "§aHello");
        assert_eq!(replace_color_macros("&zNot a code"), "&zNot a code");
    }

    #[test]
    fn existing_section_codes_are_escaped_by_the_round_trip() {
        // Java behaviour: `§` is not the deserialiser's code symbol, so it
        // becomes literal text and is re-escaped on serialisation.
        assert_eq!(replace_color_macros("§cRed"), "§§cRed");
    }

    #[test]
    fn newline_structure_is_preserved() {
        // `g` and `b` are macros; `a` is not, so it stays literal. The
        // macro consumes its own character, so `gHello` becomes `aHello`.
        assert_eq!(replace_color_macros("`gHello\n`bWorld"), "§aHello\n§9World");
        assert_eq!(replace_color_macros("`aHello"), "`aHello");
    }

    #[test]
    fn format_number_trims_but_keeps_one_digit() {
        assert_eq!(format_number(1.0), "1.0");
        assert_eq!(format_number(1.5), "1.5");
        assert_eq!(format_number(1.25), "1.25");
        // Java's String.format keeps the sign of a negative zero.
        assert_eq!(format_number(-0.0), "-0.0");
    }

    #[test]
    fn format_f64_matches_java_spelling() {
        assert_eq!(format_f64(f64::NAN), "NaN");
        assert_eq!(format_f64(f64::INFINITY), "Infinity");
        assert_eq!(format_f64(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(format_f64(2.5), "2.5");
    }
}
