//! The Pumpkin implementation of [`WorldGuardPlatform`].
//!
//! This is the single seam between `wg-core` and the server: worlds, players,
//! configuration storage and region persistence are all reached through it.
//!
//! The synchronous core delegates asynchronous host work through callback adapters.

use std::path::PathBuf;
use std::sync::Arc;

use pumpkin_plugin_api::server::Server;
use wg_core::local_player::{Actor, GameMode, LocalPlayer};
use wg_core::platform::WorldGuardPlatform;
use wg_core::protection::managers::{
    DirectoryYamlDriver, RegionContainer, RegionDatabase, StorageError,
};
use wg_core::protection::regions::ProtectedRegion;
use wg_core::text::TextComponent;

use crate::capabilities::{OptionalFlags, RIDE_OPTION, SNOWMAN_TRAILS_OPTION};
use crate::player::online_players;
use crate::text as wg_text;

/// Minecraft's overworld build bounds, used for a world that is not loaded.
const DEFAULT_MIN_Y: i32 = -64;
const DEFAULT_MAX_Y: i32 = 319;

/// Group domains require a membership API that the pinned host does not expose.
/// Refuse the whole snapshot rather than interpreting an unknown group as empty.
#[derive(Debug)]
struct SupportedDomainDatabase {
    inner: Arc<dyn RegionDatabase>,
}

impl SupportedDomainDatabase {
    fn validate(&self, regions: &[Arc<ProtectedRegion>]) -> Result<(), StorageError> {
        for region in regions {
            if !region.owners().groups().is_empty() || !region.members().groups().is_empty() {
                return Err(StorageError::Conflict {
                    message: format!(
                        "Region '{}' uses permission-group owners or members, which this host cannot resolve. Replace those domains with explicit player UUIDs and reload; the region file has not been changed.",
                        region.id()
                    ),
                });
            }
        }
        Ok(())
    }
}

impl RegionDatabase for SupportedDomainDatabase {
    fn name(&self) -> String {
        self.inner.name()
    }

    fn load_all(
        &self,
        flags: &dyn wg_core::protection::flags::registry::FlagRegistry,
    ) -> Result<Vec<Arc<ProtectedRegion>>, StorageError> {
        let regions = self.inner.load_all(flags)?;
        self.validate(&regions)?;
        Ok(regions)
    }

    fn save_all(&self, regions: &[Arc<ProtectedRegion>]) -> Result<(), StorageError> {
        self.validate(regions)?;
        self.inner.save_all(regions)
    }
}

