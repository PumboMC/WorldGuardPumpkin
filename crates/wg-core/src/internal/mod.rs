//! Permission models, ported from `com.sk89q.worldguard.internal`.
//!
//! WorldGuard's region permissions are pattern-based: the node a check consults
//! depends on whether the sender owns the region, is a member, or neither. The
//! exact grammar is reproduced here so an existing permission plugin's
//! configuration keeps working.

use std::sync::Arc;

use crate::local_player::{Actor, LocalPlayer};
use crate::protection::flags::Flag;
use crate::protection::regions::ProtectedRegion;

/// The base permission model.
///
/// Port of `AbstractPermissionModel`: every check is prefixed with
/// `worldguard.`.
#[derive(Clone, Debug)]
pub struct AbstractPermissionModel {
    sender: Arc<dyn Actor>,
}

impl AbstractPermissionModel {
    pub fn new(sender: Arc<dyn Actor>) -> Self {
        Self { sender }
    }

    /// The sender being checked.
    pub fn sender(&self) -> &Arc<dyn Actor> {
        &self.sender
    }

    /// Whether the sender holds `worldguard.<permission>`.
    pub fn has_plugin_permission(&self, permission: &str) -> bool {
        self.sender
            .has_permission(&format!("worldguard.{permission}"))
    }
}

/// The region permission model.
///
/// Port of `RegionPermissionModel`.
///
/// ## Not the model the commands use
///
/// Nothing in `wg-pumpkin` reaches this type: every `/rg` subcommand asks
/// `crates/wg-pumpkin/src/perms.rs`, a second port of the same Java class that
/// additionally models Bukkit's *undeclared* per-flag nodes answering from
/// `Permission.DEFAULT_PERMISSION`. This one is kept as the faithful reading of
/// `com.sk89q.worldguard.internal.permission.RegionPermissionModel` and is used
/// by nothing but its own tests, so a change here does not change any command.
/// Treat the two as one when porting: see [`sanitise_flag_value`] for the case
/// where they had drifted apart.
#[derive(Clone, Debug)]
pub struct RegionPermissionModel {
    inner: AbstractPermissionModel,
}

impl RegionPermissionModel {
    pub fn new(sender: Arc<dyn Actor>) -> Self {
        Self {
            inner: AbstractPermissionModel::new(sender),
        }
    }

    /// The pattern-based check every region-scoped verb uses.
    ///
    /// Port of `hasPatternPermission`: console and command blocks have full
    /// power, an owner may use either the `.own.` or `.member.` node, a member
    /// only the `.member.` node, and anyone else the bare node.
    pub fn has_pattern_permission(&self, permission: &str, region: &ProtectedRegion) -> bool {
        let sender = self.inner.sender();
        let Some(player) = sender.as_player() else {
            // Non-player senders are fully empowered.
            return true;
        };

        let id = region.id().to_lowercase();
        // Nodes are passed without the `worldguard.` prefix, because
        // `has_plugin_permission` prepends it.
        let is_owner = region.is_owner(player.as_ref());

        if is_owner {
            // An owner may satisfy either the owner or the member node.
            self.inner
                .has_plugin_permission(&format!("region.{permission}.own.{id}"))
                || self
                    .inner
                    .has_plugin_permission(&format!("region.{permission}.member.{id}"))
        } else if region.is_member(player.as_ref()) {
            self.inner
                .has_plugin_permission(&format!("region.{permission}.member.{id}"))
        } else {
            self.inner
                .has_plugin_permission(&format!("region.{permission}.{id}"))
        }
    }

    // ---------------------------------------------------------------- verbs

    pub fn may_force_load_regions(&self) -> bool {
        self.inner.has_plugin_permission("region.load")
    }

    pub fn may_force_save_regions(&self) -> bool {
        self.inner.has_plugin_permission("region.save")
    }

    pub fn may_migrate_region_store(&self) -> bool {
        self.inner.has_plugin_permission("region.migratedb")
    }

