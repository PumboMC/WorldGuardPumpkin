//! The Pumpkin implementation of [`WorldGuardPlatform`].
//!
//! This is the single seam between `wg-core` and the server: worlds, players,
//! configuration storage and region persistence are all reached through it.
//!
//! Everything here is synchronous. That is not a simplification — Pumpkin runs
//! plugin code under a single global admission lock, so there is no safe way to
//! park work on a task and have the rest of the plugin observe it.

use std::path::PathBuf;
use std::sync::Arc;

use pumpkin_plugin_api::server::Server;
use wg_core::local_player::{Actor, GameMode, LocalPlayer};
use wg_core::platform::WorldGuardPlatform;
use wg_core::protection::managers::{DirectoryYamlDriver, RegionContainer};
use wg_core::text::TextComponent;

use crate::player::online_players;
use crate::text as wg_text;

/// Minecraft's overworld build bounds.
///
/// Used for an unresolved world; maximum Y is not exposed by the live-world API.
const DEFAULT_MIN_Y: i32 = -64;
const DEFAULT_MAX_Y: i32 = 319;

/// The Pumpkin platform.
pub struct PumpkinPlatform {
    /// Shared by every [`PumpkinPlayer`], which needs it to resolve a teleport
    /// destination world. `Server` is a WIT handle and is not `Clone`.
    server: Arc<Server>,
    config_dir: PathBuf,
    regions: Arc<RegionContainer>,
    /// Loaded once during `new`; each world's file is then read on first use.
    config: Arc<wg_core::config::ConfigurationManager>,
}

impl PumpkinPlatform {
    /// Build the platform against a server handle and the plugin's data folder.
    pub fn new(
        server: Server,
        config_dir: PathBuf,
        flags: Arc<wg_core::protection::flags::registry::SimpleFlagRegistry>,
    ) -> Result<Self, String> {
        let server = Arc::new(server);
        let regions = Arc::new(RegionContainer::new());

        let mut config = wg_core::config::ConfigurationManager::new(&config_dir);
        let worlds: Vec<String> = server
            .get_all_worlds()
            .iter()
            .map(crate::player::world_resource_name)
            .collect();
        if let Err(error) = config.load(&worlds) {
            wg_core::world_guard::log_warning(&format!("failed to load configuration: {error}"));
        }
        let config = Arc::new(config);

        // Load a `regions.yml` for every world the server knows about.
        //
        // WorldGuard does this lazily, on first query. Doing it eagerly is
        // equivalent here because the plugin only runs once the server has
        // finished loading its worlds, and it means a corrupt region file is
        // reported at startup rather than on the player's first block break.
        let driver =
            DirectoryYamlDriver::new(config_dir.join("regions"), "regions.yml", flags.clone());
        for world in server.get_all_worlds() {
            let name = crate::player::world_resource_name(&world);
            match regions.load_checked(&name, driver.get(&name), flags.as_ref()) {
                Ok(manager) => {
                    for region in manager.all() {
                        for flag in region.flags().keys() {
                            if let Some(limitation) = crate::capabilities::limitation(flag) {
                                wg_core::world_guard::log_warning(&format!(
                                    "Region '{name}/{}', flag '{flag}': {limitation}",
                                    region.id()
                                ));
                            }
                        }
                    }
                }
                Err(error) => {
                    // Keep listeners installed: a missing manager fails closed in
                    // RegionQuery and cannot overwrite the unreadable region file.
                    wg_core::world_guard::log_warning(&format!(
                        "Regions unavailable for world '{name}': {error}. Region actions are denied until the file is fixed and regions are reloaded."
                    ));
                }
            }
        }

        Ok(Self {
            server,
            config_dir,
            regions,
            config,
        })
    }

    /// The server handle, shared with every [`crate::player::PumpkinPlayer`].
    pub fn server(&self) -> Arc<Server> {
        self.server.clone()
    }

    /// The loaded configuration, keyed by world.
    pub fn configuration(&self) -> Arc<wg_core::config::ConfigurationManager> {
        self.config.clone()
    }

