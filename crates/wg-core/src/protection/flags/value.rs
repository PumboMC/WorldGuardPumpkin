//! Flag values, flag states and the user-input context.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use uuid::Uuid;

use crate::local_player::{Actor, GameMode, LocalPlayer, WeatherType};
use crate::util::locations::Location;
use crate::util::vector::Vector3;
use crate::yaml::Value;

/// Raised when user input cannot be parsed into a flag value.
///
/// Mirrors `com.sk89q.worldguard.protection.InvalidFlagFormat`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidFlagFormat(pub String);

impl InvalidFlagFormat {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for InvalidFlagFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidFlagFormat {}

/// The tri-state a `StateFlag` can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum State {
    Allow,
    Deny,
}

impl State {
    pub fn name(&self) -> &'static str {
        match self {
            State::Allow => "ALLOW",
            State::Deny => "DENY",
        }
    }

    /// Parse a state, matching `StateFlag#unmarshal`: anything other than
    /// `allow`/`deny` is `None`.
    ///
    /// Java compares with `equalsIgnoreCase`, so `DENY` in a `regions.yml` is a
    /// DENY there. This exact-match form is kept for the callers that mirror
    /// `Enum.valueOf`, which *is* case-sensitive.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "allow" => Some(State::Allow),
            "deny" => Some(State::Deny),
            _ => None,
        }
    }

    /// `StateFlag#unmarshal`, which compares with `equalsIgnoreCase`.
    #[must_use]
    pub fn parse_ignoring_case(text: &str) -> Option<Self> {
        match text.to_ascii_lowercase().as_str() {
            "allow" => Some(State::Allow),
            "deny" => Some(State::Deny),
            _ => None,
        }
    }

    /// Whether any state denies, mirroring `StateFlag.test(State...)`.
    pub fn test(states: &[Option<State>]) -> bool {
        let mut allowed = false;
        for state in states {
            match state {
                Some(State::Deny) => return false,
                Some(State::Allow) => allowed = true,
                None => {}
            }
        }
        allowed
    }

    /// Combine states; `DENY` wins and short-circuits.
    pub fn combine(states: &[Option<State>]) -> Option<State> {
        let mut value: Option<State> = None;
        for state in states {
            if let Some(State::Deny) = state {
                return Some(State::Deny);
            }
            if matches!(state, Some(State::Allow)) {
                value = Some(State::Allow);
            }
        }
        value
    }

    /// `State.ALLOW` when `flag` is set, `None` otherwise.
    pub fn allow_or_none(flag: bool) -> Option<State> {
        flag.then_some(State::Allow)
    }

    /// Turn `DENY` into "unset".
    pub fn deny_to_none(state: Option<State>) -> Option<State> {
        match state {
            Some(State::Deny) => None,
            other => other,
        }
    }
}

/// Which players a flag applies to, mirroring
/// `com.sk89q.worldguard.protection.flags.RegionGroup`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RegionGroup {
    /// Owners **and** members.
    Members,
    Owners,
    NonMembers,
    NonOwners,
    All,
    None,
}

impl RegionGroup {
    pub fn name(&self) -> &'static str {
        match self {
            RegionGroup::Members => "MEMBERS",
            RegionGroup::Owners => "OWNERS",
            RegionGroup::NonMembers => "NON_MEMBERS",
            RegionGroup::NonOwners => "NON_OWNERS",
            RegionGroup::All => "ALL",
            RegionGroup::None => "NONE",
        }
    }

    /// Exact lookup, as used when unmarshalling a `<flag>-group` value.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "MEMBERS" => Some(RegionGroup::Members),
            "OWNERS" => Some(RegionGroup::Owners),
            "NON_MEMBERS" => Some(RegionGroup::NonMembers),
            "NON_OWNERS" => Some(RegionGroup::NonOwners),
            "ALL" => Some(RegionGroup::All),
            "NONE" => Some(RegionGroup::None),
            _ => None,
        }
    }

    /// The fuzzy command-line aliases from `RegionGroupFlag#detectValue`.
    ///
    /// Matched case-insensitively after trimming, in Java's enum order.
    pub fn detect_value(input: &str) -> Option<Self> {
        // `Enums.findFuzzyByValue` strips underscores from both sides and
        // compares case-insensitively.
        let lower = input.trim().to_ascii_lowercase().replace('_', "");
        Some(match lower.as_str() {
            "members" | "member" => RegionGroup::Members,
            "owners" | "owner" => RegionGroup::Owners,
            "nonowners" | "nonowner" => RegionGroup::NonOwners,
            "nonmembers" | "nonmember" => RegionGroup::NonMembers,
            "everyone" | "anyone" | "all" => RegionGroup::All,
            "none" | "noone" | "deny" => RegionGroup::None,
            _ => return None,
        })
    }

    pub fn all() -> [Self; 6] {
        [
            RegionGroup::Members,
            RegionGroup::Owners,
            RegionGroup::NonMembers,
            RegionGroup::NonOwners,
            RegionGroup::All,
            RegionGroup::None,
        ]
    }
}