    pub fn may_migrate_region_names(&self) -> bool {
        self.inner.has_plugin_permission("region.migrateuuid")
    }

    pub fn may_migrate_region_heights(&self) -> bool {
        self.inner.has_plugin_permission("region.migrateheights")
    }

    pub fn may_define(&self) -> bool {
        self.inner.has_plugin_permission("region.define")
    }

    pub fn may_claim(&self) -> bool {
        self.inner.has_plugin_permission("region.claim")
    }

    pub fn may_claim_regions_unbounded(&self) -> bool {
        self.inner.has_plugin_permission("region.unlimited")
    }

    pub fn may_redefine(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("redefine", region)
    }

    pub fn may_delete(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("remove", region)
    }

    pub fn may_set_priority(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("setpriority", region)
    }

    /// Both the child and the parent must permit the change.
    pub fn may_set_parent(
        &self,
        child: &ProtectedRegion,
        parent: Option<&ProtectedRegion>,
    ) -> bool {
        self.has_pattern_permission("setparent", child)
            && parent.is_none_or(|parent| self.has_pattern_permission("setparent", parent))
    }

    pub fn may_select(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("select", region)
    }

    pub fn may_lookup(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("info", region)
    }

    pub fn may_teleport_to(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("teleport", region)
    }

    pub fn may_teleport_to_center(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("teleportcenter", region)
    }

    pub fn may_override_location_flag_bounds(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("locationoverride", region)
    }

    pub fn may_list(&self) -> bool {
        self.inner.has_plugin_permission("region.list")
    }

    /// Listing one's own regions uses the `.own` node.
    pub fn may_list_for(&self, target_player: &str) -> bool {
        let sender = self.inner.sender();
        if sender.name().eq_ignore_ascii_case(target_player) {
            self.inner.has_plugin_permission("region.list.own")
        } else {
            self.may_list()
        }
    }

    pub fn may_set_flag(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("flag.regions", region)
    }

    /// The per-flag node, used by the no-value overload.
    ///
    /// Port of `maySetFlag(ProtectedRegion, Flag<?>)`. Distinct from
    /// [`Self::may_set_flag`], which checks the coarser `flag.regions` node.
    pub fn may_set_flag_for_flag(&self, region: &ProtectedRegion, flag: &Arc<dyn Flag>) -> bool {
        self.has_pattern_permission(
            &format!("flag.flags.{}", flag.name().to_lowercase()),
            region,
        )
    }

    /// The combined flag-and-value node.
    ///
    /// Port of `maySetFlag(ProtectedRegion, Flag<?>, String)`, which checks
    /// *only* the combined node -- the bare flag node is a separate overload.
    /// An absent value sanitises to `unset`.
    pub fn may_set_flag_value(
        &self,
        region: &ProtectedRegion,
        flag: &Arc<dyn Flag>,
        value: Option<&str>,
    ) -> bool {
        self.has_pattern_permission(
            &format!(
                "flag.flags.{}.{}",
                flag.name().to_lowercase(),
                value.map_or("unset".to_string(), sanitise_flag_value)
            ),
            region,
        )
    }

    pub fn may_add_members(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("addmember", region)
    }

    pub fn may_add_owners(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("addowner", region)
    }

    pub fn may_remove_members(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("removemember", region)
    }

    pub fn may_remove_owners(&self, region: &ProtectedRegion) -> bool {
        self.has_pattern_permission("removeowner", region)
    }

    /// Whether a non-player sender may bypass protection in `world`.
    pub fn may_ignore_region_protection(&self, world: &str) -> bool {
        self.inner
            .has_plugin_permission(&format!("region.bypass.{world}"))
    }
}

