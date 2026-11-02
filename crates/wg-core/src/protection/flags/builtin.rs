//! The 103 built-in flags, in registration order.
//!
//! Port of `com.sk89q.worldguard.protection.flags.Flags`. Order matters:
//! `Flags.INBUILT_FLAGS` drives the flag helper's display order and the
//! "Third-Party Flags" divider, and `Flags.fuzzyMatchFlag` resolves ambiguous
//! names to the first match in registry iteration order.

use std::sync::{Arc, LazyLock};

use super::flag::{Flag, RegistrySpec};
use super::registry::FlagRegistry;
use super::types::{
    BooleanFlag, BuildFlag, CommandStringFlag, DoubleFlag, GameModeFlag, IntegerFlag, LocationFlag,
    RegistryFlag, SetFlag, StateFlag, StringFlag, WeatherTypeFlag,
};
use super::value::{FlagValue, RegionGroup, State};
use crate::local_player::{GameMode, WeatherType};
use crate::yaml::Value;

/// Vanilla entity type ids, matching the set the Pumpkin plugin API exposes.
///
/// WorldGuard's `deny-spawn` flag stores `minecraft:`-namespaced ids.
static ENTITY_TYPE_IDS: &[&str] = &[
    "minecraft:acacia_boat",
    "minecraft:acacia_chest_boat",
    "minecraft:allay",
    "minecraft:area_effect_cloud",
    "minecraft:armadillo",
    "minecraft:armor_stand",
    "minecraft:arrow",
    "minecraft:axolotl",
    "minecraft:bamboo_chest_raft",
    "minecraft:bamboo_raft",
    "minecraft:bat",
    "minecraft:bee",
    "minecraft:birch_boat",
    "minecraft:birch_chest_boat",
    "minecraft:blaze",
    "minecraft:block_display",
    "minecraft:bogged",
    "minecraft:breeze",
    "minecraft:breeze_wind_charge",
    "minecraft:camel",
    "minecraft:camel_husk",
    "minecraft:cat",
    "minecraft:cave_spider",
    "minecraft:cherry_boat",
    "minecraft:cherry_chest_boat",
    "minecraft:chest_minecart",
    "minecraft:chicken",
    "minecraft:cod",
    "minecraft:command_block_minecart",
    "minecraft:copper_golem",
    "minecraft:cow",
    "minecraft:creaking",
    "minecraft:creeper",
    "minecraft:cushion",
    "minecraft:dark_oak_boat",
    "minecraft:dark_oak_chest_boat",
    "minecraft:dolphin",
    "minecraft:donkey",
    "minecraft:dragon_fireball",
    "minecraft:drowned",
    "minecraft:egg",
    "minecraft:elder_guardian",
    "minecraft:end_crystal",
    "minecraft:ender_dragon",
    "minecraft:ender_pearl",
    "minecraft:enderman",
    "minecraft:endermite",
    "minecraft:evoker",
    "minecraft:evoker_fangs",
    "minecraft:experience_bottle",
    "minecraft:experience_orb",
    "minecraft:eye_of_ender",
    "minecraft:falling_block",
    "minecraft:fireball",
    "minecraft:firework_rocket",
    "minecraft:fishing_bobber",
    "minecraft:fox",
    "minecraft:frog",
    "minecraft:furnace_minecart",
    "minecraft:ghast",
    "minecraft:giant",
    "minecraft:glow_item_frame",
    "minecraft:glow_squid",
    "minecraft:goat",
    "minecraft:guardian",
    "minecraft:happy_ghast",
    "minecraft:hoglin",
    "minecraft:hopper_minecart",
    "minecraft:horse",
    "minecraft:husk",
    "minecraft:illusioner",
    "minecraft:interaction",
    "minecraft:iron_golem",
    "minecraft:item",
    "minecraft:item_display",
    "minecraft:item_frame",
    "minecraft:jungle_boat",
    "minecraft:jungle_chest_boat",
    "minecraft:leash_knot",
    "minecraft:lightning_bolt",
    "minecraft:lingering_potion",
    "minecraft:llama",
    "minecraft:llama_spit",
    "minecraft:magma_cube",
    "minecraft:mangrove_boat",
    "minecraft:mangrove_chest_boat",
    "minecraft:mannequin",
    "minecraft:marker",
    "minecraft:minecart",
    "minecraft:mooshroom",
    "minecraft:mule",
    "minecraft:nautilus",
    "minecraft:oak_boat",
    "minecraft:oak_chest_boat",
    "minecraft:ocelot",
    "minecraft:ominous_item_spawner",
    "minecraft:painting",
    "minecraft:pale_oak_boat",
    "minecraft:pale_oak_chest_boat",
    "minecraft:panda",
    "minecraft:parched",
    "minecraft:parrot",
    "minecraft:phantom",
    "minecraft:pig",
    "minecraft:piglin",
    "minecraft:piglin_brute",
    "minecraft:pillager",
    "minecraft:player",
    "minecraft:polar_bear",
    "minecraft:poplar_boat",
    "minecraft:poplar_chest_boat",
    "minecraft:pufferfish",
    "minecraft:rabbit",
    "minecraft:ravager",
    "minecraft:salmon",
    "minecraft:sheep",
    "minecraft:shulker",
    "minecraft:shulker_bullet",
    "minecraft:silverfish",
    "minecraft:skeleton",
    "minecraft:skeleton_horse",
    "minecraft:slime",
    "minecraft:small_fireball",
    "minecraft:sniffer",
    "minecraft:snow_golem",
    "minecraft:snowball",
    "minecraft:spawner_minecart",
    "minecraft:spectral_arrow",
    "minecraft:spider",
    "minecraft:splash_potion",
    "minecraft:spruce_boat",
    "minecraft:spruce_chest_boat",
    "minecraft:squid",
    "minecraft:stray",
    "minecraft:strider",
    "minecraft:sulfur_cube",
    "minecraft:tadpole",
    "minecraft:text_display",
    "minecraft:tnt",
    "minecraft:tnt_minecart",
    "minecraft:trader_llama",
    "minecraft:trident",
    "minecraft:tropical_fish",
    "minecraft:turtle",
    "minecraft:vex",
    "minecraft:villager",
    "minecraft:vindicator",
    "minecraft:wandering_trader",
    "minecraft:warden",
    "minecraft:wind_charge",
    "minecraft:witch",
    "minecraft:wither",
    "minecraft:wither_skeleton",
    "minecraft:wither_skull",
    "minecraft:wolf",
    "minecraft:zoglin",
    "minecraft:zombie",
    "minecraft:zombie_horse",
    "minecraft:zombie_nautilus",
    "minecraft:zombie_villager",
    "minecraft:zombified_piglin",
];

