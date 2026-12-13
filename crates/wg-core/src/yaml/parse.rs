//! A YAML reader covering the subset of YAML 1.1 that WorldGuard and WorldEdit
//! files use, with SnakeYAML's implicit typing.
//!
//! Supported: block mappings, block sequences, flow collections, plain /
//! single-quoted / double-quoted scalars, literal (`|`) and folded (`>`) block
//! scalars, comments, multi-document markers and multi-line plain scalars.
//! Anchors, aliases, tags and complex keys are rejected rather than silently
//! mis-parsed, because SnakeYAML's `SafeConstructor` would also have to be
//! told about them and WorldGuard never writes them.

use std::collections::BTreeMap;

use super::value::Value;

/// A YAML parse failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// 1-based line number the failure was detected on.
    pub line: usize,
    pub message: String,
}

impl ParseError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

/// A logical line: its indentation and its content with comments removed.
#[derive(Clone, Debug)]
struct Line {
    indent: usize,
    text: String,
    number: usize,
}

/// Parse a YAML document into a [`Value`].
pub fn parse(input: &str) -> Result<Value, ParseError> {
    let lines = tokenize(input)?;
    if lines.is_empty() {
        return Ok(Value::Null);
    }
    let base = lines[0].indent;
    let mut cursor = 0usize;
    let value = parse_block(&lines, &mut cursor, base)?;
    if cursor < lines.len() {
        return Err(ParseError::new(
            lines[cursor].number,
            format!("unexpected content at indentation {}", lines[cursor].indent),
        ));
    }
    Ok(value)
}

/// Strip comments and blank lines, recording indentation.
fn tokenize(input: &str) -> Result<Vec<Line>, ParseError> {
    let mut lines = Vec::new();
    for (idx, raw) in input.lines().enumerate() {
        let number = idx + 1;
        let indent = raw.len() - raw.trim_start_matches([' ']).len();
        let body = &raw[indent..];

        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        if body == "---" {
            lines.push(Line {
                indent,
                text: String::new(),
                number,
            });
            continue;
        }
        if body.starts_with("...") {
            continue;
        }
        if raw[..indent].contains('\t') || body.starts_with('\t') {
            return Err(ParseError::new(
                number,
                "tab characters are not allowed in YAML indentation",
            ));
        }
        if let Some(stripped) = strip_comment(body) {
            let stripped = stripped.trim_end();
            if stripped.is_empty() {
                continue;
            }
            lines.push(Line {
                indent,
                text: stripped.to_string(),
                number,
            });
        }
    }
    Ok(lines)
}

/// Remove a trailing `#` comment, ignoring `#` inside quotes.
///
/// Returns the content with the comment removed, or `None` if the line is
/// entirely a comment.
fn strip_comment(body: &str) -> Option<&str> {
    let chars = scan(body);
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i].1;
        if opens_quote(&chars, i) {
            match closing_quote(&chars, i + 1, c) {
                Some(end) => i = end + 1,
                None => i += 1,
            }
            continue;
        }
        if c == '#' && (i == 0 || chars[i - 1].1 == ' ') {
            return Some(&body[..chars[i].0]);
        }
        i += 1;
    }
    Some(body)
}

/// A line as `(byte offset, char)` pairs, so quote scanning can work in
/// character positions while callers still slice the original `&str`.
fn scan(text: &str) -> Vec<(usize, char)> {
    text.char_indices().collect()
}

/// Whether `chars[i]` opens a quoted scalar.
///
/// A YAML plain scalar may contain `'` and `"` anywhere but as its first
/// character, so SnakeYAML only begins a quoted scalar at a node position:
/// `it's: cuboid` is the key `it's` while `'it''s': cuboid` is also the key
/// `it's`, but only the second one is quoted. Toggling "inside a scalar" on
/// every quote instead kept the comment in `name: O'Brien # staff` and made
/// `[O'Brien]` look unterminated.
fn opens_quote(chars: &[(usize, char)], i: usize) -> bool {
    match chars[i].1 {
        '\'' | '"' => i == 0 || ends_token(chars[i - 1].1),
        _ => false,
    }
}

/// Characters that can end a YAML token, so the character after one starts a
/// new token.
fn ends_token(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | '[' | ']' | '{' | '}' | ':')
}