/// Reduce a flag value to the permission-node form.
///
/// Port of `RegionPermissionModel`'s `sanitize`: lowercased, stripped of
/// everything outside `[a-z0-9]`, and truncated to twenty characters.
///
/// A value that sanitises to *nothing* is left as the empty string, which is
/// what Java does and is not the same as the literal `unset`. Java only reaches
/// `unset` from its `else` branch, which is a null value (`[value]` omitted or
/// `-e`); a non-null value goes through `replaceAll("[^a-z0-9]", "")` and keeps
/// whatever survives, so `"!!!"` yields `""` and the node is built with a second
/// dot — `flag.flags.pvp.` + `""` — giving
/// `worldguard.region.flag.flags.pvp..spawn`. This used to answer `unset` for
/// that case, which merged two different nodes into one and let a sender granted
/// `unset` (the grant that lets somebody *remove* a flag) set a flag to a
/// punctuation-only value.
///
/// ## This model is not the one the commands use
///
/// Nothing outside `wg-core`'s own tests reaches [`RegionPermissionModel`] or
/// this function. The commands ask `crates/wg-pumpkin/src/perms.rs`, which is a
/// second, parallel port of the same Java class and needs one thing this one does
/// not model: on Bukkit the per-flag nodes are *undeclared*, so they answer from
/// `Permission.DEFAULT_PERMISSION` and an operator holds them by default. Keep
/// this one and that one in step, or, better, reach for the one that is wired up.
pub fn sanitise_flag_value(value: &str) -> String {
    let cleaned: String = value
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect();
    // Java's cut is `if (sanitizedValue.length() > 20)`, so an empty string is
    // already past it and is returned as it stands.
    cleaned.chars().take(20).collect()
}

/// The bypass node for a world, as `AbstractSessionManager` builds it.
pub fn bypass_node(world: &str) -> String {
    format!("worldguard.region.bypass.{world}")
}

