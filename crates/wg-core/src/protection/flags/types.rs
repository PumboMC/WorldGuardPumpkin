//! The concrete flag implementations.
//!
//! One Rust type per Java class under `protection/flags`, preserving each one's
//! parsing, unmarshalling and marshalling rules — including the places where
//! those rules are asymmetric (for example `EnumFlag` is case sensitive on
//! load but not on input).

use std::collections::BTreeMap;
use std::sync::Arc;

use uuid::Uuid;

use super::flag::{Flag, FlagBase, RegistrySpec, impl_flag};
use super::value::{FlagContext, FlagValue, InvalidFlagFormat, RegionGroup, State};
use crate::local_player::{GameMode, WeatherType};
use crate::util::format::replace_color_macros;
use crate::util::locations::Location;
use crate::util::vector::Vector3;
use crate::yaml::Value;

/// `StateFlag` — a tri-state flag.
///
/// Mirrors `com.sk89q.worldguard.protection.flags.StateFlag`.
#[derive(Debug)]
pub struct StateFlag {
    base: FlagBase,
    def: bool,
}

impl StateFlag {
    /// `def` is the value used when nothing is set: `true` means `ALLOW`.
    pub fn new(name: &str, def: bool, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
            def,
        }
    }
}

impl Flag for StateFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        State::allow_or_none(self.def).map(FlagValue::State)
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        if values.is_empty() {
            return None;
        }
        let states: Vec<Option<State>> = values.iter().map(FlagValue::as_state).collect();
        State::combine(&states).map(FlagValue::State)
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input();
        match input.to_ascii_lowercase().as_str() {
            "allow" => Ok(FlagValue::State(State::Allow)),
            "deny" => Ok(FlagValue::State(State::Deny)),
            "none" => Err(InvalidFlagFormat::new(
                "Expected none/allow/deny but got 'none'".replace("'none'", &format!("'{input}'")),
            )),
            _ => Err(InvalidFlagFormat::new(format!(
                "Expected none/allow/deny but got '{input}'"
            ))),
        }
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        // `StateFlag#unmarshal` runs everything through `toString()` and compares
        // case-insensitively. It has no Boolean branch, so a YAML `false` arrives as
        // the text "false", matches neither word, and leaves the flag unset. Coercing
        // it here would turn `build: false` into an explicit ALLOW, which is the
        // opposite of what that config says.
        match value {
            Some(Value::Str(text)) => State::parse_ignoring_case(text).map(FlagValue::State),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value.as_state() {
            Some(State::Allow) => Value::Str("allow".into()),
            Some(State::Deny) => Value::Str("deny".into()),
            None => Value::Null,
        }
    }

    fn has_conflict_strategy(&self) -> bool {
        true
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn as_state_flag(&self) -> Option<&StateFlag> {
        Some(self)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        value
            .as_state()
            .map(|s| s.name().to_string())
            .unwrap_or_default()
    }

    impl_flag!();
}

/// The `build` flag.
///
/// Java keeps this package-private (`class BuildFlag extends StateFlag`) because
/// its overrides are what make region membership implicitly grant building.
#[derive(Debug)]
pub struct BuildFlag {
    inner: StateFlag,
}

impl BuildFlag {
    pub fn new(name: &str, def: bool) -> Self {
        // Java's `BuildFlag(name, def)` reaches `Flag(name)`, which delegates to
        // `this(name, RegionGroup.ALL)` — so `build` really does have a
        // `build-group` companion flag, and passing `None` here left that name
        // unregistered. A `build-group` key in a region file then had nowhere to
        // go and was registered as an unknown flag named `build`, colliding with
        // the real one on save.
        Self {
            inner: StateFlag::new(name, def, Some(RegionGroup::All)),
        }
    }
}

impl Flag for BuildFlag {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        self.inner.default_value()
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        self.inner.choose_value(values)
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        // Java's `BuildFlag` *is* a `StateFlag`, so it inherits `getRegionGroupFlag`
        // along with everything else. Without this forwarder the `build-group` flag
        // the constructor now builds is unreachable.
        self.inner.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        self.inner.parse_input(context)
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        self.inner.unmarshal(value)
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        self.inner.marshal(value)
    }

    fn has_conflict_strategy(&self) -> bool {
        true
    }

    fn implicitly_set_with_membership(&self) -> bool {
        true
    }

    fn uses_membership_as_default(&self) -> bool {
        true
    }

    fn requires_subject(&self) -> bool {
        true
    }

    fn prevents_allow_on_global(&self) -> bool {
        true
    }

    fn as_state_flag(&self) -> Option<&StateFlag> {
        Some(&self.inner)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        self.inner.display_value(value)
    }

    impl_flag!();
}

/// `BooleanFlag`.
#[derive(Debug)]
pub struct BooleanFlag {
    base: FlagBase,
}

impl BooleanFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
        }
    }
}

impl Flag for BooleanFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        match context.user_input().to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Ok(FlagValue::Bool(true)),
            "false" | "no" | "off" | "0" => Ok(FlagValue::Bool(false)),
            other => Err(InvalidFlagFormat::new(format!(
                "Not a yes/no value: {other}"
            ))),
        }
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Bool(b)) => Some(FlagValue::Bool(*b)),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        Value::Bool(value.as_bool().unwrap_or(false))
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        match value.as_bool() {
            Some(true) => "true".to_string(),
            Some(false) => "false".to_string(),
            None => String::new(),
        }
    }

    impl_flag!();
}

/// `StringFlag` — an arbitrary string with colour macros applied.
#[derive(Debug)]
pub struct StringFlag {
    base: FlagBase,
}

impl StringFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
        }
    }

    /// The `\n` unescaping performed before colour macros, matching
    /// `StringFlag#parseInput`.
    fn unescape_newlines(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let bytes: Vec<char> = input.chars().collect();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == '\\' {
                // Look for `\n` that is not itself escaped.
                let escaped = i > 0 && bytes[i - 1] == '\\';
                if i + 1 < bytes.len() && bytes[i + 1] == 'n' && !escaped {
                    out.push('\n');
                    i += 2;
                    continue;
                }
                // `\\n` becomes a literal backslash-n.
                if i + 2 < bytes.len() && bytes[i + 1] == '\\' && bytes[i + 2] == 'n' {
                    out.push_str("\\n");
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        out
    }
}

impl Flag for StringFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let unescaped = Self::unescape_newlines(context.user_input());
        Ok(FlagValue::String(replace_color_macros(&unescaped)))
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Str(s)) => Some(FlagValue::String(s.clone())),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::String(s) => Value::Str(s.clone()),
            other => Value::Str(other.to_string()),
        }
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        value.as_str().unwrap_or_default().to_string()
    }

    impl_flag!();
}

/// `CommandStringFlag` — a string normalised into a `/command` form.
#[derive(Debug)]
pub struct CommandStringFlag {
    base: FlagBase,
}

impl CommandStringFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
        }
    }
}

