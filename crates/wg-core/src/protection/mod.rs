//! Effective flag evaluation.
//!
//! Port of `com.sk89q.worldguard.protection`: [`FlagValueCalculator`] resolves
//! a flag against overlapping regions with differing priorities, inheritance
//! and region groups, and the `*RegionSet` types are the public query surface.

pub mod association;
pub mod flags;
pub mod managers;
pub mod regions;

use std::sync::Arc;

use crate::local_player::LocalPlayer;
use crate::protection::association::{Association, RegionAssociable};
use crate::protection::flags::builtin::{NONPLAYER_PROTECTION_DOMAINS, PASSTHROUGH};
use crate::protection::flags::flag::Flag;
use crate::protection::flags::types::MapFlag;
use crate::protection::flags::value::{FlagValue, RegionGroup, State};
use crate::protection::regions::{GLOBAL_REGION, ProtectedRegion};

/// Calculates the effective value of a flag across a set of regions.
///
/// Port of `FlagValueCalculator`. `applicable` must already be sorted by
/// descending priority (`NormativeOrders`), with the global region last.
#[derive(Clone, Debug)]
pub struct FlagValueCalculator {
    global_region: Option<Arc<ProtectedRegion>>,
    applicable: Vec<Arc<ProtectedRegion>>,
}

impl FlagValueCalculator {
    /// Create a calculator.
    ///
    /// `regions` is sorted here, by descending priority. Java makes that the caller's job —
    /// `FlagValueCalculator`'s parameter is documented as "a list of applicable regions that
    /// must be sorted according to `NormativeOrders`" — and gets it right because
    /// `RegionResultSet`'s constructor sorts in place when its `sorted` argument is false,
    /// which is what `QueryOption::COMPUTE_PARENTS` passes. Trusting the caller instead left
    /// `RegionQuery::applicable_regions`, which hands over the output of `query_contains` and
    /// that only sorts under `QueryOption::Sort`, as the only path that skipped the sort. The
    /// effect was that every flag whose `choose_value` is "first wins" — every message,
    /// `spawn`, `teleport-message`, `game-mode`, the command lists — was read from whichever
    /// overlapping region happened to come out of the chunk bucket first.
    ///
    /// The sort is deliberately *before* the global region is appended, because the global is
    /// always last in the walk and must stay there: its priority is `i32::MIN`, so letting
    /// the sort see it would put it first and hand it every flag.
    pub fn new(
        regions: Vec<Arc<ProtectedRegion>>,
        global_region: Option<Arc<ProtectedRegion>>,
    ) -> Self {
        let mut applicable = regions;
        crate::protection::regions::sort_regions(&mut applicable);
        if let Some(global) = &global_region {
            applicable.push(global.clone());
        }
        Self {
            global_region,
            applicable,
        }
    }

    /// The global region, if one was supplied.
    pub fn global_region(&self) -> Option<Arc<ProtectedRegion>> {
        self.global_region.clone()
    }

    /// The regions in walk order.
    pub fn applicable(&self) -> &[Arc<ProtectedRegion>] {
        let len = self.applicable.len() - usize::from(self.global_region.is_some());
        &self.applicable[..len]
    }

    /// The effective priority, with `__global__` forced to `i32::MIN`.
    ///
    /// Port of `getPriorityOf`.
    pub fn priority_of(region: &ProtectedRegion) -> i32 {
        if region.id() == GLOBAL_REGION {
            i32::MIN
        } else {
            region.priority()
        }
    }

    pub fn priority(&self, region: &Arc<ProtectedRegion>) -> i32 {
        Self::priority_of(region)
    }

    /// Walk a region and its ancestors for a flag value, honouring region
    /// groups.
    ///
    /// Port of `getEffectiveFlagOf`, including the two `__global__` special
    /// cases: `passthrough`, and any `StateFlag` that reports
    /// `preventsAllowOnGlobal` (that is, `build`).
    pub fn effective_flag_of(
        region: &Arc<ProtectedRegion>,
        flag: &Arc<dyn Flag>,
        subject: Option<&dyn RegionAssociable>,
    ) -> Option<FlagValue> {
        if region.id() == GLOBAL_REGION {
            if Arc::ptr_eq(flag, &PASSTHROUGH) {
                // A global region with members or owners behaves like a
                // regular region without passthrough.
                let passthrough = region.flag(&PASSTHROUGH).and_then(|v| v.as_state());
                return match passthrough {
                    Some(State::Deny) => None,
                    other if other != Some(State::Allow) && region.has_members_or_owners() => None,
                    _ => Some(FlagValue::State(State::Allow)),
                };
            } else if flag.as_state_flag().is_some() && flag.prevents_allow_on_global() {
                // `build` cannot be allowed on the global region.
                let value = region.flag(flag).and_then(|v| v.as_state());
                return match value {
                    Some(State::Allow) => None,
                    other => other.map(FlagValue::State),
                };
            }
        }

        let group_flag = flag.region_group_flag();
        let mut current_owned: Option<Arc<ProtectedRegion>> = None;

        loop {
            let node = current_owned.as_ref().unwrap_or(region);

            if let Some(value) = node.flag(flag) {
                let use_value = match &group_flag {
                    None => true,
                    Some(group_flag) => {
                        // Read the group value, defaulting to the flag's own
                        // default when unset.
                        let stored = match node.flag(group_flag) {
                            Some(value) => Some(value),
                            None => group_flag.default_value(),
                        };
                        match stored.as_ref().and_then(FlagValue::as_region_group_value) {
                            None => false,
                            Some(group) => match subject {
                                None => group_contains(group, Association::NonMember),
                                Some(subject) => {
                                    // `seen` accumulates the visited prefix lazily,
                                    // only when a flag is actually set with a group
                                    // and a subject.
                                    let mut seen: Vec<Arc<ProtectedRegion>> = Vec::new();
                                    let mut walk = Some(region.clone());
                                    while let Some(visited) = walk {
                                        let done = Arc::ptr_eq(&visited, node);
                                        walk = if done { None } else { visited.parent() };
                                        seen.push(visited);
                                    }
                                    group_contains(group, subject.association(&seen))
                                }
                            },
                        }
                    }
                };

                if use_value {
                    return Some(value);
                }
            }

            match node.parent() {
                Some(parent) => current_owned = Some(parent),
                None => break,
            }
        }

        None
    }