/// A flag value, with the concrete Java generic erased.
///
/// WorldGuard's `Flag<T>` is generic; erasing `T` here is the direct Rust
/// equivalent of the unchecked casts WorldGuard performs internally. The
/// variant discriminates the Java type, so a `StateFlag` can never hold an
/// integer.
#[derive(Clone, Debug)]
pub enum FlagValue {
    State(State),
    Bool(bool),
    String(String),
    Int(i32),
    Double(f64),
    RegionGroup(RegionGroup),
    /// A `SetFlag` value. Ordered so that iteration and marshalling are
    /// deterministic, where Java uses an unordered `HashSet`.
    Set(Vec<FlagValue>),
    /// A `MapFlag` value.
    Map(BTreeMap<FlagValue, FlagValue>),
    Vec3(Vector3),
    Location(Location),
    Uuid(Uuid),
    /// Epoch milliseconds, the encoding of `TimestampFlag`'s `Instant`.
    Timestamp(i64),
    /// A `GameModeTypeFlag` value.
    GameMode(GameMode),
    /// A `WeatherTypeFlag` value.
    WeatherType(WeatherType),
    /// An `UnknownFlag` value, stored verbatim.
    Unknown(Value),
}

impl FlagValue {
    /// A canonical, injective key used for ordering.
    fn sort_key(&self) -> (u8, String) {
        match self {
            FlagValue::State(v) => (0, v.name().to_string()),
            FlagValue::Bool(v) => (1, v.to_string()),
            FlagValue::String(v) => (2, v.clone()),
            FlagValue::Int(v) => (3, v.to_string()),
            FlagValue::Double(v) => (4, crate::util::format::format_f64(*v)),
            FlagValue::RegionGroup(v) => (5, v.name().to_string()),
            FlagValue::Set(items) => (
                6,
                items
                    .iter()
                    .map(|i| i.sort_key().1)
                    .collect::<Vec<_>>()
                    .join("\u{1}"),
            ),
            FlagValue::Map(entries) => (
                7,
                entries
                    .iter()
                    .map(|(k, v)| format!("{}={}", k.sort_key().1, v.sort_key().1))
                    .collect::<Vec<_>>()
                    .join("\u{1}"),
            ),
            FlagValue::Vec3(v) => (8, v.to_string()),
            FlagValue::Location(v) => (9, format!("{}@{},{},{}", v.extent, v.x, v.y, v.z)),
            FlagValue::Uuid(v) => (10, v.to_string()),
            FlagValue::Timestamp(v) => (11, v.to_string()),
            FlagValue::GameMode(v) => (13, v.id().to_string()),
            FlagValue::WeatherType(v) => (14, v.id().to_string()),
            FlagValue::Unknown(v) => (15, v.to_string()),
        }
    }