impl Flag for CommandStringFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        // `CommandStringFlag#parseInput` trims first. The `value` argument is greedy and
        // `SetFlag` splits on `,` without trimming, so the space after a comma survives
        // into here and became part of the command name.
        let input = context.user_input().trim();
        let with_slash = if input.starts_with('/') {
            input.to_string()
        } else {
            format!("/{input}")
        };
        Ok(FlagValue::String(with_slash.to_lowercase()))
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Str(s)) => Some(FlagValue::String(s.clone())),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::String(s) => Value::Str(s.clone()),
            other => Value::Str(other.to_string()),
        }
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        value.as_str().unwrap_or_default().to_string()
    }

    impl_flag!();
}

/// `SetFlag<T>` — a comma-separated set of sub-flag values.
#[derive(Debug)]
pub struct SetFlag {
    base: FlagBase,
    sub: Arc<dyn Flag>,
}

impl SetFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>, sub: Arc<dyn Flag>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
            sub,
        }
    }

    /// The sub-flag, used for value suggestions in the flag helper.
    pub fn sub_flag(&self) -> &Arc<dyn Flag> {
        &self.sub
    }
}

impl Flag for SetFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input();
        if input.is_empty() {
            return Ok(FlagValue::Set(Vec::new()));
        }
        let mut items = Vec::new();
        // `String#split(",")` drops trailing empty fields, so "a," is one element and
        // "," is none. Rust's `split` keeps them, and `CommandStringFlag` turns an empty
        // element into "/", so `blocked-cmds ,` would store `{"/"}` — a set that matches
        // every command in the world.
        //
        // Trimming the trailing commas handles "a," but not the all-commas case on its
        // own: `","` trims to `""`, and `"".split(',')` yields ONE empty element where
        // Java's yields none. Hence the empty check.
        let trimmed = input.trim_end_matches(',');
        if trimmed.is_empty() {
            return Ok(FlagValue::Set(Vec::new()));
        }
        for part in trimmed.split(',') {
            let child = self
                .sub
                .parse_input(&context.copy_with(None, Some(part), None))?;
            if !items.contains(&child) {
                items.push(child);
            }
        }
        items.sort();
        Ok(FlagValue::Set(items))
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        let items = match value {
            Some(Value::Seq(items)) => items,
            _ => return None,
        };
        let mut parsed: Vec<FlagValue> = Vec::new();
        for item in items {
            if let Some(v) = self.sub.unmarshal(Some(item)) {
                if !parsed.contains(&v) {
                    parsed.push(v);
                }
            }
        }
        parsed.sort();
        Some(FlagValue::Set(parsed))
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::Set(items) => {
                Value::Seq(items.iter().map(|i| self.sub.marshal(i)).collect())
            }
            other => Value::Seq(vec![self.sub.marshal(other)]),
        }
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        match value {
            // `String.valueOf(Set)` reaches `AbstractCollection#toString`, which
            // brackets the whole collection and joins the elements with ", ". An
            // empty set therefore renders as the bare "[]" — Java has no separate
            // wording for "nothing is set", and no singular or plural form either.
            FlagValue::Set(items) => format!(
                "[{}]",
                items
                    .iter()
                    .map(|item| self.sub.display_value(item))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            other => self.sub.display_value(other),
        }
    }

    impl_flag!();
}

/// `MapFlag<K, V>` — comma-separated `key:value` (or `key=value`) pairs.
#[derive(Debug)]
pub struct MapFlag {
    base: FlagBase,
    key_flag: Arc<dyn Flag>,
    value_flag: Arc<dyn Flag>,
}

impl MapFlag {
    pub fn new(
        name: &str,
        default_group: Option<RegionGroup>,
        key_flag: Arc<dyn Flag>,
        value_flag: Arc<dyn Flag>,
    ) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
            key_flag,
            value_flag,
        }
    }

    pub fn key_flag(&self) -> &Arc<dyn Flag> {
        &self.key_flag
    }

    pub fn value_flag(&self) -> &Arc<dyn Flag> {
        &self.value_flag
    }
}

impl Flag for MapFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input();
        if input.is_empty() {
            return Ok(FlagValue::Map(BTreeMap::new()));
        }
        let mut entries = BTreeMap::new();
        for part in input.split(',') {
            // `=` wins when present, otherwise `:`.
            let (key_raw, value_raw) = if let Some(idx) = part.find('=') {
                (&part[..idx], &part[idx + 1..])
            } else if let Some(idx) = part.find(':') {
                (&part[..idx], &part[idx + 1..])
            } else {
                return Err(InvalidFlagFormat::new(
                    "Input must be in a 'key:value,key1=value1' format. Either ':' or '=' can be used.",
                ));
            };
            let key = self
                .key_flag
                .parse_input(&context.copy_with(None, Some(key_raw), None))?;
            let value =
                self.value_flag
                    .parse_input(&context.copy_with(None, Some(value_raw), None))?;
            entries.insert(key, value);
        }
        Ok(FlagValue::Map(entries))
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        let map = match value {
            Some(Value::Map(map)) => map,
            _ => return None,
        };
        let mut entries = BTreeMap::new();
        for (key, value) in map {
            // Entries whose key or value fails to unmarshal are skipped, as in
            // `MapFlag#unmarshal`.
            let Some(key) = self.key_flag.unmarshal(Some(&Value::Str(key.clone()))) else {
                continue;
            };
            let Some(value) = self.value_flag.unmarshal(Some(value)) else {
                continue;
            };
            entries.insert(key, value);
        }
        Some(FlagValue::Map(entries))
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::Map(entries) => Value::Map(
                entries
                    .iter()
                    .map(|(k, v)| {
                        let key = match self.key_flag.marshal(k) {
                            Value::Str(s) => s,
                            other => other.to_string(),
                        };
                        (key, self.value_flag.marshal(v))
                    })
                    .collect(),
            ),
            other => Value::Map(BTreeMap::new()).tap_key(other),
        }
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn map_value_flag(&self) -> Option<Arc<dyn Flag>> {
        Some(self.value_flag.clone())
    }

    fn display_value(&self, value: &FlagValue) -> String {
        match value {
            FlagValue::Map(entries) => entries
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}: {}",
                        self.key_flag.display_value(k),
                        self.value_flag.display_value(v)
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
            other => other.to_string(),
        }
    }

    impl_flag!();
}

/// Helper so `MapFlag::marshal` can express the non-map case compactly.
trait TapKey {
    fn tap_key(self, other: &FlagValue) -> Value;
}

impl TapKey for Value {
    fn tap_key(self, other: &FlagValue) -> Value {
        let mut map = match self {
            Value::Map(m) => m,
            _ => BTreeMap::new(),
        };
        map.insert(other.to_string(), Value::Null);
        Value::Map(map)
    }
}

/// `IntegerFlag`.
#[derive(Debug)]
pub struct IntegerFlag {
    base: FlagBase,
    suggestions: Vec<f64>,
}

