//! Member/owner sets, ported from `com.sk89q.worldguard.domains`.

use std::collections::BTreeSet;
use std::sync::Arc;

use uuid::Uuid;

use crate::local_player::LocalPlayer;
use crate::text::{Color, TextComponent};
use crate::util::ChangeTracked;

/// The common membership surface, mirroring `com.sk89q.worldguard.domains.Domain`.
pub trait Domain: Send + Sync {
    /// Whether the player is in this domain, including group membership.
    fn contains_player(&self, player: &dyn LocalPlayer) -> bool;
    /// Whether the UUID is in this domain, ignoring groups.
    fn contains_uuid(&self, id: Uuid) -> bool;
    /// Number of distinct entries.
    fn size(&self) -> usize;
    fn clear(&mut self);
}

/// Players by UUID and by (legacy) name.
#[derive(Clone, Debug, Default)]
pub struct PlayerDomain {
    unique_ids: BTreeSet<Uuid>,
    names: BTreeSet<String>,
    dirty: bool,
}

impl PlayerDomain {
    pub fn new() -> Self {
        Self {
            unique_ids: BTreeSet::new(),
            names: BTreeSet::new(),
            dirty: true,
        }
    }

    pub fn copy_from(existing: &PlayerDomain) -> Self {
        Self {
            unique_ids: existing.unique_ids.clone(),
            names: existing.names.clone(),
            dirty: true,
        }
    }

    /// Add by name; names are trimmed and lowercased, and blanks are dropped.
    pub fn add_name(&mut self, name: &str) {
        let trimmed = name.trim().to_lowercase();
        if !trimmed.is_empty() {
            self.names.insert(trimmed);
        }
        self.dirty = true;
    }

    pub fn remove_name(&mut self, name: &str) {
        self.names.remove(&name.trim().to_lowercase());
        self.dirty = true;
    }

    pub fn add_uuid(&mut self, id: Uuid) {
        self.unique_ids.insert(id);
        self.dirty = true;
    }

    pub fn remove_uuid(&mut self, id: Uuid) {
        self.unique_ids.remove(&id);
        self.dirty = true;
    }

    /// Add a player by both name and UUID, mirroring
    /// `PlayerDomain#addPlayer(LocalPlayer)`.
    pub fn add_player(&mut self, player: &dyn LocalPlayer) {
        self.add_name(&player.name());
        self.add_uuid(player.unique_id());
    }

    /// Remove by both name and UUID.
    pub fn remove_player(&mut self, player: &dyn LocalPlayer) {
        self.remove_name(&player.name());
        self.remove_uuid(player.unique_id());
    }

    /// Whether the UUID is a member.
    pub fn contains_uuid(&self, id: Uuid) -> bool {
        self.unique_ids.contains(&id)
    }

    /// Whether the name is a member.
    pub fn contains_name(&self, name: &str) -> bool {
        self.names.contains(&name.trim().to_lowercase())
    }

    /// Whether the player is a member by UUID or name.
    ///
    /// Mirrors Java's `!names.isEmpty() &&` guard, which avoids a name lookup
    /// for UUID-only domains.
    pub fn contains(&self, player: &dyn LocalPlayer) -> bool {
        if self.contains_uuid(player.unique_id()) {
            return true;
        }
        !self.names.is_empty() && self.contains_name(&player.name())
    }

    pub fn names(&self) -> &BTreeSet<String> {
        &self.names
    }

    pub fn unique_ids(&self) -> &BTreeSet<Uuid> {
        &self.unique_ids
    }

    pub fn size(&self) -> usize {
        self.names.len() + self.unique_ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.unique_ids.is_empty()
    }
}

impl ChangeTracked for PlayerDomain {
    fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn set_dirty(&mut self, dirty: bool) {
        self.dirty = dirty;
    }
}

impl Domain for PlayerDomain {
    fn contains_player(&self, player: &dyn LocalPlayer) -> bool {
        self.contains(player)
    }

    fn contains_uuid(&self, id: Uuid) -> bool {
        self.contains_uuid(id)
    }

    fn size(&self) -> usize {
        self.size()
    }

    fn clear(&mut self) {
        self.names.clear();
        self.unique_ids.clear();
        self.dirty = true;
    }
}

/// Permission-system groups.
///
/// Group membership needs the server's permission provider, so it is delegated
/// to the player itself rather than resolved here.
#[derive(Clone, Debug, Default)]
pub struct GroupDomain {
    groups: BTreeSet<String>,
    dirty: bool,
}

impl GroupDomain {
    pub fn new() -> Self {
        Self {
            groups: BTreeSet::new(),
            dirty: true,
        }
    }

