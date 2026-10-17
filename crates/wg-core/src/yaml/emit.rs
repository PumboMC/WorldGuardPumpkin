//! YAML serialisation matching SnakeYAML's block emitter as configured by
//! WorldEdit's `YAMLProcessor` (`indent = 4`).
//!
//! WorldEdit builds its dumper with `DumperOptions#setIndent(4)` and a flow
//! style taken from [`YamlFormat`]: `COMPACT` uses `FlowStyle.AUTO` and
//! `EXTENDED` uses `FlowStyle.BLOCK`. Under `AUTO`, a collection of plain
//! scalars is emitted inline (`[a, b]`) while anything containing a nested
//! collection is emitted as a block; `BLOCK` always uses block style. That is
//! the rule implemented here.

use std::fmt::Write as _;

use super::YamlFormat;
use super::value::Value;

/// Serialise `value` as a YAML document body (no header).
pub fn to_string(value: &Value, format: YamlFormat) -> String {
    let mut out = String::new();
    match value {
        Value::Map(map) if !map.is_empty() => emit_map(&mut out, map, 0, format),
        Value::Seq(items) if !items.is_empty() => emit_seq(&mut out, items, 0, format),
        other => {
            out.push_str(&scalar(other));
            out.push('\n');
        }
    }
    out
}

/// Render a value inline (flow style), used for compact flag blobs.
pub fn to_flow(value: &Value) -> String {
    match value {
        Value::Map(map) => {
            let inner: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", scalar_key(k), to_flow(v)))
                .collect();
            format!("{{{}}}", inner.join(", "))
        }
        Value::Seq(items) => {
            let inner: Vec<String> = items.iter().map(to_flow).collect();
            format!("[{}]", inner.join(", "))
        }
        other => scalar(other),
    }
}

fn indent(out: &mut String, level: usize) {
    for _ in 0..level * 4 {
        out.push(' ');
    }
}

fn emit_map(
    out: &mut String,
    map: &std::collections::BTreeMap<String, Value>,
    level: usize,
    format: YamlFormat,
) {
    for (key, value) in map {
        indent(out, level);
        out.push_str(&scalar_key(key));
        out.push(':');
        emit_child(out, value, level, format, 0);
    }
}

fn emit_seq(out: &mut String, items: &[Value], level: usize, format: YamlFormat) {
    for item in items {
        indent(out, level);
        out.push('-');
        match item {
            Value::Map(map) if !map.is_empty() => {
                // SnakeYAML writes the first key inline after the dash and the
                // rest aligned to *that* column, not to a block level.
                let key_column = level * 4 + 2;
                let mut first = true;
                for (key, value) in map {
                    if first {
                        out.push(' ');
                        first = false;
                    } else {
                        for _ in 0..key_column {
                            out.push(' ');
                        }
                    }
                    out.push_str(&scalar_key(key));
                    out.push(':');
                    emit_child(out, value, level + 1, format, key_column);
                }
            }
            other => {
                out.push(' ');
                out.push_str(&scalar(other));
                out.push('\n');
            }
        }
    }
}

/// Emit the value that follows a `key:` or `-` marker, choosing inline versus
/// block form.
fn emit_child(
    out: &mut String,
    value: &Value,
    level: usize,
    format: YamlFormat,
    key_column: usize,
) {
    match value {
        Value::Map(map) if !map.is_empty() => {
            out.push('\n');
            if key_column > 0 {
                // Nested under a sequence item's inline first key.
                emit_map_at(out, map, level + 1, format, key_column + 4);
            } else {
                emit_map(out, map, level + 1, format);
            }
        }
        Value::Seq(items) if !items.is_empty() => {
            if format == YamlFormat::Compact && is_flow_candidate(items) {
                let _ = writeln!(out, " [{}]", flow_items(items));
            } else if key_column > 0 {
                out.push('\n');
                emit_seq_at(out, items, level + 1, format, key_column + 4);
            } else {
                out.push('\n');
                emit_seq(out, items, level + 1, format);
            }
        }
        other => {
            let _ = writeln!(out, " {}", scalar(other));
        }
    }
}