    /// Walk a region and its ancestors for one key of a `MapFlag`.
    ///
    /// Port of `getEffectiveMapValueOf`.
    pub fn effective_map_value_of(
        region: &Arc<ProtectedRegion>,
        map_flag: &Arc<dyn Flag>,
        key: &FlagValue,
        subject: Option<&dyn RegionAssociable>,
    ) -> Option<FlagValue> {
        let group_flag = map_flag.region_group_flag();
        let mut current_owned: Option<Arc<ProtectedRegion>> = None;

        loop {
            let node = current_owned.as_ref().unwrap_or(region);

            let value = node.flag(map_flag);
            if let Some(entries) = value.as_ref().and_then(|v| v.as_map())
                && entries.contains_key(key)
            {
                let use_value = match &group_flag {
                    None => true,
                    Some(group_flag) => {
                        let stored = match node.flag(group_flag) {
                            Some(value) => Some(value),
                            None => group_flag.default_value(),
                        };
                        match stored.as_ref().and_then(|v| v.as_region_group_value()) {
                            None => false,
                            Some(group) => match subject {
                                None => group_contains(group, Association::NonMember),
                                Some(subject) => {
                                    let mut seen: Vec<Arc<ProtectedRegion>> = Vec::new();
                                    let mut walk = Some(region.clone());
                                    while let Some(visited) = walk {
                                        let done = Arc::ptr_eq(&visited, node);
                                        walk = if done { None } else { visited.parent() };
                                        seen.push(visited);
                                    }
                                    group_contains(group, subject.association(&seen))
                                }
                            },
                        }
                    }
                };

                if use_value {
                    return entries.get(key).cloned();
                }
            }

            match node.parent() {
                Some(parent) => current_owned = Some(parent),
                None => break,
            }
        }

        None
    }

    /// The membership of `subject` across the counted regions.
    ///
    /// Port of `getMembership`. A region is "counted" unless its effective
    /// `passthrough` is `ALLOW`, or a higher-priority counted region exists.
    pub fn membership(&self, subject: &dyn RegionAssociable) -> MembershipResult {
        self.membership_with_cache(subject, &[])
    }

    fn membership_with_cache(
        &self,
        subject: &dyn RegionAssociable,
        passthrough_allows: &[Option<bool>],
    ) -> MembershipResult {
        let mut minimum_priority = i32::MIN;
        let mut result = MembershipResult::NoRegions;
        let mut ignored: Vec<Arc<ProtectedRegion>> = Vec::new();

        for (index, region) in self.applicable.iter().enumerate() {
            let priority = Self::priority_of(region);

            if priority < minimum_priority {
                break;
            }

            let passthrough_allow = match passthrough_allows.get(index).copied().flatten() {
                Some(cached) => cached,
                None => {
                    Self::effective_flag_of(region, &PASSTHROUGH, Some(subject))
                        .and_then(|v| v.as_state())
                        == Some(State::Allow)
                }
            };
            if passthrough_allow {
                continue;
            }

            if contains_identity(&ignored, region) {
                continue;
            }

            minimum_priority = priority;

            let association = subject.association(std::slice::from_ref(region));
            let member = group_contains(RegionGroup::Members, association);

            if member {
                result = MembershipResult::Success;
                add_parents(&mut ignored, region);
            } else {
                return MembershipResult::Fail;
            }
        }

        result
    }

    /// All values a flag resolves to, without collapsing them.
    ///
    /// Port of `queryAllValues(subject, flag)` (`acceptOne == false`).
    pub fn query_all_values(
        &self,
        subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
    ) -> Vec<FlagValue> {
        self.query_all_values_inner(subject, flag, false)
    }

    /// The single winning value, collapsing via the flag's own strategy.
    ///
    /// Port of `queryValue`.
    pub fn query_value(
        &self,
        subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
    ) -> Option<FlagValue> {
        let values = self.query_all_values_inner(subject, flag, true);
        flag.choose_value(&values)
    }