/// Index of the character that closes a scalar whose content starts at `start`,
/// or `None` when it is unterminated.
///
/// `''` escapes a `'` inside a single-quoted scalar and `\"` a `"` inside a
/// double-quoted one, so the scan steps over both instead of stopping at the
/// first match.
fn closing_quote(chars: &[(usize, char)], start: usize, quote: char) -> Option<usize> {
    let mut i = start;
    while i < chars.len() {
        if quote == '"' && chars[i].1 == '\\' {
            i += 2;
            continue;
        }
        if chars[i].1 == quote {
            if quote == '\'' && chars.get(i + 1).is_some_and(|(_, c)| *c == '\'') {
                i += 2;
                continue;
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Parse a block node whose entries are indented at least `indent`.
fn parse_block(lines: &[Line], cursor: &mut usize, indent: usize) -> Result<Value, ParseError> {
    // Skip document separators.
    while *cursor < lines.len() && lines[*cursor].text.is_empty() {
        *cursor += 1;
    }
    if *cursor >= lines.len() {
        return Ok(Value::Null);
    }
    if lines[*cursor].indent < indent {
        return Ok(Value::Null);
    }

    if lines[*cursor].text.starts_with("- ") || lines[*cursor].text == "-" {
        parse_block_sequence(lines, cursor, lines[*cursor].indent)
    } else {
        parse_block_mapping(lines, cursor, lines[*cursor].indent)
    }
}

fn parse_block_mapping(
    lines: &[Line],
    cursor: &mut usize,
    indent: usize,
) -> Result<Value, ParseError> {
    let mut map: BTreeMap<String, Value> = BTreeMap::new();
    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < indent {
            break;
        }
        if line.indent > indent {
            return Err(ParseError::new(
                line.number,
                "unexpected indentation in mapping",
            ));
        }
        if line.text.is_empty() {
            *cursor += 1;
            continue;
        }
        if line.text.starts_with("- ") || line.text == "-" {
            break;
        }

        let (key, rest) = split_key(&line.text, line.number)?;
        *cursor += 1;
        let value = parse_value_after_key(lines, cursor, indent, rest, line.number)?;
        // SnakeYAML keeps the last occurrence of a duplicate key.
        map.insert(key, value);
    }
    Ok(Value::Map(map))
}

fn parse_block_sequence(
    lines: &[Line],
    cursor: &mut usize,
    indent: usize,
) -> Result<Value, ParseError> {
    let mut items = Vec::new();
    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < indent {
            break;
        }
        if line.indent > indent {
            return Err(ParseError::new(
                line.number,
                "unexpected indentation in sequence",
            ));
        }
        if !(line.text.starts_with("- ") || line.text == "-") {
            break;
        }

        let rest = line.text[1..].trim_start().to_string();
        let rest_offset = line.text.len() - rest.len();
        *cursor += 1;

        if rest.is_empty() {
            items.push(parse_nested_block(lines, cursor, indent)?);
        } else if starts_flow_collection(&rest) {
            // The flow check has to come first: SnakeYAML's scanner emits a
            // FlowMappingStart here, so the `:` in `{x: 0, z: 0}` belongs to
            // the flow node. Treating it as a block mapping key yielded
            // `Map{"{x": "0, z: 0"}` for every poly2d point.
            items.push(parse_scalar_or_flow(
                lines,
                cursor,
                indent,
                &rest,
                line.number,
            )?);
        } else if starts_mapping_entry(&rest) {
            // `- key: value` starts a mapping whose indent is the position of
            // `key`, which is where the continuation lines will sit.
            let nested_indent = indent + rest_offset;
            let synthetic = Line {
                indent: nested_indent,
                text: rest,
                number: line.number,
            };
            // Re-inject the text after the dash as a mapping at its own column.
            let mut cursor_after = *cursor;
            let map = parse_inline_mapping(&synthetic, lines, &mut cursor_after, nested_indent)?;
            *cursor = cursor_after;
            items.push(map);
        } else {
            items.push(parse_scalar_or_flow(
                lines,
                cursor,
                indent,
                &rest,
                line.number,
            )?);
        }
    }
    Ok(Value::Seq(items))
}

/// Parse the value that follows a `-` on a sequence line when it opens a
/// mapping: the first entry comes from `rest`, the rest from `lines`.
fn parse_inline_mapping(
    first: &Line,
    lines: &[Line],
    cursor: &mut usize,
    indent: usize,
) -> Result<Value, ParseError> {
    let (key, rest) = split_key(&first.text, first.number)?;
    let mut map: BTreeMap<String, Value> = BTreeMap::new();
    let value = parse_value_after_key(lines, cursor, indent, rest, first.number)?;
    map.insert(key, value);

    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < indent || line.text.is_empty() {
            break;
        }
        if line.indent > indent {
            return Err(ParseError::new(
                line.number,
                "unexpected indentation in mapping",
            ));
        }
        if line.text.starts_with("- ") || line.text == "-" {
            break;
        }
        let (key, rest) = split_key(&line.text, line.number)?;
        *cursor += 1;
        let value = parse_value_after_key(lines, cursor, indent, rest, line.number)?;
        map.insert(key, value);
    }
    Ok(Value::Map(map))
}

/// Parse a value given the text that followed its `key:` or `-` marker.
fn parse_value_after_key(
    lines: &[Line],
    cursor: &mut usize,
    indent: usize,
    rest: &str,
    number: usize,
) -> Result<Value, ParseError> {
    if let Some(chomp) = block_scalar_header(rest) {
        return Ok(Value::Str(read_block_scalar(lines, cursor, indent, chomp)));
    }
    // A key with nothing after the colon owns the block below it.
    if rest.trim().is_empty() {
        return parse_nested_block(lines, cursor, indent);
    }
    parse_scalar_or_flow(lines, cursor, indent, rest, number)
}

/// Parse the block that belongs to a key on the previous line.
///
/// A block sequence may sit at the same indentation as its key, which is what
/// SnakeYAML accepts and what `regions.yml` documents use.
fn parse_nested_block(
    lines: &[Line],
    cursor: &mut usize,
    indent: usize,
) -> Result<Value, ParseError> {
    while *cursor < lines.len() && lines[*cursor].text.is_empty() {
        *cursor += 1;
    }
    let Some(line) = lines.get(*cursor) else {
        return Ok(Value::Null);
    };
    if line.indent > indent {
        return parse_block(lines, cursor, line.indent);
    }
    // A sequence may be written at the same column as its key.
    if line.indent == indent && (line.text.starts_with("- ") || line.text == "-") {
        return parse_block_sequence(lines, cursor, indent);
    }
    Ok(Value::Null)
}

fn parse_scalar_or_flow(
    lines: &[Line],
    cursor: &mut usize,
    indent: usize,
    rest: &str,
    number: usize,
) -> Result<Value, ParseError> {
    // `split_key` returns everything after the colon, which starts with the
    // separating space.
    let rest = rest.trim_start();
    if rest.starts_with('[') || rest.starts_with('{') {
        // A flow collection may span several lines.
        let mut buffer = rest.to_string();
        while !is_flow_balanced(&buffer) {
            if *cursor >= lines.len() {
                return Err(ParseError::new(number, "unterminated flow collection"));
            }
            let next = &lines[*cursor];
            *cursor += 1;
            buffer.push(' ');
            buffer.push_str(&next.text);
        }
        let mut flow = FlowReader {
            chars: buffer.chars().collect(),
            pos: 0,
            line: number,
        };
        let value = flow.parse_value()?;
        flow.skip_ws();
        if flow.pos < flow.chars.len() {
            return Err(ParseError::new(
                number,
                "trailing content after flow collection",
            ));
        }
        return Ok(value);
    }

    if rest.starts_with('&') || rest.starts_with('*') || rest.starts_with('!') {
        return Err(ParseError::new(
            number,
            "anchors, aliases and tags are not supported",
        ));
    }

    let (mut text, quoted) = decode_scalar_quoted(rest, number)?;
    if quoted {
        return Ok(Value::Str(text));
    }
    if text.starts_with('&') || text.starts_with('*') || text.starts_with('!') {
        return Err(ParseError::new(
            number,
            "anchors, aliases and tags are not supported",
        ));
    }
    // Multi-line plain scalars fold onto one line separated by a space.
    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent <= indent || line.text.starts_with("- ") || starts_mapping_entry(&line.text)
        {
            break;
        }
        text.push(' ');
        text.push_str(&decode_scalar(&line.text, line.number)?);
        *cursor += 1;
    }
    Ok(resolve_plain(&text))
}