static ENTITY_TYPE_REGISTRY: RegistrySpec = RegistrySpec {
    name: "entity",
    ids: ENTITY_TYPE_IDS,
};

/// Legacy default for `deny-message`, as
/// `LegacyComponentSerializer` renders the Java component tree.
///
/// The component is `[TextComponent.of("Hey!", RED, {BOLD})]` followed by
/// `[TextComponent.of(" Sorry, but you can't %what% here.", GRAY)]`; because the
/// second child changes colour from a state that carries formatting, the
/// serializer emits a reset first.
pub const DENY_MESSAGE_DEFAULT: &str = "§c§lHey!§r§7 Sorry, but you can't %what% here.";
/// Legacy default for `entry-deny-message`.
pub const ENTRY_DENY_MESSAGE_DEFAULT: &str =
    "§c§lHey!§r§7 You are not permitted to enter this area.";
/// Legacy default for `exit-deny-message`.
pub const EXIT_DENY_MESSAGE_DEFAULT: &str =
    "§c§lHey!§r§7 You are not permitted to leave this area.";
/// Legacy default for `teleport-message`.
pub const TELE_MESSAGE_DEFAULT: &str = "§dTeleported you to the region '%id%'.";

/// Java's `Flag(String name)` constructor delegates to `this(name, RegionGroup.ALL)`,
/// so a flag declared without an explicit group still gets a `<name>-group`
/// companion. `ALL` is therefore the default for `state_flag!`, and `NO_GROUP`
/// (`null` in Java) is the exception.
const ALL: Option<RegionGroup> = Some(RegionGroup::All);
/// `null` in Java's `Flag(name, defaultGroup)`: no `<name>-group` companion exists.
const NO_GROUP: Option<RegionGroup> = None;

