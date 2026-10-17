//! Chest protection, ported from `com.sk89q.worldguard.chest`.
//!
//! WorldGuard's sign-chest protection marks a chest as protected by putting a
//! sign under it (or on top of a non-chest). The exact neighbour-probing order
//! is reproduced here; the block lookups go through [`BlockAccess`], which the
//! Pumpkin plugin implements over live worlds.

use std::sync::Arc;

use crate::local_player::LocalPlayer;
use crate::util::vector::BlockVector3;

/// The block queries chest protection needs.
pub trait BlockAccess: Send + Sync {
    /// Whether the block is a chest-like container.
    fn is_container(&self, position: BlockVector3) -> bool;

    /// Whether the block is a sign.
    fn is_sign(&self, position: BlockVector3) -> bool;

    /// The four lines of a sign, empty when it is not a sign.
    fn sign_lines(&self, position: BlockVector3) -> Vec<String>;
}

/// Chest protection.
///
/// Port of `com.sk89q.worldguard.chest.ChestProtection`.
pub trait ChestProtection: Send + Sync {
    /// Whether opening `position` is denied for `player`.
    fn is_protected(&self, position: BlockVector3, player: &Arc<dyn LocalPlayer>) -> bool;

    /// Whether placing a block at `position` next to a protected chest is
    /// denied.
    fn is_protected_placement(&self, position: BlockVector3, player: &Arc<dyn LocalPlayer>)
    -> bool;

    /// Whether any chest adjacent to `position` is protected.
    fn is_adjacent_chest_protected(
        &self,
        position: BlockVector3,
        player: &Arc<dyn LocalPlayer>,
    ) -> bool;
}

/// The chest types WorldGuard recognises.
///
/// Port of `ChestProtection#isChest`.
pub fn is_chest_block(block_id: &str) -> bool {
    matches!(
        block_id,
        "minecraft:chest"
            | "minecraft:dispenser"
            | "minecraft:furnace"
            | "minecraft:trapped_chest"
            | "minecraft:dropper"
    )
}

/// Sign-based chest protection.
///
/// Port of `SignChestProtection`. The probing order matters and is preserved:
/// a chest checks the sign below it, a sign checks the chest above it, and
/// anything else checks for a sign above.
#[derive(Debug)]
pub struct SignChestProtection<A: BlockAccess> {
    access: A,
}

impl<A: BlockAccess> SignChestProtection<A> {
    pub fn new(access: A) -> Self {
        Self { access }
    }

    /// Whether the sign at `position` marks a protected chest.
    ///
    /// Overridden by the platform; the default reads the sign's first line for
    /// WorldGuard's `[Protected]` marker, which is what the vanilla plugin's
    /// own default does when no other integration claims the sign.
    fn is_protected_sign(&self, position: BlockVector3, _player: &Arc<dyn LocalPlayer>) -> bool {
        let lines = self.access.sign_lines(position);
        lines
            .first()
            .is_some_and(|line| line.trim().to_lowercase().contains("[protected]"))
    }

    /// `isProtectedSign` at `position`, requiring a chest at `position + 1 Y`.
    ///
    /// Port of `isProtectedSignAndChest`.
    fn is_protected_sign_and_chest(
        &self,
        position: BlockVector3,
        player: &Arc<dyn LocalPlayer>,
    ) -> bool {
        self.is_protected_sign(position, player)
            && self
                .access
                .is_container(BlockVector3::new(position.x, position.y + 1, position.z))
    }

    /// `isProtectedSign` at `position` with no chest requirement.
    ///
    /// Port of `isProtectedSignAndChestBinary`, which collapses the result to
    /// a boolean rather than short-circuiting.
    fn is_protected_sign_binary(
        &self,
        position: BlockVector3,
        player: &Arc<dyn LocalPlayer>,
    ) -> bool {
        self.is_protected_sign(position, player)
    }