    fn query_all_values_inner(
        &self,
        subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
        mut accept_one: bool,
    ) -> Vec<FlagValue> {
        // The "return as soon as one is found" shortcut is unsafe for flags
        // that combine conflicts.
        if accept_one && flag.has_conflict_strategy() {
            accept_one = false;
        }

        let mut minimum_priority = i32::MIN;
        let mut considered: Vec<(Arc<ProtectedRegion>, FlagValue)> = Vec::new();
        let mut ignored_parents: Vec<Arc<ProtectedRegion>> = Vec::new();
        let cache_passthrough = subject.is_some()
            && flag.implicitly_set_with_membership()
            && flag.uses_membership_as_default();
        let mut passthrough_allows: Vec<Option<bool>> = if cache_passthrough {
            vec![None; self.applicable.len()]
        } else {
            Vec::new()
        };

        for (index, region) in self.applicable.iter().enumerate() {
            let priority = Self::priority_of(region);

            if priority < minimum_priority {
                break;
            }

            if contains_identity(&ignored_parents, region) {
                continue;
            }

            if let Some(value) = Self::effective_flag_of(region, flag, subject) {
                minimum_priority = priority;

                if accept_one {
                    return vec![value];
                }
                match considered.iter_mut().find(|(r, _)| Arc::ptr_eq(r, region)) {
                    Some(slot) => slot.1 = value,
                    None => considered.push((region.clone(), value)),
                }
            }

            add_parents(&mut ignored_parents, region);

            // `build` is implicitly set wherever `passthrough` is not ALLOW.
            if priority != minimum_priority && flag.implicitly_set_with_membership() {
                let allows = Self::effective_flag_of(region, &PASSTHROUGH, subject)
                    .and_then(|v| v.as_state())
                    == Some(State::Allow);
                if let Some(slot) = passthrough_allows.get_mut(index) {
                    *slot = Some(allows);
                }
                if !allows {
                    minimum_priority = priority;
                }
            }
        }

        if flag.uses_membership_as_default() && considered.is_empty() {
            // Java throws a `NullPointerException` here because `build`
            // declares `requiresSubject`; the caller is expected to have caught
            // that before reaching this point.
            match subject.map(|s| self.membership_with_cache(s, &passthrough_allows)) {
                Some(MembershipResult::Fail) => return Vec::new(),
                Some(MembershipResult::Success) => return vec![FlagValue::State(State::Allow)],
                Some(MembershipResult::NoRegions) | None => {}
            }
        }

        if considered.is_empty() {
            return match flag.default_value() {
                Some(default) => vec![default],
                None => Vec::new(),
            };
        }

        considered.into_iter().map(|(_, value)| value).collect()
    }

    /// The effective value for one key of a `MapFlag`.
    ///
    /// Port of `queryMapValue`.
    pub fn query_map_value(
        &self,
        subject: Option<&dyn RegionAssociable>,
        map_flag: &Arc<dyn Flag>,
        key: &FlagValue,
        fallback: Option<&Arc<dyn Flag>>,
    ) -> Option<FlagValue> {
        let value_flag = value_flag_of(map_flag)?;

        let mut considered: Vec<(Arc<ProtectedRegion>, FlagValue)> = Vec::new();
        let mut fallbacks: Vec<(Arc<ProtectedRegion>, FlagValue)> = Vec::new();
        let mut minimum_priority = i32::MIN;
        let mut ignored_parents: Vec<Arc<ProtectedRegion>> = Vec::new();

        for region in &self.applicable {
            let priority = Self::priority_of(region);

            if priority < minimum_priority {
                break;
            }

            if contains_identity(&ignored_parents, region) {
                continue;
            }

            let effective = Self::effective_map_value_of(region, map_flag, key, subject);

            if let Some(value) = effective {
                minimum_priority = priority;
                considered.push((region.clone(), value));
            } else if let Some(fallback) = fallback
                && let Some(value) = Self::effective_flag_of(region, fallback, subject)
            {
                minimum_priority = priority;
                fallbacks.push((region.clone(), value));
            }

            add_parents(&mut ignored_parents, region);
        }

        if considered.is_empty() {
            if let Some(fallback) = fallback
                && !fallbacks.is_empty()
            {
                let values: Vec<FlagValue> = fallbacks.into_iter().map(|(_, v)| v).collect();
                return fallback.choose_value(&values);
            }
            return value_flag
                .default_value()
                .or_else(|| fallback.and_then(|f| f.default_value()));
        }

        let values: Vec<FlagValue> = considered.into_iter().map(|(_, v)| v).collect();
        value_flag.choose_value(&values)
    }
}

/// The outcome of [`FlagValueCalculator::membership`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MembershipResult {
    /// No regions, or only regions with `passthrough` enabled.
    NoRegions,
    /// The subject is not a member of every counted region.
    Fail,
    /// The subject is a member of every counted region.
    Success,
}

/// Add every ancestor of `region` to `ignored`, as `addParents` does.
fn add_parents(ignored: &mut Vec<Arc<ProtectedRegion>>, region: &Arc<ProtectedRegion>) {
    let mut parent = region.parent();
    while let Some(current) = parent {
        ignored.push(current.clone());
        parent = current.parent();
    }
}

/// Java's `HashSet<ProtectedRegion>` uses identity equality, so membership is
/// pointer identity.
fn contains_identity(list: &[Arc<ProtectedRegion>], region: &Arc<ProtectedRegion>) -> bool {
    list.iter().any(|candidate| Arc::ptr_eq(candidate, region))
}