/// Emit a mapping whose entries start at `column` spaces.
fn emit_map_at(
    out: &mut String,
    map: &std::collections::BTreeMap<String, Value>,
    level: usize,
    format: YamlFormat,
    column: usize,
) {
    for (key, value) in map {
        for _ in 0..column {
            out.push(' ');
        }
        out.push_str(&scalar_key(key));
        out.push(':');
        emit_child(out, value, level, format, column);
    }
}

/// Emit a sequence whose dashes start at `column` spaces.
fn emit_seq_at(out: &mut String, items: &[Value], level: usize, format: YamlFormat, column: usize) {
    for item in items {
        for _ in 0..column {
            out.push(' ');
        }
        out.push('-');
        match item {
            Value::Map(map) if !map.is_empty() => {
                let key_column = column + 2;
                let mut first = true;
                for (key, value) in map {
                    if first {
                        out.push(' ');
                        first = false;
                    } else {
                        for _ in 0..key_column {
                            out.push(' ');
                        }
                    }
                    out.push_str(&scalar_key(key));
                    out.push(':');
                    emit_child(out, value, level, format, key_column);
                }
            }
            other => {
                out.push(' ');
                out.push_str(&scalar(other));
                out.push('\n');
            }
        }
    }
}

/// Whether a sequence is short and scalar-only, which `FlowStyle.AUTO`
/// renders inline.
fn is_flow_candidate(items: &[Value]) -> bool {
    !items.is_empty()
        && items.iter().all(|item| {
            matches!(
                item,
                Value::Str(_) | Value::Int(_) | Value::Float(_) | Value::Bool(_) | Value::Null
            ) && !matches!(item, Value::Str(s) if s.contains('\n'))
        })
}

fn flow_items(items: &[Value]) -> String {
    items.iter().map(scalar).collect::<Vec<_>>().join(", ")
}

/// Render a scalar, choosing SnakeYAML's plain / single-quoted / double-quoted
/// style.
pub fn scalar(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(b) => (if *b { "true" } else { "false" }).to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => format_float(*f),
        Value::Str(s) => quote_if_needed(s),
        other => to_flow(other),
    }
}

/// Render a mapping key. Keys are always emitted in a style that round-trips.
fn scalar_key(key: &str) -> String {
    quote_if_needed(key)
}

fn format_float(f: f64) -> String {
    if f.is_nan() {
        return ".nan".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { ".inf" } else { "-.inf" }.to_string();
    }
    if f == f.trunc() && f.abs() < 1e15 {
        // SnakeYAML renders whole doubles with a trailing ".0".
        format!("{f:.1}")
    } else {
        let mut s = format!("{f}");
        if s.contains('e') && !s.contains('.') {
            // 1e20 -> 1.0e20 so it stays a YAML float.
            let idx = s.find('e').unwrap_or(s.len());
            s.insert_str(idx, ".0");
        }
        s
    }
}

/// SnakeYAML's `analyzeScalar` + `chooseScalarStyle`, reduced to what
/// WorldGuard's files can contain.
fn quote_if_needed(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }

    let multiline = s.contains('\n') || s.contains('\r');
    let has_non_printable = s.chars().any(|c| c.is_control() && c != '\n' && c != '\r');

    if !multiline && !has_non_printable && plain_is_safe(s) {
        return s.to_string();
    }
    if !multiline && !has_non_printable {
        return single_quote(s);
    }
    double_quote(s)
}