/// Whether `player` holds the bypass node for `world`.
pub fn has_bypass(player: &Arc<dyn LocalPlayer>, world: &str) -> bool {
    player.has_permission(&bypass_node(world))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::DefaultDomain;
    use crate::util::vector::BlockVector3;
    use uuid::Uuid;

    /// A player with an explicit permission set.
    struct TestPlayer {
        name: String,
        id: Uuid,
        permissions: Vec<String>,
    }

    impl std::fmt::Debug for TestPlayer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.name)
        }
    }

    impl LocalPlayer for TestPlayer {
        fn name(&self) -> String {
            self.name.clone()
        }
        fn unique_id(&self) -> Uuid {
            self.id
        }
        fn world_name(&self) -> String {
            "world".into()
        }
        fn location(&self) -> crate::util::locations::Location {
            crate::util::locations::Location::new("world", 0.0, 0.0, 0.0)
        }
        fn has_permission(&self, p: &str) -> bool {
            self.permissions.iter().any(|x| x == p)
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

    /// A player actor wrapping [`TestPlayer`].
    struct PlayerActor(Arc<TestPlayer>);

    impl std::fmt::Debug for PlayerActor {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.0.name)
        }
    }

    impl Actor for PlayerActor {
        fn name(&self) -> String {
            self.0.name()
        }
        fn is_player(&self) -> bool {
            true
        }
        fn unique_id(&self) -> Option<Uuid> {
            Some(self.0.unique_id())
        }
        fn world_name(&self) -> Option<String> {
            Some(self.0.world_name())
        }
        fn location(&self) -> Option<crate::util::locations::Location> {
            Some(self.0.location())
        }
        fn has_permission(&self, p: &str) -> bool {
            self.0.has_permission(p)
        }
        fn as_player(&self) -> Option<Arc<dyn LocalPlayer>> {
            Some(self.0.clone())
        }
        fn print_raw(&self, _m: &str) {}
        fn print_component(&self, _c: &crate::text::TextComponent) {}
        fn print_info(&self, _m: &str) {}
        fn print_warning(&self, _m: &str) {}
        fn print_error(&self, _m: &str) {}
    }

    fn actor(name: &str, permissions: &[&str]) -> Arc<dyn Actor> {
        Arc::new(PlayerActor(Arc::new(TestPlayer {
            name: name.to_string(),
            id: Uuid::from_u128(1),
            permissions: permissions.iter().map(|p| (*p).to_string()).collect(),
        })))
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
                let mut domain = DefaultDomain::new();
                for name in owners {
                    domain.add_player_name(name);
                }
                d.add_all(&domain);
            });
        }
        if !members.is_empty() {
            region.update_members(|d| {
                let mut domain = DefaultDomain::new();
                for name in members {
                    domain.add_player_name(name);
                }
                d.add_all(&domain);
            });
        }
        region
    }

    #[test]
    fn flag_value_sanitisation_matches_java() {
        assert_eq!(sanitise_flag_value("allow"), "allow");
        assert_eq!(sanitise_flag_value(" ALLOW "), "allow");
        assert_eq!(sanitise_flag_value("a-b c!d"), "abcd");
        assert_eq!(sanitise_flag_value(&"a".repeat(40)), "a".repeat(20));
    }

    /// A value that sanitises away to nothing leaves Java's node with an **empty**
    /// value segment -- it is not the literal `unset`.
    ///
    /// `RegionPermissionModel.java:148-157` only reaches `sanitizedValue = "unset"`
    /// from its `else` branch, which is a *null* value. For a non-null value it
    /// runs `replaceAll("[^a-z0-9]", "")` and keeps the empty string, and the
    /// `length() > 20` cut that follows leaves `""` alone because
    /// `"".length() > 20` is false. The node is then built as
    /// `"flag.flags." + name + "." + ""`, i.e. `flag.flags.pvp.` with a second
    /// dot, and `hasPatternPermission` puts the region id after that:
    /// `worldguard.region.flag.flags.pvp..spawn`.
    ///
    /// Answering `unset` instead meant the two were one node, so a sender granted
    /// the `unset` node -- the node an operator grants to let somebody *remove*
    /// a flag -- could also set any flag to a punctuation-only value.
    #[test]
    fn a_value_that_sanitises_to_nothing_asks_javas_empty_segment() {
        assert_eq!(sanitise_flag_value("!!!"), "");
        assert_eq!(sanitise_flag_value(""), "");

        let region = region("spawn", &[], &[]);
        let pvp = crate::protection::flags::builtin::PVP.clone();
        let emptied =
            RegionPermissionModel::new(actor("Bob", &["worldguard.region.flag.flags.pvp..spawn"]));
        assert!(
            emptied.may_set_flag_value(&region, &pvp, Some("!!!")),
            "a sender granted Java's `flag.flags.pvp..spawn` node may set pvp to a \
             value that sanitises to nothing"
        );

        // ... and the `unset` grant does NOT answer it, because they are two nodes.
        let unset = RegionPermissionModel::new(actor(
            "Bob",
            &["worldguard.region.flag.flags.pvp.unset.spawn"],
        ));
        assert!(
            !unset.may_set_flag_value(&region, &pvp, Some("!!!")),
            "`unset` is the null-value node and must not answer a punctuation-only value"
        );
    }

    #[test]
    fn non_player_senders_have_full_power() {
        let model =
            RegionPermissionModel::new(crate::local_player::ConsoleActor::named_actor("CONSOLE"));
        let region = region("spawn", &[], &[]);
        assert!(model.may_lookup(&region));
        assert!(model.may_delete(&region));
        assert!(model.may_redefine(&region));
    }

    #[test]
    fn an_owner_uses_the_own_node() {
        let region = region("spawn", &["steve"], &[]);
        let model =
            RegionPermissionModel::new(actor("Steve", &["worldguard.region.info.own.spawn"]));
        assert!(model.may_lookup(&region));
        assert!(!model.may_delete(&region));
    }

    #[test]
    fn an_owner_may_also_satisfy_the_member_node() {
        let region = region("spawn", &["steve"], &[]);
        let model =
            RegionPermissionModel::new(actor("Steve", &["worldguard.region.info.member.spawn"]));
        assert!(model.may_lookup(&region));
    }

    #[test]
    fn a_member_may_not_use_the_own_node() {
        let region = region("spawn", &[], &["alex"]);
        let model =
            RegionPermissionModel::new(actor("Alex", &["worldguard.region.info.own.spawn"]));
        assert!(!model.may_lookup(&region));

        let member =
            RegionPermissionModel::new(actor("Alex", &["worldguard.region.info.member.spawn"]));
        assert!(member.may_lookup(&region));
    }

    #[test]
    fn a_stranger_uses_the_bare_node() {
        let region = region("spawn", &[], &[]);
        let model = RegionPermissionModel::new(actor("Bob", &["worldguard.region.info.spawn"]));
        assert!(model.may_lookup(&region));
    }

    #[test]
    fn flat_nodes_are_prefixed_with_worldguard() {
        let model = RegionPermissionModel::new(actor("Bob", &["worldguard.region.define"]));
        assert!(model.may_define());
        assert!(!model.may_claim());
    }

    #[test]
    fn flag_value_nodes_nest_under_the_flag_node() {
        let region = region("spawn", &[], &[]);
        let pvp = crate::protection::flags::builtin::PVP.clone();
        // `maySetFlag(region, flag, value)` goes through the pattern
        // check, so the region id is appended to the flag and value nodes.
        let model = RegionPermissionModel::new(actor(
            "Bob",
            &["worldguard.region.flag.flags.pvp.allow.spawn"],
        ));
        assert!(model.may_set_flag_value(&region, &pvp, Some("allow")));
        assert!(!model.may_set_flag_value(&region, &pvp, Some("deny")));

        // The no-value overload is a separate check on the bare flag node.
        let bare =
            RegionPermissionModel::new(actor("Bob", &["worldguard.region.flag.flags.pvp.spawn"]));
        assert!(bare.may_set_flag_for_flag(&region, &pvp));
        // The value overload does not fall back to the bare node, so this is
        // refused even though the bare node is held.
        assert!(!bare.may_set_flag_value(&region, &pvp, Some("allow")));
        // An absent value sanitises to `unset`.
        let unset = RegionPermissionModel::new(actor(
            "Bob",
            &["worldguard.region.flag.flags.pvp.unset.spawn"],
        ));
        assert!(unset.may_set_flag_value(&region, &pvp, None));
    }

    #[test]
    fn set_parent_requires_both_regions() {
        let child = region("child", &[], &[]);
        let parent = region("parent", &[], &[]);
        let model =
            RegionPermissionModel::new(actor("Bob", &["worldguard.region.setparent.child"]));
        assert!(model.may_set_parent(&child, None));
        assert!(!model.may_set_parent(&child, Some(&parent)));

        let both = RegionPermissionModel::new(actor(
            "Bob",
            &[
                "worldguard.region.setparent.child",
                "worldguard.region.setparent.parent",
            ],
        ));
        assert!(both.may_set_parent(&child, Some(&parent)));
    }

    #[test]
    fn listing_your_own_uses_the_own_node() {
        let model = RegionPermissionModel::new(actor("Bob", &["worldguard.region.list.own"]));
        assert!(model.may_list_for("bob"));
        assert!(!model.may_list_for("alex"));

        let listed = RegionPermissionModel::new(actor("Bob", &["worldguard.region.list"]));
        assert!(listed.may_list_for("alex"));
        assert!(!listed.may_list_for("bob"));
    }

    #[test]
    fn bypass_node_is_world_scoped() {
        assert_eq!(bypass_node("world"), "worldguard.region.bypass.world");
        let player: Arc<dyn LocalPlayer> = Arc::new(TestPlayer {
            name: "Bob".into(),
            id: Uuid::from_u128(1),
            permissions: vec!["worldguard.region.bypass.world".into()],
        });
        assert!(has_bypass(&player, "world"));
        assert!(!has_bypass(&player, "nether"));
    }
}