    pub fn copy_from(existing: &GroupDomain) -> Self {
        Self {
            groups: existing.groups.clone(),
            dirty: true,
        }
    }

    pub fn add_group(&mut self, name: &str) {
        self.groups.insert(name.trim().to_lowercase());
        self.dirty = true;
    }

    pub fn remove_group(&mut self, name: &str) {
        self.groups.remove(&name.trim().to_lowercase());
        self.dirty = true;
    }

    pub fn contains_for(&self, player: &dyn LocalPlayer) -> bool {
        self.groups.iter().any(|g| player.has_group(g))
    }

    pub fn groups(&self) -> &BTreeSet<String> {
        &self.groups
    }

    pub fn size(&self) -> usize {
        self.groups.len()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Drop every group, as `Domain#clear` requires.
    pub fn clear(&mut self) {
        self.groups.clear();
        self.dirty = true;
    }
}

impl ChangeTracked for GroupDomain {
    fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn set_dirty(&mut self, dirty: bool) {
        self.dirty = dirty;
    }
}

/// A region's owners or members.
///
/// A member is anyone in the player domain *or* the group domain; an owner is
/// a separate domain stored on the region.
#[derive(Clone, Debug)]
pub struct DefaultDomain {
    player_domain: PlayerDomain,
    group_domain: GroupDomain,
}

impl DefaultDomain {
    pub fn new() -> Self {
        Self {
            player_domain: PlayerDomain::new(),
            group_domain: GroupDomain::new(),
        }
    }

    /// Copy, mirroring `new DefaultDomain(DefaultDomain)`.
    ///
    /// Both sub-domains come back dirty so the copy is persisted.
    pub fn copy_from(existing: &DefaultDomain) -> Self {
        Self {
            player_domain: PlayerDomain::copy_from(&existing.player_domain),
            group_domain: GroupDomain::copy_from(&existing.group_domain),
        }
    }

    pub fn player_domain(&self) -> &PlayerDomain {
        &self.player_domain
    }

    pub fn group_domain(&self) -> &GroupDomain {
        &self.group_domain
    }

    pub fn set_player_domain(&mut self, domain: PlayerDomain) {
        self.player_domain = PlayerDomain::copy_from(&domain);
    }

    pub fn set_group_domain(&mut self, domain: GroupDomain) {
        self.group_domain = GroupDomain::copy_from(&domain);
    }

    pub fn add_player_name(&mut self, name: &str) {
        self.player_domain.add_name(name);
    }

    pub fn add_player_uuid(&mut self, id: Uuid) {
        self.player_domain.add_uuid(id);
    }

    pub fn add_player(&mut self, player: &dyn LocalPlayer) {
        self.player_domain.add_player(player);
    }

    pub fn remove_player_name(&mut self, name: &str) {
        self.player_domain.remove_name(name);
    }

    pub fn remove_player_uuid(&mut self, id: Uuid) {
        self.player_domain.remove_uuid(id);
    }

    pub fn remove_player(&mut self, player: &dyn LocalPlayer) {
        self.player_domain.remove_player(player);
    }

    pub fn add_group(&mut self, name: &str) {
        self.group_domain.add_group(name);
    }

    pub fn remove_group(&mut self, name: &str) {
        self.group_domain.remove_group(name);
    }

    /// Add every entry of `other`, mirroring `DefaultDomain#addAll`.
    pub fn add_all(&mut self, other: &DefaultDomain) {
        for name in other.player_domain.names() {
            self.player_domain.add_name(name);
        }
        for id in other.player_domain.unique_ids() {
            self.player_domain.add_uuid(*id);
        }
        for group in other.group_domain.groups() {
            self.group_domain.add_group(group);
        }
    }

    /// Remove every entry of `other`, mirroring `DefaultDomain#removeAll`.
    pub fn remove_all(&mut self, other: &DefaultDomain) {
        for name in other.player_domain.names() {
            self.player_domain.remove_name(name);
        }
        for id in other.player_domain.unique_ids() {
            self.player_domain.remove_uuid(*id);
        }
        for group in other.group_domain.groups() {
            self.group_domain.remove_group(group);
        }
    }

    pub fn players(&self) -> &BTreeSet<String> {
        self.player_domain.names()
    }

    pub fn unique_ids(&self) -> &BTreeSet<Uuid> {
        self.player_domain.unique_ids()
    }

    pub fn groups(&self) -> &BTreeSet<String> {
        self.group_domain.groups()
    }

    pub fn size(&self) -> usize {
        self.group_domain.size() + self.player_domain.size()
    }

    pub fn is_empty(&self) -> bool {
        self.player_domain.is_empty() && self.group_domain.is_empty()
    }