impl IntegerFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
            suggestions: Vec::new(),
        }
    }

    pub fn with_suggestions(name: &str, suggestions: &[i32]) -> Self {
        Self {
            base: FlagBase::new(name, None),
            suggestions: suggestions.iter().map(|v| f64::from(*v)).collect(),
        }
    }
}

impl Flag for IntegerFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        context.user_input_as_int().map(FlagValue::Int)
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        // `IntegerFlag.java:41-49` takes any `Number`, not only an `Integer`:
        // `else if (o instanceof Number) return ((Number) o).intValue();`.
        // SnakeYAML resolves a written `5.0` to a Double, so `heal-delay: 5.0` used
        // to fail to parse here and leave the flag unset, where Java stores `5`.
        // `intValue` truncates toward zero, so `-5.9` is `-5` and not `-6`.
        // `DoubleFlag::unmarshal` already accepted both, so this was an asymmetry.
        match value {
            Some(Value::Int(i)) => Some(FlagValue::Int(*i as i32)),
            Some(number @ Value::Float(_)) => Some(FlagValue::Int(number.as_f64()?.trunc() as i32)),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::Int(i) => Value::Int(i64::from(*i)),
            other => Value::Int(i64::from(other.as_int().unwrap_or_default())),
        }
    }

    fn suggested_values(&self) -> &[f64] {
        &self.suggestions
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        value.as_int().unwrap_or_default().to_string()
    }

    impl_flag!();
}

/// `DoubleFlag`.
#[derive(Debug)]
pub struct DoubleFlag {
    base: FlagBase,
    suggestions: Vec<f64>,
}

impl DoubleFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
            suggestions: Vec::new(),
        }
    }

    pub fn with_suggestions(name: &str, suggestions: &[f64]) -> Self {
        Self {
            base: FlagBase::new(name, None),
            suggestions: suggestions.to_vec(),
        }
    }
}

impl Flag for DoubleFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        context.user_input_as_double().map(FlagValue::Double)
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Float(f)) => Some(FlagValue::Double(*f)),
            Some(Value::Int(i)) => Some(FlagValue::Double(*i as f64)),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        Value::Float(value.as_double().unwrap_or_default())
    }

    fn suggested_values(&self) -> &[f64] {
        &self.suggestions
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        crate::util::format::format_f64(value.as_double().unwrap_or_default())
    }

    impl_flag!();
}

/// `EnumFlag<T>` — a value drawn from a closed set of names.
///
/// Java's version lowercases and uppercases asymmetrically: input is matched
/// case-insensitively via `detectValue`, but loading uses the case-sensitive
/// `Enum.valueOf`. That asymmetry is preserved here.
#[derive(Debug)]
pub struct EnumFlag {
    base: FlagBase,
    variants: &'static [&'static str],
    /// The Java class name, used in the "Unknown value" message.
    class_name: &'static str,
}

impl EnumFlag {
    pub fn new(name: &str, variants: &'static [&'static str], class_name: &'static str) -> Self {
        Self {
            base: FlagBase::new(name, None),
            variants,
            class_name,
        }
    }
}

impl Flag for EnumFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input();
        let upper = input.to_uppercase();
        if let Some(found) = self.variants.iter().find(|v| **v == upper) {
            return Ok(FlagValue::String((*found).to_string()));
        }
        // `detectValue` is WorldEdit's own fuzzy matcher; fall back to the
        // underscore-insensitive comparison it performs.
        let normalized = upper.replace('_', "");
        if let Some(found) = self
            .variants
            .iter()
            .find(|v| v.replace('_', "") == normalized)
        {
            return Ok(FlagValue::String((*found).to_string()));
        }
        Err(InvalidFlagFormat::new(format!(
            "Unknown value '{input}' in {}",
            self.class_name
        )))
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Str(s)) if self.variants.contains(&s.as_str()) => {
                Some(FlagValue::String(s.clone()))
            }
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        Value::Str(value.as_str().unwrap_or_default().to_string())
    }

    fn display_value(&self, value: &FlagValue) -> String {
        value.as_str().unwrap_or_default().to_string()
    }

    impl_flag!();
}

/// `RegistryFlag<T>` — a value drawn from a WorldEdit-style registry.
///
/// The value is the registry key as a string, which is exactly what
/// `RegistryFlag#marshal` writes (`o.id()`). Typed flags that need more than
/// the id use [`GameModeFlag`] and [`WeatherTypeFlag`] instead.
#[derive(Debug)]
pub struct RegistryFlag {
    base: FlagBase,
    spec: RegistrySpec,
}

impl RegistryFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>, spec: RegistrySpec) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
            spec,
        }
    }

    /// The registry's display name, used in the "Unknown ..." error.
    pub fn registry_name(&self) -> &'static str {
        self.spec.name
    }

    /// Resolve a key the way WorldEdit's `Registry#get(String)` does.
    ///
    /// The bare key is tried first, then the `minecraft:`-namespaced form, so
    /// registries whose ids are unnamespaced (`clear`, `creative`) and those
    /// whose ids are namespaced (`minecraft:zombie`) both work.
    fn lookup(&self, key: &str) -> Option<&'static str> {
        let lower = key.to_lowercase();
        if let Some(found) = self.spec.get(&lower) {
            return Some(found);
        }
        if !lower.contains(':') {
            return self.spec.get(&format!("minecraft:{lower}"));
        }
        None
    }
}

impl Flag for RegistryFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input().trim();
        self.lookup(input)
            .map(|id| FlagValue::String((*id).to_string()))
            .ok_or_else(|| {
                InvalidFlagFormat::new(format!(
                    "Unknown {}: {}",
                    self.spec.name,
                    input.to_lowercase()
                ))
            })
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Str(s)) => self
                .lookup(s)
                .map(|id| FlagValue::String((*id).to_string())),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        Value::Str(value.as_str().unwrap_or_default().to_string())
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        value.as_str().unwrap_or_default().to_string()
    }

    impl_flag!();
}

/// `GameModeTypeFlag` — the `game-mode` flag.
#[derive(Debug)]
pub struct GameModeFlag {
    base: FlagBase,
}

impl GameModeFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
        }
    }
}

impl Flag for GameModeFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input().trim();
        GameMode::from_id(input)
            .map(FlagValue::GameMode)
            .ok_or_else(|| InvalidFlagFormat::new(format!("Unknown game mode: {input}")))
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Str(s)) => GameMode::from_id(s).map(FlagValue::GameMode),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::GameMode(mode) => Value::Str(mode.id().to_string()),
            other => Value::Str(other.to_string()),
        }
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        match value {
            FlagValue::GameMode(mode) => mode.id().to_string(),
            other => other.to_string(),
        }
    }

    impl_flag!();
}

/// `WeatherTypeFlag` — the `weather-lock` flag.
#[derive(Debug)]
pub struct WeatherTypeFlag {
    base: FlagBase,
}

impl WeatherTypeFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
        }
    }
}

