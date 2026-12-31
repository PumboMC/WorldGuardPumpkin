//! Configuration, ported from `com.sk89q.worldguard.config`.
//!
//! WorldGuard keeps two files: a global `config.yml` and one
//! `worlds/<world>/config.yml` per world, where the per-world file overrides
//! the global one. Both are read through the same dotted-path helpers, and a
//! key absent from the per-world file falls back to the global value — the
//! inheritance `YamlWorldConfiguration` implements.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use crate::blacklist::Blacklist;
use crate::yaml::{Value, YamlFormat, YamlProcessor};

/// The header of `config.yml`, verbatim from `ConfigurationManager`.
pub const CONFIG_HEADER: &str = "\
#
# WorldGuard's main configuration file
#
# This is the global configuration file. Anything placed into here will
# be applied to all worlds. However, each world has its own configuration
# file to allow you to replace most settings in here for that world only.
#
# About editing this file:
# - DO NOT USE TABS. You MUST use spaces or the server will complain. If
#   you use an editor like Notepad++ (recommended for Windows users), you
#   must configure it to \"replace tabs with spaces.\" In Notepad++, this can
#   be changed in Settings > Preferences > Language Menu.
# - Don't get rid of the indents. They are indented so some entries are
#   in categories (like \"enforce-single-session\" is in the \"protection\"
#   category.
# - If you want to check the format of this file before putting it
#   into WorldGuard, paste it into http://yaml-online-parser.appspot.com/
#   and see if it gives \"ERROR:\".
# - Lines starting with # are comments and so they are ignored.
";

/// The header of a per-world `config.yml`.
pub const WORLD_CONFIG_HEADER: &str = "\
#
# WorldGuard's world configuration file
#
# This is a world configuration file. Anything placed into here will only
# affect this world. If you don't put anything in this file, then the
# settings will be inherited from the main configuration file.
#
# If you see {} below, that means that there are NO entries in this file.
# Remove the {} and add your own entries.
#
";

/// The global settings, ported from `YamlConfigurationManager`.
#[derive(Clone, Debug)]
pub struct GlobalConfiguration {
    pub use_regions_creature_spawn_event: bool,
    pub use_regions_pre_creature_spawn_event: bool,
    pub activity_halt_toggle: bool,
    pub use_god_permission: bool,
    pub use_god_group: bool,
    pub use_amphibious_group: bool,
    pub use_player_move: bool,
    pub use_player_teleports: bool,
    pub deop_on_join: bool,
    pub block_in_game_op: bool,
    pub migrate_regions_to_uuid: bool,
    pub keep_unresolved_names: bool,
    pub particle_effects: bool,
    pub disable_permission_cache: bool,
    pub disable_default_bypass: bool,
    pub announce_bypass_status: bool,
    pub host_keys: BTreeMap<String, String>,
    pub host_keys_allow_fml_clients: bool,
    /// `true` when `regions.sql.use` was set.
    pub use_sql_database: bool,
    pub sql_dsn: String,
    pub sql_username: String,
    pub sql_password: String,
    pub sql_table_prefix: String,
    /// `custom-metrics-charts`; bStats only, so it is read but unused here.
    pub custom_metrics_charts: bool,
}

impl Default for GlobalConfiguration {
    fn default() -> Self {
        Self {
            use_regions_creature_spawn_event: true,
            use_regions_pre_creature_spawn_event: true,
            activity_halt_toggle: false,
            use_god_permission: false,
            use_god_group: false,
            use_amphibious_group: false,
            use_player_move: true,
            use_player_teleports: true,
            deop_on_join: false,
            block_in_game_op: false,
            migrate_regions_to_uuid: true,
            keep_unresolved_names: true,
            particle_effects: true,
            disable_permission_cache: false,
            disable_default_bypass: false,
            announce_bypass_status: false,
            host_keys: BTreeMap::new(),
            host_keys_allow_fml_clients: false,
            use_sql_database: false,
            sql_dsn: "jdbc:mysql://localhost/worldguard".to_string(),
            sql_username: "worldguard".to_string(),
            sql_password: "worldguard".to_string(),
            sql_table_prefix: String::new(),
            custom_metrics_charts: true,
        }
    }
}

/// A world's settings.
///
/// The field list is `WorldConfiguration` plus the Bukkit-only keys, and each
/// field's default matches the table in `BukkitWorldConfiguration`.
#[derive(Clone, Debug)]
pub struct WorldConfiguration {
    pub world_name: String,
    /// A read/parse failure makes protection unavailable, never default-permissive.
    pub load_error: Option<String>,
    pub blacklist_file: PathBuf,

    pub summary_on_start: bool,
    pub op_permissions: bool,
    pub build_permissions: bool,
    pub build_permission_deny_message: String,
    pub strict_entity_spawn: bool,
    pub ignore_hopper_move_events: bool,
    pub break_denied_hoppers: bool,
    pub use_paper_entity_origin: bool,

    pub item_durability: bool,
    pub remove_infinite_stacks: bool,
    pub disable_exp_drops: bool,
    pub use_max_priority_association: bool,

    pub block_potions: Vec<String>,
    pub block_potions_always: bool,
    pub disable_conduit_effects: bool,

    pub simulate_sponge: bool,
    /// `max(1, radius) - 1`, so the default `3` yields `2`.
    pub sponge_radius: i32,
    pub redstone_sponges: bool,

    pub pumpkin_scuba: bool,
    pub disable_health_regain: bool,

    pub no_physics_gravel: bool,
    pub no_physics_sand: bool,
    pub rope_ladders: bool,
    pub allow_portal_anywhere: bool,
    pub prevent_water_damage: Vec<String>,

    pub block_tnt_explosions: bool,
    pub block_tnt_block_damage: bool,
    pub block_lighter: bool,

    pub prevent_lava_fire: bool,
    pub disable_fire_spread: bool,
    pub disable_fire_spread_blocks: Vec<String>,
    pub allowed_lava_spread_over: Vec<String>,

