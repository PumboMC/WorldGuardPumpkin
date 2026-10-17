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

/// `Double.toString(d)` — the spelling Java prints a flag value with.
///
/// Not [`format_number`], which rounds to two decimals because WorldGuard prints
/// *coordinates* that way. `Double.toString` prints the shortest form that reads
/// back as the same double, and it always carries a fraction, so a region flag of
/// `heal-min-health: 16.0` shows as `16.0` and not as `16`. Outside `[1e-3, 1e7)`
/// it switches to scientific notation with an uppercase `E`, no `+` on a positive
/// exponent, and at least one digit either side of the point.
pub fn format_f64(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    // Zero has to be handled before the range test, because `0.0.abs()` is not
    // in `[1e-3, 1e7)` and would otherwise be spelled `-0.0E0`.
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0".to_string()
        } else {
            "0.0".to_string()
        };
    }

    if !(1e-3..1e7).contains(&value.abs()) {
        let scientific = format!("{value:e}");
        let (mantissa, exponent) = scientific
            .split_once('e')
            .expect("Rust's LowerExp always writes an exponent");
        let mantissa = if mantissa.contains('.') {
            mantissa.to_string()
        } else {
            format!("{mantissa}.0")
        };
        return format!("{mantissa}E{exponent}");
    }

    let shortest = format!("{value}");
    if shortest.contains('.') {
        shortest
    } else {
        format!("{shortest}.0")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Double.toString`, measured against a JDK 25 rather than inferred.
    ///
    /// The `16.0 -> "16.0"` case is the one that matters: a region flag of
    /// `heal-min-health: 16.0` is shown by `/rg info`, and Rust's `{}` drops the
    /// fraction, so it read `16` where Java reads `16.0`.
    #[test]
    fn format_f64_is_javas_double_to_string() {
        // Non-finite, which `Double.toString` spells rather than formats.
        assert_eq!(format_f64(f64::NAN), "NaN");
        assert_eq!(format_f64(f64::INFINITY), "Infinity");
        assert_eq!(format_f64(f64::NEG_INFINITY), "-Infinity");

        // Zero keeps its sign and its fraction, and must not become `-0.0E0`.
        assert_eq!(format_f64(0.0), "0.0");
        assert_eq!(format_f64(-0.0), "-0.0");

        // A whole value inside the decimal range still carries a fraction.
        assert_eq!(format_f64(16.0), "16.0");
        assert_eq!(format_f64(-3.0), "-3.0");
        assert_eq!(format_f64(2.5), "2.5");

        // Outside `[1e-3, 1e7)` Java switches to scientific, with an uppercase E,
        // no `+` on a positive exponent, and a digit either side of the point.
        assert_eq!(format_f64(1.5e7), "1.5E7");
        assert_eq!(format_f64(1.0e-5), "1.0E-5");
        assert_eq!(format_f64(1e7), "1.0E7");

        // The boundaries themselves are INSIDE the decimal range.
        assert_eq!(format_f64(1e-3), "0.001");
        assert_eq!(format_f64(9_999_999.0), "9999999.0");
    }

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
