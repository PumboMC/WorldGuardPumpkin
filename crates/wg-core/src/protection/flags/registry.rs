//! The flag registry, ported from `protection/flags/registry`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use super::flag::Flag;
use super::types::UnknownFlag;
use super::value::FlagValue;
use crate::yaml::Value;

/// Parsed flag/value pairs in registry order.
pub type ParsedFlags = Vec<(Arc<dyn Flag>, FlagValue)>;

/// Raised when a flag name is already taken.
///
/// Mirrors `com.sk89q.worldguard.protection.flags.registry.FlagConflictException`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlagConflictException(pub String);

impl std::fmt::Display for FlagConflictException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FlagConflictException {}

/// A lookup table of flags.
///
/// Mirrors `com.sk89q.worldguard.protection.flags.registry.FlagRegistry`.
pub trait FlagRegistry: Send + Sync {
    /// Register a flag, failing if the name is taken.
    fn register(&self, flag: Arc<dyn Flag>) -> Result<(), FlagConflictException>;

    /// Register several flags.
    fn register_all(&self, flags: Vec<Arc<dyn Flag>>) {
        for flag in flags {
            // Java collects conflicts and rethrows the first.
            if let Err(err) = self.register(flag) {
                tracing_warn(&err.0);
            }
        }
    }

    /// Look a flag up by name (case-insensitive).
    fn get(&self, name: &str) -> Option<Arc<dyn Flag>>;

    /// Every registered flag.
    fn get_all(&self) -> Vec<Arc<dyn Flag>>;

    /// Convert a raw YAML flag map into flag values.
    ///
    /// `create_unknown` controls whether flags that are not registered become
    /// [`UnknownFlag`] placeholders.
    fn unmarshal(
        &self,
        raw: &BTreeMap<String, Value>,
        create_unknown: bool,
    ) -> Vec<(Arc<dyn Flag>, FlagValue)>;

    /// Parse a persistent map without silently discarding malformed flags.
    /// Unknown plugin flags retain the normal lossless placeholder behavior.
    fn unmarshal_checked(
        &self,
        raw: &BTreeMap<String, Value>,
        create_unknown: bool,
    ) -> Result<ParsedFlags, String> {
        let parsed = self.unmarshal(raw, create_unknown);
        for (name, value) in raw {
            let flag = if name.ends_with("-group") {
                self.get(&name.replace("-group", ""))
                    .and_then(|parent| parent.region_group_flag())
                    .or_else(|| self.get(name))
            } else {
                self.get(name)
            };
            if flag.is_none_or(|flag| flag.unmarshal(Some(value)).is_none()) {
                return Err(format!("Invalid value for flag '{name}': {value}"));
            }
        }
        Ok(parsed)
    }

    /// How many flags are registered.
    fn size(&self) -> usize;
}

fn tracing_warn(message: &str) {
    // `wg-core` is embedded in a plugin sandbox whose logger is configured by
    // the host, so use the host-agnostic callback installed by the platform
    // layer rather than a concrete logging crate here.
    crate::world_guard::log_warning(message);
}

/// The standard registry.
///
/// Mirrors `SimpleFlagRegistry`: names are matched case-insensitively and the
/// registry freezes once initialisation completes, which is what stops other
/// plugins from registering flags after startup.
#[derive(Debug, Default)]
pub struct SimpleFlagRegistry {
    /// Keyed by lowercased name, mirroring Java's `ConcurrentMap<String, Flag<?>>`.
    flags: RwLock<BTreeMap<String, Arc<dyn Flag>>>,
    /// Registration order.
    ///
    /// `Flags.INBUILT_FLAGS` is insertion-ordered and the flag helper and
    /// `fuzzyMatchFlag` both depend on that order, so a third-party flag must
    /// not shadow a built-in one on a dash-insensitive match. A `BTreeMap`
    /// would order by name instead, so the order is tracked separately.
    order: RwLock<Vec<Arc<dyn Flag>>>,
    lock: Mutex<()>,
    initialized: AtomicBool,
}