    pub block_creeper_explosions: bool,
    pub block_creeper_block_damage: bool,
    pub block_wither_explosions: bool,
    pub block_wither_block_damage: bool,
    pub block_wither_skull_explosions: bool,
    pub block_wither_skull_block_damage: bool,
    pub block_enderdragon_block_damage: bool,
    pub block_enderdragon_portal_creation: bool,
    pub block_fireball_explosions: bool,
    pub block_fireball_block_damage: bool,
    pub block_wind_charge_explosions: bool,
    pub anti_wolf_dumbness: bool,
    pub allow_tamed_spawns: bool,
    pub disable_enderman_griefing: bool,
    pub disable_snowman_trails: bool,
    pub block_entity_painting_destroy: bool,
    pub block_entity_item_frame_destroy: bool,
    pub block_entity_armor_stand_destroy: bool,
    pub block_plugin_spawning: bool,
    pub block_ground_slimes: bool,
    pub block_other_explosions: bool,
    pub block_zombie_door_destruction: bool,
    pub block_entity_vehicle_entry: bool,
    pub block_creature_spawn: Vec<String>,

    pub disable_fall_damage: bool,
    pub disable_lava_damage: bool,
    pub disable_fire_damage: bool,
    pub disable_lightning_damage: bool,
    pub disable_drowning_damage: bool,
    pub disable_suffocation_damage: bool,
    pub disable_contact_damage: bool,
    pub teleport_on_suffocation: bool,
    pub disable_void_damage: bool,
    pub teleport_on_void: bool,
    pub safe_fall_on_void: bool,
    pub disable_explosion_damage: bool,
    pub disable_mob_damage: bool,
    pub disable_death_messages: bool,

    pub sign_chest_protection: bool,
    pub disable_sign_chest_protection_check: bool,

    pub disable_creature_crop_trampling: bool,
    pub disable_player_crop_trampling: bool,
    pub disable_creature_turtle_egg_trampling: bool,
    pub disable_player_turtle_egg_trampling: bool,
    pub disable_creature_sniffer_egg_trampling: bool,
    pub disable_player_sniffer_egg_trampling: bool,

    pub disallowed_lightning_blocks: Vec<String>,
    pub prevent_lightning_fire: bool,
    pub disable_thunder: bool,
    pub disable_weather: bool,
    pub disable_pig_zap: bool,
    pub disable_villager_zap: bool,
    pub disable_creeper_power: bool,
    pub always_raining: bool,
    pub always_thundering: bool,

    pub disable_mushroom_spread: bool,
    pub disable_ice_melting: bool,
    pub disable_snow_melting: bool,
    pub disable_snow_formation: bool,
    pub disable_ice_formation: bool,
    pub disable_leaf_decay: bool,
    pub disable_grass_growth: bool,
    pub disable_mycelium_spread: bool,
    pub disable_vine_growth: bool,
    pub disable_rock_growth: bool,
    pub disable_sculk_growth: bool,
    pub disable_crop_growth: bool,
    pub disable_soil_dehydration: bool,
    pub disable_soil_moisture_change: bool,
    pub disable_coral_block_fade: bool,
    pub disable_copper_block_fade: bool,
    pub disable_lava_harden: bool,
    pub allowed_snow_fall_over: Vec<String>,

    pub use_regions: bool,
    pub region_invincibility_removes_mobs: bool,
    pub region_cancel_empty_chat_events: bool,
    pub region_nether_portal_protection: bool,
    pub force_default_title_times: bool,
    pub fake_player_build_override: bool,
    pub explosion_flag_cancellation: bool,
    pub high_freq_flags: bool,
    pub check_liquid_flow: bool,
    pub region_wand: String,
    pub max_claim_volume: i32,
    pub claim_only_inside_existing_regions: bool,
    pub set_parent_on_claim: String,
    pub bounded_location_flags: bool,
    pub max_region_count_per_player: i32,
    /// Per-group overrides of `max_region_count_per_player`.
    pub max_region_counts: BTreeMap<String, i32>,

    pub use_blacklist_as_whitelist: bool,
    pub blacklist_console_logging: bool,
    pub blacklist_database_logging: bool,
    pub blacklist_database_dsn: String,
    pub blacklist_database_user: String,
    pub blacklist_database_pass: String,
    pub blacklist_database_table: String,
    pub blacklist_file_logging: bool,
    pub blacklist_file_path: String,
    pub blacklist_file_open_files: i32,

    /// `event-handling.interaction-whitelist`.
    pub allow_all_interact: Vec<String>,
    /// `event-handling.emit-block-use-at-feet`.
    pub block_use_at_feet: Vec<String>,

    /// Transient toggle, not read from YAML.
    pub fire_spread_disable_toggle: bool,

    /// The parsed blacklist, loaded alongside the settings.
    pub blacklist: Blacklist,
}

