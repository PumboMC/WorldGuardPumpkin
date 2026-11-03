//! Region association, ported from
//! `com.sk89q.worldguard.protection.association`.
//!
//! An *association* answers "what is this actor's relationship to these
//! regions?". Flags use it to decide whether a region group applies.

use std::sync::Arc;

use crate::local_player::LocalPlayer;
use crate::protection::regions::ProtectedRegion;

/// How an actor relates to a region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Association {
    Owner,
    Member,
    NonMember,
}

impl Association {
    pub fn name(&self) -> &'static str {
        match self {
            Association::Owner => "OWNER",
            Association::Member => "MEMBER",
            Association::NonMember => "NON_MEMBER",
        }
    }
}

/// Something whose association with a set of regions can be determined.
///
/// Port of `RegionAssociable`. Java uses this as the `subject` parameter of
/// every flag query.
pub trait RegionAssociable {
    /// The strongest association across `regions`.
    ///
    /// The order is owner, then member, then non-member, matching
    /// `LocalPlayer.getAssociation`.
    fn association(&self, regions: &[Arc<ProtectedRegion>]) -> Association;
}

/// Adapts a player handle to [`RegionAssociable`].
///
/// Java's `LocalPlayer` *is* a `RegionAssociable`, but Rust will not coerce a
/// `&dyn LocalPlayer` into a `&dyn RegionAssociable` (trait-object upcasting is
/// unstable), so the delegation is made explicit here.
#[derive(Clone, Copy, Debug)]
pub struct PlayerSubject<'a>(pub &'a dyn LocalPlayer);

impl LocalPlayer for PlayerSubject<'_> {
    fn name(&self) -> String {
        self.0.name()
    }
    fn unique_id(&self) -> uuid::Uuid {
        self.0.unique_id()
    }
    fn world_name(&self) -> String {
        self.0.world_name()
    }
    fn location(&self) -> crate::util::locations::Location {
        self.0.location()
    }
    fn has_permission(&self, permission: &str) -> bool {
        self.0.has_permission(permission)
    }
    fn has_group(&self, group: &str) -> bool {
        self.0.has_group(group)
    }
    fn kick(&self, message: &str) {
        self.0.kick(message)
    }
    fn ban(&self, message: &str) {
        self.0.ban(message)
    }
    fn health(&self) -> f64 {
        self.0.health()
    }
    fn set_health(&self, health: f64) {
        self.0.set_health(health)
    }
    fn max_health(&self) -> f64 {
        self.0.max_health()
    }
    fn food_level(&self) -> i32 {
        self.0.food_level()
    }
    fn set_food_level(&self, level: i32) {
        self.0.set_food_level(level)
    }
    fn saturation(&self) -> f64 {
        self.0.saturation()
    }
    fn set_saturation(&self, saturation: f64) {
        self.0.set_saturation(saturation)
    }
    fn exhaustion(&self) -> f64 {
        self.0.exhaustion()
    }
    fn set_exhaustion(&self, exhaustion: f64) {
        self.0.set_exhaustion(exhaustion)
    }
    fn game_mode(&self) -> crate::local_player::GameMode {
        self.0.game_mode()
    }
    fn set_game_mode(&self, mode: crate::local_player::GameMode) {
        self.0.set_game_mode(mode)
    }
    fn fire_ticks(&self) -> i32 {
        self.0.fire_ticks()
    }
    fn set_fire_ticks(&self, ticks: i32) {
        self.0.set_fire_ticks(ticks)
    }
    fn reset_fall_distance(&self) {
        self.0.reset_fall_distance()
    }
    fn player_weather(&self) -> crate::local_player::WeatherType {
        self.0.player_weather()
    }
    fn set_player_weather(&self, weather: crate::local_player::WeatherType) {
        self.0.set_player_weather(weather)
    }
    fn reset_player_weather(&self) {
        self.0.reset_player_weather()
    }
    fn is_player_time_relative(&self) -> bool {
        self.0.is_player_time_relative()
    }
    fn player_time_offset(&self) -> i64 {
        self.0.player_time_offset()
    }
    fn set_player_time(&self, time: i64, relative: bool) {
        self.0.set_player_time(time, relative)
    }
    fn reset_player_time(&self) {
        self.0.reset_player_time()
    }
    fn teleport(
        &self,
        location: &crate::util::locations::Location,
        success: Option<&str>,
        fail: Option<&str>,
    ) {
        self.0.teleport(location, success, fail)
    }
    fn is_npc(&self) -> bool {
        self.0.is_npc()
    }
    fn print_raw(&self, message: &str) {
        self.0.print_raw(message)
    }
    fn print_component(&self, component: &crate::text::TextComponent) {
        self.0.print_component(component)
    }
    fn print_debug(&self, message: &str) {
        self.0.print_debug(message)
    }
    fn print_info(&self, message: &str) {
        self.0.print_info(message)
    }
    fn print_warning(&self, message: &str) {
        self.0.print_warning(message)
    }
    fn print_error(&self, message: &str) {
        self.0.print_error(message)
    }
    fn send_title(&self, title: &str, subtitle: Option<&str>) {
        self.0.send_title(title, subtitle)
    }
}