/// `RegionGroup#contains(Association)`.
///
/// `MEMBERS` covers owners and members; `ALL` covers everything; the negative
/// groups cover everything else. An unset group is never applicable.
fn group_contains(group: RegionGroup, association: Association) -> bool {
    match group {
        RegionGroup::Members => matches!(association, Association::Owner | Association::Member),
        RegionGroup::Owners => association == Association::Owner,
        RegionGroup::NonMembers => association == Association::NonMember,
        RegionGroup::NonOwners => association != Association::Owner,
        RegionGroup::All => true,
        RegionGroup::None => false,
    }
}

/// Recover the `MapFlag` handle from an erased flag so the value sub-flag's own
/// `chooseValue`/`getDefault` can be used.
fn value_flag_of(map_flag: &Arc<dyn Flag>) -> Option<Arc<dyn Flag>> {
    map_flag.map_value_flag()
}

impl FlagValue {
    /// Narrow to a region group, for the group-flag read paths.
    pub(crate) fn as_region_group_value(&self) -> Option<RegionGroup> {
        match self {
            FlagValue::RegionGroup(group) => Some(*group),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Region sets
// ---------------------------------------------------------------------------

/// The public query surface over a set of applicable regions.
///
/// Port of `ApplicableRegionSet` plus `AbstractRegionSet`.
pub trait ApplicableRegionSet: Send + Sync {
    /// Whether this is a synthetic set rather than a real region list.
    fn is_virtual(&self) -> bool;

    /// The regions in the set.
    fn regions(&self) -> Vec<Arc<ProtectedRegion>>;

    /// How many regions are in the set.
    fn size(&self) -> usize;

    /// Every value the flag resolves to.
    fn query_all_values(
        &self,
        subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
    ) -> Vec<FlagValue>;

    /// The single winning value.
    fn query_value(
        &self,
        subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
    ) -> Option<FlagValue>;

    /// One key of a map flag.
    fn query_map_value(
        &self,
        subject: Option<&dyn RegionAssociable>,
        map_flag: &Arc<dyn Flag>,
        key: &FlagValue,
        fallback: Option<&Arc<dyn Flag>>,
    ) -> Option<FlagValue>;

    /// The combined state of several state flags.
    fn query_state(
        &self,
        subject: Option<&dyn RegionAssociable>,
        flags: &[Arc<dyn Flag>],
    ) -> Option<State> {
        let mut value: Option<State> = None;
        for flag in flags {
            value = State::combine(&[
                value,
                self.query_value(subject, flag).and_then(|v| v.as_state()),
            ]);
            if value == Some(State::Deny) {
                break;
            }
        }
        value
    }

    /// Whether the combined state allows the action.
    fn test_state(&self, subject: Option<&dyn RegionAssociable>, flags: &[Arc<dyn Flag>]) -> bool {
        State::test(&[self.query_state(subject, flags)])
    }

    /// Whether the player owns every region in the set.
    fn is_owner_of_all(&self, player: &dyn LocalPlayer) -> bool;

    /// Whether the player is a member of every region in the set.
    fn is_member_of_all(&self, player: &dyn LocalPlayer) -> bool;
}

/// A concrete set of regions, backed by [`FlagValueCalculator`].
///
/// Port of `RegionResultSet`.
#[derive(Clone, Debug)]
pub struct RegionResultSet {
    calculator: FlagValueCalculator,
}

impl RegionResultSet {
    /// Build from an already-sorted list, as
    /// `RegionResultSet(List, ProtectedRegion, boolean sorted)` does.
    pub fn from_sorted_list(
        regions: Vec<Arc<ProtectedRegion>>,
        global_region: Option<Arc<ProtectedRegion>>,
    ) -> Self {
        Self {
            calculator: FlagValueCalculator::new(regions, global_region),
        }
    }

    /// Build, sorting by descending priority first.
    pub fn new(
        regions: Vec<Arc<ProtectedRegion>>,
        global_region: Option<Arc<ProtectedRegion>>,
    ) -> Self {
        Self::from_sorted_list(regions, global_region)
    }

    /// The underlying calculator, for callers that need the walk.
    pub fn calculator(&self) -> &FlagValueCalculator {
        &self.calculator
    }
}

impl ApplicableRegionSet for RegionResultSet {
    fn is_virtual(&self) -> bool {
        false
    }

    fn regions(&self) -> Vec<Arc<ProtectedRegion>> {
        self.calculator.applicable().to_vec()
    }

    fn size(&self) -> usize {
        self.calculator.applicable().len()
    }

    fn query_all_values(
        &self,
        subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
    ) -> Vec<FlagValue> {
        self.calculator.query_all_values(subject, flag)
    }

    fn query_value(
        &self,
        subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
    ) -> Option<FlagValue> {
        self.calculator.query_value(subject, flag)
    }

    fn query_map_value(
        &self,
        subject: Option<&dyn RegionAssociable>,
        map_flag: &Arc<dyn Flag>,
        key: &FlagValue,
        fallback: Option<&Arc<dyn Flag>>,
    ) -> Option<FlagValue> {
        self.calculator
            .query_map_value(subject, map_flag, key, fallback)
    }

    fn is_owner_of_all(&self, player: &dyn LocalPlayer) -> bool {
        self.calculator
            .applicable()
            .iter()
            .all(|region| region.is_owner(player))
    }

    fn is_member_of_all(&self, player: &dyn LocalPlayer) -> bool {
        self.calculator
            .applicable()
            .iter()
            .all(|region| region.is_member(player))
    }
}

/// The set returned when a world has region support switched off.
///
/// Port of `PermissiveRegionSet`: everything is allowed except building, which
/// is denied so that the build checks still run.
#[derive(Clone, Copy, Debug)]
pub struct PermissiveRegionSet;

impl PermissiveRegionSet {
    /// The singleton instance.
    pub const fn instance() -> Self {
        Self
    }
}

impl ApplicableRegionSet for PermissiveRegionSet {
    fn is_virtual(&self) -> bool {
        true
    }

    fn regions(&self) -> Vec<Arc<ProtectedRegion>> {
        Vec::new()
    }

    fn size(&self) -> usize {
        0
    }

    fn query_all_values(
        &self,
        _subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
    ) -> Vec<FlagValue> {
        if Arc::ptr_eq(flag, &crate::protection::flags::builtin::BUILD) {
            return vec![FlagValue::State(State::Deny)];
        }
        flag.default_value().into_iter().collect()
    }

    fn query_value(
        &self,
        _subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
    ) -> Option<FlagValue> {
        if Arc::ptr_eq(flag, &crate::protection::flags::builtin::BUILD) {
            return Some(FlagValue::State(State::Deny));
        }
        flag.default_value()
    }

    fn query_map_value(
        &self,
        _subject: Option<&dyn RegionAssociable>,
        map_flag: &Arc<dyn Flag>,
        _key: &FlagValue,
        fallback: Option<&Arc<dyn Flag>>,
    ) -> Option<FlagValue> {
        match map_flag.default_value() {
            Some(default) => default
                .as_map()
                .and_then(|map| map.get(&FlagValue::String(String::new())).cloned()),
            None => fallback.and_then(|f| f.default_value()),
        }
    }

    fn is_owner_of_all(&self, _player: &dyn LocalPlayer) -> bool {
        true
    }

    fn is_member_of_all(&self, _player: &dyn LocalPlayer) -> bool {
        true
    }
}

/// The set returned when a world's region data failed to load.
///
/// Port of `FailedLoadRegionSet`: the whole world is protected as a
/// precaution and a deny message explains why.
#[derive(Clone, Copy, Debug)]
pub struct FailedLoadRegionSet;

impl FailedLoadRegionSet {
    /// The singleton instance.
    pub const fn instance() -> Self {
        Self
    }

    /// The message shown for every denied action.
    pub const DENY_MESSAGE: &'static str = "Region data for WorldGuard failed to load for this world, so everything has been \
         protected as a precaution. Please inform a server administrator.";
}

impl ApplicableRegionSet for FailedLoadRegionSet {
    fn is_virtual(&self) -> bool {
        true
    }

    fn regions(&self) -> Vec<Arc<ProtectedRegion>> {
        Vec::new()
    }

    fn size(&self) -> usize {
        0
    }

    fn query_all_values(
        &self,
        _subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
    ) -> Vec<FlagValue> {
        if flag.as_state_flag().is_some() {
            return vec![FlagValue::State(State::Deny)];
        }
        if Arc::ptr_eq(flag, &crate::protection::flags::builtin::DENY_MESSAGE) {
            return vec![FlagValue::String(Self::DENY_MESSAGE.to_string())];
        }
        flag.default_value().into_iter().collect()
    }

    fn query_value(
        &self,
        _subject: Option<&dyn RegionAssociable>,
        flag: &Arc<dyn Flag>,
    ) -> Option<FlagValue> {
        if flag.as_state_flag().is_some() {
            return Some(FlagValue::State(State::Deny));
        }
        if Arc::ptr_eq(flag, &crate::protection::flags::builtin::DENY_MESSAGE) {
            return Some(FlagValue::String(Self::DENY_MESSAGE.to_string()));
        }
        flag.default_value()
    }

    fn query_map_value(
        &self,
        _subject: Option<&dyn RegionAssociable>,
        map_flag: &Arc<dyn Flag>,
        _key: &FlagValue,
        fallback: Option<&Arc<dyn Flag>>,
    ) -> Option<FlagValue> {
        self.query_value(None, map_flag)
            .or_else(|| fallback.and_then(|f| f.default_value()))
    }

    fn is_owner_of_all(&self, _player: &dyn LocalPlayer) -> bool {
        false
    }

    fn is_member_of_all(&self, _player: &dyn LocalPlayer) -> bool {
        false
    }
}

/// Build the `nonplayer-protection-domains` lookup helper used by
/// [`crate::protection::association::RegionOverlapAssociation`].
pub fn nonplayer_protection_domains() -> Arc<dyn Flag> {
    NONPLAYER_PROTECTION_DOMAINS.clone()
}

/// A `MapFlag` handle, for callers that need the typed API.
pub type MapFlagHandle = Arc<MapFlag>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protection::association::{PlayerSubject, subject};
    use crate::protection::flags::builtin::{
        BLOCK_BREAK, BUILD, ENTRY, EXIT, PASSTHROUGH, PVP, SPAWN_LOC,
    };
    use crate::protection::flags::value::State;
    use crate::protection::regions::ProtectedRegion;
    use crate::util::vector::BlockVector2;
    use crate::util::vector::BlockVector3;

    struct TestPlayer {
        name: String,
        id: uuid::Uuid,
    }

    impl std::fmt::Debug for TestPlayer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.name)
        }
    }

    impl TestPlayer {
        fn new(name: &str) -> Self {
            Self {
                name: name.to_string(),
                id: uuid::Uuid::from_u128(1),
            }
        }
    }

    impl LocalPlayer for TestPlayer {
        fn name(&self) -> String {
            self.name.clone()
        }
        fn unique_id(&self) -> uuid::Uuid {
            self.id
        }
        fn world_name(&self) -> String {
            "world".into()
        }
        fn location(&self) -> crate::util::locations::Location {
            crate::util::locations::Location::new("world", 0.0, 0.0, 0.0)
        }
        fn has_permission(&self, _p: &str) -> bool {
            false
        }
        fn has_group(&self, _g: &str) -> bool {
            false
        }
        fn kick(&self, _m: &str) {}
        fn ban(&self, _m: &str) {}
        fn health(&self) -> f64 {
            20.0
        }
        fn set_health(&self, _h: f64) {}
        fn max_health(&self) -> f64 {
            20.0
        }
        fn food_level(&self) -> i32 {
            20
        }
        fn set_food_level(&self, _l: i32) {}
        fn saturation(&self) -> f64 {
            5.0
        }
        fn set_saturation(&self, _s: f64) {}
        fn exhaustion(&self) -> f64 {
            0.0
        }
        fn set_exhaustion(&self, _e: f64) {}
        fn game_mode(&self) -> crate::local_player::GameMode {
            crate::local_player::GameMode::Survival
        }
        fn set_game_mode(&self, _m: crate::local_player::GameMode) {}
        fn fire_ticks(&self) -> i32 {
            0
        }
        fn set_fire_ticks(&self, _t: i32) {}
        fn reset_fall_distance(&self) {}
        fn player_weather(&self) -> crate::local_player::WeatherType {
            crate::local_player::WeatherType::Clear
        }
        fn set_player_weather(&self, _w: crate::local_player::WeatherType) {}
        fn reset_player_weather(&self) {}
        fn is_player_time_relative(&self) -> bool {
            false
        }
        fn player_time_offset(&self) -> i64 {
            0
        }
        fn set_player_time(&self, _t: i64, _r: bool) {}
        fn reset_player_time(&self) {}
        fn teleport(
            &self,
            _l: &crate::util::locations::Location,
            _s: Option<&str>,
            _f: Option<&str>,
        ) {
        }
        fn print_raw(&self, _m: &str) {}
        fn print_component(&self, _c: &crate::text::TextComponent) {}
        fn print_debug(&self, _m: &str) {}
        fn print_info(&self, _m: &str) {}
        fn print_warning(&self, _m: &str) {}
        fn print_error(&self, _m: &str) {}
        fn send_title(&self, _t: &str, _s: Option<&str>) {}
    }

    fn cube(id: &str) -> Arc<ProtectedRegion> {
        ProtectedRegion::cuboid(
            id,
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        )
        .unwrap()
    }

    fn calculator(regions: Vec<Arc<ProtectedRegion>>) -> FlagValueCalculator {
        FlagValueCalculator::new(regions, None)
    }

    #[test]
    fn effective_flag_walks_parents() {
        let parent = cube("parent");
        parent.set_flag(&PVP, Some(FlagValue::State(State::Deny)));
        let child = cube("child");
        child.set_parent(Some(&parent)).unwrap();

        let calc = calculator(vec![child.clone()]);
        assert_eq!(
            calc.query_value(None, &PVP),
            Some(FlagValue::State(State::Deny))
        );
    }

    #[test]
    fn child_value_overrides_parent() {
        let parent = cube("parent");
        parent.set_flag(&PVP, Some(FlagValue::State(State::Deny)));
        let child = cube("child");
        child.set_parent(Some(&parent)).unwrap();
        child.set_flag(&PVP, Some(FlagValue::State(State::Allow)));

        let calc = calculator(vec![child]);
        assert_eq!(
            calc.query_value(None, &PVP),
            Some(FlagValue::State(State::Allow))
        );
    }

    #[test]
    fn equal_priority_child_precedes_parent_for_both_values() {
        for (parent_value, child_value) in
            [(State::Deny, State::Allow), (State::Allow, State::Deny)]
        {
            let parent = cube("aaa");
            let child = cube("zzz");
            child.set_parent(Some(&parent)).unwrap();
            parent.set_flag(&PVP, Some(FlagValue::State(parent_value)));
            child.set_flag(&PVP, Some(FlagValue::State(child_value)));
            for regions in [
                vec![parent.clone(), child.clone()],
                vec![child.clone(), parent.clone()],
            ] {
                assert_eq!(
                    calculator(regions).query_value(None, &PVP),
                    Some(FlagValue::State(child_value))
                );
            }
        }
    }

    #[test]
    fn global_is_fallback_not_public_region() {
        let global = ProtectedRegion::global("__global__").unwrap();
        global.set_flag(&PVP, Some(FlagValue::State(State::Deny)));
        let set = RegionResultSet::new(vec![], Some(global));
        assert_eq!(set.size(), 0);
        assert!(set.regions().is_empty());
        assert!(set.is_owner_of_all(&TestPlayer::new("alex")));
        assert_eq!(
            set.query_value(None, &PVP),
            Some(FlagValue::State(State::Deny))
        );
    }

    #[test]
    fn unset_flag_falls_back_to_its_default() {
        // `pvp` defaults to unset, so nothing resolves.
        let calc = calculator(vec![cube("r")]);
        assert_eq!(calc.query_value(None, &PVP), None);
        // `item-pickup` defaults to ALLOW.
        let pickup = crate::protection::flags::builtin::ITEM_PICKUP.clone();
        assert_eq!(
            calc.query_value(None, &pickup),
            Some(FlagValue::State(State::Allow))
        );
    }

    #[test]
    fn higher_priority_region_wins() {
        let high = cube("high");
        high.set_priority(10);
        high.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Allow)));
        let low = cube("low");
        low.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Deny)));

        // Must be sorted descending, which `RegionResultSet::new` does.
        let calc = calculator(vec![high, low]);
        assert_eq!(
            calc.query_value(None, &BLOCK_BREAK),
            Some(FlagValue::State(State::Allow))
        );
    }

    #[test]
    fn equal_priority_regions_are_combined_with_deny_winning() {
        let a = cube("a");
        a.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Allow)));
        let b = cube("b");
        b.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Deny)));

        let calc = calculator(vec![a, b]);
        assert_eq!(
            calc.query_value(None, &BLOCK_BREAK),
            Some(FlagValue::State(State::Deny))
        );
    }

    #[test]
    fn lower_priority_regions_are_skipped_after_a_hit() {
        let high = cube("high");
        high.set_priority(5);
        high.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Allow)));
        let low = cube("low");
        low.set_priority(1);
        low.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Deny)));

        let calc = calculator(vec![high, low]);
        assert_eq!(
            calc.query_value(None, &BLOCK_BREAK),
            Some(FlagValue::State(State::Allow))
        );
    }

    #[test]
    fn passthrough_suppresses_only_via_builds_membership_fallback() {
        // `queryAllValues` never reads PASSTHROUGH: the priority floor is
        // raised only by a region that actually holds a value, so a
        // lower-priority region still contributes its own.
        let pass = cube("pass");
        pass.set_priority(10);
        pass.set_flag(&PASSTHROUGH, Some(FlagValue::State(State::Allow)));
        let protected = cube("protected");
        protected.set_priority(1);
        protected.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Deny)));

        let calc = calculator(vec![pass.clone(), protected.clone()]);
        assert_eq!(
            calc.query_value(None, &BLOCK_BREAK),
            Some(FlagValue::State(State::Deny))
        );

        // In `getMembership` a passthrough region *is* skipped, so whether
        // the result is NO_REGIONS or FAIL depends only on what is left.
        let member_region = protected.clone();
        member_region.update_members(|d| {
            d.add_player_name("steve");
        });
        let member = TestPlayer::new("steve");
        assert_eq!(
            calc.membership(&subject(&member)),
            MembershipResult::Success
        );

        // With only the passthrough region left there is nothing to count.
        let calc = calculator(vec![pass]);
        assert_eq!(
            calc.membership(&subject(&member)),
            MembershipResult::NoRegions
        );
    }

    #[test]
    fn global_region_build_allow_is_discarded() {
        let global = ProtectedRegion::global("__global__").unwrap();
        global.set_flag(&BUILD, Some(FlagValue::State(State::Allow)));
        // `build` on the global region reads back as unset.
        assert_eq!(
            FlagValueCalculator::effective_flag_of(&global, &BUILD, None),
            None
        );

        global.set_flag(&BUILD, Some(FlagValue::State(State::Deny)));
        assert_eq!(
            FlagValueCalculator::effective_flag_of(&global, &BUILD, None),
            Some(FlagValue::State(State::Deny))
        );
    }

    #[test]
    fn global_region_passthrough_needs_no_membership() {
        let global = ProtectedRegion::global("__global__").unwrap();
        // No members: passthrough resolves to ALLOW.
        assert_eq!(
            FlagValueCalculator::effective_flag_of(&global, &PASSTHROUGH, None),
            Some(FlagValue::State(State::Allow))
        );

        // With members, it resolves to nothing unless explicitly allowed.
        global.update_owners(|d| {
            d.add_player_name("steve");
        });
        assert_eq!(
            FlagValueCalculator::effective_flag_of(&global, &PASSTHROUGH, None),
            None
        );
        global.set_flag(&PASSTHROUGH, Some(FlagValue::State(State::Allow)));
        assert_eq!(
            FlagValueCalculator::effective_flag_of(&global, &PASSTHROUGH, None),
            Some(FlagValue::State(State::Allow))
        );
    }

    #[test]
    fn build_uses_membership_as_default() {
        let member_region = cube("member_region");
        member_region.update_members(|d| {
            d.add_player_name("steve");
        });

        let calc = calculator(vec![member_region]);
        let member = TestPlayer::new("steve");
        let player = subject(&member);
        assert_eq!(
            calc.query_value(Some(&player), &BUILD),
            Some(FlagValue::State(State::Allow))
        );

        let stranger = TestPlayer::new("alex");
        let outsider = subject(&stranger);
        assert_eq!(calc.query_value(Some(&outsider), &BUILD), None);
    }

    #[test]
    fn membership_reports_fail_for_a_non_member() {
        let region = cube("region");
        region.update_members(|d| {
            d.add_player_name("steve");
        });
        let calc = calculator(vec![region]);
        assert_eq!(
            calc.membership(&subject(&TestPlayer::new("steve"))),
            MembershipResult::Success
        );
        assert_eq!(
            calc.membership(&subject(&TestPlayer::new("alex"))),
            MembershipResult::Fail
        );
    }

    #[test]
    fn membership_ignores_passthrough_regions() {
        let pass = cube("pass");
        pass.set_flag(&PASSTHROUGH, Some(FlagValue::State(State::Allow)));
        let calc = calculator(vec![pass]);
        assert_eq!(
            calc.membership(&subject(&TestPlayer::new("alex"))),
            MembershipResult::NoRegions
        );
    }

    #[test]
    fn region_group_gates_the_value() {
        // `spawn` defaults to MEMBERS, so a non-member gets nothing.
        let region = ProtectedRegion::polygonal(
            "region",
            vec![
                BlockVector2::new(0, 0),
                BlockVector2::new(5, 0),
                BlockVector2::new(5, 5),
            ],
            0,
            10,
        )
        .unwrap();
        let spawn = crate::util::locations::Location::new("world", 1.0, 1.0, 1.0);
        region.set_flag(&SPAWN_LOC, Some(FlagValue::Location(spawn.clone())));
        region.update_members(|d| {
            d.add_player_name("steve");
        });

        let calc = calculator(vec![region.clone()]);
        assert_eq!(
            calc.query_value(Some(&subject(&TestPlayer::new("steve"))), &SPAWN_LOC),
            Some(FlagValue::Location(spawn.clone()))
        );
        assert_eq!(
            calc.query_value(Some(&subject(&TestPlayer::new("alex"))), &SPAWN_LOC),
            None
        );
    }

    #[test]
    fn query_state_combines_and_short_circuits_on_deny() {
        let region = cube("region");
        region.set_flag(&ENTRY, Some(FlagValue::State(State::Allow)));
        region.set_flag(&EXIT, Some(FlagValue::State(State::Deny)));

        let calc = calculator(vec![region]);
        assert_eq!(
            calc.query_value(None, &ENTRY),
            Some(FlagValue::State(State::Allow))
        );
        assert_eq!(
            calc.query_value(None, &EXIT),
            Some(FlagValue::State(State::Deny))
        );
    }

    #[test]
    fn permissive_set_denies_build_but_allows_the_rest() {
        let set = PermissiveRegionSet::instance();
        assert!(set.is_virtual());
        assert_eq!(set.size(), 0);
        assert_eq!(
            set.query_value(None, &BUILD),
            Some(FlagValue::State(State::Deny))
        );
        let pickup = crate::protection::flags::builtin::ITEM_PICKUP.clone();
        assert_eq!(
            set.query_value(None, &pickup),
            Some(FlagValue::State(State::Allow))
        );
        assert_eq!(set.query_value(None, &PVP), None);
    }

    #[test]
    fn failed_load_set_denies_everything_with_a_message() {
        let set = FailedLoadRegionSet::instance();
        assert_eq!(
            set.query_value(None, &BUILD),
            Some(FlagValue::State(State::Deny))
        );
        assert_eq!(
            set.query_value(None, &crate::protection::flags::builtin::DENY_MESSAGE),
            Some(FlagValue::String(
                FailedLoadRegionSet::DENY_MESSAGE.to_string()
            ))
        );
        assert!(!set.is_owner_of_all(&TestPlayer::new("steve")));
    }

    #[test]
    fn region_result_set_sorts_by_priority() {
        let low = cube("zzz");
        let high = cube("aaa");
        high.set_priority(10);

        let set = RegionResultSet::new(vec![low.clone(), high.clone()], None);
        let ids: Vec<String> = set.regions().iter().map(|r| r.id().to_string()).collect();
        assert_eq!(ids, vec!["aaa".to_string(), "zzz".to_string()]);
        assert!(!set.is_virtual());
        assert_eq!(set.size(), 2);
    }

    #[test]
    fn owners_and_members_are_reported_across_the_set() {
        let owned = cube("owned");
        owned.update_owners(|d| {
            d.add_player_name("steve");
        });
        let joined = cube("joined");
        joined.update_members(|d| {
            d.add_player_name("steve");
        });

        let set = RegionResultSet::new(vec![owned, joined], None);
        assert!(!set.is_owner_of_all(&TestPlayer::new("steve")));
        assert!(set.is_member_of_all(&TestPlayer::new("steve")));
    }

    #[test]
    fn test_state_uses_the_combined_result() {
        let region = cube("region");
        region.set_flag(&BLOCK_BREAK, Some(FlagValue::State(State::Deny)));
        let set = RegionResultSet::new(vec![region], None);
        assert!(!set.test_state(None, std::slice::from_ref(&*BLOCK_BREAK)));
        assert!(set.test_state(
            None,
            std::slice::from_ref(&*crate::protection::flags::builtin::ITEM_PICKUP)
        ));
    }

    #[test]
    fn unused_import_guard() {
        // `MapFlagHandle` is re-exported for the command layer; the type is
        // what matters, not an instance of it.
        let _: Option<MapFlagHandle> = None;
        let _: Option<PlayerSubject<'_>> = None;
    }
}