macro_rules! state_flag {
    ($name:ident, $flag_name:literal, $def:expr) => {
        pub static $name: LazyLock<Arc<dyn Flag>> =
            LazyLock::new(|| Arc::new(StateFlag::new($flag_name, $def, ALL)));
    };
    ($name:ident, $flag_name:literal, $def:expr, $group:expr) => {
        pub static $name: LazyLock<Arc<dyn Flag>> =
            LazyLock::new(|| Arc::new(StateFlag::new($flag_name, $def, $group)));
    };
}

// -- Overrides membership check ------------------------------------------
/// Overrides the membership check.
pub static PASSTHROUGH: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(StateFlag::new("passthrough", false, ALL)));
/// Entity domains that ignore player protection. Has no region group.
pub static NONPLAYER_PROTECTION_DOMAINS: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(SetFlag::new(
        "nonplayer-protection-domains",
        NO_GROUP,
        Arc::new(StringFlag::new("", ALL)),
    ))
});

/// Forces the checking of region membership.
pub static BUILD: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(BuildFlag::new("build", true)));

// -- Checked in tandem with BUILD (default false) -------------------------
state_flag!(BLOCK_BREAK, "block-break", false);
state_flag!(BLOCK_PLACE, "block-place", false);
state_flag!(USE, "use", false);
state_flag!(INTERACT, "interact", false);
state_flag!(DAMAGE_ANIMALS, "damage-animals", false);
state_flag!(PVP, "pvp", false);
state_flag!(SLEEP, "sleep", false);
state_flag!(RESPAWN_ANCHORS, "respawn-anchors", false);
state_flag!(TNT, "tnt", false);
state_flag!(CHEST_ACCESS, "chest-access", false);
state_flag!(PLACE_VEHICLE, "vehicle-place", false);
state_flag!(DESTROY_VEHICLE, "vehicle-destroy", false);
state_flag!(LIGHTER, "lighter", false);
state_flag!(RIDE, "ride", false);
state_flag!(POTION_SPLASH, "potion-splash", false);
state_flag!(ITEM_FRAME_ROTATE, "item-frame-rotation", false);
state_flag!(TRAMPLE_BLOCKS, "block-trampling", false);
state_flag!(FIREWORK_DAMAGE, "firework-damage", false);
state_flag!(USE_ANVIL, "use-anvil", false);
state_flag!(USE_DRIPLEAF, "use-dripleaf", false);
state_flag!(WIND_CHARGE_BURST, "wind-charge-burst", false);

// -- Checked in tandem with BUILD (default true) --------------------------
state_flag!(ITEM_PICKUP, "item-pickup", true);
state_flag!(ITEM_DROP, "item-drop", true);
state_flag!(EXP_DROPS, "exp-drops", true);

// -- Behaviour flags (default true) ---------------------------------------
state_flag!(MOB_DAMAGE, "mob-damage", true);
state_flag!(CREEPER_EXPLOSION, "creeper-explosion", true);
state_flag!(ENDERDRAGON_BLOCK_DAMAGE, "enderdragon-block-damage", true);
state_flag!(GHAST_FIREBALL, "ghast-fireball", true);
state_flag!(OTHER_EXPLOSION, "other-explosion", true);
state_flag!(BREEZE_WIND_CHARGE, "breeze-charge-explosion", true);
state_flag!(WITHER_DAMAGE, "wither-damage", true);
state_flag!(ENDER_BUILD, "enderman-grief", true);
state_flag!(SNOWMAN_TRAILS, "snowman-trails", true);
state_flag!(RAVAGER_RAVAGE, "ravager-grief", true);
state_flag!(ENTITY_PAINTING_DESTROY, "entity-painting-destroy", true);
state_flag!(ENTITY_ITEM_FRAME_DESTROY, "entity-item-frame-destroy", true);

state_flag!(MOB_SPAWNING, "mob-spawning", true);
/// Entity types that may not spawn. Set-valued, default unset.
pub static DENY_SPAWN: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(SetFlag::new(
        "deny-spawn",
        ALL,
        Arc::new(RegistryFlag::new("", ALL, ENTITY_TYPE_REGISTRY)),
    ))
});