/// Whether the text opens a `key:` mapping entry.
fn starts_mapping_entry(text: &str) -> bool {
    // A flow indicator cannot begin a plain key, so `- {x: 0, z: 0}` is a
    // flow mapping rather than an entry keyed by `{x`.
    if starts_flow_collection(text) {
        return false;
    }
    split_key(text, 0).is_ok()
}

/// Whether the text opens a `[` or `{` flow collection.
fn starts_flow_collection(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with('[') || text.starts_with('{')
}

/// Split `key: rest` at the first `:` that is followed by a space or ends the
/// line, honouring quoted keys.
fn split_key(text: &str, line: usize) -> Result<(String, &str), ParseError> {
    let chars = scan(text);
    let mut i = 0usize;

    while i < chars.len() {
        let c = chars[i].1;
        if opens_quote(&chars, i) {
            match closing_quote(&chars, i + 1, c) {
                Some(end) => i = end + 1,
                None => i += 1,
            }
            continue;
        }
        if c == ':' {
            let next_is_space = chars.get(i + 1).is_none_or(|(_, n)| *n == ' ');
            if next_is_space {
                let at = chars[i].0;
                let key_raw = text[..at].trim();
                if key_raw.is_empty() {
                    return Err(ParseError::new(line, "mapping key is empty"));
                }
                let key = decode_key(key_raw, line)?;
                return Ok((key, &text[at + 1..]));
            }
        }
        i += 1;
    }
    Err(ParseError::new(line, "expected 'key: value'"))
}

fn decode_key(raw: &str, line: usize) -> Result<String, ParseError> {
    // YAML permits non-string keys; WorldGuard never writes them, so the
    // decoded text is used directly.
    decode_scalar(raw.trim(), line)
}

/// Decode a scalar, reporting whether it was quoted.
///
/// Quoted scalars are always strings: SnakeYAML's resolver never sees them.
fn decode_scalar_quoted(text: &str, line: usize) -> Result<(String, bool), ParseError> {
    let text = text.trim();
    for quote in ['\'', '"'] {
        let Some(inner) = text.strip_prefix(quote) else {
            continue;
        };
        let chars = scan(inner);
        if let Some(end) = closing_quote(&chars, 0, quote)
            && inner[chars[end].0 + quote.len_utf8()..].trim().is_empty()
        {
            let body = &inner[..chars[end].0];
            return Ok(if quote == '\'' {
                (body.replace("''", "'"), true)
            } else {
                (unescape_double(body, line)?, true)
            });
        }
    }
    Ok((text.to_string(), false))
}

/// Decode a scalar as plain text, discarding whether it was quoted.
fn decode_scalar(text: &str, line: usize) -> Result<String, ParseError> {
    decode_scalar_quoted(text, line).map(|(text, _)| text)
}

fn unescape_double(text: &str, line: usize) -> Result<String, ParseError> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(esc) = chars.next() else {
            return Err(ParseError::new(line, "trailing backslash in scalar"));
        };
        match esc {
            '0' => out.push('\0'),
            'a' => out.push('\u{7}'),
            'b' => out.push('\u{8}'),
            't' => out.push('\t'),
            'n' => out.push('\n'),
            'v' => out.push('\u{b}'),
            'f' => out.push('\u{c}'),
            'r' => out.push('\r'),
            'e' => out.push('\u{1b}'),
            ' ' => out.push(' '),
            '"' => out.push('"'),
            '/' => out.push('/'),
            '\\' => out.push('\\'),
            'N' => out.push('\u{85}'),
            '_' => out.push('\u{a0}'),
            'L' => out.push('\u{2028}'),
            'P' => out.push('\u{2029}'),
            'x' => out.push(read_hex(&mut chars, 2, line)?),
            'u' => out.push(read_hex(&mut chars, 4, line)?),
            'U' => out.push(read_hex(&mut chars, 8, line)?),
            other => {
                return Err(ParseError::new(
                    line,
                    format!("unsupported escape sequence '\\{other}'"),
                ));
            }
        }
    }
    Ok(out)
}

fn read_hex(
    chars: &mut std::str::Chars<'_>,
    count: usize,
    line: usize,
) -> Result<char, ParseError> {
    let mut digits = String::with_capacity(count);
    for _ in 0..count {
        match chars.next() {
            Some(c) => digits.push(c),
            None => return Err(ParseError::new(line, "truncated escape sequence")),
        }
    }
    let code = u32::from_str_radix(&digits, 16)
        .map_err(|_| ParseError::new(line, "invalid escape sequence"))?;
    char::from_u32(code).ok_or_else(|| ParseError::new(line, "invalid code point"))
}

/// Block scalar header: returns the chomping indicator and whether folded.
fn block_scalar_header(rest: &str) -> Option<(bool, char)> {
    let rest = rest.trim();
    let mut chars = rest.chars();
    let folded = match chars.next()? {
        '|' => false,
        '>' => true,
        _ => return None,
    };
    let chomp = match chars.next() {
        Some('-') => '-',
        Some('+') => '+',
        _ => ' ',
    };
    if chars.any(|c| !c.is_ascii_digit()) {
        return None;
    }
    Some((folded, chomp))
}

fn read_block_scalar(
    lines: &[Line],
    cursor: &mut usize,
    indent: usize,
    (folded, chomp): (bool, char),
) -> String {
    // The raw text of a block scalar must keep its own indentation, which the
    // tokenizer discarded, so re-read from the trimmed content and reconstruct.
    let mut collected: Vec<String> = Vec::new();
    let mut block_indent: Option<usize> = None;
    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent <= indent {
            break;
        }
        let bi = *block_indent.get_or_insert(line.indent);
        collected.push(" ".repeat(line.indent - bi) + &line.text);
        *cursor += 1;
    }

    let mut body = if folded {
        collected.join(" ")
    } else {
        collected.join("\n")
    };

    match chomp {
        '-' => body = body.trim_end_matches('\n').to_string(),
        '+' => {}
        _ => {
            if !body.is_empty() {
                body.push('\n');
            }
        }
    }
    body
}