impl Flag for WeatherTypeFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input().trim();
        WeatherType::from_id(input)
            .map(FlagValue::WeatherType)
            .ok_or_else(|| InvalidFlagFormat::new(format!("Unknown weather type: {input}")))
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Str(s)) => WeatherType::from_id(s).map(FlagValue::WeatherType),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::WeatherType(weather) => Value::Str(weather.id().to_string()),
            other => Value::Str(other.to_string()),
        }
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        match value {
            FlagValue::WeatherType(weather) => weather.id().to_string(),
            other => other.to_string(),
        }
    }

    impl_flag!();
}

/// `RegionGroupFlag` — the `<flag>-group` companion.
///
/// Never registered in the flag registry; it is reached through
/// [`Flag::region_group_flag`].
#[derive(Debug)]
pub struct RegionGroupFlag {
    name: String,
    def: RegionGroup,
}

impl RegionGroupFlag {
    /// Used by `FlagBase` to build the companion flag.
    pub(crate) fn new_owned(name: String, def: RegionGroup) -> Self {
        Self { name, def }
    }

    pub fn new(name: &str, def: RegionGroup) -> Self {
        Self::new_owned(name.to_string(), def)
    }

    /// The group used when nothing is set.
    pub fn default_group(&self) -> RegionGroup {
        self.def
    }
}

impl Flag for RegionGroupFlag {
    fn name(&self) -> &str {
        &self.name
    }

    fn default_value(&self) -> Option<FlagValue> {
        Some(FlagValue::RegionGroup(self.def))
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input();
        RegionGroup::detect_value(input)
            .map(FlagValue::RegionGroup)
            .ok_or_else(|| {
                // Mirrors `EnumFlag#parseInput`'s failure path.
                InvalidFlagFormat::new(format!(
                    "Unknown value '{input}' in {}",
                    REGION_GROUP_CLASS_NAME
                ))
            })
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Str(s)) => RegionGroup::from_name(s).map(FlagValue::RegionGroup),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::RegionGroup(group) => Value::Str(group.name().to_string()),
            other => Value::Str(other.to_string()),
        }
    }

    fn display_value(&self, value: &FlagValue) -> String {
        match value {
            FlagValue::RegionGroup(group) => group.name().to_string(),
            other => other.to_string(),
        }
    }

    impl_flag!();
}

/// The Java class name used in `EnumFlag` error messages.
const REGION_GROUP_CLASS_NAME: &str = "com.sk89q.worldguard.protection.flags.RegionGroup";

/// `LocationFlag` — a world position, entered as `here` or `x,y,z[,yaw[,pitch]]`.
#[derive(Debug)]
pub struct LocationFlag {
    base: FlagBase,
}

impl LocationFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
        }
    }

    fn validate_location(
        context: &FlagContext,
        mut location: Location,
    ) -> Result<FlagValue, InvalidFlagFormat> {
        if ![
            location.x,
            location.y,
            location.z,
            f64::from(location.yaw),
            f64::from(location.pitch),
        ]
        .into_iter()
        .all(f64::is_finite)
        {
            return Err(InvalidFlagFormat::new("Expected 'here' or x,y,z."));
        }
        if context.env().bounded_location_flags
            && let Some(region) = context.region()
        {
            if !region.contains(location.to_vector().to_block_point()) {
                if !context.env().allow_location_flag_outside_region {
                    return Err(InvalidFlagFormat::new(
                        "You can't set that flag outside of the region boundaries.",
                    ));
                }
                if let Ok(player) = context.player_sender() {
                    player.print_debug("WARNING: Flag location is outside of region.");
                }
            }
            // Java clamps only bounded region flags, after the boundary check.
            location.y = location.y.clamp(
                0.0,
                f64::from(context.env().world_max_y.unwrap_or(i32::MAX)).max(0.0),
            );
        }
        Ok(FlagValue::Location(location))
    }
}

impl Flag for LocationFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input();
        let player = context.player_sender()?;
        let world = player.world_name();
        let here = player.location();

        let location = if input.eq_ignore_ascii_case("here") {
            Some(here)
        } else {
            let parts: Vec<&str> = input.split(',').collect();
            if parts.len() < 3 {
                return Err(InvalidFlagFormat::new("Expected 'here' or x,y,z."));
            }
            let parsed_x = parts[0].trim().parse::<f64>();
            let parsed_y = parts[1].trim().parse::<f64>();
            let parsed_z = parts[2].trim().parse::<f64>();
            let (Ok(x), Ok(y), Ok(z)) = (parsed_x, parsed_y, parsed_z) else {
                return Err(InvalidFlagFormat::new("Expected 'here' or x,y,z."));
            };
            let yaw = if parts.len() < 4 {
                0.0
            } else {
                parts[3]
                    .trim()
                    .parse::<f32>()
                    .map_err(|_| InvalidFlagFormat::new("Expected 'here' or x,y,z."))?
            };
            let pitch = if parts.len() < 5 {
                0.0
            } else {
                parts[4]
                    .trim()
                    .parse::<f32>()
                    .map_err(|_| InvalidFlagFormat::new("Expected 'here' or x,y,z."))?
            };
            Some(Location::new(world, x, y, z).with_rotation(yaw, pitch))
        };

        // Bounded location flags: reject positions outside the region being
        // edited unless the sender may override.
        let location = match location {
            Some(location) => location,
            None => return Err(InvalidFlagFormat::new("Expected 'here' or x,y,z.")),
        };

        Self::validate_location(context, location)
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        let map = value?.as_map()?;
        let world = map.get("world")?.as_str()?.to_string();
        let x = map.get("x")?.as_f64()?;
        let y = map.get("y")?.as_f64()?;
        let z = map.get("z")?.as_f64()?;
        // Java requires all six keys.
        let yaw = map.get("yaw")?.as_f64()? as f32;
        let pitch = map.get("pitch")?.as_f64()? as f32;
        Some(FlagValue::Location(
            Location::new(world, x, y, z).with_rotation(yaw, pitch),
        ))
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value.as_location() {
            Some(location) => Value::map([
                ("world", Value::Str(location.extent.clone())),
                ("x", Value::Float(location.x)),
                ("y", Value::Float(location.y)),
                ("z", Value::Float(location.z)),
                ("yaw", Value::Float(f64::from(location.yaw))),
                ("pitch", Value::Float(f64::from(location.pitch))),
            ]),
            None => Value::Null,
        }
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        // `LocationFlag` has no `value()` of its own; `/rg info` reaches
        // `String.valueOf(val)` (`RegionPrintoutBuilder.java:164`), and both of
        // `LocationFlag`'s two entry points hand out a `LazyLocation`
        // (`LocationFlag.java:51,64` parsing and `:119` unmarshalling). So this
        // is `LazyLocation#toString` (`LazyLocation.java:91-100`): the world name
        // leads, every component is narrowed to `int` — truncating toward zero,
        // which is what Rust's `as` cast already does — and there are no brackets.
        //
        // The rotation branch is Java's as written. It tests *both* angles against
        // zero, so a single non-zero angle is enough to take it, and it appends
        // pitch before yaw.
        let Some(location) = value.as_location() else {
            // Java never reaches this: a flag with no location is not in the
            // region's flag map, so `appendFlagsList` skips it before it can be
            // rendered.
            return String::new();
        };
        let (x, y, z) = (location.x as i32, location.y as i32, location.z as i32);
        if location.pitch == 0.0 && location.yaw == 0.0 {
            format!("{}, {x}, {y}, {z}", location.extent)
        } else {
            format!(
                "{}, {x}, {y}, {z}, {}, {}",
                location.extent, location.pitch as i32, location.yaw as i32
            )
        }
    }

    impl_flag!();
}