state_flag!(PISTONS, "pistons", true);
state_flag!(FIRE_SPREAD, "fire-spread", true);
state_flag!(LAVA_FIRE, "lava-fire", true);
state_flag!(LIGHTNING, "lightning", true);
state_flag!(SNOW_FALL, "snow-fall", true);
state_flag!(SNOW_MELT, "snow-melt", true);
state_flag!(ICE_FORM, "ice-form", true);
state_flag!(ICE_MELT, "ice-melt", true);
state_flag!(FROSTED_ICE_MELT, "frosted-ice-melt", true);
state_flag!(FROSTED_ICE_FORM, "frosted-ice-form", false);
state_flag!(MUSHROOMS, "mushroom-growth", true);
state_flag!(LEAF_DECAY, "leaf-decay", true);
state_flag!(GRASS_SPREAD, "grass-growth", true);
state_flag!(MYCELIUM_SPREAD, "mycelium-spread", true);
state_flag!(VINE_GROWTH, "vine-growth", true);
state_flag!(ROCK_GROWTH, "rock-growth", true);
state_flag!(SCULK_GROWTH, "sculk-growth", true);
state_flag!(CROP_GROWTH, "crop-growth", true);
state_flag!(SOIL_DRY, "soil-dry", true);
state_flag!(CORAL_FADE, "coral-fade", true);
state_flag!(COPPER_FADE, "copper-fade", true);
state_flag!(WATER_FLOW, "water-flow", true);
state_flag!(LAVA_FLOW, "lava-flow", true);
state_flag!(MOISTURE_CHANGE, "moisture-change", true);
state_flag!(LAVA_HARDEN, "lava-harden", true);

/// Weather a player is locked to.
pub static WEATHER_LOCK: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(WeatherTypeFlag::new("weather-lock", ALL)));
/// A signed integer of ticks, or `-`/`+` for relative time.
pub static TIME_LOCK: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(StringFlag::new("time-lock", ALL)));

state_flag!(SEND_CHAT, "send-chat", true);
state_flag!(RECEIVE_CHAT, "receive-chat", true);
/// Commands a player may not run.
pub static BLOCKED_CMDS: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(SetFlag::new(
        "blocked-cmds",
        ALL,
        Arc::new(CommandStringFlag::new("", ALL)),
    ))
});
/// Commands a player may run; overrides `blocked-cmds`.
pub static ALLOWED_CMDS: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(SetFlag::new(
        "allowed-cmds",
        ALL,
        Arc::new(CommandStringFlag::new("", ALL)),
    ))
});

/// Where `/rg teleport` sends a player.
pub static TELE_LOC: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(LocationFlag::new("teleport", ALL)));
/// Respawn point for members.
pub static SPAWN_LOC: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(LocationFlag::new("spawn", Some(RegionGroup::Members))));

/// Message shown after a successful `/rg teleport`.
pub static TELE_MESSAGE: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(FlagWithDefault::new(
        "teleport-message",
        FlagValue::String(TELE_MESSAGE_DEFAULT.to_string()),
    ))
});

state_flag!(INVINCIBILITY, "invincible", false);
state_flag!(FALL_DAMAGE, "fall-damage", true);
state_flag!(HEALTH_REGEN, "natural-health-regen", true);
state_flag!(HUNGER_DRAIN, "natural-hunger-drain", true);

state_flag!(ENTRY, "entry", true, Some(RegionGroup::NonMembers));
state_flag!(EXIT, "exit", true, Some(RegionGroup::NonMembers));
/// Allows leaving a region that denies exit.
pub static EXIT_OVERRIDE: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(BooleanFlag::new("exit-override", ALL)));
state_flag!(EXIT_VIA_TELEPORT, "exit-via-teleport", true);
state_flag!(ENDERPEARL, "enderpearl", true);
state_flag!(CHORUS_TELEPORT, "chorus-fruit-teleport", true);

/// Chat message sent on entering a region.
pub static GREET_MESSAGE: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(StringFlag::new("greeting", ALL)));
/// Chat message sent on leaving a region.
pub static FAREWELL_MESSAGE: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(StringFlag::new("farewell", ALL)));
/// Title shown on entering a region.
pub static GREET_TITLE: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(StringFlag::new("greeting-title", ALL)));
/// Title shown on leaving a region.
pub static FAREWELL_TITLE: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(StringFlag::new("farewell-title", ALL)));

/// Broadcasts when a player enters a notify region.
pub static NOTIFY_ENTER: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(BooleanFlag::new("notify-enter", ALL)));
/// Broadcasts when a player leaves a notify region.
pub static NOTIFY_LEAVE: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(BooleanFlag::new("notify-leave", ALL)));

/// Forced game mode.
pub static GAME_MODE: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(GameModeFlag::new("game-mode", ALL)));