fn is_flow_balanced(text: &str) -> bool {
    let chars = scan(text);
    let mut depth: i32 = 0;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i].1;
        if opens_quote(&chars, i) {
            match closing_quote(&chars, i + 1, c) {
                Some(end) => i = end + 1,
                None => i += 1,
            }
            continue;
        }
        match c {
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    depth == 0
}

/// Flow-collection parser (`[a, b]`, `{a: b}` and nesting).
struct FlowReader {
    chars: Vec<char>,
    pos: usize,
    line: usize,
}

impl FlowReader {
    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn parse_value(&mut self) -> Result<Value, ParseError> {
        self.skip_ws();
        match self.chars.get(self.pos) {
            Some('[') => self.parse_seq(),
            Some('{') => self.parse_map(),
            _ => {
                let (raw, quoted) = self.parse_flow_scalar(false)?;
                // A quoted scalar never reaches the implicit resolver, as
                // `decode_scalar_quoted` notes: `['1']` is the string "1",
                // not the integer 1.
                Ok(if quoted {
                    Value::Str(raw)
                } else {
                    resolve_plain(&raw)
                })
            }
        }
    }

    fn parse_seq(&mut self) -> Result<Value, ParseError> {
        self.pos += 1; // consume '['
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            match self.chars.get(self.pos) {
                Some(']') => {
                    self.pos += 1;
                    break;
                }
                None => return Err(ParseError::new(self.line, "unterminated flow sequence")),
                _ => {}
            }
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.chars.get(self.pos) {
                Some(',') => self.pos += 1,
                Some(']') => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    return Err(ParseError::new(
                        self.line,
                        "expected ',' or ']' in flow sequence",
                    ));
                }
            }
        }
        Ok(Value::Seq(items))
    }

    fn parse_map(&mut self) -> Result<Value, ParseError> {
        self.pos += 1; // consume '{'
        let mut map = BTreeMap::new();
        loop {
            self.skip_ws();
            match self.chars.get(self.pos) {
                Some('}') => {
                    self.pos += 1;
                    break;
                }
                None => return Err(ParseError::new(self.line, "unterminated flow mapping")),
                _ => {}
            }
            let (key, quoted) = self.parse_flow_scalar(true)?;
            self.skip_ws();
            if self.chars.get(self.pos) != Some(&':') {
                return Err(ParseError::new(self.line, "expected ':' in flow mapping"));
            }
            self.pos += 1;
            let value = self.parse_value()?;
            map.insert(
                if quoted {
                    key
                } else {
                    resolve_plain(&key).to_string()
                },
                value,
            );
            self.skip_ws();
            match self.chars.get(self.pos) {
                Some(',') => self.pos += 1,
                Some('}') => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    return Err(ParseError::new(
                        self.line,
                        "expected ',' or '}' in flow mapping",
                    ));
                }
            }
        }
        Ok(Value::Map(map))
    }

    /// Read one flow-context scalar, reporting whether it was quoted.
    fn parse_flow_scalar(&mut self, key: bool) -> Result<(String, bool), ParseError> {
        self.skip_ws();
        match self.chars.get(self.pos) {
            Some('\'') => {
                self.pos += 1;
                let mut raw = String::new();
                loop {
                    match self.chars.get(self.pos) {
                        None => {
                            return Err(ParseError::new(self.line, "unterminated quoted scalar"));
                        }
                        Some('\'') => {
                            if self.chars.get(self.pos + 1) == Some(&'\'') {
                                raw.push('\'');
                                self.pos += 2;
                            } else {
                                self.pos += 1;
                                break;
                            }
                        }
                        Some(&c) => {
                            raw.push(c);
                            self.pos += 1;
                        }
                    }
                }
                Ok((raw, true))
            }
            Some('"') => {
                self.pos += 1;
                let mut raw = String::new();
                loop {
                    match self.chars.get(self.pos) {
                        None => {
                            return Err(ParseError::new(self.line, "unterminated quoted scalar"));
                        }
                        Some('\\') => {
                            raw.push('\\');
                            self.pos += 1;
                            if let Some(&next) = self.chars.get(self.pos) {
                                raw.push(next);
                                self.pos += 1;
                            }
                        }
                        Some('"') => {
                            self.pos += 1;
                            break;
                        }
                        Some(&c) => {
                            raw.push(c);
                            self.pos += 1;
                        }
                    }
                }
                unescape_double(&raw, self.line).map(|text| (text, true))
            }
            _ => {
                let mut raw = String::new();
                while let Some(&c) = self.chars.get(self.pos) {
                    // A namespace colon inside a value, as in minecraft:cow, is plain text.
                    let colon_separator = c == ':'
                        && (key
                            || self.chars.get(self.pos + 1).is_none_or(|next| {
                                next.is_whitespace() || matches!(next, ',' | '[' | ']' | '{' | '}')
                            }));
                    if matches!(c, ',' | ']' | '}') || colon_separator {
                        break;
                    }
                    raw.push(c);
                    self.pos += 1;
                }
                Ok((raw.trim().to_string(), false))
            }
        }
    }
}

/// Apply SnakeYAML's implicit resolver to a plain scalar.
///
/// Also used by the emitter, which must quote anything this would retype.
pub(super) fn resolve_plain(text: &str) -> Value {
    let trimmed = text.trim();
    match trimmed {
        "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" | "yes" | "Yes" | "YES" | "on" | "On" | "ON" => {
            return Value::Bool(true);
        }
        "false" | "False" | "FALSE" | "no" | "No" | "NO" | "off" | "Off" | "OFF" => {
            return Value::Bool(false);
        }
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => {
            return Value::Float(f64::INFINITY);
        }
        "-.inf" | "-.Inf" | "-.INF" => return Value::Float(f64::NEG_INFINITY),
        ".nan" | ".NaN" | ".NAN" => return Value::Float(f64::NAN),
        _ => {}
    }

    // `Resolver` lists FLOAT before INT, but the two patterns are disjoint: no
    // scalar can match both, so the order does not change the result.
    if let Some(i) = parse_yaml_int(trimmed) {
        return Value::Int(i);
    }
    if let Some(f) = parse_yaml_float(trimmed) {
        return Value::Float(f);
    }
    Value::Str(trimmed.to_string())
}