impl WorldConfiguration {
    /// A configuration with WorldGuard's documented defaults.
    pub fn new(world_name: impl Into<String>, data_dir: &Path) -> Self {
        let world_name = world_name.into();
        Self {
            world_name: world_name.clone(),
            load_error: None,
            blacklist_file: data_dir
                .join("worlds")
                .join(&world_name)
                .join("blacklist.txt"),
            summary_on_start: true,
            op_permissions: true,
            build_permissions: false,
            // Java runs the default through `replaceColorMacros` on load, so
            // the in-memory default already carries legacy codes.
            build_permission_deny_message: crate::util::format::replace_color_macros(
                "&eSorry, but you are not permitted to do that here.",
            ),
            strict_entity_spawn: false,
            ignore_hopper_move_events: false,
            break_denied_hoppers: true,
            use_paper_entity_origin: false,
            item_durability: true,
            remove_infinite_stacks: false,
            disable_exp_drops: false,
            use_max_priority_association: false,
            block_potions: Vec::new(),
            block_potions_always: false,
            disable_conduit_effects: false,
            simulate_sponge: false,
            sponge_radius: 2,
            redstone_sponges: false,
            pumpkin_scuba: false,
            disable_health_regain: false,
            no_physics_gravel: false,
            no_physics_sand: false,
            rope_ladders: false,
            allow_portal_anywhere: false,
            prevent_water_damage: Vec::new(),
            block_tnt_explosions: false,
            block_tnt_block_damage: false,
            block_lighter: false,
            prevent_lava_fire: false,
            disable_fire_spread: false,
            disable_fire_spread_blocks: Vec::new(),
            allowed_lava_spread_over: Vec::new(),
            block_creeper_explosions: false,
            block_creeper_block_damage: false,
            block_wither_explosions: false,
            block_wither_block_damage: false,
            block_wither_skull_explosions: false,
            block_wither_skull_block_damage: false,
            block_enderdragon_block_damage: false,
            block_enderdragon_portal_creation: false,
            block_fireball_explosions: false,
            block_fireball_block_damage: false,
            block_wind_charge_explosions: false,
            anti_wolf_dumbness: false,
            allow_tamed_spawns: true,
            disable_enderman_griefing: false,
            disable_snowman_trails: false,
            block_entity_painting_destroy: false,
            block_entity_item_frame_destroy: false,
            block_entity_armor_stand_destroy: false,
            block_plugin_spawning: true,
            block_ground_slimes: false,
            block_other_explosions: false,
            block_zombie_door_destruction: false,
            block_entity_vehicle_entry: false,
            block_creature_spawn: Vec::new(),
            disable_fall_damage: false,
            disable_lava_damage: false,
            disable_fire_damage: false,
            disable_lightning_damage: false,
            disable_drowning_damage: false,
            disable_suffocation_damage: false,
            disable_contact_damage: false,
            teleport_on_suffocation: false,
            disable_void_damage: false,
            teleport_on_void: false,
            safe_fall_on_void: false,
            disable_explosion_damage: false,
            disable_mob_damage: false,
            disable_death_messages: false,
            sign_chest_protection: false,
            disable_sign_chest_protection_check: true,
            disable_creature_crop_trampling: false,
            disable_player_crop_trampling: false,
            disable_creature_turtle_egg_trampling: false,
            disable_player_turtle_egg_trampling: false,
            disable_creature_sniffer_egg_trampling: false,
            disable_player_sniffer_egg_trampling: false,
            disallowed_lightning_blocks: Vec::new(),
            prevent_lightning_fire: false,
            disable_thunder: false,
            disable_weather: false,
            disable_pig_zap: false,
            disable_villager_zap: false,
            disable_creeper_power: false,
            always_raining: false,
            always_thundering: false,
            disable_mushroom_spread: false,
            disable_ice_melting: false,
            disable_snow_melting: false,
            disable_snow_formation: false,
            disable_ice_formation: false,
            disable_leaf_decay: false,
            disable_grass_growth: false,
            disable_mycelium_spread: false,
            disable_vine_growth: false,
            disable_rock_growth: false,
            disable_sculk_growth: false,
            disable_crop_growth: false,
            disable_soil_dehydration: false,
            disable_soil_moisture_change: false,
            disable_coral_block_fade: false,
            disable_copper_block_fade: false,
            disable_lava_harden: false,
            allowed_snow_fall_over: Vec::new(),
            use_regions: true,
            region_invincibility_removes_mobs: false,
            region_cancel_empty_chat_events: true,
            region_nether_portal_protection: true,
            force_default_title_times: true,
            fake_player_build_override: true,
            explosion_flag_cancellation: true,
            high_freq_flags: false,
            check_liquid_flow: false,
            region_wand: "minecraft:leather".to_string(),
            max_claim_volume: 30000,
            claim_only_inside_existing_regions: false,
            set_parent_on_claim: String::new(),
            bounded_location_flags: false,
            max_region_count_per_player: 7,
            max_region_counts: BTreeMap::new(),
            use_blacklist_as_whitelist: false,
            blacklist_console_logging: true,
            blacklist_database_logging: false,
            blacklist_database_dsn: "jdbc:mysql://localhost:3306/minecraft".to_string(),
            blacklist_database_user: "root".to_string(),
            blacklist_database_pass: String::new(),
            blacklist_database_table: "blacklist_events".to_string(),
            blacklist_file_logging: false,
            blacklist_file_path: "worldguard/logs/%Y-%m-%d.log".to_string(),
            blacklist_file_open_files: 10,
            allow_all_interact: Vec::new(),
            block_use_at_feet: Vec::new(),
            fire_spread_disable_toggle: false,
            blacklist: Blacklist::new(false),
        }
    }

    /// The effective region limit for a player.
    ///
    /// Port of `WorldConfiguration#getMaxRegionCount`: the maximum across the
    /// player's groups, falling back to the default.
    pub fn max_region_count(&self, groups: &[String]) -> i32 {
        let mut max = -1;
        for group in groups {
            if let Some(count) = self.max_region_counts.get(group) {
                max = max.max(*count);
            }
        }
        if max <= -1 {
            self.max_region_count_per_player
        } else {
            max
        }
    }

    /// Whether the chest-protection override permissions apply.
    ///
    /// Either of the two node spellings bypasses sign chest protection.
    pub const CHEST_OVERRIDE_PERMISSIONS: [&'static str; 2] = [
        "worldguard.chest-protection.override",
        "worldguard.override.chest-protection",
    ];

    /// Whether a player bypasses chest protection.
    pub fn chest_protection_overridden(&self, permissions: impl Fn(&str) -> bool) -> bool {
        Self::CHEST_OVERRIDE_PERMISSIONS
            .iter()
            .any(|node| permissions(node))
    }
}

/// Read a value with the per-world file taking precedence.
///
/// Port of `YamlWorldConfiguration`'s getters: the child value wins when it is
/// present and non-null, otherwise the parent's.
fn read(parent: &YamlProcessor, child: &YamlProcessor, path: &str) -> Option<Value> {
    let own = child.get_property(path).cloned();
    match own {
        Some(Value::Null) | None => parent.get_property(path).cloned(),
        Some(value) => Some(value),
    }
}

fn read_bool(parent: &YamlProcessor, child: &YamlProcessor, path: &str, default: bool) -> bool {
    read(parent, child, path)
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

fn read_string(parent: &YamlProcessor, child: &YamlProcessor, path: &str, default: &str) -> String {
    read(parent, child, path)
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| default.to_string())
}

fn read_int(parent: &YamlProcessor, child: &YamlProcessor, path: &str, default: i32) -> i32 {
    read(parent, child, path)
        .and_then(|v| v.as_i64())
        .map(|v| v as i32)
        .unwrap_or(default)
}