/// Suggestion lists, exactly as in Java.
const DELAY_VALUES: &[i32] = &[0, 1, 5];
const VITALS_VALUES: &[i32] = &[0, 5, 10, 20];
const VITALS_MINS: &[i32] = &[0, 10];
const VITALS_MAXS: &[i32] = &[10, 20];

/// Seconds between heal ticks.
pub static HEAL_DELAY: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(IntegerFlag::with_suggestions("heal-delay", DELAY_VALUES)));
/// Half-hearts restored per tick.
pub static HEAL_AMOUNT: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(IntegerFlag::with_suggestions("heal-amount", VITALS_VALUES)));
/// Health below which `heal-amount` does not heal.
pub static MIN_HEAL: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(DoubleFlag::with_suggestions(
        "heal-min-health",
        &[0.0, 10.0],
    ))
});
/// Health ceiling for `heal-amount`.
pub static MAX_HEAL: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(DoubleFlag::with_suggestions(
        "heal-max-health",
        &[10.0, 20.0],
    ))
});

/// Seconds between feed ticks.
pub static FEED_DELAY: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(IntegerFlag::with_suggestions("feed-delay", DELAY_VALUES)));
/// Hunger restored per tick.
pub static FEED_AMOUNT: LazyLock<Arc<dyn Flag>> =
    LazyLock::new(|| Arc::new(IntegerFlag::with_suggestions("feed-amount", VITALS_VALUES)));
/// Hunger below which `feed-amount` does not feed.
pub static MIN_FOOD: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(IntegerFlag::with_suggestions(
        "feed-min-hunger",
        VITALS_MINS,
    ))
});
/// Hunger ceiling for `feed-amount`.
pub static MAX_FOOD: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(IntegerFlag::with_suggestions(
        "feed-max-hunger",
        VITALS_MAXS,
    ))
});

/// Message shown when a `build`-gated action is denied.
pub static DENY_MESSAGE: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(FlagWithDefault::new(
        "deny-message",
        FlagValue::String(DENY_MESSAGE_DEFAULT.to_string()),
    ))
});
/// Message shown when entry is denied.
pub static ENTRY_DENY_MESSAGE: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(FlagWithDefault::new(
        "entry-deny-message",
        FlagValue::String(ENTRY_DENY_MESSAGE_DEFAULT.to_string()),
    ))
});
/// Message shown when exit is denied.
pub static EXIT_DENY_MESSAGE: LazyLock<Arc<dyn Flag>> = LazyLock::new(|| {
    Arc::new(FlagWithDefault::new(
        "exit-deny-message",
        FlagValue::String(EXIT_DENY_MESSAGE_DEFAULT.to_string()),
    ))
});

/// A `StringFlag` that carries a non-null default.
///
/// Java reaches this via `new StringFlag(name, default)`, which stores the
/// default separately from the `null` returned by `getDefault()`.
#[derive(Debug)]
struct FlagWithDefault {
    inner: StringFlag,
    default: FlagValue,
}

impl FlagWithDefault {
    fn new(name: &str, default: FlagValue) -> Self {
        Self {
            inner: StringFlag::new(name, ALL),
            default,
        }
    }
}

impl Flag for FlagWithDefault {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn default_value(&self) -> Option<FlagValue> {
        Some(self.default.clone())
    }

    fn choose_value(&self, values: &[FlagValue]) -> Option<FlagValue> {
        self.inner.choose_value(values)
    }

    fn parse_input(
        &self,
        context: &super::value::FlagContext,
    ) -> Result<FlagValue, super::value::InvalidFlagFormat> {
        self.inner.parse_input(context)
    }

    fn unmarshal(&self, value: Option<&Value>) -> Option<FlagValue> {
        self.inner.unmarshal(value)
    }

    fn marshal(&self, value: &FlagValue) -> Value {
        self.inner.marshal(value)
    }

    fn region_group_flag(&self) -> Option<Arc<dyn Flag>> {
        self.inner.region_group_flag()
    }