impl RegionAssociable for PlayerSubject<'_> {
    fn association(&self, regions: &[Arc<ProtectedRegion>]) -> Association {
        association_for_player(self.0, regions)
    }
}

/// Build a subject from a player handle.
pub fn subject(player: &dyn LocalPlayer) -> PlayerSubject<'_> {
    PlayerSubject(player)
}

/// The default `LocalPlayer#getAssociation` implementation.
///
/// Owners win over members, so a player who owns one of several regions is
/// treated as an owner for the whole set.
pub fn association_for_player(
    player: &dyn LocalPlayer,
    regions: &[Arc<ProtectedRegion>],
) -> Association {
    let mut member = false;
    for region in regions {
        if region.is_owner(player) {
            return Association::Owner;
        } else if !member && region.is_member(player) {
            member = true;
        }
    }
    if member {
        Association::Member
    } else {
        Association::NonMember
    }
}

/// The default `LocalPlayer#getAssociation` implementation, by name.
///
/// Deprecated in Java in favour of the UUID-aware variant, retained for the
/// name-based command paths.
pub fn association_for_player_name(name: &str, regions: &[Arc<ProtectedRegion>]) -> Association {
    let mut member = false;
    for region in regions {
        if region.is_owner_name(name) {
            return Association::Owner;
        } else if !member && region.is_member_name(name) {
            member = true;
        }
    }
    if member {
        Association::Member
    } else {
        Association::NonMember
    }
}

/// An associable with a fixed association.
///
/// Port of `Associables.constant(Association)`; used for non-player causes,
/// which are treated as non-members everywhere.
#[derive(Clone, Copy, Debug)]
pub struct ConstantAssociable {
    association: Association,
}

impl ConstantAssociable {
    pub fn new(association: Association) -> Self {
        Self { association }
    }

    pub fn non_member() -> Self {
        Self::new(Association::NonMember)
    }
}

impl RegionAssociable for ConstantAssociable {
    fn association(&self, _regions: &[Arc<ProtectedRegion>]) -> Association {
        self.association
    }
}

/// An associable resolved from the regions a location overlaps.
///
/// Port of `AbstractRegionOverlapAssociation` and
/// `DelayedRegionOverlapAssociation`. Used for entity and block causes, where
/// the actor has no player identity: the "source" is simply the set of regions
/// the cause's position lies in, and every such region counts as owned.
#[derive(Clone, Debug)]
pub struct RegionOverlapAssociation {
    /// The regions the cause's position lies in.
    source: Arc<Vec<Arc<ProtectedRegion>>>,
    /// `true` when only the highest-priority source region grants ownership
    /// (`protection.use-max-priority-association`).
    use_max_priority: bool,
    /// The highest source priority, and the regions achieving it.
    ///
    /// Computed by [`Self::calc_max_priority`]; Java seeds `best` at `0`, so a
    /// set whose regions all have priority `<= 0` still matches at `0`.
    max_priority: i32,
    max_priority_regions: Arc<Vec<Arc<ProtectedRegion>>>,
    /// The cause's domains, matched against `nonplayer-protection-domains`.
    domain_store: Option<Arc<Vec<String>>>,
}

impl RegionOverlapAssociation {
    /// Build an association from a pre-computed set of overlapping regions.
    pub fn new(source: Vec<Arc<ProtectedRegion>>, use_max_priority: bool) -> Self {
        let mut association = Self {
            source: Arc::new(source),
            use_max_priority,
            max_priority: 0,
            max_priority_regions: Arc::new(Vec::new()),
            domain_store: None,
        };
        association.calc_max_priority();
        association
    }

    /// Port of `AbstractRegionOverlapAssociation#calcMaxPriority`.
    fn calc_max_priority(&mut self) {
        let mut best = 0;
        let mut best_regions = Vec::new();
        for region in self.source.iter() {
            let priority = region.priority();
            if priority > best {
                best = priority;
                best_regions.clear();
                best_regions.push(region.clone());
            } else if priority == best {
                best_regions.push(region.clone());
            }
        }
        self.max_priority = best;
        self.max_priority_regions = Arc::new(best_regions);
    }

    /// The regions the cause lies in.
    pub fn source(&self) -> &[Arc<ProtectedRegion>] {
        &self.source
    }

    /// Whether `region` is in the source set, by identity.
    fn source_contains(&self, region: &Arc<ProtectedRegion>) -> bool {
        self.source.iter().any(|r| Arc::ptr_eq(r, region))
    }