fn read_strings(parent: &YamlProcessor, child: &YamlProcessor, path: &str) -> Vec<String> {
    read(parent, child, path)
        .and_then(|v| v.as_seq().map(|items| items.to_vec()))
        .map(|items| {
            items
                .iter()
                .map(|item| match item {
                    Value::Str(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect()
        })
        .unwrap_or_default()
}

impl WorldConfiguration {
    /// Load a world's configuration from `config.yml` and `blacklist.txt`.
    ///
    /// `parent` is the global `config.yml`, whose values this world's file
    /// overrides. Every key and default matches
    /// `BukkitWorldConfiguration.loadConfiguration`.
    pub fn load(world_name: &str, parent: &YamlProcessor, data_dir: &Path) -> Self {
        let mut config = Self::new(world_name, data_dir);
        let world_dir = data_dir.join("worlds").join(world_name);
        let config_path = world_dir.join("config.yml");
        let mut child = YamlProcessor::new(config_path.clone(), true, YamlFormat::Extended);
        child.set_header(WORLD_CONFIG_HEADER);
        if let Err(err) = child.load() {
            config.load_error = Some(format!("{}: {err}", config_path.display()));
            crate::world_guard::log_warning(&format!(
                "Failed to load the configuration for '{world_name}': {err}"
            ));
            return config;
        }

        macro_rules! boolean {
            ($($field:ident => $key:literal),* $(,)?) => {
                $(config.$field = read_bool(parent, &child, $key, config.$field);)*
            };
        }

        boolean! {
            summary_on_start => "summary-on-start",
            op_permissions => "op-permissions",
            build_permissions => "build-permission-nodes.enable",
            strict_entity_spawn => "event-handling.block-entity-spawns-with-untraceable-cause",
            ignore_hopper_move_events => "event-handling.ignore-hopper-item-move-events",
            break_denied_hoppers => "event-handling.break-hoppers-on-denied-move",
            use_paper_entity_origin => "regions.use-paper-entity-origin",
            item_durability => "protection.item-durability",
            remove_infinite_stacks => "protection.remove-infinite-stacks",
            disable_exp_drops => "protection.disable-xp-orb-drops",
            use_max_priority_association => "protection.use-max-priority-association",
            block_potions_always => "gameplay.block-potions-overly-reliably",
            disable_conduit_effects => "gameplay.disable-conduit-effects",
            simulate_sponge => "simulation.sponge.enable",
            redstone_sponges => "simulation.sponge.redstone",
            pumpkin_scuba => "default.pumpkin-scuba",
            disable_health_regain => "default.disable-health-regain",
            no_physics_gravel => "physics.no-physics-gravel",
            no_physics_sand => "physics.no-physics-sand",
            rope_ladders => "physics.vine-like-rope-ladders",
            allow_portal_anywhere => "physics.allow-portal-anywhere",
            block_tnt_explosions => "ignition.block-tnt",
            block_tnt_block_damage => "ignition.block-tnt-block-damage",
            block_lighter => "ignition.block-lighter",
            prevent_lava_fire => "fire.disable-lava-fire-spread",
            disable_fire_spread => "fire.disable-all-fire-spread",
            block_creeper_explosions => "mobs.block-creeper-explosions",
            block_creeper_block_damage => "mobs.block-creeper-block-damage",
            block_wither_explosions => "mobs.block-wither-explosions",
            block_wither_block_damage => "mobs.block-wither-block-damage",
            block_wither_skull_explosions => "mobs.block-wither-skull-explosions",
            block_wither_skull_block_damage => "mobs.block-wither-skull-block-damage",
            block_enderdragon_block_damage => "mobs.block-enderdragon-block-damage",
            block_enderdragon_portal_creation => "mobs.block-enderdragon-portal-creation",
            block_fireball_explosions => "mobs.block-fireball-explosions",
            block_fireball_block_damage => "mobs.block-fireball-block-damage",
            block_wind_charge_explosions => "mobs.block-windcharge-explosions",
            anti_wolf_dumbness => "mobs.anti-wolf-dumbness",
            allow_tamed_spawns => "mobs.allow-tamed-spawns",
            disable_enderman_griefing => "mobs.disable-enderman-griefing",
            disable_snowman_trails => "mobs.disable-snowman-trails",
            block_entity_painting_destroy => "mobs.block-painting-destroy",
            block_entity_item_frame_destroy => "mobs.block-item-frame-destroy",
            block_entity_armor_stand_destroy => "mobs.block-armor-stand-destroy",
            block_plugin_spawning => "mobs.block-plugin-spawning",
            block_ground_slimes => "mobs.block-above-ground-slimes",
            block_other_explosions => "mobs.block-other-explosions",
            block_zombie_door_destruction => "mobs.block-zombie-door-destruction",
            block_entity_vehicle_entry => "mobs.block-vehicle-entry",
            disable_fall_damage => "player-damage.disable-fall-damage",
            disable_lava_damage => "player-damage.disable-lava-damage",
            disable_fire_damage => "player-damage.disable-fire-damage",
            disable_lightning_damage => "player-damage.disable-lightning-damage",
            disable_drowning_damage => "player-damage.disable-drowning-damage",
            disable_suffocation_damage => "player-damage.disable-suffocation-damage",
            disable_contact_damage => "player-damage.disable-contact-damage",
            teleport_on_suffocation => "player-damage.teleport-on-suffocation",
            disable_void_damage => "player-damage.disable-void-damage",
            teleport_on_void => "player-damage.teleport-on-void-falling",
            safe_fall_on_void => "player-damage.reset-fall-on-void-teleport",
            disable_explosion_damage => "player-damage.disable-explosion-damage",
            disable_mob_damage => "player-damage.disable-mob-damage",
            disable_death_messages => "player-damage.disable-death-messages",
            sign_chest_protection => "chest-protection.enable",
            disable_sign_chest_protection_check => "chest-protection.disable-off-check",
            disable_creature_crop_trampling => "crops.disable-creature-trampling",
            disable_player_crop_trampling => "crops.disable-player-trampling",
            disable_creature_turtle_egg_trampling => "turtle-egg.disable-creature-trampling",
            disable_player_turtle_egg_trampling => "turtle-egg.disable-player-trampling",
            disable_creature_sniffer_egg_trampling => "sniffer-egg.disable-creature-trampling",
            disable_player_sniffer_egg_trampling => "sniffer-egg.disable-player-trampling",
            prevent_lightning_fire => "weather.disable-lightning-strike-fire",
            disable_thunder => "weather.disable-thunderstorm",
            disable_weather => "weather.disable-weather",
            disable_pig_zap => "weather.disable-pig-zombification",
            disable_villager_zap => "weather.disable-villager-witchification",
            disable_creeper_power => "weather.disable-powered-creepers",
            always_raining => "weather.always-raining",
            always_thundering => "weather.always-thundering",
            disable_mushroom_spread => "dynamics.disable-mushroom-spread",
            disable_ice_melting => "dynamics.disable-ice-melting",
            disable_snow_melting => "dynamics.disable-snow-melting",
            disable_snow_formation => "dynamics.disable-snow-formation",
            disable_ice_formation => "dynamics.disable-ice-formation",
            disable_leaf_decay => "dynamics.disable-leaf-decay",
            disable_grass_growth => "dynamics.disable-grass-growth",
            disable_mycelium_spread => "dynamics.disable-mycelium-spread",
            disable_vine_growth => "dynamics.disable-vine-growth",
            disable_rock_growth => "dynamics.disable-rock-growth",
            disable_sculk_growth => "dynamics.disable-sculk-growth",
            disable_crop_growth => "dynamics.disable-crop-growth",
            disable_soil_dehydration => "dynamics.disable-soil-dehydration",
            disable_soil_moisture_change => "dynamics.disable-soil-moisture-change",
            disable_coral_block_fade => "dynamics.disable-coral-block-fade",
            disable_copper_block_fade => "dynamics.disable-copper-block-fade",
            disable_lava_harden => "dynamics.disable-lava-harden",
            use_regions => "regions.enable",
            region_invincibility_removes_mobs => "regions.invincibility-removes-mobs",
            region_cancel_empty_chat_events => "regions.cancel-chat-without-recipients",
            region_nether_portal_protection => "regions.nether-portal-protection",
            fake_player_build_override => "regions.fake-player-build-override",
            explosion_flag_cancellation => "regions.explosion-flags-block-entity-damage",
            high_freq_flags => "regions.high-frequency-flags",
            check_liquid_flow => "regions.protect-against-liquid-flow",
            claim_only_inside_existing_regions => "regions.claim-only-inside-existing-regions",
            bounded_location_flags => "regions.location-flags-only-inside-regions",
            use_blacklist_as_whitelist => "blacklist.use-as-whitelist",
            blacklist_console_logging => "blacklist.logging.console.enable",
            blacklist_database_logging => "blacklist.logging.database.enable",
            blacklist_file_logging => "blacklist.logging.file.enable",
        }

        config.force_default_title_times = read_bool(
            parent,
            &child,
            "regions.titles-always-use-default-times",
            true,
        );

        config.build_permission_deny_message =
            crate::util::format::replace_color_macros(&read_string(
                parent,
                &child,
                "build-permission-nodes.deny-message",
                &config.build_permission_deny_message,
            ));

        config.sponge_radius = read_int(parent, &child, "simulation.sponge.radius", 3).max(1) - 1;

        macro_rules! strings {
            ($($field:ident => $key:literal),* $(,)?) => {
                $(config.$field = read_strings(parent, &child, $key);)*
            };
        }
        strings! {
            block_potions => "gameplay.block-potions",
            prevent_water_damage => "physics.disable-water-damage-blocks",
            disable_fire_spread_blocks => "fire.disable-fire-spread-blocks",
            allowed_lava_spread_over => "fire.lava-spread-blocks",
            block_creature_spawn => "mobs.block-creature-spawn",
            disallowed_lightning_blocks => "weather.prevent-lightning-strike-blocks",
            allowed_snow_fall_over => "dynamics.snow-fall-blocks",
            allow_all_interact => "event-handling.interaction-whitelist",
            block_use_at_feet => "event-handling.emit-block-use-at-feet",
        }

        config.region_wand = read_string(parent, &child, "regions.wand", &config.region_wand);
        config.max_claim_volume = read_int(parent, &child, "regions.max-claim-volume", 30000);
        config.set_parent_on_claim = read_string(parent, &child, "regions.set-parent-on-claim", "");
        config.max_region_count_per_player = read_int(
            parent,
            &child,
            "regions.max-region-count-per-player.default",
            7,
        );

        // Per-group overrides, plus the `null` key Java stores for the default.
        config.max_region_counts = read(parent, &child, "regions.max-region-count-per-player")
            .and_then(|v| v.as_map().cloned())
            .map(|map| {
                map.into_iter()
                    .filter_map(|(group, value)| value.as_i64().map(|v| (group, v as i32)))
                    .collect()
            })
            .unwrap_or_default();
        config
            .max_region_counts
            .insert(String::new(), config.max_region_count_per_player);

        config.blacklist_database_dsn = read_string(
            parent,
            &child,
            "blacklist.logging.database.dsn",
            &config.blacklist_database_dsn,
        );
        config.blacklist_database_user = read_string(
            parent,
            &child,
            "blacklist.logging.database.user",
            &config.blacklist_database_user,
        );
        config.blacklist_database_pass = read_string(
            parent,
            &child,
            "blacklist.logging.database.pass",
            &config.blacklist_database_pass,
        );
        config.blacklist_database_table = read_string(
            parent,
            &child,
            "blacklist.logging.database.table",
            &config.blacklist_database_table,
        );
        config.blacklist_file_path = read_string(
            parent,
            &child,
            "blacklist.logging.file.path",
            &config.blacklist_file_path,
        );
        config.blacklist_file_open_files =
            read_int(parent, &child, "blacklist.logging.file.open-files", 10).max(1);

        // Legacy keys Java removes on load.
        let _ = child.remove_property("suppress-tick-sync-warnings");
        let _ = child.remove_property("protection.disable-obsidian-generators");
        if !config.simulate_sponge {
            let _ = child.remove_property("simulation");
        }
        if !config.sign_chest_protection {
            let _ = child.remove_property("chest-protection");
        }

        // The blacklist is separate from the settings but loaded with them.
        config.blacklist = Blacklist::new(config.use_blacklist_as_whitelist);
        match config.blacklist.load(&config.blacklist_file) {
            Ok(()) => {}
            // A world with no blacklist file is the normal state of a fresh
            // install, not a fault. Warning about it on every startup trains
            // people to ignore warnings. A file that exists but cannot be read
            // is a real problem and is reported.
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                config.load_error = Some(format!("{}: {err}", config.blacklist_file.display()));
                crate::world_guard::log_warning(&format!(
                    "Failed to load the blacklist for '{}': {err}",
                    config.world_name
                ));
            }
            Err(_) => {}
        }

        config
    }

    /// Write the world file back out.
    pub fn save(&self) -> std::io::Result<()> {
        let world_dir = self
            .blacklist_file
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut processor =
            YamlProcessor::new(world_dir.join("config.yml"), true, YamlFormat::Extended);
        processor.set_header(WORLD_CONFIG_HEADER);
        // Never replace an unreadable document with an empty one.
        processor.load().map_err(std::io::Error::other)?;
        processor.save().map(|_| ())
    }

    /// The lines printed by the startup summary, matching WorldGuard's.
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "Loaded configuration for world '{}'",
            self.world_name
        )];
        if !self.blacklist.is_empty() {
            lines.push(format!(
                "{} blacklist entr{} loaded",
                self.blacklist.item_count(),
                if self.blacklist.item_count() == 1 {
                    "y"
                } else {
                    "ies"
                }
            ));
        }
        lines.push(if self.block_tnt_explosions {
            "TNT ignition is blocked.".to_string()
        } else {
            "TNT ignition is PERMITTED.".to_string()
        });
        lines.push(if self.block_lighter {
            "Lighters are blocked.".to_string()
        } else {
            "Lighters are PERMITTED.".to_string()
        });
        lines.push(if self.prevent_lava_fire {
            "Lava fire is blocked.".to_string()
        } else {
            "Lava fire is PERMITTED.".to_string()
        });
        lines.push(if self.disable_fire_spread {
            "All fire spread is disabled.".to_string()
        } else if !self.disable_fire_spread_blocks.is_empty() {
            format!(
                "Fire spread is limited to {} block types.",
                self.disable_fire_spread_blocks.len()
            )
        } else {
            "Fire spread is UNRESTRICTED.".to_string()
        });
        lines
    }
}