impl SimpleFlagRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether registration has been closed.
    pub fn is_initialized(&self) -> bool {
        self.initialized.load(Ordering::Acquire)
    }

    /// Close registration.
    ///
    /// Called once the plugin has finished loading, mirroring
    /// `WorldGuardPlugin.onEnable`'s final `setInitialized(true)`.
    pub fn set_initialized(&self, initialized: bool) {
        self.initialized.store(initialized, Ordering::Release);
    }

    /// Register, ignoring an already-frozen registry.
    ///
    /// Mirrors `SimpleFlagRegistry#forceRegister`, which is what
    /// `getOrCreate` uses while unmarshalling.
    pub fn force_register(&self, flag: Arc<dyn Flag>) -> Result<(), FlagConflictException> {
        let _guard = self.lock.lock().expect("flag registry lock");
        self.insert_locked(flag)
    }

    /// Insert under the lock the caller already holds.
    ///
    /// Split out from [`Self::force_register`] so `get_or_create` can register
    /// without re-entering the (non-reentrant) lock.
    fn insert_locked(&self, flag: Arc<dyn Flag>) -> Result<(), FlagConflictException> {
        let key = flag.name().to_lowercase();
        if self
            .flags
            .read()
            .expect("flag registry read")
            .contains_key(&key)
        {
            return Err(FlagConflictException(format!(
                "A flag already exists by the name {}",
                flag.name()
            )));
        }
        self.flags
            .write()
            .expect("flag registry write")
            .insert(key, flag.clone());
        self.order.write().expect("flag registry order").push(flag);
        Ok(())
    }

    /// Get a flag, creating an [`UnknownFlag`] when asked.
    ///
    /// Port of `SimpleFlagRegistry#getOrCreate`, which re-checks under the
    /// lock so two threads cannot both create the placeholder.
    fn get_or_create(&self, name: &str) -> Arc<dyn Flag> {
        if let Some(flag) = self.get(name) {
            return flag;
        }
        let _guard = self.lock.lock().expect("flag registry lock");
        if let Some(flag) = self.get(name) {
            return flag;
        }
        let flag: Arc<dyn Flag> = Arc::new(UnknownFlag::new(name));
        let _ = self.insert_locked(flag.clone());
        flag
    }

    /// `flags.get(flag)` by flag identity, mirroring `ProtectedRegion#getFlag`'s
    /// map lookup: Java keys the map on the flag object, so this compares
    /// `Arc` pointers.
    fn get_by_identity(&self, flag: &Arc<dyn Flag>) -> Option<Arc<dyn Flag>> {
        let flags = self.flags.read().expect("flag registry read");
        flags
            .values()
            .find(|candidate| Arc::ptr_eq(candidate, flag))
            .cloned()
    }
}

impl FlagRegistry for SimpleFlagRegistry {
    fn register(&self, flag: Arc<dyn Flag>) -> Result<(), FlagConflictException> {
        if self.is_initialized() {
            return Err(FlagConflictException(
                "New flags cannot be registered at this time".to_string(),
            ));
        }
        self.force_register(flag)
    }

    fn get(&self, name: &str) -> Option<Arc<dyn Flag>> {
        self.flags
            .read()
            .expect("flag registry read")
            .get(&name.to_lowercase())
            .cloned()
    }

    /// Every registered flag, in registration order.
    fn get_all(&self) -> Vec<Arc<dyn Flag>> {
        let order = self.order.read().expect("flag registry order");
        let flags = self.flags.read().expect("flag registry read");
        order
            .iter()
            .filter(|flag| flags.contains_key(&flag.name().to_lowercase()))
            .cloned()
            .collect()
    }

    fn size(&self) -> usize {
        self.flags.read().expect("flag registry read").len()
    }