    /// Whether any of `region`'s non-player protection domains intersects
    /// `domains`.
    ///
    /// Port of `AbstractRegionOverlapAssociation#checkNonplayerProtectionDomains`.
    /// Returns `false` for an empty candidate or domain set, matching Java.
    fn check_nonplayer_protection_domains(
        source: &[Arc<ProtectedRegion>],
        regions: &[Arc<ProtectedRegion>],
        domains: &[String],
        subject: &dyn RegionAssociable,
    ) -> bool {
        if source.is_empty() || domains.is_empty() {
            return false;
        }
        for region in regions {
            let region_domains = crate::protection::FlagValueCalculator::effective_flag_of(
                region,
                &crate::protection::flags::builtin::NONPLAYER_PROTECTION_DOMAINS,
                Some(subject),
            );
            let Some(set) = region_domains.as_ref().and_then(|v| v.as_set()) else {
                continue;
            };
            if set.is_empty() {
                continue;
            }
            // `Collections.disjoint(regionDomains, domains) == false`
            let overlaps = set.iter().any(|item| match item.as_str() {
                Some(name) => domains.iter().any(|d| d == name),
                None => false,
            });
            if overlaps {
                return true;
            }
        }
        false
    }
}

impl RegionAssociable for RegionOverlapAssociation {
    /// Port of `AbstractRegionOverlapAssociation#getAssociation`.
    ///
    /// Walks each candidate region and then its ancestors. Ownership is granted
    /// when a candidate is in the source set (subject to the max-priority
    /// rule), or when a candidate's effective
    /// `nonplayer-protection-domains` intersects the cause's domains.
    fn association(&self, regions: &[Arc<ProtectedRegion>]) -> Association {
        for candidate in regions {
            let mut region: Option<Arc<ProtectedRegion>> = Some(candidate.clone());
            while let Some(current) = region {
                if current.id() == crate::protection::regions::GLOBAL_REGION
                    && self.source.is_empty()
                {
                    return Association::Owner;
                }

                if self.source_contains(&current) {
                    if self.use_max_priority {
                        if current.priority() == self.max_priority {
                            return Association::Owner;
                        }
                    } else {
                        return Association::Owner;
                    }
                }

                let source: &[Arc<ProtectedRegion>] = if self.use_max_priority {
                    &self.max_priority_regions
                } else {
                    &self.source
                };

                if Self::check_nonplayer_protection_domains(
                    source,
                    std::slice::from_ref(&current),
                    self.domains(),
                    self,
                ) {
                    return Association::Owner;
                }

                region = current.parent();
            }
        }

        Association::NonMember
    }
}

impl RegionOverlapAssociation {
    /// The domains of the cause, used to match
    /// `nonplayer-protection-domains`.
    ///
    /// Java passes the cause's domain collection here (an entity type or block
    /// type depending on the cause). The Pumpkin platform supplies it through
    /// [`Self::with_domains`]; an association with no domains matches no flag.
    fn domains(&self) -> &[String] {
        match &self.domain_store {
            Some(store) => store.as_slice(),
            None => &[],
        }
    }