    /// Whether the player is in the player domain or the group domain.
    pub fn contains(&self, player: &dyn LocalPlayer) -> bool {
        self.player_domain.contains(player) || self.group_domain.contains_for(player)
    }

    /// Whether the UUID is in the player domain (no group check).
    pub fn contains_uuid(&self, id: Uuid) -> bool {
        self.player_domain.contains_uuid(id)
    }

    /// Whether the name is in the player domain (no group check).
    pub fn contains_name(&self, name: &str) -> bool {
        self.player_domain.contains_name(name)
    }

    pub fn clear(&mut self) {
        self.player_domain.clear();
        self.group_domain.clear();
    }

    /// Render players as `name:<name>` / `uuid:<uuid>`, sorted case-insensitively.
    ///
    /// Java prefixes a resolved UUID with its profile name followed by `*`;
    /// the Pumpkin plugin API exposes no name lookup by UUID, so unresolved
    /// UUIDs always render in the `uuid:` form.
    pub fn to_players_string(&self) -> String {
        let mut parts: Vec<String> = Vec::with_capacity(self.size());
        for name in self.player_domain.names() {
            parts.push(format!("name:{name}"));
        }
        for id in self.player_domain.unique_ids() {
            parts.push(format!("uuid:{id}"));
        }
        parts.sort_by_key(|p| p.to_lowercase());
        parts.join(", ")
    }

