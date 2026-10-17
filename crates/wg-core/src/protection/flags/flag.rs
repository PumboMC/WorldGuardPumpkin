//! The `Flag` trait, with WorldGuard's generic `T` erased.

use std::sync::Arc;

use super::StateFlag;
use super::value::{FlagContext, FlagValue, InvalidFlagFormat, RegionGroup};
use crate::yaml::Value;

/// A flag: a named value holder with per-region-group applicability.
///
/// Port of `com.sk89q.worldguard.protection.flags.Flag<T>`. Java's `T` is
/// erased here into [`FlagValue`], which carries the concrete type in its
/// variant so a `StateFlag` can never hold a string.
pub trait Flag: Send + Sync + std::fmt::Debug {
    /// The flag name, e.g. `block-break`.
    fn name(&self) -> &str;

    /// The value used when nothing is set.
    ///
    /// `None` means "no default"; the distinction from `Some(None)` matters
    /// because Java's `null` default is observable in `PermissiveRegionSet`.
    fn default_value(&self) -> Option<FlagValue>;

    /// Pick one value out of several, mirroring `Flag#chooseValue`.
    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue>;

    /// Parse user input from a command.
    fn parse_input(&self, context: &FlagContext) -> Result<FlagValue, InvalidFlagFormat>;

    /// Rebuild a value from YAML, returning `None` when the data is unusable.
    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue>;

    /// Convert a value to YAML.
    fn marshal(&self, value: &FlagValue) -> Value;

    /// Whether several regions' values must be combined rather than picked.
    fn has_conflict_strategy(&self) -> bool {
        false
    }

    /// Whether the flag applies implicitly to members, as `build` does.
    fn implicitly_set_with_membership(&self) -> bool {
        false
    }

    /// Whether the flag defaults to allow for members and deny for others.
    fn uses_membership_as_default(&self) -> bool {
        false
    }

    /// Whether the flag cannot be evaluated without a subject.
    fn requires_subject(&self) -> bool {
        false
    }

    /// Whether `ALLOW` on the `__global__` region is discarded, which is how
    /// `build` behaves.
    fn prevents_allow_on_global(&self) -> bool {
        false
    }

    /// The companion `<name>-group` flag, when this flag has a region group.
    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        None
    }

    /// Tab-completion suggestions, mirroring `NumberFlag#getSuggestedValues`.
    fn suggested_values(&self) -> &[f64] {
        &[]
    }

    /// Narrow to a `StateFlag`, which several call sites need.
    fn as_state_flag(&self) -> Option<&StateFlag> {
        None
    }

    /// For a `MapFlag`, the flag describing its values.
    ///
    /// `queryMapValue` defers to the value flag's `chooseValue`/`getDefault`,
    /// so this has to be reachable through the erased handle.
    fn map_value_flag(&self) -> Option<Arc<dyn Flag>> {
        None
    }

    /// The display form used by `/rg info` and the flag helper.
    fn display_value(&self, value: &FlagValue) -> String {
        value.to_string()
    }

    /// Downcast support, mirroring Java's typed `getFlag`.
    fn as_any(&self) -> &dyn std::any::Any;
}

/// Whether `name` is a legal flag name.
///
/// Mirrors `Flag.isValidName`: `^[:A-Za-z0-9\-]{1,40}$`.
pub fn is_valid_name(name: &str) -> bool {
    let len = name.chars().count();
    if len == 0 || len > 40 {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-'))
}

/// Implement `Flag` for a type, forwarding `as_any` automatically.
macro_rules! impl_flag {
    () => {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    };
}

pub(crate) use impl_flag;

/// Registry-style lookup for the deprecated `RegistryFlag`-family flags.
///
/// Java takes a WorldEdit `Registry<T extends Keyed>`; the Pumpkin plugin API
/// exposes those collections as plain id lists, so the ids and the registry's
/// display name are supplied directly.
#[derive(Clone, Copy, Debug)]
pub struct RegistrySpec {
    pub name: &'static str,
    pub ids: &'static [&'static str],
}

impl RegistrySpec {
    /// Look a key up the way `RegistryFlag#unmarshal` does: lowercase, then
    /// `String.valueOf(o).toLowerCase()`.
    pub fn get(&self, key: &str) -> Option<&'static str> {
        let lower = key.to_lowercase();
        self.ids.iter().copied().find(|id| *id == lower)
    }
}

/// Shared state for every flag: name plus optional region group.
#[derive(Debug)]
pub struct FlagBase {
    name: String,
    region_group: Option<Arc<super::RegionGroupFlag>>,
}

impl FlagBase {
    /// Build a flag base, creating the `<name>-group` companion when
    /// `default_group` is `Some`.
    pub fn new(name: &str, default_group: Option<RegionGroup>) -> Self {
        let region_group = default_group.map(|group| {
            Arc::new(super::RegionGroupFlag::new_owned(
                format!("{name}-group"),
                group,
            ))
        });
        Self {
            name: name.to_string(),
            region_group,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn region_group_flag(&self) -> Option<Arc<super::RegionGroupFlag>> {
        self.region_group.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_names_follow_the_java_pattern() {
        assert!(is_valid_name("build"));
        assert!(is_valid_name("block-break"));
        assert!(is_valid_name(":leading-colon"));
        assert!(is_valid_name("a"));
        assert!(!is_valid_name(""));
        assert!(!is_valid_name("has space"));
        assert!(!is_valid_name("under_score"));
        assert!(!is_valid_name(&"a".repeat(41)));
        assert!(is_valid_name(&"a".repeat(40)));
    }

    #[test]
    fn registry_spec_lookup_is_case_insensitive() {
        static IDS: &[&str] = &["zombie", "creeper"];
        static SPEC: RegistrySpec = RegistrySpec {
            name: "entity",
            ids: IDS,
        };
        assert_eq!(SPEC.get("ZOMBIE"), Some("zombie"));
        assert_eq!(SPEC.get("creeper"), Some("creeper"));
        assert_eq!(SPEC.get("wither"), None);
    }

    #[test]
    fn flag_base_creates_a_group_flag_when_requested() {
        let with_group = FlagBase::new("spawn", Some(RegionGroup::Members));
        let group = with_group.region_group_flag().unwrap();
        assert_eq!(group.name(), "spawn-group");
        assert_eq!(
            group.default_value(),
            Some(FlagValue::RegionGroup(RegionGroup::Members))
        );

        let without = FlagBase::new("deny-spawn", None);
        assert!(without.region_group_flag().is_none());
    }
}