    /// Attach the cause's domains.
    pub fn with_domains(mut self, domains: Vec<String>) -> Self {
        self.domain_store = Some(Arc::new(domains));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::locations::Location;
    use crate::util::vector::BlockVector3;
    use std::sync::Mutex;
    use std::sync::OnceLock;

    type NameTable = Vec<(String, Vec<String>)>;
    static NAMES: OnceLock<Mutex<NameTable>> = OnceLock::new();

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
        fn location(&self) -> Location {
            Location::new("world", 0.0, 0.0, 0.0)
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
        fn teleport(&self, _l: &Location, _s: Option<&str>, _f: Option<&str>) {}
        fn print_raw(&self, _m: &str) {}
        fn print_component(&self, _c: &crate::text::TextComponent) {}
        fn print_debug(&self, _m: &str) {}
        fn print_info(&self, _m: &str) {}
        fn print_warning(&self, _m: &str) {}
        fn print_error(&self, _m: &str) {}
        fn send_title(&self, _t: &str, _s: Option<&str>) {}
    }

    fn region(id: &str, owners: &[&str], members: &[&str]) -> Arc<ProtectedRegion> {
        let region = ProtectedRegion::cuboid(
            id,
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        )
        .unwrap();
        if !owners.is_empty() {
            region.update_owners(|d| {
                for name in owners {
                    d.add_player_name(name);
                }
            });
        }
        if !members.is_empty() {
            region.update_members(|d| {
                for name in members {
                    d.add_player_name(name);
                }
            });
        }
        region
    }

    #[test]
    fn owner_wins_across_a_region_set() {
        let owned = region("owned", &["steve"], &[]);
        let joined = region("joined", &[], &["steve"]);
        let association = association_for_player(&TestPlayer::new("steve"), &[owned, joined]);
        assert_eq!(association, Association::Owner);
    }

    #[test]
    fn member_wins_over_non_member() {
        let joined = region("joined", &[], &["alex"]);
        let other = region("other", &[], &[]);
        assert_eq!(
            association_for_player(&TestPlayer::new("alex"), &[joined, other]),
            Association::Member
        );
    }

    #[test]
    fn non_member_when_nothing_matches() {
        let other = region("other", &[], &[]);
        assert_eq!(
            association_for_player(&TestPlayer::new("alex"), &[other]),
            Association::NonMember
        );
        assert_eq!(
            association_for_player(&TestPlayer::new("alex"), &[]),
            Association::NonMember
        );
    }

    #[test]
    fn constant_associable_reports_a_fixed_value() {
        let a = ConstantAssociable::new(Association::Owner);
        assert_eq!(a.association(&[]), Association::Owner);
        assert_eq!(
            ConstantAssociable::non_member().association(&[]),
            Association::NonMember
        );
    }

    #[test]
    fn region_overlap_association_grants_owner_to_the_source_regions() {
        let inside = region("inside", &[], &[]);
        let outside = region("outside", &[], &[]);
        let subject = RegionOverlapAssociation::new(vec![inside.clone()], false);
        assert_eq!(
            subject.association(std::slice::from_ref(&inside)),
            Association::Owner
        );
        assert_eq!(
            subject.association(std::slice::from_ref(&outside)),
            Association::NonMember
        );
    }

    #[test]
    fn region_overlap_association_treats_an_empty_source_as_global_owner() {
        let global = ProtectedRegion::global("__global__").unwrap();
        let subject = RegionOverlapAssociation::new(Vec::new(), false);
        assert_eq!(subject.association(&[global]), Association::Owner);
    }

    #[test]
    fn max_priority_association_requires_matching_priority() {
        let high = region("high", &[], &[]);
        high.set_priority(5);
        let low = region("low", &[], &[]);
        low.set_priority(1);

        let subject = RegionOverlapAssociation::new(vec![high.clone(), low.clone()], true);
        assert_eq!(
            subject.association(std::slice::from_ref(&high)),
            Association::Owner
        );
        // The low-priority region is in the source but is not the maximum.
        assert_eq!(
            subject.association(std::slice::from_ref(&low)),
            Association::NonMember
        );
    }

    #[test]
    fn region_overlap_association_walks_parents() {
        let parent = region("parent", &[], &[]);
        let child = region("child", &[], &[]);
        child.set_parent(Some(&parent)).unwrap();

        let subject = RegionOverlapAssociation::new(vec![parent.clone()], false);
        assert_eq!(
            subject.association(std::slice::from_ref(&child)),
            Association::Owner
        );
    }

    #[test]
    fn nonplayer_protection_domains_grant_owner() {
        use crate::protection::flags::builtin::NONPLAYER_PROTECTION_DOMAINS;
        use crate::protection::flags::value::FlagValue;

        let guarded = region("guarded", &[], &[]);
        guarded.set_flag(
            &NONPLAYER_PROTECTION_DOMAINS,
            Some(FlagValue::Set(vec![FlagValue::String("monster".into())])),
        );
        // The cause overlaps a *different* region, so the only thing that can
        // grant ownership is the flag on the candidate.
        let elsewhere = region("elsewhere", &[], &[]);

        let subject = RegionOverlapAssociation::new(vec![elsewhere.clone()], false)
            .with_domains(vec!["monster".to_string()]);
        assert_eq!(
            subject.association(std::slice::from_ref(&guarded)),
            Association::Owner
        );

        let other = RegionOverlapAssociation::new(vec![elsewhere.clone()], false)
            .with_domains(vec!["animal".to_string()]);
        assert_eq!(
            other.association(std::slice::from_ref(&guarded)),
            Association::NonMember
        );

        // An empty source short-circuits, matching Java's null check.
        let empty = RegionOverlapAssociation::new(Vec::new(), false)
            .with_domains(vec!["monster".to_string()]);
        assert_eq!(empty.association(&[guarded]), Association::NonMember);
    }

    #[test]
    fn name_based_association_matches_the_player_rules() {
        let owned = region("owned", &["steve"], &[]);
        assert_eq!(
            association_for_player_name("Steve", std::slice::from_ref(&owned)),
            Association::Owner
        );
        assert_eq!(
            association_for_player_name("Alex", &[owned]),
            Association::NonMember
        );
    }

    #[test]
    fn names_table_is_unused_but_present() {
        // Keeps the test-module-only fixtures honest if names are ever needed.
        let _ = NAMES.get_or_init(|| Mutex::new(Vec::new()));
    }
}