/// Whether `s` can be written unquoted and read back unchanged as a string.
fn plain_is_safe(s: &str) -> bool {
    // Leading/trailing whitespace is lost by the plain style.
    if s.trim() != s {
        return false;
    }

    let chars: Vec<char> = s.chars().collect();

    // Leading indicators. `-`, `?` and `:` only act as indicators when they are
    // followed by a space or sit at the end.
    match chars[0] {
        ',' | '[' | ']' | '{' | '}' | '#' | '&' | '*' | '!' | '|' | '>' | '\'' | '"' | '%'
        | '@' | '`' => return false,
        '-' | '?' | ':' => {
            if chars.len() == 1 || chars[1] == ' ' {
                return false;
            }
        }
        _ => {}
    }

    for (i, &c) in chars.iter().enumerate() {
        match c {
            // `: ` or a trailing `:` starts a mapping.
            ':' => {
                if i + 1 == chars.len() || chars[i + 1] == ' ' {
                    return false;
                }
            }
            // ` #` starts a comment.
            '#' => {
                if i > 0 && chars[i - 1] == ' ' {
                    return false;
                }
            }
            // Control characters cannot appear in a plain scalar.
            c if c.is_control() => return false,
            _ => {}
        }
    }

    // A plain scalar that would resolve to a non-string type must be quoted.
    !resolves_to_non_string(s)
}

/// SnakeYAML's implicit resolver, as the reader applies it.
///
/// The reader is the single source of truth so that writer and reader can never
/// disagree: a string the resolver would turn into a number, boolean or null has
/// to be quoted. SnakeYAML quotes exactly the same set (`{a: '08', ...
/// c: '1e5', ... d: '1:20', ... e: '1_000.5'}`), and leaves `0o17` alone because
/// YAML 1.1 has no `0o` prefix. The merge key is added because SnakeYAML's
/// emitter quotes `<<` (`Resolver.MERGE`) even though no WorldGuard file uses
/// one.
fn resolves_to_non_string(s: &str) -> bool {
    s == "<<"
        || looks_like_leading_zero_number(s)
        || !matches!(super::parse::resolve_plain(s), Value::Str(_))
}

/// Whether the string looks like a leading-zero YAML 1.1 octal number.
///
/// `Emitter#analyzeScalar` takes plain style away for these, so SnakeYAML writes
/// `'08'` and `'00'` even though its own resolver reads them back as strings:
/// the guard is about how a leading zero reads, not about the tag. Note that it
/// is stricter than `Resolver.INT` -- `08` is not valid octal and is quoted all
/// the same.
fn looks_like_leading_zero_number(s: &str) -> bool {
    s.strip_prefix('0').is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'_')
    })
}

fn single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if c == '\'' {
            out.push('\'');
        }
        out.push(c);
    }
    out.push('\'');
    out
}