/// Split a leading `+`/`-`, which `Resolver.INT` and `Resolver.FLOAT` both put
/// outside the digit grammar.
fn split_sign(text: &str) -> (i64, &str) {
    match text.as_bytes().first() {
        Some(b'-') => (-1, &text[1..]),
        Some(b'+') => (1, &text[1..]),
        _ => (1, text),
    }
}

/// SnakeYAML's `Resolver.INT`, ported:
///
/// ```text
/// ^(?:[-+]?0b_*[0-1][0-1_]*
///   |[-+]?0_*[0-7][0-7_]*
///   |[-+]?(?:0|[1-9][0-9_]*)
///   |[-+]?0x_*[0-9a-fA-F][0-9a-fA-F_]*
///   |[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+)$
/// ```
///
/// YAML 1.1 has no `0o` prefix, so `0o17` is a string, and a leading zero means
/// octal, so `08` is a string too: the octal arm's first digit cannot be `8`.
///
/// An integer too large for `i64` stays a string. SnakeYAML builds a
/// `BigInteger` there, which no WorldGuard file contains and which `Value`
/// cannot hold without a variant every match on it would have to handle.
fn parse_yaml_int(text: &str) -> Option<i64> {
    let (sign, body) = split_sign(text);
    let magnitude = if body == "0" {
        0
    } else if let Some(digits) = body.strip_prefix("0b") {
        radix_value(strip_leading_underscores(digits), 2)?
    } else if let Some(digits) = body.strip_prefix("0x") {
        radix_value(strip_leading_underscores(digits), 16)?
    } else if let Some(digits) = body.strip_prefix('0') {
        radix_value(strip_leading_underscores(digits), 8)?
    } else if body.contains(':') {
        sexagesimal_int(body)?
    } else {
        radix_value(body, 10)?
    };
    sign.checked_mul(magnitude)
}

/// Parse `digits` in `base`, honouring `_` separators.
///
/// `Resolver.INT` only allows `_` between digits or right after a prefix
/// (`0b_*[0-1]...`), so a leading `_` run has already been stripped and the
/// first character still has to be a digit: `0b_101` is 5 but `_1` is a string.
fn radix_value(digits: &str, base: u32) -> Option<i64> {
    if !digits.starts_with(|c: char| c.is_digit(base)) {
        return None;
    }
    let cleaned: String = digits.chars().filter(|c| *c != '_').collect();
    i64::from_str_radix(&cleaned, base).ok()
}

/// The `_`* run that `Resolver.INT` allows directly after a `0b`, `0x` or `0`
/// prefix.
fn strip_leading_underscores(digits: &str) -> &str {
    digits.trim_start_matches('_')
}

/// `Resolver.INT`'s base-60 arm, `[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+`, so
/// `1:20` is `80`.
fn sexagesimal_int(body: &str) -> Option<i64> {
    let mut parts = body.split(':');
    // The head is `[1-9][0-9_]*`, which is why `0:20` stays a string.
    let head = parts.next()?;
    if !matches!(head.chars().next(), Some('1'..='9')) {
        return None;
    }
    let mut total = radix_value(head, 10)?;
    let mut groups = 0usize;
    for part in parts {
        total = total
            .checked_mul(60)?
            .checked_add(sexagesimal_group(part)?)?;
        groups += 1;
    }
    if groups == 0 {
        return None;
    }
    Some(total)
}

/// One `(?::[0-5]?[0-9])+` group: a single digit, or two whose tens digit is at
/// most `5`. `1:60` therefore stays a string.
fn sexagesimal_group(part: &str) -> Option<i64> {
    let bytes = part.as_bytes();
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    match bytes {
        [units] => Some(i64::from(units - b'0')),
        [tens, units] if *tens <= b'5' => {
            Some(i64::from(tens - b'0') * 10 + i64::from(units - b'0'))
        }
        _ => None,
    }
}

/// SnakeYAML's `Resolver.FLOAT`, ported:
///
/// ```text
/// ^(?:[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+]?[0-9]+)?
///   |[-+]?(?:[0-9][0-9_]*)(?:[eE][-+]?[0-9]+)
///   |[-+]?\.[0-9_]+(?:[eE][-+]?[0-9]+)?
///   |[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*
///   |[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN))$
/// ```
///
/// The `.inf` and `.nan` spellings are resolved by [`resolve_plain`] before
/// this runs, so only the numeric arms are matched here.
fn parse_yaml_float(text: &str) -> Option<f64> {
    let (sign, body) = split_sign(text);
    let sign = sign as f64;
    if body.contains(':') {
        return sexagesimal_float(body).map(|f| sign * f);
    }
    if matches_float(body) {
        // Once `_` is out of the way Rust's parser takes the same grammar:
        // `1.`, `.5` and `1e5` are all accepted.
        return body.replace('_', "").parse::<f64>().ok().map(|f| sign * f);
    }
    None
}

/// Whether `body` matches `Resolver.FLOAT`'s first three arms, which cover
/// every float that is not written in base 60.
fn matches_float(body: &str) -> bool {
    let split = body
        .as_bytes()
        .iter()
        .position(|b| !b.is_ascii_digit() && *b != b'_')
        .unwrap_or(body.len());
    let (integer, rest) = body.split_at(split);

    // `\.[0-9_]+(?:[eE][-+]?[0-9]+)?`: no integer part at all.
    if integer.is_empty() {
        let Some(fraction) = rest.strip_prefix('.') else {
            return false;
        };
        let (fraction, exponent) = split_exponent(fraction);
        return !fraction.is_empty() && is_separated_digits(fraction) && matches_exponent(exponent);
    }
    // `(?::[0-5]?[0-9])+` is the base-60 arm, which `sexagesimal_float` owns.
    if rest.starts_with(':') || !is_int_digits(integer) {
        return false;
    }
    // `[0-9][0-9_]*\.[0-9_]*(?:[eE][-+]?[0-9]+)?`
    if let Some(fraction) = rest.strip_prefix('.') {
        let (fraction, exponent) = split_exponent(fraction);
        return is_separated_digits(fraction) && matches_exponent(exponent);
    }
    // `[0-9][0-9_]*(?:[eE][-+]?[0-9]+)`: an exponent, and here a mandatory one.
    let (mantissa, exponent) = split_exponent(rest);
    mantissa.is_empty() && !exponent.is_empty() && matches_exponent(exponent)
}