    fn unmarshal(
        &self,
        raw: &BTreeMap<String, Value>,
        create_unknown: bool,
    ) -> Vec<(Arc<dyn Flag>, FlagValue)> {
        // Java calls `Flags.registerAll()` first so the built-ins exist.
        super::builtin::register_all(self);

        // `Arc<dyn Flag>` has no `Ord`, so the result is an ordered list keyed
        // by pointer identity, mirroring Java's insertion-ordered `HashMap`.
        let mut result: Vec<(Arc<dyn Flag>, FlagValue)> = Vec::new();
        let mut region_flags: BTreeMap<String, Value> = BTreeMap::new();

        for (name, value) in raw {
            if name.ends_with("-group") {
                region_flags.insert(name.clone(), value.clone());
                continue;
            }

            let flag = if create_unknown {
                self.get_or_create(name)
            } else {
                match self.get(name) {
                    Some(flag) => flag,
                    None => {
                        tracing_warn(&format!(
                            "Failed to unmarshal flag '{name}' with value '{value}'"
                        ));
                        continue;
                    }
                }
            };

            match flag.unmarshal(Some(value)) {
                Some(parsed) => {
                    let canonical = self.get_by_identity(&flag).unwrap_or_else(|| flag.clone());
                    push_flag(&mut result, canonical, parsed);
                }
                None => tracing_warn(&format!(
                    "Failed to parse flag '{name}' with value '{value}'"
                )),
            }
        }

        // Second pass: attach `<flag>-group` values to their parent flag.
        for (name, value) in region_flags {
            // Java uses `replaceAll`, which removes *every* occurrence.
            let parent_name = name.replace("-group", "");
            // `get`, not `getOrCreate`: Java never invents a placeholder for the
            // missing parent, only for the `<flag>-group` key itself.
            let parent = self.get(&parent_name);

            match parent {
                // Java's condition is `parent == null || parent instanceof
                // UnknownFlag`. `region_group_flag` is `None` for an
                // `UnknownFlag` and for a flag registered without a region
                // group, which Java would let throw on the null group flag.
                Some(parent) if parent.region_group_flag().is_some() => {
                    let group_flag = parent.region_group_flag().expect("checked above");
                    let canonical = self
                        .get_by_identity(&group_flag)
                        .unwrap_or_else(|| group_flag.clone());
                    if let Some(parsed) = group_flag.unmarshal(Some(&value)) {
                        push_flag(&mut result, canonical, parsed);
                    }
                }
                _ => {
                    // Java stores the value under an `UnknownFlag` named with
                    // the FULL key, gated on that key not being registered yet.
                    if create_unknown && self.get(&name).is_none() {
                        let flag: Arc<dyn Flag> = Arc::new(UnknownFlag::new(&name));
                        let _ = self.force_register(flag);
                    }
                    let Some(unknown) = self.get(&name) else {
                        continue;
                    };
                    if let Some(parsed) = unknown.unmarshal(Some(&value)) {
                        push_flag(&mut result, unknown, parsed);
                    }
                }
            }
        }

        result
    }
}

