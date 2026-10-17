//! The platform SPI.
//!
//! Port of `com.sk89q.worldguard.internal.platform.WorldGuardPlatform`: the
//! single seam between `wg-core` and a concrete server. Everything WorldGuard
//! needs from its host — worlds, players, configuration storage, sessions,
//! region persistence — is reached through this trait, which is what lets the
//! whole core be unit-tested without a server.

use std::path::PathBuf;
use std::sync::Arc;

use crate::local_player::{GameMode, LocalPlayer};
use crate::text::TextComponent;
use crate::util::ChangeTracked;

/// Access to the host server.
///
/// Port of `WorldGuardPlatform`. The Java version also exposes profile
/// services, task supervisors and debug handlers; those are omitted here
/// because the Pumpkin plugin API has no equivalent and their callers are
/// correspondingly out of scope.
pub trait WorldGuardPlatform: Send + Sync + std::fmt::Debug {
    /// A short name for the platform, e.g. `Pumpkin`.
    fn platform_name(&self) -> &'static str;

    /// The host version string.
    fn platform_version(&self) -> String;

    /// The plugin's configuration directory.
    fn config_dir(&self) -> PathBuf;

    /// Bring the platform's subsystems up.
    fn load(&self);

    /// Tear the platform's subsystems down.
    fn unload(&self);

    /// The default game mode for players without an explicit one.
    fn default_game_mode(&self) -> GameMode;

    /// Send a notification to every player holding `worldguard.notify`.
    fn broadcast_notification_raw(&self, message: &str);

    /// Send a styled notification.
    fn broadcast_notification_component(&self, component: &TextComponent);

    /// Every world name known to the host, including dimensions.
    fn world_names(&self) -> Vec<String>;

    /// The region's minimum Y, for the height migration and spawn protection.
    fn world_min_y(&self, world: &str) -> i32;

    /// The region's maximum Y.
    fn world_max_y(&self, world: &str) -> i32;

    /// Whether a spawn-protection region exists for `world`.
    ///
    /// Mirrors `WorldGuardPlatform#getSpawnProtection`: WorldGuard only ever
    /// protects the primary world's spawn, and only when the server's spawn
    /// radius is greater than zero.
    fn spawn_protection_region(&self, world: &str) -> Option<(i32, i32, i32)> {
        let _ = world;
        None
    }

    /// The min/max X/Z of a world's spawn protection, if any.
    fn spawn_protection_bounds(&self, world: &str) -> Option<((i32, i32), (i32, i32))>;

    /// Whether the sender may bypass region protection in `world`.
    ///
    /// Takes a reference rather than a handle: a host whose player object owns
    /// its target cannot produce an `Arc` for every call site.
    fn check_bypass(&self, player: &dyn LocalPlayer, world: &str) -> bool;

    /// Resolve an `@`-style or partial player filter to players.
    ///
    /// Port of `StringMatcher#matchPlayers`.
    fn match_players(
        &self,
        source: &Arc<dyn crate::local_player::Actor>,
        filter: &str,
    ) -> Result<Vec<Arc<dyn LocalPlayer>>, String>;

    /// Resolve a single player, erroring on ambiguity.
    fn match_single_player(
        &self,
        source: &Arc<dyn crate::local_player::Actor>,
        filter: &str,
    ) -> Result<Arc<dyn LocalPlayer>, String> {
        let matches = self.match_players(source, filter)?;
        match matches.len() {
            1 => Ok(matches.into_iter().next().expect("length checked")),
            0 => Err("No players matched query.".to_string()),
            _ => Err("More than one player found! Use @<name> for exact matching.".to_string()),
        }
    }

    /// Expand `%name%`-style macros in a message.
    ///
    /// Port of `StringMatcher#replaceMacros`.
    fn replace_macros(&self, actor: &Arc<dyn crate::local_player::Actor>, message: &str) -> String;

    /// A region container capable of producing region queries.
    fn region_container(&self) -> Arc<crate::protection::managers::RegionContainer>;
}

/// Tracks whether an object has unsaved changes.
///
/// Convenience re-export so platform implementations only need one import.
pub type Dirty = dyn ChangeTracked;