/// `Resolver.FLOAT`'s base-60 arm,
/// `[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*`, so `190:20:30.5` is
/// `685230.5`.
fn sexagesimal_float(body: &str) -> Option<f64> {
    let (groups, fraction) = body.split_once('.')?;
    let mut parts = groups.split(':');
    let head = parts.next()?;
    if !is_int_digits(head) {
        return None;
    }
    let mut total = radix_value(head, 10)? as f64;
    for part in parts {
        total = total * 60.0 + sexagesimal_group(part)? as f64;
    }
    // `constructYamlFloat` reads the last group with `Double.parseDouble`,
    // so `190:20:30.` and `190:20:30.50` are both 685230.5.
    let fraction = fraction.replace('_', "");
    if !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(total + fraction.parse::<f64>().unwrap_or(0.0) / 10f64.powi(fraction.len() as i32))
}

/// `[0-9_]*`: a decimal run with `_` separators, possibly empty.
fn is_separated_digits(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit() || b == b'_')
}

/// `[0-9][0-9_]*`: the integer part every non-base-60 float arm starts with.
fn is_int_digits(text: &str) -> bool {
    text.as_bytes().first().is_some_and(u8::is_ascii_digit) && is_separated_digits(text)
}

/// The mantissa and exponent of `text`, split at the first `e`/`E`.
///
/// `Resolver.FLOAT` writes the exponent as `[eE][-+]?[0-9]+` with no
/// separator, so that is the only place it can begin.
fn split_exponent(text: &str) -> (&str, &str) {
    match text.find(['e', 'E']) {
        Some(at) => (&text[..at], &text[at..]),
        None => (text, ""),
    }
}