/// Insert by flag identity, replacing an existing entry for the same flag.
fn push_flag(into: &mut Vec<(Arc<dyn Flag>, FlagValue)>, flag: Arc<dyn Flag>, value: FlagValue) {
    match into
        .iter_mut()
        .find(|(candidate, _)| Arc::ptr_eq(candidate, &flag))
    {
        Some(slot) => slot.1 = value,
        None => into.push((flag, value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protection::flags::types::{BooleanFlag, StateFlag};
    use crate::protection::flags::value::RegionGroup;
    use crate::protection::flags::value::State;
    use std::sync::LazyLock;

    static FLAG: LazyLock<Arc<dyn Flag>> =
        LazyLock::new(|| Arc::new(StateFlag::new("sample", false, None)));
    static OTHER: LazyLock<Arc<dyn Flag>> =
        LazyLock::new(|| Arc::new(BooleanFlag::new("other", None)));

    fn registry_with(flags: Vec<Arc<dyn Flag>>) -> SimpleFlagRegistry {
        let registry = SimpleFlagRegistry::new();
        for flag in flags {
            registry.force_register(flag).expect("fresh registry");
        }
        registry
    }

    #[test]
    fn lookup_is_case_insensitive() {
        let registry = registry_with(vec![FLAG.clone()]);
        assert!(registry.get("SAMPLE").is_some());
        assert!(registry.get("sample").is_some());
        assert!(registry.get("missing").is_none());
    }

    #[test]
    fn duplicate_registration_conflicts() {
        let registry = SimpleFlagRegistry::new();
        assert!(registry.force_register(FLAG.clone()).is_ok());
        let err = registry.force_register(FLAG.clone()).unwrap_err();
        assert_eq!(err.0, "A flag already exists by the name sample");
    }

    #[test]
    fn registration_freezes_once_initialized() {
        let registry = registry_with(vec![FLAG.clone()]);
        registry.set_initialized(true);
        assert!(registry.is_initialized());
        let err = registry.register(OTHER.clone()).unwrap_err();
        assert_eq!(err.0, "New flags cannot be registered at this time");
    }

    #[test]
    fn unmarshal_converts_known_flags() {
        let registry = registry_with(vec![FLAG.clone()]);
        let raw = BTreeMap::from([("sample".to_string(), Value::Str("deny".into()))]);
        let parsed = registry.unmarshal(&raw, false);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].1, FlagValue::State(State::Deny));
    }

    #[test]
    fn unmarshal_skips_unknown_flags_without_create() {
        let registry = SimpleFlagRegistry::new();
        let raw = BTreeMap::from([("ghost".to_string(), Value::Str("x".into()))]);
        assert!(registry.unmarshal(&raw, false).is_empty());
    }

    #[test]
    fn unmarshal_creates_unknown_flags_on_request() {
        let registry = SimpleFlagRegistry::new();
        let raw = BTreeMap::from([("ghost".to_string(), Value::Str("x".into()))]);
        let parsed = registry.unmarshal(&raw, true);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].1, FlagValue::Unknown(Value::Str("x".into())));
        assert!(registry.get("ghost").is_some());
    }

    #[test]
    fn group_values_attach_to_the_parent_flag() {
        use crate::protection::flags::types::StringFlag;

        let parent: Arc<dyn Flag> = Arc::new(StringFlag::new("greet", Some(RegionGroup::Members)));
        let registry = registry_with(vec![parent.clone()]);

        let raw = BTreeMap::from([
            ("greet".to_string(), Value::Str("hi".into())),
            ("greet-group".to_string(), Value::Str("OWNERS".into())),
        ]);
        let parsed = registry.unmarshal(&raw, false);

        let names: Vec<String> = parsed.iter().map(|(f, _)| f.name().to_string()).collect();
        assert!(names.contains(&"greet".to_string()));
        assert!(names.contains(&"greet-group".to_string()));
        assert!(
            parsed
                .iter()
                .any(|(_, v)| *v == FlagValue::RegionGroup(RegionGroup::Owners))
        );
    }

    #[test]
    fn orphan_group_values_become_unknown_flags() {
        // `SimpleFlagRegistry#unmarshal` registers the placeholder under the
        // FULL `entry.getKey()`, not the stripped parent name. A regions.yml
        // carrying a leftover `someplugin-flag-group` from an uninstalled
        // plugin must keep that key, otherwise the marshaller writes it back
        // renamed on every load/save cycle.
        let registry = SimpleFlagRegistry::new();
        let raw = BTreeMap::from([("orphan-group".to_string(), Value::Str("OWNERS".into()))]);
        let parsed = registry.unmarshal(&raw, true);
        assert_eq!(parsed.len(), 1);
        // `UnknownFlag#unmarshal` is the identity, so the raw scalar survives.
        assert_eq!(parsed[0].0.name(), "orphan-group");
        assert_eq!(parsed[0].1, FlagValue::Unknown(Value::Str("OWNERS".into())));
        // Registered under the full key, which is what the marshaller looks up.
        assert!(registry.get("orphan-group").is_some());
        // The missing parent is not invented: Java reads it with `get`, so no
        // placeholder appears under the stripped name.
        assert!(registry.get("orphan").is_none());
    }

    #[test]
    fn size_reflects_registration() {
        let registry = registry_with(vec![FLAG.clone(), OTHER.clone()]);
        assert_eq!(registry.size(), 2);
    }
}