/// `VectorFlag` — `here` or `x,y,z`.
#[derive(Debug)]
pub struct VectorFlag {
    base: FlagBase,
}

impl VectorFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
        }
    }
}

impl Flag for VectorFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input();
        if input.eq_ignore_ascii_case("here") {
            let player = context.player_sender()?;
            return Ok(FlagValue::Vec3(player.location().to_vector()));
        }
        let parts: Vec<&str> = input.split(',').collect();
        if parts.len() != 3 {
            return Err(InvalidFlagFormat::new("Expected 'here' or x,y,z."));
        }
        let (Ok(x), Ok(y), Ok(z)) = (
            parts[0].trim().parse::<f64>(),
            parts[1].trim().parse::<f64>(),
            parts[2].trim().parse::<f64>(),
        ) else {
            return Err(InvalidFlagFormat::new("Expected 'here' or x,y,z."));
        };
        Ok(FlagValue::Vec3(Vector3::new(x, y, z)))
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        let map = value?.as_map()?;
        Some(FlagValue::Vec3(Vector3::new(
            map.get("x")?.as_f64()?,
            map.get("y")?.as_f64()?,
            map.get("z")?.as_f64()?,
        )))
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::Vec3(v) => Value::map([
                ("x", Value::Float(v.x)),
                ("y", Value::Float(v.y)),
                ("z", Value::Float(v.z)),
            ]),
            _ => Value::Null,
        }
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        match value {
            FlagValue::Vec3(v) => v.to_string(),
            other => other.to_string(),
        }
    }

    impl_flag!();
}

/// `UUIDFlag` — `self` or a UUID.
#[derive(Debug)]
pub struct UUIDFlag {
    base: FlagBase,
}

impl UUIDFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
        }
    }
}

impl Flag for UUIDFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input();
        if input.eq_ignore_ascii_case("self") {
            let sender = context
                .sender()
                .ok_or_else(|| InvalidFlagFormat::new("Not a player"))?;
            let id = sender
                .unique_id()
                .ok_or_else(|| InvalidFlagFormat::new("Not a player"))?;
            return Ok(FlagValue::Uuid(id));
        }
        Uuid::parse_str(input.trim())
            .map(FlagValue::Uuid)
            .map_err(|_| InvalidFlagFormat::new(format!("Not a valid uuid: {input}")))
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Str(s)) => Uuid::parse_str(s).ok().map(FlagValue::Uuid),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::Uuid(id) => Value::Str(id.to_string()),
            other => Value::Str(other.to_string()),
        }
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        value.as_uuid().map(|u| u.to_string()).unwrap_or_default()
    }

    impl_flag!();
}

/// `TimestampFlag` — `now` or an ISO-8601 instant.
///
/// Values are stored as epoch milliseconds; Java uses `java.time.Instant`.
#[derive(Debug)]
pub struct TimestampFlag {
    base: FlagBase,
}

impl TimestampFlag {
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        Self {
            base: FlagBase::new(name, default_group),
        }
    }
}

impl Flag for TimestampFlag {
    fn name(&self) -> &str {
        self.base.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        let input = context.user_input();
        if input.eq_ignore_ascii_case("now") {
            return Ok(FlagValue::Timestamp(now_millis()));
        }
        parse_iso8601(input)
            .map(FlagValue::Timestamp)
            .ok_or_else(|| InvalidFlagFormat::new("Expected 'now' or ISO 8601 formatted input."))
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        match value {
            Some(Value::Str(s)) => parse_iso8601(s).map(FlagValue::Timestamp),
            _ => None,
        }
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::Timestamp(ms) => Value::Str(format_iso8601(*ms)),
            other => Value::Str(other.to_string()),
        }
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.base.region_group_flag().map(|f| f as Arc<dyn Flag>)
    }

    fn display_value(&self, value: &FlagValue) -> String {
        match value {
            FlagValue::Timestamp(ms) => format_iso8601(*ms),
            other => other.to_string(),
        }
    }

    impl_flag!();
}