/// `[eE][-+]?[0-9]+`, or nothing at all: the exponent is optional but a sign
/// in one must be followed by a digit.
fn matches_exponent(text: &str) -> bool {
    let Some(digits) = text.strip_prefix(['e', 'E']) else {
        return text.is_empty();
    };
    let digits = digits.strip_prefix(['+', '-']).unwrap_or(digits);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_simple_mapping() {
        let doc = parse("a: 1\nb: two\n").unwrap();
        assert_eq!(doc.get("a"), Some(&Value::Int(1)));
        assert_eq!(doc.get("b"), Some(&Value::Str("two".into())));
    }

    #[test]
    fn parses_nested_mappings_with_four_space_indent() {
        let doc =
            parse("regions:\n    spawn:\n        priority: 3\n        type: cuboid\n").unwrap();
        assert_eq!(doc.get_path("regions.spawn.priority"), Some(&Value::Int(3)));
        assert_eq!(
            doc.get_path("regions.spawn.type"),
            Some(&Value::Str("cuboid".into()))
        );
    }

    #[test]
    fn parses_block_and_flow_sequences() {
        let doc = parse("a:\n    - one\n    - two\nb: [three, four]\n").unwrap();
        assert_eq!(doc.get("a"), Some(&Value::seq(["one", "two"])));
        assert_eq!(doc.get("b"), Some(&Value::seq(["three", "four"])));
    }

    #[test]
    fn compact_region_lists_round_trip_namespaced_ids() {
        let source = "regions:\n    __global__:\n        flags:\n            deny-spawn: [minecraft:cow, minecraft:pig]\n";
        let doc = parse(source).unwrap();
        assert_eq!(
            doc.get_path("regions.__global__.flags.deny-spawn"),
            Some(&Value::seq(["minecraft:cow", "minecraft:pig"]))
        );
        let yaml = crate::yaml::emit::to_string(&doc, crate::yaml::YamlFormat::Compact);
        assert_eq!(parse(&yaml).unwrap(), doc);
        let inline = parse("region: {id:minecraft:overworld}\n").unwrap();
        assert_eq!(
            inline.get_path("region.id"),
            Some(&Value::Str("minecraft:overworld".into()))
        );
    }

    #[test]
    fn parses_sequence_of_mappings() {
        let doc = parse("points:\n    - x: 0\n      z: 0\n    - x: 10\n      z: -5\n").unwrap();
        let points = doc.get("points").unwrap().as_seq().unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[1].get("z"), Some(&Value::Int(-5)));
    }

    #[test]
    fn parses_inline_flow_mapping() {
        let doc = parse("min: {x: -10, y: 0, z: 10}\n").unwrap();
        assert_eq!(doc.get_path("min.x"), Some(&Value::Int(-10)));
        assert_eq!(doc.get_path("min.z"), Some(&Value::Int(10)));
    }

    #[test]
    fn resolves_snakeyaml_scalars() {
        let doc = parse("i: 5\nf: 1.5\nt: true\ny: yes\nn: null\ns: hello\nq: '5'\n").unwrap();
        assert_eq!(doc.get("i"), Some(&Value::Int(5)));
        assert_eq!(doc.get("f"), Some(&Value::Float(1.5)));
        assert_eq!(doc.get("t"), Some(&Value::Bool(true)));
        assert_eq!(doc.get("y"), Some(&Value::Bool(true)));
        assert_eq!(doc.get("n"), Some(&Value::Null));
        assert_eq!(doc.get("s"), Some(&Value::Str("hello".into())));
        assert_eq!(doc.get("q"), Some(&Value::Str("5".into())));
    }

    #[test]
    fn ignores_comments() {
        let doc = parse("# leading\na: 1 # trailing\nb: \"has # hash\"\n").unwrap();
        assert_eq!(doc.get("a"), Some(&Value::Int(1)));
        assert_eq!(doc.get("b"), Some(&Value::Str("has # hash".into())));
    }

    #[test]
    fn handles_empty_values() {
        let doc = parse("owners:\nmembers:\n").unwrap();
        assert_eq!(doc.get("owners"), Some(&Value::Null));
        assert_eq!(doc.get("members"), Some(&Value::Null));
    }

    #[test]
    fn last_duplicate_key_wins() {
        let doc = parse("a: 1\na: 2\n").unwrap();
        assert_eq!(doc.get("a"), Some(&Value::Int(2)));
    }

    #[test]
    fn round_trips_through_the_emitter() {
        let src = "regions:\n    spawn:\n        flags:\n            build: deny\n            players: [a, b]\n";
        let doc = parse(src).unwrap();
        let text = super::super::emit::to_string(&doc, super::super::YamlFormat::Compact);
        assert_eq!(super::parse(&text).unwrap(), doc);
    }

    #[test]
    fn rejects_tab_indentation() {
        let err = parse("a:\n\tb: 1\n").unwrap_err();
        assert!(err.message.contains("tab"));
    }

    #[test]
    fn rejects_anchors() {
        let err = parse("a: &anchor 1\n").unwrap_err();
        assert!(err.message.contains("anchor"));
    }

    #[test]
    fn parses_block_literal_scalar() {
        let doc = parse("message: |\n    line one\n    line two\n").unwrap();
        assert_eq!(
            doc.get("message"),
            Some(&Value::Str("line one\nline two\n".into()))
        );
    }

    #[test]
    fn parses_multi_line_flow_collection() {
        let doc = parse("players: [a,\n    b,\n    c]\n").unwrap();
        assert_eq!(doc.get("players"), Some(&Value::seq(["a", "b", "c"])));
    }

    #[test]
    fn keys_may_contain_colons() {
        let doc = parse("\"a:b\": 1\n").unwrap();
        assert_eq!(doc.get("a:b"), Some(&Value::Int(1)));
    }

    #[test]
    fn flow_mapping_after_a_dash_is_a_flow_node() {
        // `YamlRegionFile#saveAll` stores poly2d points as a list of maps, and
        // `createYamlProcessor` builds SnakeYAML with `YAMLFormat.COMPACT`, i.e.
        // `FlowStyle.AUTO`. SnakeYAML renders the nested maps inline, so a
        // Java-written regions.yml reads back as
        //     points:
        //     - {x: -100, z: -100}
        // The `:` inside the braces must not be taken for a block mapping key,
        // which used to yield `Map{"{x": "-100, z: -100"}` and silently lose the
        // region when the loader looked for `x`.
        let doc = parse("points:\n    - {x: 0, z: 0}\n    - {x: -100, z: -100}\n").unwrap();
        let points = doc.get("points").unwrap().as_seq().unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].get("x"), Some(&Value::Int(0)));
        assert_eq!(points[0].get("z"), Some(&Value::Int(0)));
        assert_eq!(points[1].get("x"), Some(&Value::Int(-100)));
        assert_eq!(points[1].get("z"), Some(&Value::Int(-100)));
    }

    #[test]
    fn flow_mapping_may_span_lines_after_a_dash() {
        let doc = parse("points:\n    - {x: 0,\n       z: -5}\n").unwrap();
        let points = doc.get("points").unwrap().as_seq().unwrap();
        assert_eq!(points[0].get("x"), Some(&Value::Int(0)));
        assert_eq!(points[0].get("z"), Some(&Value::Int(-5)));
    }

    #[test]
    fn plain_scalars_may_contain_apostrophes() {
        // A YAML plain scalar may contain `'` anywhere but as its first
        // character, so SnakeYAML only starts a quoted scalar at a node
        // position. Toggling "inside a quote" on every `'` used to reject all
        // three of these.
        let doc = parse("players: [O'Brien]\n").unwrap();
        assert_eq!(doc.get("players"), Some(&Value::seq(["O'Brien"])));

        let doc = parse("it's: cuboid\n").unwrap();
        assert_eq!(doc.get("it's"), Some(&Value::Str("cuboid".into())));

        let doc = parse("name: O'Brien # staff\n").unwrap();
        assert_eq!(doc.get("name"), Some(&Value::Str("O'Brien".into())));
    }

    #[test]
    fn a_quoted_scalar_still_starts_at_a_token_start() {
        let doc = parse("a: 'O''Brien' # staff\nb: \"it's # fine\"\n").unwrap();
        assert_eq!(doc.get("a"), Some(&Value::Str("O'Brien".into())));
        assert_eq!(doc.get("b"), Some(&Value::Str("it's # fine".into())));

        let doc = parse("'it''s': cuboid\n").unwrap();
        assert_eq!(doc.get("it's"), Some(&Value::Str("cuboid".into())));

        let doc = parse("a: {x: O'Brien}\n").unwrap();
        assert_eq!(doc.get_path("a.x"), Some(&Value::Str("O'Brien".into())));
    }

    #[test]
    fn quoted_scalars_in_a_flow_collection_stay_strings() {
        // The resolver never sees a quoted scalar, which is what makes the
        // emitter's `'1'` round trip back to a string rather than to 1.
        let doc = parse("a: ['1', \"2\", 3]\n").unwrap();
        assert_eq!(
            doc.get("a"),
            Some(&Value::Seq(vec![
                Value::Str("1".into()),
                Value::Str("2".into()),
                Value::Int(3),
            ]))
        );
    }

    #[test]
    fn escaped_quotes_do_not_close_a_double_quoted_scalar() {
        let doc = parse("a: \"x\\\"y\"\nb: \"back\\\\slash\"\n").unwrap();
        assert_eq!(doc.get("a"), Some(&Value::Str("x\"y".into())));
        assert_eq!(doc.get("b"), Some(&Value::Str("back\\slash".into())));
    }

    #[test]
    fn matches_the_snakeyaml_integer_resolver() {
        // `Resolver.INT` is YAML 1.1: a leading zero means octal, there is no
        // `0o` prefix, and `_` is a digit separator.
        let doc = parse("a: 08\nb: 0o17\nc: 010\nd: 0x1F\ne: 1_000\nf: 0b101\ng: 0X1f\n").unwrap();
        assert_eq!(doc.get("a"), Some(&Value::Str("08".into())));
        assert_eq!(doc.get("b"), Some(&Value::Str("0o17".into())));
        assert_eq!(doc.get("c"), Some(&Value::Int(8)));
        assert_eq!(doc.get("d"), Some(&Value::Int(31)));
        assert_eq!(doc.get("e"), Some(&Value::Int(1000)));
        assert_eq!(doc.get("f"), Some(&Value::Int(5)));
        assert_eq!(doc.get("g"), Some(&Value::Str("0X1f".into())));
    }

    #[test]
    fn matches_the_snakeyaml_float_resolver() {
        let doc = parse("a: 1e5\nb: .5\nc: 5.\nd: 1_000.5\ne: 1.2e3\nf: 1e\n").unwrap();
        assert_eq!(doc.get("a"), Some(&Value::Float(100000.0)));
        assert_eq!(doc.get("b"), Some(&Value::Float(0.5)));
        assert_eq!(doc.get("c"), Some(&Value::Float(5.0)));
        assert_eq!(doc.get("d"), Some(&Value::Float(1000.5)));
        assert_eq!(doc.get("e"), Some(&Value::Float(1200.0)));
        assert_eq!(doc.get("f"), Some(&Value::Str("1e".into())));
    }

    #[test]
    fn reads_sexagesimal_numbers() {
        // `Resolver.INT`'s `(?::[0-5]?[0-9])+` arm and `Resolver.FLOAT`'s
        // trailing `\.[0-9_]*` arm.
        let doc = parse(
            "a: 1:20\nb: 190:20:30\nc: 12:34:56\nd: -1:20\ne: 1:60\nf: 0:20\ng: 190:20:30.5\n",
        )
        .unwrap();
        assert_eq!(doc.get("a"), Some(&Value::Int(80)));
        assert_eq!(doc.get("b"), Some(&Value::Int(685230)));
        assert_eq!(doc.get("c"), Some(&Value::Int(45296)));
        assert_eq!(doc.get("d"), Some(&Value::Int(-80)));
        // A group is one or two digits with the tens digit at most 5, so
        // `1:60` and `0:20` are plain strings.
        assert_eq!(doc.get("e"), Some(&Value::Str("1:60".into())));
        assert_eq!(doc.get("f"), Some(&Value::Str("0:20".into())));
        assert_eq!(doc.get("g"), Some(&Value::Float(685230.5)));
    }

    /// Every expected value below was read back out of SnakeYAML 2.0 (the
    /// version `gradle/libs.versions.toml` pins) with `SafeConstructor`, using
    /// `Resolver.INT`/`Resolver.FLOAT` taken from the jar itself.
    #[test]
    fn matches_a_snakeyaml_resolver_corpus() {
        let corpus: &[(&str, Value)] = &[
            // YAML 1.1 integers: leading zero is octal, there is no `0o`.
            ("0", Value::Int(0)),
            ("00", Value::Int(0)),
            ("-0", Value::Int(0)),
            ("+0", Value::Int(0)),
            ("010", Value::Int(8)),
            ("0777", Value::Int(511)),
            ("0b101", Value::Int(5)),
            ("0x1F", Value::Int(31)),
            ("0x_1F", Value::Int(31)),
            ("0b_101", Value::Int(5)),
            ("1_000", Value::Int(1000)),
            ("+1_000", Value::Int(1000)),
            ("1_", Value::Int(1)),
            ("08", Value::Str("08".into())),
            ("09", Value::Str("09".into())),
            ("-08", Value::Str("-08".into())),
            ("+08", Value::Str("+08".into())),
            ("0o17", Value::Str("0o17".into())),
            ("0O17", Value::Str("0O17".into())),
            ("0o8", Value::Str("0o8".into())),
            ("0X1f", Value::Str("0X1f".into())),
            ("0B1", Value::Str("0B1".into())),
            ("0b", Value::Str("0b".into())),
            ("0x", Value::Str("0x".into())),
            ("0_", Value::Str("0_".into())),
            ("_1", Value::Str("_1".into())),
            // Sexagesimal integers.
            ("1:5", Value::Int(65)),
            ("1:12", Value::Int(72)),
            ("1:20", Value::Int(80)),
            ("-1:20", Value::Int(-80)),
            ("+1:20", Value::Int(80)),
            ("1:2:3", Value::Int(3723)),
            ("12:34:56", Value::Int(45296)),
            ("190:20:30", Value::Int(685230)),
            ("1:20:30:40", Value::Int(289840)),
            ("1_0:20", Value::Int(620)),
            ("1:99", Value::Str("1:99".into())),
            ("1:60:1", Value::Str("1:60:1".into())),
            ("0:20", Value::Str("0:20".into())),
            ("0:0", Value::Str("0:0".into())),
            ("00:30", Value::Str("00:30".into())),
            // Floats, including the leading-dot and exponent-only forms.
            (".5", Value::Float(0.5)),
            ("-.5", Value::Float(-0.5)),
            (".0", Value::Float(0.0)),
            ("0.5", Value::Float(0.5)),
            ("5.", Value::Float(5.0)),
            ("1.", Value::Float(1.0)),
            ("1e5", Value::Float(100000.0)),
            ("1.2e3", Value::Float(1200.0)),
            ("1.5e+3", Value::Float(1500.0)),
            (".5e3", Value::Float(500.0)),
            ("1_0.5", Value::Float(10.5)),
            ("1_000.5", Value::Float(1000.5)),
            ("190:20:30.5", Value::Float(685230.5)),
            ("190:20:30.50", Value::Float(685230.5)),
            ("1e", Value::Str("1e".into())),
            ("1.2.3", Value::Str("1.2.3".into())),
            ("-.inf", Value::Float(f64::NEG_INFINITY)),
            // SnakeYAML builds a `BigInteger` here, which `Value` has no room
            // for; see `parse_yaml_int`. The emitter quotes this spelling.
            (
                "9223372036854775808",
                Value::Str("9223372036854775808".into()),
            ),
        ];

        for (text, expected) in corpus {
            let doc = parse(&format!("v: {text}\n")).unwrap();
            assert_eq!(doc.get("v"), Some(expected), "plain scalar {text:?}");
        }

        // `NaN` is not equal to itself, so it cannot sit in the table.
        let doc = parse("v: .nan\n").unwrap();
        assert!(matches!(doc.get("v"), Some(Value::Float(f)) if f.is_nan()));
    }
}