    fn display_value(&self, value: &FlagValue) -> String {
        self.inner.display_value(value)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Every built-in flag, in `Flags.INBUILT_FLAGS` order.
///
/// The order is observable: `Flags.INBUILT_FLAGS` decides which flags the
/// helper lists first and where the third-party divider goes, and
/// `FlagHelperBox` uses it to colour flags.
pub fn inbuilt() -> Vec<Arc<dyn Flag>> {
    vec![
        PASSTHROUGH.clone(),
        NONPLAYER_PROTECTION_DOMAINS.clone(),
        BUILD.clone(),
        BLOCK_BREAK.clone(),
        BLOCK_PLACE.clone(),
        USE.clone(),
        INTERACT.clone(),
        DAMAGE_ANIMALS.clone(),
        PVP.clone(),
        SLEEP.clone(),
        RESPAWN_ANCHORS.clone(),
        TNT.clone(),
        CHEST_ACCESS.clone(),
        PLACE_VEHICLE.clone(),
        DESTROY_VEHICLE.clone(),
        LIGHTER.clone(),
        RIDE.clone(),
        POTION_SPLASH.clone(),
        ITEM_FRAME_ROTATE.clone(),
        TRAMPLE_BLOCKS.clone(),
        FIREWORK_DAMAGE.clone(),
        USE_ANVIL.clone(),
        USE_DRIPLEAF.clone(),
        WIND_CHARGE_BURST.clone(),
        ITEM_PICKUP.clone(),
        ITEM_DROP.clone(),
        EXP_DROPS.clone(),
        MOB_DAMAGE.clone(),
        CREEPER_EXPLOSION.clone(),
        ENDERDRAGON_BLOCK_DAMAGE.clone(),
        GHAST_FIREBALL.clone(),
        OTHER_EXPLOSION.clone(),
        BREEZE_WIND_CHARGE.clone(),
        WITHER_DAMAGE.clone(),
        ENDER_BUILD.clone(),
        SNOWMAN_TRAILS.clone(),
        RAVAGER_RAVAGE.clone(),
        ENTITY_PAINTING_DESTROY.clone(),
        ENTITY_ITEM_FRAME_DESTROY.clone(),
        MOB_SPAWNING.clone(),
        DENY_SPAWN.clone(),
        PISTONS.clone(),
        FIRE_SPREAD.clone(),
        LAVA_FIRE.clone(),
        LIGHTNING.clone(),
        SNOW_FALL.clone(),
        SNOW_MELT.clone(),
        ICE_FORM.clone(),
        ICE_MELT.clone(),
        FROSTED_ICE_MELT.clone(),
        FROSTED_ICE_FORM.clone(),
        MUSHROOMS.clone(),
        LEAF_DECAY.clone(),
        GRASS_SPREAD.clone(),
        MYCELIUM_SPREAD.clone(),
        VINE_GROWTH.clone(),
        ROCK_GROWTH.clone(),
        SCULK_GROWTH.clone(),
        CROP_GROWTH.clone(),
        SOIL_DRY.clone(),
        CORAL_FADE.clone(),
        COPPER_FADE.clone(),
        WATER_FLOW.clone(),
        LAVA_FLOW.clone(),
        MOISTURE_CHANGE.clone(),
        LAVA_HARDEN.clone(),
        WEATHER_LOCK.clone(),
        TIME_LOCK.clone(),
        SEND_CHAT.clone(),
        RECEIVE_CHAT.clone(),
        BLOCKED_CMDS.clone(),
        ALLOWED_CMDS.clone(),
        TELE_LOC.clone(),
        SPAWN_LOC.clone(),
        TELE_MESSAGE.clone(),
        INVINCIBILITY.clone(),
        FALL_DAMAGE.clone(),
        HEALTH_REGEN.clone(),
        HUNGER_DRAIN.clone(),
        ENTRY.clone(),
        EXIT.clone(),
        EXIT_OVERRIDE.clone(),
        EXIT_VIA_TELEPORT.clone(),
        ENDERPEARL.clone(),
        CHORUS_TELEPORT.clone(),
        GREET_MESSAGE.clone(),
        FAREWELL_MESSAGE.clone(),
        GREET_TITLE.clone(),
        FAREWELL_TITLE.clone(),
        NOTIFY_ENTER.clone(),
        NOTIFY_LEAVE.clone(),
        GAME_MODE.clone(),
        HEAL_DELAY.clone(),
        HEAL_AMOUNT.clone(),
        MIN_HEAL.clone(),
        MAX_HEAL.clone(),
        FEED_DELAY.clone(),
        FEED_AMOUNT.clone(),
        MIN_FOOD.clone(),
        MAX_FOOD.clone(),
        DENY_MESSAGE.clone(),
        ENTRY_DENY_MESSAGE.clone(),
        EXIT_DENY_MESSAGE.clone(),
    ]
}

/// The built-in flag names, mirroring `Flags.INBUILT_FLAGS`.
pub fn inbuilt_names() -> Vec<String> {
    inbuilt().iter().map(|f| f.name().to_string()).collect()
}

/// Register every built-in flag into `registry`.
///
/// Java triggers this from `SimpleFlagRegistry#unmarshal` and from
/// `WorldGuard`'s static initialiser; doing it more than once is harmless
/// because conflicts are ignored.
pub fn register_all(registry: &dyn FlagRegistry) {
    for flag in inbuilt() {
        if registry
            .get(flag.name())
            .is_some_and(|existing| Arc::ptr_eq(&existing, &flag))
        {
            continue;
        }
        if let Err(err) = registry.register(flag) {
            crate::world_guard::log_warning(&format!("flag already registered: {}", err.0));
        }
    }
}

/// Resolve a flag name leniently, mirroring `Flags.fuzzyMatchFlag`.
///
/// Dashes are stripped from both sides and the comparison is
/// case-insensitive, so `blockbreak` finds `block-break`.
pub fn fuzzy_match_flag(registry: &dyn FlagRegistry, id: &str) -> Option<Arc<dyn Flag>> {
    let compact = id.replace('-', "");
    registry
        .get_all()
        .into_iter()
        .find(|flag| flag.name().replace('-', "").eq_ignore_ascii_case(&compact))
}

/// Typed accessors used across the crate so callers do not have to narrow
/// through `as_state_flag` everywhere.
pub fn as_state(flag: &Arc<dyn Flag>) -> Option<&super::types::StateFlag> {
    flag.as_state_flag()
}

/// Convenience: the default of a state flag as an option.
pub fn state_default(flag: &Arc<dyn Flag>) -> Option<State> {
    flag.default_value().and_then(|v| v.as_state())
}

/// Game modes accepted by `game-mode`.
pub fn game_mode_ids() -> Vec<String> {
    GameMode::values()
        .iter()
        .map(|m| m.id().to_string())
        .collect()
}

/// Weather types accepted by `weather-lock`.
pub fn weather_ids() -> Vec<String> {
    WeatherType::values()
        .iter()
        .map(|w| w.id().to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protection::flags::registry::SimpleFlagRegistry;

    fn registry() -> SimpleFlagRegistry {
        let registry = SimpleFlagRegistry::new();
        register_all(&registry);
        registry
    }

    #[test]
    fn there_are_exactly_103_builtin_flags() {
        assert_eq!(inbuilt().len(), 103);
    }

    #[test]
    fn builtin_names_are_unique() {
        let names = inbuilt_names();
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len());
    }

    #[test]
    fn every_builtin_flag_registers_and_is_retrievable() {
        let registry = registry();
        for name in inbuilt_names() {
            assert!(registry.get(&name).is_some(), "missing flag {name}");
        }
        assert!(registry.size() >= 103);
    }

    #[test]
    fn registration_order_matches_inbuilt_names() {
        let registry = SimpleFlagRegistry::new();
        register_all(&registry);
        let registered: Vec<String> = registry
            .get_all()
            .iter()
            .map(|f| f.name().to_string())
            .collect();
        assert_eq!(registered, inbuilt_names());
    }

    #[test]
    fn state_flag_defaults_match_the_java_table() {
        // Checked against Flags.java: `false` means no default.
        assert_eq!(state_default(&BUILD), Some(State::Allow));
        assert_eq!(state_default(&BLOCK_BREAK), None);
        assert_eq!(state_default(&PVP), None);
        assert_eq!(state_default(&ITEM_PICKUP), Some(State::Allow));
        assert_eq!(state_default(&FROSTED_ICE_FORM), None);
        assert_eq!(state_default(&LAVA_HARDEN), Some(State::Allow));
        assert_eq!(state_default(&INVINCIBILITY), None);
        assert_eq!(state_default(&ENTRY), Some(State::Allow));
        assert_eq!(state_default(&EXIT_OVERRIDE), None);
    }

    #[test]
    fn group_defaults_match_the_java_table() {
        assert_eq!(
            SPAWN_LOC.region_group_flag().unwrap().default_value(),
            Some(FlagValue::RegionGroup(RegionGroup::Members))
        );
        assert_eq!(
            ENTRY.region_group_flag().unwrap().default_value(),
            Some(FlagValue::RegionGroup(RegionGroup::NonMembers))
        );
        assert_eq!(
            EXIT.region_group_flag().unwrap().default_value(),
            Some(FlagValue::RegionGroup(RegionGroup::NonMembers))
        );
        // Flags declared with `RegionGroup.ALL` (or no group at all) use ALL.
        assert_eq!(
            BLOCK_BREAK.region_group_flag().unwrap().default_value(),
            Some(FlagValue::RegionGroup(RegionGroup::All))
        );
        assert!(NONPLAYER_PROTECTION_DOMAINS.region_group_flag().is_none());
    }

    #[test]
    fn message_defaults_are_the_legacy_strings() {
        assert_eq!(
            DENY_MESSAGE.default_value(),
            Some(FlagValue::String(
                "§c§lHey!§r§7 Sorry, but you can't %what% here.".into()
            ))
        );
        assert_eq!(
            ENTRY_DENY_MESSAGE.default_value(),
            Some(FlagValue::String(
                "§c§lHey!§r§7 You are not permitted to enter this area.".into()
            ))
        );
        assert_eq!(
            EXIT_DENY_MESSAGE.default_value(),
            Some(FlagValue::String(
                "§c§lHey!§r§7 You are not permitted to leave this area.".into()
            ))
        );
        assert_eq!(
            TELE_MESSAGE.default_value(),
            Some(FlagValue::String(
                "§dTeleported you to the region '%id%'.".into()
            ))
        );
        // The greeting/farewell flags default to unset.
        assert_eq!(GREET_MESSAGE.default_value(), None);
        assert_eq!(FAREWELL_TITLE.default_value(), None);
    }

    #[test]
    fn suggestion_lists_match_java() {
        assert_eq!(HEAL_DELAY.suggested_values(), &[0.0, 1.0, 5.0]);
        assert_eq!(HEAL_AMOUNT.suggested_values(), &[0.0, 5.0, 10.0, 20.0]);
        assert_eq!(MIN_HEAL.suggested_values(), &[0.0, 10.0]);
        assert_eq!(MAX_HEAL.suggested_values(), &[10.0, 20.0]);
        assert_eq!(FEED_DELAY.suggested_values(), &[0.0, 1.0, 5.0]);
    }

    #[test]
    fn fuzzy_match_ignores_dashes_and_case() {
        let registry = registry();
        assert_eq!(
            fuzzy_match_flag(&registry, "blockbreak").map(|f| f.name().to_string()),
            Some("block-break".to_string())
        );
        assert_eq!(
            fuzzy_match_flag(&registry, "BLOCK-BREAK").map(|f| f.name().to_string()),
            Some("block-break".to_string())
        );
        assert!(fuzzy_match_flag(&registry, "nope").is_none());
    }

    #[test]
    fn deny_spawn_rejects_unknown_entity_types() {
        use crate::protection::flags::value::FlagContext;
        let parsed = DENY_SPAWN
            .parse_input(&FlagContext::create().input("zombie").build())
            .unwrap();
        assert_eq!(
            parsed,
            FlagValue::Set(vec![FlagValue::String("minecraft:zombie".into())])
        );
        assert!(
            DENY_SPAWN
                .parse_input(&FlagContext::create().input("not-a-mob").build())
                .is_err()
        );
    }

    #[test]
    fn weather_lock_accepts_registry_ids() {
        use crate::protection::flags::value::FlagContext;
        let parsed = WEATHER_LOCK
            .parse_input(&FlagContext::create().input("thunder").build())
            .unwrap();
        assert_eq!(parsed, FlagValue::WeatherType(WeatherType::Thunder));
        assert_eq!(WEATHER_LOCK.marshal(&parsed), Value::Str("thunder".into()));
        assert!(
            WEATHER_LOCK
                .parse_input(&FlagContext::create().input("snow").build())
                .is_err()
        );
    }

    #[test]
    fn game_mode_flag_uses_typed_values() {
        use crate::protection::flags::value::FlagContext;
        let parsed = GAME_MODE
            .parse_input(&FlagContext::create().input("spectator").build())
            .unwrap();
        assert_eq!(parsed, FlagValue::GameMode(GameMode::Spectator));
        assert_eq!(GAME_MODE.marshal(&parsed), Value::Str("spectator".into()));
    }
}