    /// Whether `position` or one of its four neighbours has a protected sign.
    ///
    /// Port of `isProtectedSignAround`: the block itself is checked first,
    /// then `-X`, `+X`, `-Z` and `+Z`, where the neighbours additionally
    /// require a chest above them.
    pub fn is_protected_sign_around(
        &self,
        position: BlockVector3,
        player: &Arc<dyn LocalPlayer>,
    ) -> bool {
        if self.is_protected_sign_and_chest(position, player) {
            return true;
        }
        for offset in NEIGHBOURS {
            let neighbour =
                BlockVector3::new(position.x + offset.0, position.y, position.z + offset.1);
            if self.is_protected_sign_and_chest(neighbour, player) {
                return true;
            }
        }
        false
    }
}

/// The four cardinal neighbours, in WorldGuard's probe order.
const NEIGHBOURS: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

impl<A: BlockAccess> ChestProtection for SignChestProtection<A> {
    fn is_protected(&self, position: BlockVector3, player: &Arc<dyn LocalPlayer>) -> bool {
        if self.access.is_container(position) {
            // A chest is protected by a sign underneath it.
            let below = BlockVector3::new(position.x, position.y - 1, position.z);
            return self.is_protected_sign_around(below, player);
        }
        if self.access.is_sign(position) {
            // A sign is protected by a chest on top of it.
            return self.is_protected_sign_binary(position, player)
                && self.access.is_container(BlockVector3::new(
                    position.x,
                    position.y + 1,
                    position.z,
                ));
        }
        // Anything else is protected by a sign directly above it.
        let above = BlockVector3::new(position.x, position.y + 1, position.z);
        self.is_protected_sign(above, player)
    }

    fn is_protected_placement(
        &self,
        position: BlockVector3,
        player: &Arc<dyn LocalPlayer>,
    ) -> bool {
        self.is_protected_sign_around(position, player)
    }