/// Owns `config.yml` and every world's configuration.
///
/// Port of `ConfigurationManager` / `YamlConfigurationManager`.
#[derive(Debug)]
pub struct ConfigurationManager {
    data_dir: PathBuf,
    global: YamlProcessor,
    global_load_error: Option<String>,
    worlds: RwLock<BTreeMap<String, std::sync::Arc<WorldConfiguration>>>,
    reloaded: RwLock<Option<std::sync::Arc<ConfigurationManager>>>,
}

impl ConfigurationManager {
    /// Create a manager rooted at the plugin's data directory.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let mut global =
            YamlProcessor::new(data_dir.join("config.yml"), true, YamlFormat::Extended);
        global.set_header(CONFIG_HEADER);
        Self {
            data_dir,
            global,
            global_load_error: None,
            worlds: RwLock::new(BTreeMap::new()),
            reloaded: RwLock::new(None),
        }
    }

    /// The data directory.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The `worlds/` directory.
    pub fn worlds_data_dir(&self) -> PathBuf {
        self.data_dir.join("worlds")
    }

    /// Access to the global processor, for keys the callers read directly.
    pub fn global(&self) -> &YamlProcessor {
        &self.global
    }

    /// Whether the permission cache is disabled in the active global config,
    /// including after [`Self::reload`].
    pub fn disable_permission_cache(&self) -> bool {
        if let Some(current) = self
            .reloaded
            .read()
            .expect("reloaded configuration")
            .clone()
        {
            return current.disable_permission_cache();
        }
        self.global.read_boolean("disable-permission-cache", false)
    }

    /// Load the global configuration and every world's.
    pub fn load(&mut self, worlds: &[String]) -> Result<(), crate::yaml::LoadError> {
        *self.reloaded.write().expect("reloaded configuration") = None;
        self.global.set_header(CONFIG_HEADER);
        if let Err(error) = self.global.load() {
            self.global_load_error = Some(format!("{}: {error}", self.global.path().display()));
            self.worlds.write().expect("world configs").clear();
            return Err(error);
        }
        self.global_load_error = None;
        self.worlds.write().expect("world configs").clear();
        let mut errors = Vec::new();
        for world in worlds {
            if let Some(error) = &self.get(world).load_error {
                errors.push(error.clone());
            }
        }
        if !errors.is_empty() {
            return Err(crate::yaml::LoadError::Parse(crate::yaml::ParseError {
                line: 1,
                message: errors.join("; "),
            }));
        }
        Ok(())
    }

    /// Release every world's configuration.
    pub fn unload(&self) {
        if let Some(current) = self
            .reloaded
            .read()
            .expect("reloaded configuration")
            .clone()
        {
            current.unload();
            return;
        }
        self.worlds.write().expect("world configs").clear();
    }

    /// Publish a fully validated replacement for world configuration readers.
    /// Existing manager handles continue to observe the new snapshot.
    pub fn reload(&self, worlds: &[String]) -> Result<(), crate::yaml::LoadError> {
        let mut candidate = Self::new(&self.data_dir);
        candidate.load(worlds)?;
        if candidate.global.read_boolean("regions.sql.use", false) {
            return Err(crate::yaml::LoadError::Parse(crate::yaml::ParseError {
                line: 1,
                message: "SQL region storage is not supported".to_string(),
            }));
        }
        *self.reloaded.write().expect("reloaded configuration") =
            Some(std::sync::Arc::new(candidate));
        Ok(())
    }

    /// The configuration for a world, loading it on first use.
    pub fn get(&self, world: &str) -> std::sync::Arc<WorldConfiguration> {
        if let Some(current) = self
            .reloaded
            .read()
            .expect("reloaded configuration")
            .clone()
        {
            return current.get(world);
        }
        {
            let worlds = self.worlds.read().expect("world configs");
            if let Some(config) = worlds.get(world) {
                return config.clone();
            }
        }
        let config = if let Some(error) = &self.global_load_error {
            let mut config = WorldConfiguration::new(world, &self.data_dir);
            config.load_error = Some(error.clone());
            config
        } else {
            WorldConfiguration::load(world, &self.global, &self.data_dir)
        };
        let config = std::sync::Arc::new(config);
        let mut worlds = self.worlds.write().expect("world configs");
        worlds.insert(world.to_string(), config.clone());
        config
    }

    /// Every loaded world configuration.
    pub fn world_configs(&self) -> Vec<std::sync::Arc<WorldConfiguration>> {
        if let Some(current) = self
            .reloaded
            .read()
            .expect("reloaded configuration")
            .clone()
        {
            return current.world_configs();
        }
        self.worlds
            .read()
            .expect("world configs")
            .values()
            .cloned()
            .collect()
    }

    /// Read the global settings.
    pub fn global_settings(&mut self) -> GlobalConfiguration {
        let mut config = GlobalConfiguration::default();
        let mut get_bool = |processor: &mut YamlProcessor, key: &str, default: bool| {
            processor.get_boolean(key, default)
        };
        let _ = &mut get_bool;

        config.migrate_regions_to_uuid = self
            .global
            .get_boolean("regions.uuid-migration.perform-on-next-start", true);
        config.keep_unresolved_names = self
            .global
            .get_boolean("regions.uuid-migration.keep-names-that-lack-uuids", true);
        config.use_regions_creature_spawn_event = self
            .global
            .get_boolean("regions.use-creature-spawn-event", true);
        config.use_regions_pre_creature_spawn_event = self
            .global
            .get_boolean("regions.use-pre-creature-spawn-event", true);
        config.disable_default_bypass = self
            .global
            .get_boolean("regions.disable-bypass-by-default", false);
        config.announce_bypass_status = self
            .global
            .get_boolean("regions.announce-bypass-status", false);

        // `auto-invincible` falls back to the legacy key, which is then removed.
        let legacy = self.global.get_boolean("auto-invincible-permission", false);
        config.use_god_permission = self.global.get_boolean("auto-invincible", legacy);
        config.use_god_group = self.global.get_boolean("auto-invincible-group", false);
        config.use_amphibious_group = self.global.get_boolean("auto-no-drowning-group", false);
        let _ = self.global.remove_property("auto-invincible-permission");

        config.use_player_move = self.global.get_boolean("use-player-move-event", true);
        config.use_player_teleports = self.global.get_boolean("use-player-teleports", true);
        config.particle_effects = self.global.get_boolean("use-particle-effects", true);
        config.disable_permission_cache =
            self.global.get_boolean("disable-permission-cache", false);

        config.deop_on_join = self
            .global
            .get_boolean("security.deop-everyone-on-join", false);
        config.block_in_game_op = self
            .global
            .get_boolean("security.block-in-game-op-command", false);
        config.host_keys_allow_fml_clients = self
            .global
            .get_boolean("security.host-keys-allow-forge-clients", false);

        config.host_keys = self
            .global
            .get_property("host-keys")
            .and_then(|v| v.as_map().cloned())
            .map(|map| {
                map.into_iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.to_lowercase(), v.to_string())))
                    .collect()
            })
            .unwrap_or_default();

        config.use_sql_database = self.global.get_boolean("regions.sql.use", false);
        config.sql_dsn = self
            .global
            .get_string("regions.sql.dsn", "jdbc:mysql://localhost/worldguard");
        config.sql_username = self.global.get_string("regions.sql.username", "worldguard");
        config.sql_password = self.global.get_string("regions.sql.password", "worldguard");
        config.sql_table_prefix = self.global.get_string("regions.sql.table-prefix", "");
        if !config.use_sql_database {
            let _ = self.global.remove_property("regions.sql");
        } else {
            crate::world_guard::log_warning(
                "SQL support for WorldGuard region storage is deprecated for removal in a future version. Please migrate to YAML storage.",
            );
            crate::world_guard::log_warning(
                "For details, see https://worldguard.enginehub.org/en/latest/regions/storage/",
            );
        }

        config.custom_metrics_charts = self.global.get_boolean("custom-metrics-charts", true);

        let _ = self.global.remove_property("suppress-tick-sync-warnings");
        config
    }

    /// Turn off the one-shot UUID migration and persist the change.
    pub fn disable_uuid_migration(&mut self) {
        self.global
            .set_property("regions.uuid-migration.perform-on-next-start", false);
        if let Err(err) = self.global.save() {
            crate::world_guard::log_warning(&format!("Error saving configuration! {err}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!("wg-config-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn defaults_match_the_java_table() {
        let dir = temp_dir("defaults");
        let config = WorldConfiguration::new("world", &dir);
        assert!(config.use_regions);
        assert_eq!(config.max_claim_volume, 30000);
        assert_eq!(config.max_region_count_per_player, 7);
        assert_eq!(config.sponge_radius, 2);
        assert!(config.allow_tamed_spawns);
        assert!(config.block_plugin_spawning);
        assert!(config.region_cancel_empty_chat_events);
        assert!(config.region_nether_portal_protection);
        assert!(config.explosion_flag_cancellation);
        assert!(config.fake_player_build_override);
        assert!(config.disable_sign_chest_protection_check);
        assert!(!config.sign_chest_protection);
        assert!(!config.build_permissions);
        assert!(config.op_permissions);
        assert_eq!(config.region_wand, "minecraft:leather");
        assert_eq!(config.blacklist_file_open_files, 10);
        assert_eq!(
            config.build_permission_deny_message,
            "§eSorry, but you are not permitted to do that here."
        );
    }

    #[test]
    fn per_world_file_overrides_the_global_one() {
        let dir = temp_dir("override");
        std::fs::create_dir_all(dir.join("worlds").join("nether")).unwrap();
        std::fs::write(
            dir.join("config.yml"),
            "regions:\n    enable: true\n    max-claim-volume: 30000\nsign-chest-protection:\n    enable: true\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("worlds").join("nether").join("config.yml"),
            "regions:\n    max-claim-volume: 100\n    enable: false\nsign-chest-protection:\n    enable: false\n",
        )
        .unwrap();

        let mut manager = ConfigurationManager::new(&dir);
        manager.load(&["nether".to_string()]).unwrap();

        let config = manager.get("nether");
        assert_eq!(config.max_claim_volume, 100);
        assert!(!config.use_regions);
        assert!(!config.sign_chest_protection);
    }

    #[test]
    fn global_settings_use_java_defaults() {
        let dir = temp_dir("global");
        let mut manager = ConfigurationManager::new(&dir);
        manager.load(&[]).unwrap();
        let settings = manager.global_settings();

        assert!(settings.migrate_regions_to_uuid);
        assert!(settings.keep_unresolved_names);
        assert!(settings.use_player_move);
        assert!(settings.use_player_teleports);
        assert!(settings.particle_effects);
        assert!(settings.use_regions_creature_spawn_event);
        assert!(!settings.disable_default_bypass);
        assert!(!settings.announce_bypass_status);
        assert_eq!(settings.sql_dsn, "jdbc:mysql://localhost/worldguard");
        assert_eq!(settings.sql_username, "worldguard");
        assert_eq!(settings.sql_password, "worldguard");
    }

    #[test]
    fn legacy_invincible_key_is_used_then_removed() {
        let dir = temp_dir("legacy");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.yml"), "auto-invincible-permission: true\n").unwrap();
        let mut manager = ConfigurationManager::new(&dir);
        manager.load(&[]).unwrap();
        let settings = manager.global_settings();
        assert!(settings.use_god_permission);
        assert_eq!(
            manager.global().get_property("auto-invincible-permission"),
            None
        );
    }

    #[test]
    fn per_group_region_limits_take_the_maximum() {
        let dir = temp_dir("limits");
        let mut config = WorldConfiguration::new("world", &dir);
        config.max_region_count_per_player = 7;
        config.max_region_counts.insert("builders".to_string(), 20);
        config.max_region_counts.insert(String::new(), 7);

        assert_eq!(config.max_region_count(&["builders".to_string()]), 20);
        assert_eq!(config.max_region_count(&["miners".to_string()]), 7);
        assert_eq!(config.max_region_count(&[]), 7);
    }

    #[test]
    fn chest_override_accepts_either_node() {
        let dir = temp_dir("chest");
        let config = WorldConfiguration::new("world", &dir);
        assert!(
            config
                .chest_protection_overridden(|node| node == "worldguard.override.chest-protection")
        );
        assert!(
            config
                .chest_protection_overridden(|node| node == "worldguard.chest-protection.override")
        );
        assert!(!config.chest_protection_overridden(|_| false));
    }

    #[test]
    fn summary_lines_report_the_toggles() {
        let dir = temp_dir("summary");
        let config = WorldConfiguration::new("world", &dir);
        let lines = config.summary_lines();
        assert!(lines[0].contains("Loaded configuration for world 'world'"));
        assert!(
            lines
                .iter()
                .any(|l| l.contains("TNT ignition is PERMITTED."))
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("Fire spread is UNRESTRICTED."))
        );
    }

    #[test]
    fn configs_are_cached_per_world() {
        let dir = temp_dir("cache");
        let mut manager = ConfigurationManager::new(&dir);
        manager.load(&["world".to_string()]).unwrap();
        let a = manager.get("world");
        let b = manager.get("world");
        assert!(std::sync::Arc::ptr_eq(&a, &b));
        assert_eq!(manager.world_configs().len(), 1);
    }

    #[test]
    fn reload_publishes_to_existing_handles_and_rejects_bad_snapshots() {
        let dir = temp_dir("reload-snapshot");
        std::fs::create_dir_all(dir.join("worlds/world")).unwrap();
        let global = dir.join("config.yml");
        let world = dir.join("worlds/world/config.yml");
        std::fs::write(&global, "regions:\n  max-claim-volume: 30\n").unwrap();
        let mut manager = ConfigurationManager::new(&dir);
        manager.load(&["world".into()]).unwrap();
        let manager = std::sync::Arc::new(manager);
        let retained = manager.clone();
        std::fs::write(&global, "regions:\n  max-claim-volume: 20\n").unwrap();
        manager.reload(&["world".into()]).unwrap();
        assert_eq!(retained.get("world").max_claim_volume, 20);
        assert!(!retained.disable_permission_cache());
        std::fs::write(
            &global,
            "disable-permission-cache: true\nregions:\n  max-claim-volume: 20\n",
        )
        .unwrap();
        manager.reload(&["world".into()]).unwrap();
        assert!(retained.disable_permission_cache());
        std::fs::write(&world, "regions: [broken").unwrap();
        assert!(manager.reload(&["world".into()]).is_err());
        assert_eq!(retained.get("world").max_claim_volume, 20);
        std::fs::write(&world, "{}\n").unwrap();
        std::fs::write(&global, "regions:\n  sql:\n    use: true\n").unwrap();
        assert!(manager.reload(&["world".into()]).is_err());
        assert_eq!(retained.get("world").max_claim_volume, 20);
    }

    #[test]
    fn saving_world_config_preserves_keys_and_refuses_invalid_input() {
        let dir = temp_dir("safe-world-save");
        let world_dir = dir.join("worlds/world");
        std::fs::create_dir_all(&world_dir).unwrap();
        let path = world_dir.join("config.yml");
        std::fs::write(&path, "custom-key: value\n").unwrap();
        let config = WorldConfiguration::new("world", &dir);
        config.save().unwrap();
        let mut read = YamlProcessor::new(&path, false, YamlFormat::Extended);
        read.load().unwrap();
        assert_eq!(
            read.get_property("custom-key").and_then(Value::as_str),
            Some("value")
        );
        std::fs::write(&path, "regions: [broken").unwrap();
        assert!(config.save().is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "regions: [broken");
    }

    #[test]
    fn malformed_world_config_is_unavailable_instead_of_inheriting_defaults() {
        let dir = temp_dir("bad-world-config");
        let world_dir = dir.join("worlds").join("world");
        std::fs::create_dir_all(&world_dir).unwrap();
        std::fs::write(
            dir.join("config.yml"),
            "regions:\n    max-claim-volume: 30000\n",
        )
        .unwrap();
        std::fs::write(world_dir.join("config.yml"), "regions: [broken").unwrap();
        let mut manager = ConfigurationManager::new(&dir);
        assert!(manager.load(&["world".into()]).is_err());
        assert!(manager.get("world").load_error.is_some());
        assert!(manager.get("other").load_error.is_none());
        assert_eq!(
            std::fs::read_to_string(world_dir.join("config.yml")).unwrap(),
            "regions: [broken"
        );
        std::fs::write(
            world_dir.join("config.yml"),
            "regions:\n    max-claim-volume: 10\n",
        )
        .unwrap();
        manager.load(&["world".into()]).unwrap();
        assert!(manager.get("world").load_error.is_none());
        assert_eq!(manager.get("world").max_claim_volume, 10);
    }

    #[test]
    fn unreadable_config_and_global_parse_errors_are_not_silent_fallbacks() {
        let dir = temp_dir("bad-global-config");
        std::fs::create_dir_all(dir.join("config.yml")).unwrap();
        let mut manager = ConfigurationManager::new(&dir);
        assert!(manager.load(&["world".into()]).is_err());
        assert!(manager.get("world").load_error.is_some());
        assert!(manager.get("late-world").load_error.is_some());

        let dir = temp_dir("malformed-global-config");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.yml"), "regions: [broken").unwrap();
        let mut manager = ConfigurationManager::new(&dir);
        assert!(manager.load(&[]).is_err());
        assert!(manager.get("world").load_error.is_some());
        std::fs::write(
            dir.join("config.yml"),
            "regions:\n    location-flags-only-inside-regions: true\n",
        )
        .unwrap();
        manager.load(&["world".into()]).unwrap();
        assert!(manager.get("world").load_error.is_none());
        assert!(manager.get("world").bounded_location_flags);
    }
}