    /// Reload clean managers and retry worlds that failed their initial read.
    pub fn reload_regions(
        &self,
        flags: Arc<wg_core::protection::flags::registry::SimpleFlagRegistry>,
    ) -> Result<(), String> {
        let dirty: Vec<_> = self
            .regions
            .loaded()
            .iter()
            .filter_map(|world| self.regions.get(world))
            .filter(|manager| manager.has_changed() || manager.save_failed())
            .map(|manager| manager.name().to_string())
            .collect();
        if !dirty.is_empty() {
            return Err(format!(
                "Reload refused: unsaved changes or save failures in {}. Save explicitly first; no worlds were reloaded.",
                dirty.join(", ")
            ));
        }
        let driver = DirectoryYamlDriver::new(
            self.config_dir.join("regions"),
            "regions.yml",
            flags.clone(),
        );
        let mut failures = Vec::new();
        for world in self.server.get_all_worlds() {
            let name = crate::player::world_resource_name(&world);
            let result = match self.regions.get(&name) {
                Some(manager) => manager.load(flags.as_ref()),
                None => self
                    .regions
                    .load_checked(&name, driver.get(&name), flags.as_ref())
                    .map(|_| ()),
            };
            if let Err(error) = result {
                failures.push(format!("{name}: {error}"));
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Region reload failed: {}. Other worlds may have reloaded; failed reads preserve existing protection.",
                failures.join("; ")
            ))
        }
    }
}

impl std::fmt::Debug for PumpkinPlatform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PumpkinPlatform")
            .field("config_dir", &self.config_dir)
            .finish()
    }
}

impl WorldGuardPlatform for PumpkinPlatform {
    fn platform_name(&self) -> &'static str {
        "Pumpkin"
    }

    fn platform_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    fn config_dir(&self) -> PathBuf {
        self.config_dir.clone()
    }

    fn load(&self) {
        self.broadcast_notification_raw("&eWorldGuard has been reloaded.");
    }

    fn unload(&self) {
        // Clean managers must not overwrite externally edited files on shutdown.
        for world in self.regions.loaded() {
            if let Some(manager) = self.regions.get(&world)
                && manager.has_changed()
                && let Err(error) = manager.save()
            {
                wg_core::world_guard::log_warning(&format!(
                    "Failed to save regions for '{world}' during unload: {error}"
                ));
            }
        }
    }

    fn default_game_mode(&self) -> GameMode {
        crate::player::from_pumpkin_gamemode(self.server.get_default_gamemode())
    }

    fn broadcast_notification_raw(&self, message: &str) {
        for player in self
            .server
            .get_all_players()
            .into_iter()
            .filter(crate::player::receives_notifications)
        {
            player.send_system_message(crate::player::legacy(message), false);
        }
    }

    fn broadcast_notification_component(&self, component: &TextComponent) {
        for player in self
            .server
            .get_all_players()
            .into_iter()
            .filter(crate::player::receives_notifications)
        {
            player.send_system_message(wg_text::to_pumpkin(component), false);
        }
    }

    fn world_names(&self) -> Vec<String> {
        self.server
            .get_all_worlds()
            .iter()
            .map(crate::player::world_resource_name)
            .collect()
    }

    fn world_min_y(&self, world: &str) -> i32 {
        crate::player::world_by_name(&self.server, world)
            .map(|world| world.get_min_y())
            .unwrap_or(DEFAULT_MIN_Y)
    }

    fn world_max_y(&self, _world: &str) -> i32 {
        DEFAULT_MAX_Y
    }

    fn spawn_protection_bounds(&self, _world: &str) -> Option<((i32, i32), (i32, i32))> {
        // Pumpkin exposes no server-level spawn-protection radius, and the
        // vanilla `spawn-protection` gamerule is not reachable from a plugin.
        // Without a radius WorldGuard protects nothing, so this reports none.
        None
    }

    fn check_bypass(&self, player: &dyn LocalPlayer, _world: &str) -> bool {
        // The release API has no world-scoped permission lookup.
        player.has_permission(crate::nodes::BYPASS)
    }

    fn match_players(
        &self,
        _source: &Arc<dyn Actor>,
        filter: &str,
    ) -> Result<Vec<Arc<dyn LocalPlayer>>, String> {
        let online = online_players(&self.server);
        // `@name` is an exact match; anything else is a prefix, matching
        // `StringMatcher`'s use of the server's own `getPlayer`.
        if let Some(exact) = filter.strip_prefix('@') {
            return Ok(online
                .into_iter()
                .filter(|p| p.name().eq_ignore_ascii_case(exact))
                .collect());
        }
        if filter.eq_ignore_ascii_case("*") {
            return Ok(online);
        }
        Ok(online
            .into_iter()
            .filter(|p| p.name().to_lowercase().starts_with(&filter.to_lowercase()))
            .collect())
    }

    fn replace_macros(&self, actor: &Arc<dyn Actor>, message: &str) -> String {
        // Port of `StringMatcher#replaceMacros`: `%player%` is the sender's
        // name, `%world%` the world they are in.
        let world = actor.world_name().unwrap_or_default();
        message
            .replace("%player%", &actor.name())
            .replace("%world%", &world)
    }

    fn region_container(&self) -> Arc<RegionContainer> {
        self.regions.clone()
    }
}