/// Current time in epoch milliseconds.
fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// Java accepts ISO local date-times (interpreted as UTC) and explicit offsets.
fn parse_iso8601(input: &str) -> Option<i64> {
    use time::{OffsetDateTime, PrimitiveDateTime, format_description::well_known::Iso8601};
    let (_, clock) = input.split_once(['T', 't'])?;
    let date_time = if clock.contains(['Z', 'z', '+', '-']) {
        OffsetDateTime::parse(input, &Iso8601::DEFAULT).ok()?
    } else {
        PrimitiveDateTime::parse(input, &Iso8601::DEFAULT)
            .ok()?
            .assume_utc()
    };
    i64::try_from(date_time.unix_timestamp_nanos().div_euclid(1_000_000)).ok()
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// algorithm).
#[cfg(test)]
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Render epoch milliseconds as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
fn format_iso8601(millis: i64) -> String {
    let total_seconds = millis.div_euclid(1000);
    let ms = millis.rem_euclid(1000);
    let days = total_seconds.div_euclid(86_400);
    let secs_of_day = total_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `UnknownFlag` — a placeholder for a flag whose plugin is not installed.
#[derive(Debug)]
pub struct UnknownFlag {
    name: String,
}

impl UnknownFlag {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl Flag for UnknownFlag {
    fn name(&self) -> &str {
        &self.name
    }

    fn default_value(&self) -> Option<FlagValue> {
        None
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        values.first().cloned()
    }

    fn parse_input(&self, _context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat> {
        Err(InvalidFlagFormat::new(
            "The plugin that registered this flag is not currently installed",
        ))
    }

    /// Identity: the value round-trips unchanged so the data is not lost.
    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        value.cloned().map(FlagValue::Unknown)
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        match value {
            FlagValue::Unknown(v) => v.clone(),
            other => Value::Str(other.to_string()),
        }
    }

    fn display_value(&self, value: &FlagValue) -> String {
        value.to_string()
    }

    impl_flag!();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(input: &str) -> FlagContext {
        FlagContext::create().input(input).build()
    }

    #[test]
    fn state_flag_defaults_and_parsing() {
        let allow = StateFlag::new("x", true, None);
        assert_eq!(allow.default_value(), Some(FlagValue::State(State::Allow)));
        let deny = StateFlag::new("x", false, None);
        assert_eq!(deny.default_value(), None);

        assert_eq!(
            allow.parse_input(&ctx("DENY")),
            Ok(FlagValue::State(State::Deny))
        );
        assert!(allow.parse_input(&ctx("none")).is_err());
        assert_eq!(
            allow.parse_input(&ctx("none")).unwrap_err().0,
            "Expected none/allow/deny but got 'none'"
        );
    }

    /// `StateFlag#unmarshal` compares with `equalsIgnoreCase`, so an upper-case
    /// word in a `regions.yml` is a state rather than a discarded flag. Anything
    /// else, a YAML boolean included, arrives as text that matches neither word and
    /// leaves the flag unset.
    #[test]
    fn state_flag_unmarshal_ignores_case_and_rejects_non_words() {
        let flag = StateFlag::new("x", false, None);
        assert_eq!(
            flag.unmarshal(Some(&Value::Str("deny".into()))),
            Some(FlagValue::State(State::Deny))
        );
        assert_eq!(
            flag.unmarshal(Some(&Value::Str("DENY".into()))),
            Some(FlagValue::State(State::Deny))
        );
        assert_eq!(
            flag.unmarshal(Some(&Value::Str("Allow".into()))),
            Some(FlagValue::State(State::Allow))
        );

        // A boolean reaches Java as `toString()`, so "false" is not "deny".
        assert_eq!(flag.unmarshal(Some(&Value::Bool(false))), None);
        assert_eq!(flag.unmarshal(Some(&Value::Bool(true))), None);
        assert_eq!(flag.unmarshal(Some(&Value::Null)), None);
        assert_eq!(flag.unmarshal(Some(&Value::Int(0))), None);
    }

    /// Java's `Flag(name)` constructor chains to `RegionGroup.ALL`, so a flag
    /// declared without an explicit group still owns a `<name>-group` companion.
    /// Without one, a `build-group` key in a region file had nowhere to go.
    #[test]
    fn a_flag_declared_without_a_group_still_has_one() {
        assert_eq!(
            BuildFlag::new("build", true)
                .region_group_flag()
                .map(|f| f.name().to_string()),
            Some("build-group".to_string())
        );
        assert_eq!(
            crate::protection::flags::builtin::PASSTHROUGH
                .region_group_flag()
                .map(|f| f.name().to_string()),
            Some("passthrough-group".to_string())
        );
        // Java passes `null` here, so this one genuinely has no companion.
        assert!(
            crate::protection::flags::builtin::NONPLAYER_PROTECTION_DOMAINS
                .region_group_flag()
                .is_none()
        );
    }

    #[test]
    fn build_flag_overrides() {
        let flag = BuildFlag::new("build", true);
        assert!(flag.implicitly_set_with_membership());
        assert!(flag.uses_membership_as_default());
        assert!(flag.requires_subject());
        assert!(flag.prevents_allow_on_global());
        assert!(flag.has_conflict_strategy());
        assert_eq!(flag.default_value(), Some(FlagValue::State(State::Allow)));
    }

    #[test]
    fn boolean_flag_parses_yes_no_family() {
        let flag = BooleanFlag::new("b", None);
        for input in ["true", "YES", "on", "1"] {
            assert_eq!(flag.parse_input(&ctx(input)), Ok(FlagValue::Bool(true)));
        }
        for input in ["false", "NO", "off", "0"] {
            assert_eq!(flag.parse_input(&ctx(input)), Ok(FlagValue::Bool(false)));
        }
        assert_eq!(
            flag.parse_input(&ctx("maybe")).unwrap_err().0,
            "Not a yes/no value: maybe"
        );
    }

    #[test]
    fn string_flag_unescapes_newlines_and_colour_macros() {
        let flag = StringFlag::new("s", None);
        assert_eq!(
            flag.parse_input(&ctx(r"a\nb")),
            Ok(FlagValue::String("a\nb".into()))
        );
        assert_eq!(
            flag.parse_input(&ctx("`gHello")),
            Ok(FlagValue::String("§aHello".into()))
        );
    }

    #[test]
    fn command_string_flag_normalises() {
        let flag = CommandStringFlag::new("c", None);
        assert_eq!(
            flag.parse_input(&ctx("Gamemode")),
            Ok(FlagValue::String("/gamemode".into()))
        );
        assert_eq!(
            flag.parse_input(&ctx("/Already")),
            Ok(FlagValue::String("/already".into()))
        );
    }

    #[test]
    fn set_flag_parses_and_sorts() {
        let sub: Arc<dyn Flag> = Arc::new(StringFlag::new(null_name(), None));
        let flag = SetFlag::new("s", None, sub);
        let parsed = flag.parse_input(&ctx("b,a,c")).unwrap();
        assert_eq!(
            parsed,
            FlagValue::Set(vec![
                FlagValue::String("a".into()),
                FlagValue::String("b".into()),
                FlagValue::String("c".into())
            ])
        );
        assert_eq!(flag.parse_input(&ctx("")), Ok(FlagValue::Set(Vec::new())));
    }

    /// `","` is no elements at all, where `"a,"` is one.
    ///
    /// Measured against a JDK 25: `",".split(",")` has length 0 and `",,".split(",")`
    /// has length 0, while `"a,".split(",")` is `["a"]`.
    ///
    /// The distinction matters because `SetFlag` is built over `CommandStringFlag` for
    /// `blocked-cmds` and `allowed-cmds`, and that turns an empty element into `/` —
    /// a set of `{"/"}`, which is a command block that matches everything. So
    /// `/rg flag <region> blocked-cmds ,` blocked every command in the world.
    #[test]
    fn a_set_flag_of_nothing_but_commas_is_empty() {
        let command: Arc<dyn Flag> = Arc::new(CommandStringFlag::new(null_name(), None));
        let flag = SetFlag::new("blocked-cmds", None, command);

        for input in [",", ",,", ",,,", ""] {
            assert_eq!(
                flag.parse_input(&ctx(input)),
                Ok(FlagValue::Set(Vec::new())),
                "input {input:?} is no elements in Java, not one empty one"
            );
        }

        // And a trailing comma is still just the one element, not an extra empty one.
        let parsed = flag.parse_input(&ctx("/stop,")).unwrap();
        assert_eq!(
            parsed,
            FlagValue::Set(vec![FlagValue::String("/stop".into())])
        );
    }

    /// `IntegerFlag` takes any `Number`, truncating toward zero.
    ///
    /// Measured: SnakeYAML resolves a written `5.0` to a Double, and Java's
    /// `IntegerFlag.java:41-49` hands that to `intValue()`. Ours matched only an
    /// `Int`, so `heal-delay: 5.0` logged a parse failure and left the flag unset.
    #[test]
    fn an_integer_flag_truncates_a_whole_valued_double() {
        let flag = IntegerFlag::new("heal-delay", None);

        assert_eq!(
            flag.unmarshal(Some(&Value::Float(5.0))),
            Some(FlagValue::Int(5))
        );
        assert_eq!(
            flag.unmarshal(Some(&Value::Float(5.9))),
            Some(FlagValue::Int(5))
        );
        // `intValue()` truncates toward zero, so -5.9 is -5 and NOT -6.
        assert_eq!(
            flag.unmarshal(Some(&Value::Float(-5.9))),
            Some(FlagValue::Int(-5))
        );
        // An Integer still works, and a non-number still does not parse.
        assert_eq!(
            flag.unmarshal(Some(&Value::Int(7))),
            Some(FlagValue::Int(7))
        );
        assert_eq!(flag.unmarshal(Some(&Value::Str("5".into()))), None);
    }

    /// Java's sub-flags are constructed with a `null` name because they are
    /// never registered.
    fn null_name() -> &'static str {
        ""
    }

    #[test]
    fn set_flag_marshals_to_a_sequence() {
        let sub: Arc<dyn Flag> = Arc::new(StringFlag::new("", None));
        let flag = SetFlag::new("s", None, sub);
        let value = FlagValue::Set(vec![FlagValue::String("a".into())]);
        assert_eq!(flag.marshal(&value), Value::seq(["a"]));
    }

    #[test]
    fn map_flag_accepts_both_separators() {
        let key: Arc<dyn Flag> = Arc::new(StringFlag::new("", None));
        let value: Arc<dyn Flag> = Arc::new(StateFlag::new("", false, None));
        let flag = MapFlag::new("m", None, key, value);

        let parsed = flag.parse_input(&ctx("a:deny,b=allow")).unwrap();
        let entries = parsed.as_map().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries.get(&FlagValue::String("a".into())).unwrap(),
            &FlagValue::State(State::Deny)
        );

        let bad = flag.parse_input(&ctx("a deny"));
        assert_eq!(
            bad.unwrap_err().0,
            "Input must be in a 'key:value,key1=value1' format. Either ':' or '=' can be used."
        );
    }

    #[test]
    fn number_flags_report_bad_input() {
        let int = IntegerFlag::new("i", None);
        assert_eq!(int.parse_input(&ctx("5")), Ok(FlagValue::Int(5)));
        assert_eq!(int.parse_input(&ctx("x")).unwrap_err().0, "Not a number: x");

        let dbl = DoubleFlag::new("d", None);
        assert_eq!(dbl.parse_input(&ctx("1.5")), Ok(FlagValue::Double(1.5)));
    }

    #[test]
    fn number_flags_expose_suggestions() {
        let flag = IntegerFlag::with_suggestions("heal-delay", &[0, 1, 5]);
        assert_eq!(flag.suggested_values(), &[0.0, 1.0, 5.0]);
    }

    #[test]
    fn enum_flag_is_case_sensitive_on_load() {
        const VARIANTS: &[&str] = &["MEMBERS", "OWNERS", "ALL"];
        let flag = EnumFlag::new("e", VARIANTS, "com.example.E");
        assert_eq!(
            flag.parse_input(&ctx("members")),
            Ok(FlagValue::String("MEMBERS".into()))
        );
        assert_eq!(
            flag.unmarshal(Some(&Value::Str("MEMBERS".into()))),
            Some(FlagValue::String("MEMBERS".into()))
        );
        // Lower case is not a valid enum constant name in Java.
        assert_eq!(flag.unmarshal(Some(&Value::Str("members".into()))), None);
        assert!(flag.parse_input(&ctx("nope")).is_err());
    }

    #[test]
    fn registry_flag_accepts_both_namespaced_and_bare_keys() {
        static IDS: &[&str] = &["minecraft:zombie", "minecraft:creeper"];
        static SPEC: RegistrySpec = RegistrySpec {
            name: "entity",
            ids: IDS,
        };
        let flag = RegistryFlag::new("r", None, SPEC);
        assert_eq!(
            flag.parse_input(&ctx("Zombie")),
            Ok(FlagValue::String("minecraft:zombie".into()))
        );
        assert_eq!(
            flag.parse_input(&ctx("minecraft:Zombie")),
            Ok(FlagValue::String("minecraft:zombie".into()))
        );
        assert_eq!(
            flag.parse_input(&ctx("wither")).unwrap_err().0,
            "Unknown entity: wither"
        );
    }

    #[test]
    fn region_group_flag_round_trips() {
        let flag = RegionGroupFlag::new("spawn-group", RegionGroup::Members);
        assert_eq!(flag.default_group(), RegionGroup::Members);
        assert_eq!(
            flag.parse_input(&ctx("non_members")),
            Ok(FlagValue::RegionGroup(RegionGroup::NonMembers))
        );
        // `findFuzzyByValue` strips underscores only, so the hyphenated
        // spelling is not accepted.
        assert!(flag.parse_input(&ctx("non-members")).is_err());
        assert_eq!(
            flag.unmarshal(Some(&Value::Str("OWNERS".into()))),
            Some(FlagValue::RegionGroup(RegionGroup::Owners))
        );
        assert_eq!(
            flag.marshal(&FlagValue::RegionGroup(RegionGroup::Owners)),
            Value::Str("OWNERS".into())
        );
    }

    #[test]
    fn unknown_flag_is_an_identity_placeholder() {
        let flag = UnknownFlag::new("some-plugin:custom");
        let raw = Value::map([("mode", Value::Int(3))]);
        assert_eq!(
            flag.unmarshal(Some(&raw)),
            Some(FlagValue::Unknown(raw.clone()))
        );
        assert_eq!(flag.marshal(&FlagValue::Unknown(raw.clone())), raw);
        assert!(flag.parse_input(&ctx("x")).is_err());
    }

    #[test]
    fn location_flag_round_trips_through_yaml() {
        let flag = LocationFlag::new("teleport", None);
        let location = Location::new("world", 1.5, 64.0, -2.5).with_rotation(90.0, 45.0);
        let marshalled = flag.marshal(&FlagValue::Location(location.clone()));
        assert_eq!(
            flag.unmarshal(Some(&marshalled)),
            Some(FlagValue::Location(location))
        );
    }

    #[test]
    fn bounded_locations_enforce_region_and_override_before_clamping() {
        use super::super::value::FlagEnv;
        use crate::protection::regions::ProtectedRegion;
        use crate::util::vector::BlockVector3;
        let region = ProtectedRegion::cuboid(
            "test",
            BlockVector3::new(0, -64, 0),
            BlockVector3::new(10, 400, 10),
        )
        .unwrap();
        let env = FlagEnv {
            bounded_location_flags: true,
            world_max_y: Some(319),
            ..Default::default()
        };
        let context = FlagContext::create()
            .region(region.clone())
            .env(env.clone())
            .build();
        let here = Location::new("world", 5.0, 350.0, 5.0).with_rotation(90.0, 45.0);
        let parsed = LocationFlag::validate_location(&context, here.clone()).unwrap();
        assert_eq!(parsed.as_location().unwrap().y, 319.0);
        assert_eq!(parsed.as_location().unwrap().yaw, 90.0);
        let outside = Location::new("world", 11.0, 50.0, 5.0);
        assert!(LocationFlag::validate_location(&context, outside.clone()).is_err());
        let override_context = FlagContext::create()
            .region(region.clone())
            .env(FlagEnv {
                allow_location_flag_outside_region: true,
                ..env
            })
            .build();
        assert!(LocationFlag::validate_location(&override_context, outside).is_ok());
        let unbounded = FlagContext::create()
            .region(region)
            .env(FlagEnv {
                world_max_y: Some(319),
                ..Default::default()
            })
            .build();
        assert_eq!(
            LocationFlag::validate_location(&unbounded, here.clone()).unwrap(),
            FlagValue::Location(here)
        );
        assert!(
            LocationFlag::validate_location(&unbounded, Location::new("world", f64::NAN, 0.0, 0.0))
                .is_err()
        );
        assert!(context.copy_with(None, None, None).region().is_some());
    }

    /// `LocationFlag` never hands out a bare `Location`: both `parseInput` and
    /// `unmarshal` build a `LazyLocation` (`LocationFlag.java:51,64,119`), so
    /// `/rg info` and `/rg flag` render through `LazyLocation#toString` — world
    /// name first, every component cast to `int`, and no brackets.
    ///
    /// The rotation branch is Java's as written: it tests *both* angles against
    /// zero, and when either is set it appends **pitch before yaw**
    /// (`LazyLocation.java:91-100`).
    #[test]
    fn a_location_flag_prints_the_world_and_whole_pixels() {
        let flag = LocationFlag::new("teleport", None);
        assert_eq!(
            flag.display_value(&FlagValue::Location(Location::new(
                "world", 1.9, 64.0, -2.5
            ))),
            "world, 1, 64, -2",
            "with yaw and pitch both zero the world name leads and the three \
             coordinates are truncated toward zero"
        );
        assert_eq!(
            flag.display_value(&FlagValue::Location(
                Location::new("nether", 1.5, -64.0, -2.5).with_rotation(90.0, 45.0)
            )),
            "nether, 1, -64, -2, 45, 90",
            "a rotation adds pitch and then yaw, in that order"
        );
        // A negative angle truncates toward zero as well, rather than flooring.
        assert_eq!(
            flag.display_value(&FlagValue::Location(
                Location::new("world", 0.0, 0.0, 0.0).with_rotation(-90.9, -0.9)
            )),
            "world, 0, 0, 0, 0, -90"
        );
    }

    /// `SetFlag` stores a `HashSet` and is printed with `String.valueOf`, so it
    /// reaches `AbstractCollection#toString`: `[]` when empty and `[a, b]` —
    /// square brackets, comma **and** space — otherwise. There is no wording
    /// for an empty set, singular or plural; the empty brackets are all of it.
    #[test]
    fn a_set_flag_prints_as_a_java_collection() {
        let sub: Arc<dyn Flag> = Arc::new(CommandStringFlag::new("", None));
        let flag = SetFlag::new("blocked-cmds", None, sub);

        assert_eq!(
            flag.display_value(&FlagValue::Set(vec![
                FlagValue::String("/stop".into()),
                FlagValue::String("/ban".into()),
            ])),
            "[/stop, /ban]",
            "elements are separated by a comma and a space"
        );
        assert_eq!(
            flag.display_value(&FlagValue::Set(vec![FlagValue::String("/stop".into())])),
            "[/stop]",
            "one element still gets both brackets"
        );
        assert_eq!(flag.display_value(&FlagValue::Set(Vec::new())), "[]");
    }

    #[test]
    fn vector_flag_requires_three_components() {
        let flag = VectorFlag::new("v", None);
        assert_eq!(
            flag.parse_input(&ctx("1,2,3")),
            Ok(FlagValue::Vec3(Vector3::new(1.0, 2.0, 3.0)))
        );
        assert!(flag.parse_input(&ctx("1,2")).is_err());
        let marshalled = flag.marshal(&FlagValue::Vec3(Vector3::new(1.0, 2.0, 3.0)));
        assert_eq!(
            flag.unmarshal(Some(&marshalled)),
            Some(FlagValue::Vec3(Vector3::new(1.0, 2.0, 3.0)))
        );
    }

    #[test]
    fn uuid_flag_parses_and_reports() {
        let flag = UUIDFlag::new("u", None);
        let id = Uuid::from_u128(42);
        assert_eq!(
            flag.parse_input(&ctx(&id.to_string())),
            Ok(FlagValue::Uuid(id))
        );
        assert_eq!(
            flag.parse_input(&ctx("nope")).unwrap_err().0,
            "Not a valid uuid: nope"
        );
        assert_eq!(
            flag.marshal(&FlagValue::Uuid(id)),
            Value::Str(id.to_string())
        );
    }

    #[test]
    fn timestamp_flag_round_trips_iso8601() {
        let flag = TimestampFlag::new("t", None);
        let millis = 1_700_000_000_123i64;
        let parsed = flag.parse_input(&ctx("2023-11-14T22:13:20.123Z")).unwrap();
        assert_eq!(parsed, FlagValue::Timestamp(millis));
        assert_eq!(
            flag.marshal(&parsed),
            Value::Str("2023-11-14T22:13:20.123Z".into())
        );
        assert!(flag.parse_input(&ctx("yesterday")).is_err());
        assert_eq!(
            flag.parse_input(&ctx("yesterday")).unwrap_err().0,
            "Expected 'now' or ISO 8601 formatted input."
        );
    }

    #[test]
    fn timestamps_accept_local_and_offset_and_reject_invalid_dates() {
        let expected = parse_iso8601("2025-01-01T00:00:00Z").unwrap();
        assert_eq!(parse_iso8601("2025-01-01T00:00:00"), Some(expected));
        assert_eq!(parse_iso8601("2025-01-01T01:00:00+01:00"), Some(expected));
        assert_eq!(parse_iso8601("2024-12-31T19:00:00-05:00"), Some(expected));
        assert_eq!(
            parse_iso8601("2025-01-01T00:00:00.123456789Z"),
            Some(expected + 123)
        );
        for bad in [
            "2025-02-30T00:00:00Z",
            "2025-01-01T25:00:00Z",
            "2025/01/01T00:00:00Z",
            "2025-01-01T00:00:00.1Zjunk",
            "2025-01-01T00:00:00+99:00",
        ] {
            assert_eq!(parse_iso8601(bad), None, "{bad}");
        }
    }

    #[test]
    fn days_from_civil_matches_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11017);
        assert_eq!(days_from_civil(2024, 2, 29), 19782);
    }

    #[test]
    fn civil_from_days_round_trips() {
        for days in [0i64, 1, 10000, 19782, 25000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }
}