    fn is_adjacent_chest_protected(
        &self,
        position: BlockVector3,
        player: &Arc<dyn LocalPlayer>,
    ) -> bool {
        if self.is_protected(position, player) {
            return true;
        }
        NEIGHBOURS.iter().any(|offset| {
            self.is_protected(
                BlockVector3::new(position.x + offset.0, position.y, position.z + offset.1),
                player,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_player::{GameMode, LocalPlayer};
    use crate::text::TextComponent;
    use crate::util::locations::Location;
    use std::collections::HashMap;

    /// An in-memory world with chests and signs.
    #[derive(Default)]
    struct FakeWorld {
        containers: Vec<BlockVector3>,
        signs: HashMap<BlockVector3, Vec<String>>,
    }

    impl FakeWorld {
        fn add_chest(&mut self, position: BlockVector3) {
            self.containers.push(position);
        }

        fn add_sign(&mut self, position: BlockVector3, lines: Vec<String>) {
            self.signs.insert(position, lines);
        }
    }

    impl BlockAccess for FakeWorld {
        fn is_container(&self, position: BlockVector3) -> bool {
            self.containers.contains(&position)
        }

        fn is_sign(&self, position: BlockVector3) -> bool {
            self.signs.contains_key(&position)
        }

        fn sign_lines(&self, position: BlockVector3) -> Vec<String> {
            self.signs.get(&position).cloned().unwrap_or_default()
        }
    }

    struct TestPlayer;

    impl std::fmt::Debug for TestPlayer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("TestPlayer")
        }
    }

    impl LocalPlayer for TestPlayer {
        fn name(&self) -> String {
            "Steve".into()
        }
        fn unique_id(&self) -> uuid::Uuid {
            uuid::Uuid::from_u128(1)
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

    fn player() -> Arc<dyn LocalPlayer> {
        Arc::new(TestPlayer)
    }

    #[test]
    fn chest_block_ids_match_java() {
        assert!(is_chest_block("minecraft:chest"));
        assert!(is_chest_block("minecraft:trapped_chest"));
        assert!(is_chest_block("minecraft:furnace"));
        assert!(!is_chest_block("minecraft:stone"));
    }

    #[test]
    fn a_sign_under_a_chest_protects_it() {
        let mut world = FakeWorld::default();
        world.add_chest(BlockVector3::new(0, 64, 0));
        world.add_sign(BlockVector3::new(0, 63, 0), vec!["[Protected]".to_string()]);
        let protection = SignChestProtection::new(world);
        assert!(protection.is_protected(BlockVector3::new(0, 64, 0), &player()));
    }

    #[test]
    fn a_sign_under_a_neighbouring_chest_protects_it() {
        // `isProtectedSignAround` probes the block below the chest and its
        // four cardinal neighbours, each of which needs a chest above it.
        let mut world = FakeWorld::default();
        world.add_chest(BlockVector3::new(0, 64, 0));
        world.add_chest(BlockVector3::new(1, 64, 0));
        world.add_sign(BlockVector3::new(1, 63, 0), vec!["[Protected]".to_string()]);
        let protection = SignChestProtection::new(world);
        assert!(protection.is_protected(BlockVector3::new(0, 64, 0), &player()));
        assert!(protection.is_protected(BlockVector3::new(1, 64, 0), &player()));
    }

    #[test]
    fn a_sign_beside_a_chest_does_not_protect_it() {
        // A sign at the same height has no chest above it, so it marks
        // nothing.
        let mut world = FakeWorld::default();
        world.add_chest(BlockVector3::new(0, 64, 0));
        world.add_sign(BlockVector3::new(1, 64, 0), vec!["[Protected]".to_string()]);
        let protection = SignChestProtection::new(world);
        assert!(!protection.is_protected(BlockVector3::new(0, 64, 0), &player()));
    }

    #[test]
    fn a_sign_with_no_chest_does_not_protect() {
        let mut world = FakeWorld::default();
        world.add_sign(BlockVector3::new(0, 64, 0), vec!["[Protected]".to_string()]);
        let protection = SignChestProtection::new(world);
        // The sign has no chest above it.
        assert!(!protection.is_protected(BlockVector3::new(0, 64, 0), &player()));
    }

    #[test]
    fn an_unrelated_block_is_unprotected() {
        let mut world = FakeWorld::default();
        world.add_chest(BlockVector3::new(0, 64, 0));
        let protection = SignChestProtection::new(world);
        assert!(!protection.is_protected(BlockVector3::new(5, 64, 5), &player()));
    }

    #[test]
    fn adjacent_chests_are_reported() {
        let mut world = FakeWorld::default();
        world.add_chest(BlockVector3::new(0, 64, 0));
        world.add_sign(BlockVector3::new(0, 63, 0), vec!["[Protected]".to_string()]);
        let protection = SignChestProtection::new(world);
        assert!(protection.is_adjacent_chest_protected(BlockVector3::new(1, 64, 0), &player()));
        assert!(!protection.is_adjacent_chest_protected(BlockVector3::new(9, 64, 9), &player()));
    }

    #[test]
    fn placement_next_to_a_protected_chest_is_denied() {
        // `isProtectedSignAround(block)` probes the block and its neighbours,
        // each needing a chest one block above.
        let mut world = FakeWorld::default();
        world.add_chest(BlockVector3::new(1, 65, 0));
        world.add_sign(BlockVector3::new(1, 64, 0), vec!["[Protected]".to_string()]);
        let protection = SignChestProtection::new(world);
        assert!(protection.is_protected_placement(BlockVector3::new(1, 64, 0), &player()));
        assert!(!protection.is_protected_placement(BlockVector3::new(9, 64, 9), &player()));
    }

    #[test]
    fn sign_matching_ignores_case_and_padding() {
        let mut world = FakeWorld::default();
        world.add_chest(BlockVector3::new(0, 64, 0));
        world.add_sign(
            BlockVector3::new(0, 63, 0),
            vec!["  [PROTECTED]  ".to_string()],
        );
        let protection = SignChestProtection::new(world);
        assert!(protection.is_protected(BlockVector3::new(0, 64, 0), &player()));
    }
}