/// The Pumpkin platform.
pub struct PumpkinPlatform {
    /// Shared by every [`PumpkinPlayer`], which needs it to resolve a teleport
    /// destination world. `Server` is a WIT handle and is not `Clone`.
    server: Arc<Server>,
    config_dir: PathBuf,
    regions: Arc<RegionContainer>,
    /// Loaded once during `new`; each world's file is then read on first use.
    config: Arc<wg_core::config::ConfigurationManager>,
    optional_flags: OptionalFlags,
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
        let optional_flags = OptionalFlags {
            ride: config.global().read_boolean(RIDE_OPTION, false),
            snowman_trails: config.global().read_boolean(SNOWMAN_TRAILS_OPTION, false),
        };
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
            if let Some(error) = &config.get(&name).load_error {
                wg_core::world_guard::log_warning(&format!(
                    "Protection unavailable for '{name}' because its configuration could not be read: {error}. Repair the configuration and restart; region files will not be saved."
                ));
                continue;
            }
            let database = Arc::new(SupportedDomainDatabase {
                inner: driver.get(&name),
            });
            match regions.load_checked(&name, database, flags.as_ref()) {
                Ok(manager) => {
                    for region in manager.all() {
                        for flag in region.flags().keys() {
                            if let Some(limitation) = optional_flags.limitation(flag) {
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
            optional_flags,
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

    /// Optional listeners and flag availability are fixed at startup.
    pub fn optional_flags(&self) -> OptionalFlags {
        self.optional_flags
    }

    fn ensure_regions_clean(&self) -> Result<(), String> {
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
        Ok(())
    }

    /// Reload configuration and then region data, without discarding dirty edits.
    pub fn reload(
        &self,
        flags: Arc<wg_core::protection::flags::registry::SimpleFlagRegistry>,
    ) -> Result<(), String> {
        self.ensure_regions_clean()?;
        let worlds: Vec<_> = self
            .server
            .get_all_worlds()
            .iter()
            .map(crate::player::world_resource_name)
            .collect();
        self.config.reload(&worlds).map_err(|error| format!(
            "Configuration reload failed: {error}. Previous configuration and regions remain active."
        ))?;
        if let Some(sessions) = crate::try_sessions() {
            sessions.set_disable_permission_cache(self.config.disable_permission_cache());
        }
        self.reload_regions(flags)
            .map_err(|error| format!("Configuration reloaded, but {error}"))
    }

    /// Reload clean managers and retry worlds that failed their initial read.
    pub fn reload_regions(
        &self,
        flags: Arc<wg_core::protection::flags::registry::SimpleFlagRegistry>,
    ) -> Result<(), String> {
        self.ensure_regions_clean()?;
        let driver = DirectoryYamlDriver::new(
            self.config_dir.join("regions"),
            "regions.yml",
            flags.clone(),
        );
        let mut failures = Vec::new();
        for world in self.server.get_all_worlds() {
            let name = crate::player::world_resource_name(&world);
            if let Some(error) = &self.config.get(&name).load_error {
                failures.push(format!(
                    "{name}: configuration unavailable ({error}); repair it and restart"
                ));
                continue;
            }
            let result = match self.regions.get(&name) {
                Some(manager) => manager.load(flags.as_ref()),
                None => self
                    .regions
                    .load_checked(
                        &name,
                        Arc::new(SupportedDomainDatabase {
                            inner: driver.get(&name),
                        }),
                        flags.as_ref(),
                    )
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
        let message = message.to_string();
        crate::player::notify_players(&self.server, move || crate::player::legacy(&message));
    }

    fn broadcast_notification_component(&self, component: &TextComponent) {
        let component = component.clone();
        crate::player::notify_players(&self.server, move || wg_text::to_pumpkin(&component));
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

    fn world_max_y(&self, world: &str) -> i32 {
        // The host reports the exclusive build limit; WorldEdit's maximum is inclusive.
        crate::player::world_by_name(&self.server, world)
            .map(|world| world.get_max_y() - 1)
            .unwrap_or(DEFAULT_MAX_Y)
    }

    fn spawn_protection_bounds(&self, world: &str) -> Option<((i32, i32), (i32, i32))> {
        // `BukkitWorldGuardPlatform#getSpawnProtection`: only the server's first world has
        // spawn protection, a square of the configured radius around its spawn.
        let first = self.server.get_all_worlds().into_iter().next()?;
        if !crate::player::world_resource_name(&first).eq_ignore_ascii_case(world) {
            return None;
        }
        spawn_square(
            self.server.get_spawn_protection_radius(),
            first.get_spawn_location().pos,
        )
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

/// The square `radius` blocks around `spawn`, or none for a radius of zero.
fn spawn_square(
    radius: u32,
    spawn: pumpkin_plugin_api::common::BlockPos,
) -> Option<((i32, i32), (i32, i32))> {
    let radius = i32::try_from(radius).ok().filter(|radius| *radius > 0)?;
    Some((
        (
            spawn.x.saturating_sub(radius),
            spawn.z.saturating_sub(radius),
        ),
        (
            spawn.x.saturating_add(radius),
            spawn.z.saturating_add(radius),
        ),
    ))
}

#[cfg(test)]
mod spawn_tests {
    use super::spawn_square;
    use pumpkin_plugin_api::common::BlockPos;

    #[test]
    fn spawn_protection_is_a_square_of_the_radius_and_off_at_zero() {
        let spawn = BlockPos {
            x: 10,
            y: 64,
            z: -5,
        };
        assert_eq!(spawn_square(0, spawn), None);
        assert_eq!(spawn_square(16, spawn), Some(((-6, -21), (26, 11))));
    }
}

#[cfg(test)]
mod domain_tests {
    use super::*;
    use wg_core::protection::flags::{builtin, registry::SimpleFlagRegistry, value::State};
    use wg_core::protection::managers::QueryOption;
    use wg_core::util::locations::Location;

    #[test]
    fn unsupported_groups_are_not_published_or_saved_and_reloads_preserve_protection() {
        let root = std::env::temp_dir().join(format!("wg-group-store-{}", std::process::id()));
        let path = root.join("world/regions.yml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let flags = Arc::new(SimpleFlagRegistry::new());
        builtin::register_all(flags.as_ref());
        let driver = DirectoryYamlDriver::new(&root, "regions.yml", flags.clone());
        let database = Arc::new(SupportedDomainDatabase {
            inner: driver.get("world"),
        });
        let invalid = "regions:\n    __global__:\n        type: global\n        members:\n            groups: [builders]\n        flags:\n            pvp: deny\n";
        std::fs::write(&path, invalid).unwrap();
        let container = Arc::new(RegionContainer::new());
        let error = container
            .load_checked("world", database.clone(), flags.as_ref())
            .unwrap_err();
        assert!(error.to_string().contains("explicit player UUIDs"));
        assert!(container.get("world").is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);

        let good = "regions:\n    __global__:\n        type: global\n        flags:\n            pvp: deny\n";
        std::fs::write(&path, good).unwrap();
        let manager = container
            .load_checked("world", database.clone(), flags.as_ref())
            .unwrap();
        std::fs::write(&path, invalid).unwrap();
        assert!(manager.load(flags.as_ref()).is_err());
        assert!(manager.ensure_writable().is_err());
        assert!(manager.save().is_err());
        let config = wg_core::config::WorldConfiguration::new("world", &root);
        assert_eq!(
            container
                .create_query()
                .applicable_regions(
                    &Location::new("world", 0., 0., 0.),
                    QueryOption::None,
                    &config,
                )
                .query_state(None, std::slice::from_ref(&*builtin::PVP)),
            Some(State::Deny),
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);

        let region = ProtectedRegion::global("__global__").unwrap();
        region.update_owners(|domain| domain.add_group("owners"));
        assert!(database.save_all(&[region]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
        std::fs::write(&path, good).unwrap();
        manager.load(flags.as_ref()).unwrap();
        manager.ensure_writable().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }
}