    /// Render groups as `g:<group>`.
    pub fn to_groups_string(&self) -> String {
        self.group_domain
            .groups()
            .iter()
            .map(|g| format!("g:{g}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Players, then `"; "` and the groups when there are any.
    pub fn to_user_friendly_string(&self) -> String {
        let players = self.to_players_string();
        if self.group_domain.is_empty() {
            return players;
        }
        format!("{players}; {}", self.to_groups_string())
    }

    /// The coloured form used by `/rg info`.
    ///
    /// Groups render as a grey `g:` followed by a gold group name with a
    /// "Groups" hover; unresolved UUIDs collapse into a grey
    /// `<n> unknown uuid(s)` run, matching
    /// `DefaultDomain#toUserFriendlyComponent`.
    pub fn to_user_friendly_component(&self) -> TextComponent {
        let mut out = TextComponent::empty();

        for (index, name) in self.player_domain.names().iter().enumerate() {
            if index > 0 {
                out = out.append(TextComponent::colored(", ", Color::Gray));
            }
            out = out.append(TextComponent::of(name.clone()));
        }

        if !self.player_domain.unique_ids().is_empty() {
            if !self.player_domain.names().is_empty() {
                out = out.append(TextComponent::colored(", ", Color::Gray));
            }
            let count = self.player_domain.unique_ids().len();
            let label = format!(
                "{} unknown uuid{}",
                count,
                if count == 1 { "" } else { "s" }
            );
            out = out.append(
                TextComponent::colored(label, Color::Gray)
                    .hover_text("Unable to resolve the name for:"),
            );
        }

        if !self.group_domain.is_empty() {
            if !self.is_empty() {
                out = out.append(TextComponent::colored("; ", Color::Gray));
            }
            for (index, group) in self.group_domain.groups().iter().enumerate() {
                if index > 0 {
                    out = out.append(TextComponent::colored(", ", Color::Gray));
                }
                out = out.append(
                    TextComponent::colored("g:", Color::Gray)
                        .append(TextComponent::colored(group.clone(), Color::Gold))
                        .hover_text("Groups"),
                );
            }
        }

        out
    }
}

impl Default for DefaultDomain {
    fn default() -> Self {
        Self::new()
    }
}

impl ChangeTracked for DefaultDomain {
    fn is_dirty(&self) -> bool {
        self.player_domain.is_dirty() || self.group_domain.is_dirty()
    }

    fn set_dirty(&mut self, dirty: bool) {
        self.player_domain.set_dirty(dirty);
        self.group_domain.set_dirty(dirty);
    }
}

/// A shared, interior-mutable domain handle.
///
/// Java passes `DefaultDomain` by reference and mutates it through
/// `setProperty`/`addPlayer` calls scattered across the command layer; the
/// same ergonomics are needed here, so the command layer holds an `Arc` and
/// mutates behind a lock rather than rebuilding owners on every access.
pub type SharedDomain = Arc<std::sync::Mutex<DefaultDomain>>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_player::{GameMode, LocalPlayer};
    use crate::util::Normal;
    use crate::util::locations::Location;

    fn uuid(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    /// A minimal player for exercising domain lookups.
    #[derive(Debug)]
    struct TestPlayer {
        name: String,
        id: Uuid,
        groups: Vec<String>,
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
        fn location(&self) -> Location {
            Location::new("world", 0.0, 0.0, 0.0)
        }
        fn has_permission(&self, _p: &str) -> bool {
            false
        }
        fn has_group(&self, group: &str) -> bool {
            self.groups.iter().any(|g| g == group)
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
        fn game_mode(&self) -> GameMode {
            GameMode::Survival
        }
        fn set_game_mode(&self, _m: GameMode) {}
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
        fn print_component(&self, _c: &TextComponent) {}
        fn print_debug(&self, _m: &str) {}
        fn print_info(&self, _m: &str) {}
        fn print_warning(&self, _m: &str) {}
        fn print_error(&self, _m: &str) {}
        fn send_title(&self, _t: &str, _s: Option<&str>) {}
    }

    fn player(name: &str, id: u128, groups: &[&str]) -> TestPlayer {
        TestPlayer {
            name: name.into(),
            id: uuid(id),
            groups: groups.iter().map(|g| (*g).to_string()).collect(),
        }
    }

    #[test]
    fn names_are_trimmed_and_lowercased() {
        let mut domain = DefaultDomain::new();
        domain.add_player_name("  Steve ");
        assert!(domain.contains_name("steve"));
        assert!(domain.contains_name("STEVE"));
    }

    #[test]
    fn blank_names_are_dropped() {
        let mut domain = DefaultDomain::new();
        domain.add_player_name("   ");
        assert!(domain.is_empty());
    }

    #[test]
    fn players_match_by_uuid_or_name() {
        let mut domain = DefaultDomain::new();
        domain.add_player_name("Steve");
        // A name entry matches any player with that name, whatever their UUID.
        assert!(domain.contains(&player("Steve", 1, &[])));
        assert!(domain.contains(&player("Steve", 2, &[])));
        assert!(!domain.contains(&player("Alex", 1, &[])));

        // A UUID-only domain matches only that UUID.
        let mut by_uuid = DefaultDomain::new();
        by_uuid.add_player_uuid(uuid(2));
        assert!(by_uuid.contains(&player("Steve", 2, &[])));
        assert!(!by_uuid.contains(&player("Steve", 1, &[])));
    }

    #[test]
    fn groups_expand_membership() {
        let mut domain = DefaultDomain::new();
        domain.add_group("Builders");
        assert!(domain.contains(&player("Alex", 3, &["builders"])));
        assert!(!domain.contains(&player("Alex", 3, &["miners"])));
    }

    #[test]
    fn add_all_and_remove_all_mirror_entries() {
        let mut a = DefaultDomain::new();
        a.add_player_name("Steve");
        a.add_group("builders");

        let mut b = DefaultDomain::new();
        b.add_all(&a);
        assert_eq!(b.size(), a.size());
        assert!(b.contains_name("steve"));
        assert!(b.groups().contains("builders"));

        b.remove_all(&a);
        assert!(b.is_empty());
    }

    #[test]
    fn string_rendering_matches_java() {
        let mut domain = DefaultDomain::new();
        domain.add_player_name("Alex");
        domain.add_player_uuid(uuid(7));
        domain.add_group("builders");

        assert_eq!(
            domain.to_players_string(),
            "name:alex, uuid:00000000-0000-0000-0000-000000000007"
        );
        assert_eq!(domain.to_groups_string(), "g:builders");
        assert_eq!(
            domain.to_user_friendly_string(),
            "name:alex, uuid:00000000-0000-0000-0000-000000000007; g:builders"
        );
    }

    #[test]
    fn user_friendly_component_collapses_unknown_uuids() {
        let mut domain = DefaultDomain::new();
        domain.add_player_uuid(uuid(1));
        domain.add_player_uuid(uuid(2));
        let rendered = domain.to_user_friendly_component().plain();
        assert_eq!(rendered, "2 unknown uuids");
    }

    #[test]
    fn size_counts_names_and_uuids_separately() {
        let mut domain = DefaultDomain::new();
        domain.add_player_name("Steve");
        domain.add_player_uuid(uuid(1));
        domain.add_group("builders");
        assert_eq!(domain.size(), 3);
    }

    #[test]
    fn dirty_tracking_covers_both_subdomains() {
        let mut domain = DefaultDomain::new();
        assert!(domain.is_dirty());
        domain.set_dirty(false);
        assert!(!domain.is_dirty());
        domain.add_group("x");
        assert!(domain.is_dirty());
    }

    #[test]
    fn normal_is_usable_for_name_keys() {
        assert_eq!(Normal::new("MyRegion").normal(), "myregion");
    }
}