fn double_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{b}' => out.push_str("\\v"),
            '\u{c}' => out.push_str("\\f"),
            '\u{1b}' => out.push_str("\\e"),
            c if c.is_control() => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn map(entries: &[(&str, Value)]) -> Value {
        Value::Map(
            entries
                .iter()
                .map(|(k, v)| ((*k).to_string(), v.clone()))
                .collect::<BTreeMap<_, _>>(),
        )
    }

    #[test]
    fn simple_map_uses_four_space_indent() {
        let doc = map(&[(
            "regions",
            map(&[("spawn", map(&[("priority", Value::Int(0))]))]),
        )]);
        let text = to_string(&doc, YamlFormat::Compact);
        assert_eq!(text, "regions:\n    spawn:\n        priority: 0\n");
    }

    #[test]
    fn scalar_sequences_are_inline_in_compact_mode() {
        let doc = map(&[("players", Value::seq(["Steve", "Alex"]))]);
        assert_eq!(
            to_string(&doc, YamlFormat::Compact),
            "players: [Steve, Alex]\n"
        );
    }

    #[test]
    fn scalar_sequences_are_block_in_extended_mode() {
        let doc = map(&[("players", Value::seq(["Steve", "Alex"]))]);
        assert_eq!(
            to_string(&doc, YamlFormat::Extended),
            "players:\n    - Steve\n    - Alex\n"
        );
    }

    #[test]
    fn nested_collections_force_block_style() {
        let doc = map(&[(
            "points",
            Value::Seq(vec![
                map(&[("x", Value::Int(0)), ("z", Value::Int(0))]),
                map(&[("x", Value::Int(10)), ("z", Value::Int(10))]),
            ]),
        )]);
        let text = to_string(&doc, YamlFormat::Compact);
        assert_eq!(
            text,
            "points:\n    - x: 0\n      z: 0\n    - x: 10\n      z: 10\n"
        );
    }

    #[test]
    fn ambiguous_strings_are_quoted() {
        assert_eq!(quote_if_needed("deny"), "deny");
        assert_eq!(quote_if_needed("true"), "'true'");
        assert_eq!(quote_if_needed("yes"), "'yes'");
        assert_eq!(quote_if_needed("12"), "'12'");
        assert_eq!(quote_if_needed("1.5"), "'1.5'");
        assert_eq!(quote_if_needed(""), "''");
        assert_eq!(quote_if_needed("null"), "'null'");
    }

    #[test]
    fn structural_strings_are_quoted() {
        assert_eq!(quote_if_needed("a: b"), "'a: b'");
        assert_eq!(quote_if_needed("a #b"), "'a #b'");
        assert_eq!(quote_if_needed("- item"), "'- item'");
        assert_eq!(quote_if_needed("[x]"), "'[x]'");
        assert_eq!(quote_if_needed(" padded "), "' padded '");
    }

    #[test]
    fn leading_dash_only_quotes_when_delimited() {
        assert_eq!(quote_if_needed("-x"), "-x");
        assert_eq!(quote_if_needed("-"), "'-'");
    }

    #[test]
    fn a_mid_string_apostrophe_stays_plain() {
        // Only a *leading* quote is an indicator, so this needs no quoting and
        // round-trips unchanged.
        assert_eq!(quote_if_needed("it's"), "it's");
        assert_eq!(quote_if_needed("'quoted'"), "'\''quoted'\''");
    }

    #[test]
    fn multiline_strings_use_double_quotes() {
        assert_eq!(quote_if_needed("one\ntwo"), "\"one\\ntwo\"");
    }

    #[test]
    fn whole_floats_keep_a_decimal_point() {
        assert_eq!(scalar(&Value::Float(3.0)), "3.0");
        assert_eq!(scalar(&Value::Float(3.25)), "3.25");
    }

    #[test]
    fn empty_sequences_and_maps_render_inline() {
        assert_eq!(to_flow(&Value::Seq(vec![])), "[]");
        assert_eq!(to_flow(&Value::Map(BTreeMap::new())), "{}");
    }

    #[test]
    fn flow_maps_are_emitted_inline() {
        let doc = map(&[("x", Value::Int(1)), ("z", Value::Int(2))]);
        assert_eq!(to_flow(&doc), "{x: 1, z: 2}");
    }

    #[test]
    fn nested_sequences_end_their_line() {
        // `FlowStyle.AUTO` keeps a sequence of scalars inline even when it is
        // an item of another sequence. Every item still needs its own line, or
        // the second one is swallowed as trailing content.
        let doc = map(&[(
            "a",
            Value::Seq(vec![Value::seq(["1", "2"]), Value::seq(["3"])]),
        )]);
        let text = to_string(&doc, YamlFormat::Compact);
        assert_eq!(text, "a:\n    - ['1', '2']\n    - ['3']\n");
        assert_eq!(crate::yaml::parse::parse(&text).unwrap(), doc);
    }

    #[test]
    fn strings_the_resolver_would_retype_are_quoted() {
        // The reader's resolver is the source of truth here, so a string the
        // implicit resolver would turn into a number must be quoted. SnakeYAML
        // writes exactly the same set (`{a: '08', ... c: '1e5', ... d: '1:20',
        // ... e: '1_000.5'}`), and leaves `0o17` alone because YAML 1.1 has no
        // `0o` prefix.
        assert_eq!(quote_if_needed("08"), "'08'");
        assert_eq!(quote_if_needed("00"), "'00'");
        assert_eq!(quote_if_needed("1e5"), "'1e5'");
        assert_eq!(quote_if_needed(".5"), "'.5'");
        assert_eq!(quote_if_needed("1:20"), "'1:20'");
        assert_eq!(quote_if_needed("1_000.5"), "'1_000.5'");
        assert_eq!(quote_if_needed("0o17"), "0o17");
        assert_eq!(quote_if_needed("<<"), "'<<'");
    }
}