    pub fn as_state(&self) -> Option<State> {
        match self {
            FlagValue::State(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            FlagValue::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            FlagValue::String(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i32> {
        match self {
            FlagValue::Int(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_double(&self) -> Option<f64> {
        match self {
            FlagValue::Double(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&BTreeMap<FlagValue, FlagValue>> {
        match self {
            FlagValue::Map(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_set(&self) -> Option<&[FlagValue]> {
        match self {
            FlagValue::Set(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_location(&self) -> Option<&Location> {
        match self {
            FlagValue::Location(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_uuid(&self) -> Option<Uuid> {
        match self {
            FlagValue::Uuid(v) => Some(*v),
            _ => None,
        }
    }
}

impl PartialEq for FlagValue {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for FlagValue {}

impl Ord for FlagValue {
    fn cmp(&self, other: &Self) -> Ordering {
        self.sort_key().cmp(&other.sort_key())
    }
}

impl PartialOrd for FlagValue {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::hash::Hash for FlagValue {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.sort_key().hash(state);
    }
}

impl std::fmt::Display for FlagValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.sort_key().1)
    }
}

impl From<State> for FlagValue {
    fn from(v: State) -> Self {
        FlagValue::State(v)
    }
}

impl From<bool> for FlagValue {
    fn from(v: bool) -> Self {
        FlagValue::Bool(v)
    }
}

impl From<String> for FlagValue {
    fn from(v: String) -> Self {
        FlagValue::String(v)
    }
}

impl From<&str> for FlagValue {
    fn from(v: &str) -> Self {
        FlagValue::String(v.to_string())
    }
}

impl From<i32> for FlagValue {
    fn from(v: i32) -> Self {
        FlagValue::Int(v)
    }
}

impl From<f64> for FlagValue {
    fn from(v: f64) -> Self {
        FlagValue::Double(v)
    }
}

impl From<Uuid> for FlagValue {
    fn from(v: Uuid) -> Self {
        FlagValue::Uuid(v)
    }
}

impl From<Location> for FlagValue {
    fn from(v: Location) -> Self {
        FlagValue::Location(v)
    }
}

impl From<Vector3> for FlagValue {
    fn from(v: Vector3) -> Self {
        FlagValue::Vec3(v)
    }
}

impl From<RegionGroup> for FlagValue {
    fn from(v: RegionGroup) -> Self {
        FlagValue::RegionGroup(v)
    }
}

impl From<GameMode> for FlagValue {
    fn from(v: GameMode) -> Self {
        FlagValue::GameMode(v)
    }
}

impl From<WeatherType> for FlagValue {
    fn from(v: WeatherType) -> Self {
        FlagValue::WeatherType(v)
    }
}

/// Platform facts that `parse_input` needs but cannot obtain on its own.
///
/// Java reads these from `WorldGuard.getInstance().getPlatform()` inside
/// `LocationFlag#parseInput`. Collect them here explicitly so the parser stays
/// free of platform lookups; the command layer fills them in before parsing.
#[derive(Clone, Debug, Default)]
pub struct FlagEnv {
    /// `worldConfig.boundedLocationFlags`: reject location flags outside the
    /// region being edited.
    pub bounded_location_flags: bool,
    /// Whether the sender may override the bounds check
    /// (`worldguard.region.locationoverride...`).
    pub allow_location_flag_outside_region: bool,
    /// The world's `getMaxY()`, used to clamp location-flag Y.
    pub world_max_y: Option<i32>,
}

/// The context a flag parses user input in.
///
/// Port of `com.sk89q.worldguard.protection.flags.FlagContext`.
#[derive(Clone, Debug)]
pub struct FlagContext {
    sender: Option<Arc<dyn Actor>>,
    input: String,
    objects: BTreeMap<String, Arc<Value>>,
    env: FlagEnv,
    region: Option<Arc<crate::protection::regions::ProtectedRegion>>,
}

impl FlagContext {
    /// Start building a context.
    pub fn create() -> FlagContextBuilder {
        FlagContextBuilder {
            sender: None,
            input: String::new(),
            objects: BTreeMap::new(),
            env: FlagEnv::default(),
            region: None,
        }
    }

    /// The platform facts supplied by the command layer.
    pub fn env(&self) -> &FlagEnv {
        &self.env
    }

    pub fn region(&self) -> Option<&crate::protection::regions::ProtectedRegion> {
        self.region.as_deref()
    }

    pub fn set_env(&mut self, env: FlagEnv) {
        self.env = env;
    }

    /// The user-supplied text being parsed.
    pub fn user_input(&self) -> &str {
        &self.input
    }

    pub fn sender(&self) -> Option<&Arc<dyn Actor>> {
        self.sender.as_ref()
    }

    /// The sender as a player, or `InvalidFlagFormat("Not a player")`.
    pub fn player_sender(&self) -> Result<Arc<dyn LocalPlayer>, InvalidFlagFormat> {
        self.sender
            .as_ref()
            .and_then(|a| a.as_player())
            .ok_or_else(|| InvalidFlagFormat::new("Not a player"))
    }

    pub fn user_input_as_int(&self) -> Result<i32, InvalidFlagFormat> {
        self.input
            .parse::<i32>()
            .map_err(|_| InvalidFlagFormat::new(format!("Not a number: {}", self.input)))
    }

    pub fn user_input_as_double(&self) -> Result<f64, InvalidFlagFormat> {
        self.input
            .parse::<f64>()
            .map_err(|_| InvalidFlagFormat::new(format!("Not a number: {}", self.input)))
    }

    /// A context object, or `default` when the key is absent **or** the stored
    /// value is null, mirroring `FlagContext#get(String, Object)`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.objects.get(key).map(|v| v.as_ref())
    }

    pub fn get_or(&self, key: &str, default: &Value) -> Value {
        match self.get(key) {
            Some(Value::Null) | None => default.clone(),
            Some(value) => value.clone(),
        }
    }

    pub fn put(&mut self, key: &str, value: Value) {
        self.objects.insert(key.to_string(), Arc::new(value));
    }

    /// Copy the context, overriding the sender, input and/or object map.
    pub fn copy_with(
        &self,
        sender: Option<Arc<dyn Actor>>,
        input: Option<&str>,
        objects: Option<BTreeMap<String, Arc<Value>>>,
    ) -> FlagContext {
        FlagContext {
            sender: sender.or_else(|| self.sender.clone()),
            input: input
                .map(str::to_string)
                .unwrap_or_else(|| self.input.clone()),
            objects: objects.unwrap_or_else(|| self.objects.clone()),
            env: self.env.clone(),
            region: self.region.clone(),
        }
    }
}

/// Builder for [`FlagContext`], mirroring `FlagContext.FlagContextBuilder`.
#[derive(Clone, Debug)]
pub struct FlagContextBuilder {
    sender: Option<Arc<dyn Actor>>,
    input: String,
    objects: BTreeMap<String, Arc<Value>>,
    env: FlagEnv,
    region: Option<Arc<crate::protection::regions::ProtectedRegion>>,
}

impl FlagContextBuilder {
    pub fn region(mut self, region: Arc<crate::protection::regions::ProtectedRegion>) -> Self {
        self.region = Some(region);
        self
    }
    pub fn sender(mut self, sender: Arc<dyn Actor>) -> Self {
        self.sender = Some(sender);
        self
    }

    pub fn env(mut self, env: FlagEnv) -> Self {
        self.env = env;
        self
    }

    pub fn input(mut self, input: impl Into<String>) -> Self {
        self.input = input.into();
        self
    }

    pub fn object(mut self, key: &str, value: Value) -> Self {
        self.objects.insert(key.to_string(), Arc::new(value));
        self
    }

    /// Insert only when the key is absent, mirroring `tryAddToMap`.
    pub fn try_add_object(&mut self, key: &str, value: Value) -> bool {
        if self.objects.contains_key(key) {
            false
        } else {
            self.objects.insert(key.to_string(), Arc::new(value));
            true
        }
    }

    pub fn build(self) -> FlagContext {
        FlagContext {
            sender: self.sender,
            input: self.input,
            objects: self.objects,
            env: self.env,
            region: self.region,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_test_and_combine_follow_java() {
        assert!(!State::test(&[Some(State::Deny)]));
        assert!(!State::test(&[Some(State::Allow), Some(State::Deny)]));
        assert!(State::test(&[Some(State::Allow), None]));
        assert!(!State::test(&[None, None]));

        assert_eq!(
            State::combine(&[None, Some(State::Allow)]),
            Some(State::Allow)
        );
        assert_eq!(
            State::combine(&[Some(State::Allow), Some(State::Deny)]),
            Some(State::Deny)
        );
        assert_eq!(State::combine(&[None, None]), None);
    }

    #[test]
    fn state_helpers() {
        assert_eq!(State::allow_or_none(true), Some(State::Allow));
        assert_eq!(State::allow_or_none(false), None);
        assert_eq!(State::deny_to_none(Some(State::Deny)), None);
        assert_eq!(State::deny_to_none(Some(State::Allow)), Some(State::Allow));
    }

    #[test]
    fn state_parse_is_case_sensitive_like_unmarshal() {
        assert_eq!(State::parse("allow"), Some(State::Allow));
        assert_eq!(State::parse("ALLOW"), None);
        assert_eq!(State::parse("none"), None);
    }

    #[test]
    fn region_group_detect_value_matches_fuzzy_aliases() {
        assert_eq!(
            RegionGroup::detect_value("members"),
            Some(RegionGroup::Members)
        );
        assert_eq!(
            RegionGroup::detect_value("Member"),
            Some(RegionGroup::Members)
        );
        assert_eq!(
            RegionGroup::detect_value("NONOWNERS"),
            Some(RegionGroup::NonOwners)
        );
        assert_eq!(
            RegionGroup::detect_value(" everyone "),
            Some(RegionGroup::All)
        );
        assert_eq!(RegionGroup::detect_value("noone"), Some(RegionGroup::None));
        assert_eq!(RegionGroup::detect_value("banana"), None);
    }

    #[test]
    fn flag_value_ordering_is_total_and_type_safe() {
        let mut values = vec![
            FlagValue::String("b".into()),
            FlagValue::Int(1),
            FlagValue::Bool(true),
            FlagValue::State(State::Deny),
            FlagValue::String("a".into()),
        ];
        values.sort();
        // Ordering is by type discriminant first, then by value within a type.
        assert_eq!(values[0], FlagValue::State(State::Deny));
        assert_eq!(values[1], FlagValue::Bool(true));
        assert_eq!(values[2], FlagValue::String("a".into()));
        assert_eq!(values[3], FlagValue::String("b".into()));
        assert_eq!(values[4], FlagValue::Int(1));
    }

    #[test]
    fn flag_value_equality_uses_the_same_rule_as_ordering() {
        assert_eq!(FlagValue::Int(3), FlagValue::Int(3));
        assert_ne!(FlagValue::Int(3), FlagValue::Double(3.0));
        assert_ne!(FlagValue::String("3".into()), FlagValue::Int(3));
    }

    #[test]
    fn flag_context_copies_and_defaults() {
        let mut ctx = FlagContext::create()
            .input("42")
            .object("region", Value::Str("spawn".into()))
            .build();
        assert_eq!(ctx.user_input_as_int(), Ok(42));
        assert_eq!(ctx.get("region"), Some(&Value::Str("spawn".into())));

        let copy = ctx.copy_with(None, Some("7"), None);
        assert_eq!(copy.user_input_as_int(), Ok(7));
        assert_eq!(copy.get("region"), Some(&Value::Str("spawn".into())));

        ctx.put("region", Value::Null);
        assert_eq!(
            ctx.get_or("region", &Value::Str("fallback".into())),
            Value::Str("fallback".into())
        );
    }

    #[test]
    fn flag_context_reports_bad_numbers() {
        let ctx = FlagContext::create().input("abc").build();
        assert_eq!(
            ctx.user_input_as_int(),
            Err(InvalidFlagFormat::new("Not a number: abc"))
        );
    }

    #[test]
    fn try_add_object_only_inserts_once() {
        let mut builder = FlagContext::create();
        assert!(builder.try_add_object("k", Value::Int(1)));
        assert!(!builder.try_add_object("k", Value::Int(2)));
        assert_eq!(builder.build().get("k"), Some(&Value::Int(1)));
    }
}
