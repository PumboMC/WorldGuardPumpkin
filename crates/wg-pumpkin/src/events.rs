//! Event listeners that enforce region protection.
//!
//! Each handler is a port of the corresponding Bukkit listener in
//! `worldguard-bukkit`'s `listeners`. The pattern WorldGuard uses throughout is
//! the same, so it is factored into [`Guard::check`] rather than repeated a
//! dozen times:
//!
//! 1. Build the [`Location`] the action concerns.
//! 2. Ask [`RegionQuery::test_build`] whether the actor may act there, with the
//!    action's own flag alongside `build`.
//! 3. If not, tell the actor why using the configured `build-deny-message`.
//!
//! ## Blocking handlers
//!
//! Every handler registers with `blocking = true`. Pumpkin discards the return
//! value of a non-blocking handler, so a non-blocking registration would
//! silently let every protected action through.
//!
//! ## Ordering
//!
//! Pumpkin records `EventPriority` but does not use it to order handlers; they
//! run in registration order. Registration order is therefore the Java listener
//! declaration order, which is what `HIGH` asks for everywhere.
//!
//! ## Taking the player handle out of a record
//!
//! A Pumpkin `player` is a WIT resource handle: it owns its target and is not
//! `Clone`. A handler that needs a `LocalPlayer` therefore moves the handle out
//! of the record, wraps it for the duration of the check, and hands it back
//! before returning. Each handler destructures its record for that reason, which
//! also makes the return path explicit about which fields survive.
//!
//! Event coverage and remaining host limitations are recorded in `API-AUDIT.md`.

use std::sync::Arc;

use pumpkin_plugin_api::events::block::{
    block_break::BlockBreakEvent, block_explode::BlockExplodeEvent,
    block_from_to::BlockFromToEvent, block_place::BlockPlaceEvent, sign_change::SignChangeEvent,
};
use pumpkin_plugin_api::events::entity::{
    creature_spawn::CreatureSpawnEvent, entity_damage_by_entity::EntityDamageByEntityEvent,
    entity_explode::EntityExplodeEvent, entity_spawn::EntitySpawnEvent,
};
use pumpkin_plugin_api::events::player::{
    player_chat::PlayerChatEvent, player_command_send::PlayerCommandSendEvent,
    player_interact::PlayerInteractEvent,
};
use pumpkin_plugin_api::events::{EventHandler, EventPriority};
use pumpkin_plugin_api::events_wit::{
    BlockBreakEventData, BlockExplodeEventData, BlockPlaceEventData, CreatureSpawnEventData,
    EntityExplodeEventData, EntitySpawnEventData, PlayerChatEventData, PlayerCommandSendEventData,
    PlayerInteractEventData, SignChangeEventData,
};
use pumpkin_plugin_api::{Context, Server};
use wg_core::config::ConfigurationManager;
use wg_core::local_player::{Actor, LocalPlayer};
use wg_core::platform::WorldGuardPlatform;
use wg_core::protection::ApplicableRegionSet;
use wg_core::protection::association::{RegionAssociable, subject};
use wg_core::protection::flags::value::FlagValue;
use wg_core::protection::flags::{Flag, builtin};
use wg_core::protection::managers::{QueryOption, RegionQuery};
use wg_core::util::command_filter::CommandFilter;
use wg_core::util::locations::Location;

use crate::platform::PumpkinPlatform;
use crate::player::{PumpkinActor, PumpkinPlayer};

/// A `Location` for an integer block position in `world`.
pub(crate) fn block_location(world: &str, x: i32, y: i32, z: i32) -> Location {
    Location::new(world, x as f64, y as f64, z as f64)
}

/// The flags an entity explosion is judged against.
///
/// The host omits the explosion source. Checking both is conservative and can
/// block an unrelated explosion; it cannot classify the actual cause.
fn explosion_flags() -> Vec<Arc<dyn Flag>> {
    vec![
        builtin::CREEPER_EXPLOSION.clone(),
        builtin::OTHER_EXPLOSION.clone(),
    ]
}

/// Read a set flag's entries as command strings.
fn command_list(value: Option<FlagValue>) -> Option<Vec<String>> {
    value.and_then(|v| {
        v.as_set().map(|items| {
            items
                .iter()
                .filter_map(|i| i.as_str().map(String::from))
                .collect()
        })
    })
}

/// Everything a listener needs, resolved once per event.
///
/// Holds `Arc`s rather than borrowing, because the platform and the
/// configuration manager are installed by `on_load` and outlive it.
pub(crate) struct Guard {
    query: RegionQuery,
    config: Arc<ConfigurationManager>,
    platform: Arc<PumpkinPlatform>,
}

impl Guard {
    /// Build a context from the installed platform.
    pub(crate) fn new(platform: &Arc<PumpkinPlatform>) -> Self {
        Self {
            query: platform.region_container().create_query(),
            config: platform.configuration(),
            platform: platform.clone(),
        }
    }

    /// Wrap a Pumpkin player handle.
    pub(crate) fn player(&self, handle: pumpkin_plugin_api::player::Player) -> PumpkinPlayer {
        PumpkinPlayer::new(handle, self.platform.server())
    }

    /// Whether `player` may perform the action governed by `flag` at `location`.
    ///
    /// This is `RegionQuery#testBuild` with the action's flag added to `build`,
    /// which is how Java composes them: `build` alone is the region-wide gate,
    /// and each listener adds the one flag it cares about so a region can deny
    /// just that action while leaving the rest alone.
    pub(crate) fn allows(
        &self,
        location: &Location,
        player: &PumpkinPlayer,
        flag: &Arc<dyn Flag>,
    ) -> bool {
        // Through the session manager rather than straight to `check_bypass`, because the
        // session manager is where a player's own `/rg bypass off` is honoured: it
        // short-circuits on `Session#hasBypassDisabled` and caches the permission answer
        // for the two seconds `AbstractSessionManager` caches it for. Asking the platform
        // directly would ignore the toggle entirely, making the command inert.
        if self.has_bypass(player, &location.extent) {
            return true;
        }
        let world_config = self.config.get(&location.extent);
        self.query
            .test_build(location, player, std::slice::from_ref(flag), &world_config)
    }

    /// Refuse an action, using the configured `build-deny-message`.
    pub(crate) fn deny(&self, player: &PumpkinPlayer, location: &Location) {
        let world_config = self.config.get(&location.extent);
        // A named actor rather than a borrow of the adapter: `Actor::as_player`
        // has to return a `'static` handle, and a Pumpkin `player` owns its
        // target and cannot be cloned out of the adapter. Macro expansion only
        // needs the name and the world.
        let actor: Arc<dyn Actor> = Arc::new(PumpkinActor::named(
            player.name(),
            Some(location.extent.clone()),
            false,
        ));
        let message = self
            .platform
            .replace_macros(&actor, &world_config.build_permission_deny_message);
        player.print_raw(&message);
    }

    /// Allow the action, or deny it and report false.
    fn check(&self, location: &Location, player: &PumpkinPlayer, flag: &Arc<dyn Flag>) -> bool {
        if self.allows(location, player, flag) {
            return true;
        }
        self.deny(player, location);
        false
    }

    /// Whether `flag` is explicitly **denied** at `location`, for `player`.
    ///
    /// This is deliberately not the negation of [`Guard::allows`]. `allows` is `test_build`,
    /// which treats `build` as the region-wide gate; the PvP rule needs the narrower
    /// `queryState(...) != DENY` instead, because a region that allows `build` but denies
    /// `pvp` has to stop PvP and nothing else. The two answer differently on purpose, and
    /// both are needed.
    pub(crate) fn denied_at(
        &self,
        location: &Location,
        player: &PumpkinPlayer,
        flag: &Arc<dyn Flag>,
    ) -> bool {
        self.regions(location)
            .query_state(Some(&subject(player)), std::slice::from_ref(flag))
            == Some(wg_core::protection::flags::value::State::Deny)
    }

    /// Refuse an action with the `deny-message` flag rather than `build-deny-message`.
    ///
    /// Port of `RegionProtectionListener#tellErrorMessage`, which reads `Flags.DENY_MESSAGE`
    /// and substitutes `%what%` — "PvP", "sleep here" — for the thing that was refused. The
    /// two are separate settings, and a player who sets one does not expect the other's
    /// wording.
    ///
    /// An empty `deny-message` prints nothing, as Java does: the flag exists so an operator
    /// can silence a denial entirely.
    pub(crate) fn deny_with(&self, location: &Location, player: &PumpkinPlayer, what: &str) {
        let actor: Arc<dyn Actor> = Arc::new(PumpkinActor::named(
            player.name(),
            Some(location.extent.clone()),
            false,
        ));
        let subject = subject(player);
        let regions = self.regions(location);
        let Some(value) = regions.query_value(Some(&subject), &builtin::DENY_MESSAGE) else {
            return;
        };
        let Some(raw) = value.as_str() else {
            return;
        };
        if raw.is_empty() {
            return;
        }
        let expanded = self.platform.replace_macros(&actor, raw);
        player.print_raw(&expanded.replace("%what%", what));
    }

    fn has_bypass(&self, player: &PumpkinPlayer, world: &str) -> bool {
        crate::sessions().has_bypass_for(player.unique_id(), world, || {
            self.platform.check_bypass(player, world)
        })
    }

    /// The applicable region set at `location`, with parent chains resolved.
    pub(crate) fn regions(
        &self,
        location: &Location,
    ) -> Box<dyn wg_core::protection::ApplicableRegionSet> {
        let world_config = self.config.get(&location.extent);
        self.query
            .applicable_regions(location, QueryOption::ComputeParents, &world_config)
    }

    /// The primary world name, for events that carry no actor to ask.
    pub(crate) fn default_world(&self) -> Option<String> {
        let worlds = self.platform.world_names();
        (worlds.len() == 1).then(|| worlds[0].clone())
    }
}

/// Port of `RegionEventsListener#onBlockBreak`.
struct OnBlockBreak;

impl EventHandler<BlockBreakEvent> for OnBlockBreak {
    fn handle(&self, _server: Server, mut event: BlockBreakEventData) -> BlockBreakEventData {
        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let handle = event.player.take();
        // Without an actor the break is not subject to region protection.
        let Some(handle) = handle else {
            return event;
        };
        let player = guard.player(handle);
        let location = block_location(
            &player.world_name(),
            event.block_pos.x,
            event.block_pos.y,
            event.block_pos.z,
        );
        if !guard.check(&location, &player, &builtin::BLOCK_BREAK) {
            event.cancelled = true;
        }
        event.player = Some(player.into_handle());
        event
    }
}

/// The host's earlier buildability event has no target position, so region
/// authorization is deferred to this target-aware placement event.
struct OnBlockPlace;

impl EventHandler<BlockPlaceEvent> for OnBlockPlace {
    fn handle(&self, _server: Server, event: BlockPlaceEventData) -> BlockPlaceEventData {
        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let BlockPlaceEventData {
            player: handle,
            block_placed,
            block_placed_against,
            block_pos,
            can_build,
            cancelled,
        } = event;
        let player = guard.player(handle);
        let location = block_location(&player.world_name(), block_pos.x, block_pos.y, block_pos.z);
        let cancelled = cancelled || !guard.check(&location, &player, &builtin::BLOCK_PLACE);
        BlockPlaceEventData {
            player: player.into_handle(),
            block_placed,
            block_placed_against,
            block_pos,
            can_build,
            cancelled,
        }
    }
}

/// Port of `RegionEventsListener#onPlayerInteract`.
struct OnPlayerInteract;

impl EventHandler<PlayerInteractEvent> for OnPlayerInteract {
    fn handle(&self, _server: Server, event: PlayerInteractEventData) -> PlayerInteractEventData {
        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let PlayerInteractEventData {
            player: handle,
            action,
            clicked_pos,
            block,
            cancelled,
        } = event;
        let player = guard.player(handle);
        // Java uses the block that was clicked when the client sent one, and
        // falls back to the player's own position otherwise (air clicks).
        let location = match clicked_pos {
            Some(pos) => block_location(&player.world_name(), pos.x, pos.y, pos.z),
            None => player.location(),
        };
        let flag = interaction_flag(&action, &block);
        let cancelled =
            cancelled || flag.is_some_and(|flag| !guard.check(&location, &player, flag));
        PlayerInteractEventData {
            player: player.into_handle(),
            action,
            clicked_pos,
            block,
            cancelled,
        }
    }
}

fn interaction_flag(
    action: &pumpkin_plugin_api::events_wit::InteractAction,
    block: &str,
) -> Option<&'static Arc<dyn Flag>> {
    use pumpkin_plugin_api::events_wit::InteractAction;
    if !matches!(action, InteractAction::RightClickBlock) {
        return None;
    }
    let name = block.strip_prefix("minecraft:").unwrap_or(block);
    if matches!(
        name,
        "chest"
            | "trapped_chest"
            | "ender_chest"
            | "barrel"
            | "hopper"
            | "dispenser"
            | "dropper"
            | "furnace"
            | "blast_furnace"
            | "smoker"
            | "brewing_stand"
    ) || name.ends_with("shulker_box")
    {
        Some(&builtin::CHEST_ACCESS)
    } else if matches!(
        name,
        "lever" | "stone_button" | "polished_blackstone_button" | "note_block" | "bell"
    ) || name.ends_with("_button")
        || name.ends_with("_door")
        || name.ends_with("_trapdoor")
        || name.ends_with("_fence_gate")
    {
        Some(&builtin::USE)
    } else {
        None
    }
}

/// Port of `RegionEventsListener#onPlayerChat`.
struct OnPlayerChat;

impl EventHandler<PlayerChatEvent> for OnPlayerChat {
    fn handle(&self, _server: Server, event: PlayerChatEventData) -> PlayerChatEventData {
        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let PlayerChatEventData {
            player: handle,
            message,
            recipients,
            signature,
            cancelled,
        } = event;
        let player = guard.player(handle);
        let location = player.location();
        let regions = guard.regions(&location);
        let cancelled = if !cancelled && !chat_allowed(regions.as_ref(), Some(&subject(&player))) {
            guard.deny_with(&location, &player, "chat");
            true
        } else {
            cancelled
        };
        PlayerChatEventData {
            player: player.into_handle(),
            message,
            recipients,
            signature,
            cancelled,
        }
    }
}

fn chat_allowed(regions: &dyn ApplicableRegionSet, player: Option<&dyn RegionAssociable>) -> bool {
    regions.test_state(player, std::slice::from_ref(&*builtin::SEND_CHAT))
}

fn command_allowed(filter: &CommandFilter, command: &str, bypass: bool) -> bool {
    // Client command packets omit the first slash, including for // commands.
    bypass || filter.test(&format!("/{command}"))
}

/// Port of `RegionEventsListener#onPlayerCommandPreprocess`.
///
/// Not a plain flag test: WorldGuard resolves `allowed-commands` and
/// `blocked-commands` into a [`CommandFilter`] and asks whether the command
/// survives. A permitted command short-circuits before any other check.
struct OnPlayerCommandSend;

impl EventHandler<PlayerCommandSendEvent> for OnPlayerCommandSend {
    fn handle(
        &self,
        _server: Server,
        event: PlayerCommandSendEventData,
    ) -> PlayerCommandSendEventData {
        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let PlayerCommandSendEventData {
            player: handle,
            command,
            mut cancelled,
        } = event;
        let player = guard.player(handle);
        let location = player.location();
        let set = guard.regions(&location);
        let subject = subject(&player as &dyn LocalPlayer);

        let filter = CommandFilter::new(
            command_list(set.query_value(Some(&subject), &builtin::ALLOWED_CMDS)),
            command_list(set.query_value(Some(&subject), &builtin::BLOCKED_CMDS)),
        );

        // `CommandFilter#test` returns true when the command is allowed.
        if !cancelled
            && !command_allowed(
                &filter,
                &command,
                guard.has_bypass(&player, &location.extent),
            )
        {
            guard.deny(&player, &location);
            cancelled = true;
        }
        PlayerCommandSendEventData {
            player: player.into_handle(),
            command,
            cancelled,
        }
    }
}

/// Port of `RegionEventsListener#onEntityExplode`.
struct OnEntityExplode;

impl EventHandler<EntityExplodeEvent> for OnEntityExplode {
    fn handle(&self, _server: Server, mut event: EntityExplodeEventData) -> EntityExplodeEventData {
        let platform = crate::platform();
        let guard = Guard::new(&platform);
        // An explosion is judged with no actor: it is governed by the explosion
        // flags alone, exactly as in Java.
        let (x, y, z) = event.position;
        let Some(world) = guard.default_world() else {
            return event;
        };
        let location = Location::new(world, x, y, z);
        if !guard
            .regions(&location)
            .test_state(None, &explosion_flags())
        {
            event.cancelled = true;
        }
        event
    }
}

/// Port of `RegionEventsListener#onBlockExplode`.
struct OnBlockExplode;

impl EventHandler<BlockExplodeEvent> for OnBlockExplode {
    fn handle(&self, _server: Server, mut event: BlockExplodeEventData) -> BlockExplodeEventData {
        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let Some(world) = guard.default_world() else {
            return event;
        };
        let location = block_location(
            &world,
            event.block_pos.x,
            event.block_pos.y,
            event.block_pos.z,
        );
        // This event is fired for block destruction by any explosion, not only
        // explosions originating from blocks. The source is not in the payload.
        if !guard
            .regions(&location)
            .test_state(None, &explosion_flags())
        {
            event.cancelled = true;
        }
        event
    }
}

/// Port of `RegionEventsListener#onSignChange`.
///
/// A sign is governed by `use`, not by a dedicated flag: the player is
/// interacting with the block.
struct OnSignChange;

impl EventHandler<SignChangeEvent> for OnSignChange {
    fn handle(&self, _server: Server, event: SignChangeEventData) -> SignChangeEventData {
        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let SignChangeEventData {
            player: handle,
            block_pos,
            lines,
            cancelled,
        } = event;
        let player = guard.player(handle);
        let location = block_location(&player.world_name(), block_pos.x, block_pos.y, block_pos.z);
        let cancelled = cancelled || !guard.check(&location, &player, &builtin::USE);
        SignChangeEventData {
            player: player.into_handle(),
            block_pos,
            lines,
            cancelled,
        }
    }
}

/// Port of `EntitySpawnListener#onEntitySpawn`.
///
/// The type is a numeric ID, and there is no creature classification or reason.
struct OnEntitySpawn;

impl EventHandler<EntitySpawnEvent> for OnEntitySpawn {
    fn handle(&self, _server: Server, event: EntitySpawnEventData) -> EntitySpawnEventData {
        event
    }
}

// The generic spawn event supplies a numeric type ID, not a registry name or
// creature classification. The separate creature event supplies both a name
// and world, although on this host it only fires for egg/bucket spawn paths.
struct OnCreatureSpawn;

fn spawn_denied_by_list(value: Option<FlagValue>, entity_type: &str) -> bool {
    let entity_type = entity_type
        .strip_prefix("minecraft:")
        .unwrap_or(entity_type);
    value
        .and_then(|v| {
            v.as_set().map(|items| {
                items.iter().any(|item| {
                    item.as_str().is_some_and(|name| {
                        name.strip_prefix("minecraft:").unwrap_or(name) == entity_type
                    })
                })
            })
        })
        .unwrap_or(false)
}

impl EventHandler<CreatureSpawnEvent> for OnCreatureSpawn {
    fn handle(&self, _server: Server, mut event: CreatureSpawnEventData) -> CreatureSpawnEventData {
        let guard = Guard::new(&crate::platform());
        let (x, y, z) = event.position;
        let location = Location::new(
            crate::player::world_resource_name(&event.target_world),
            x,
            y,
            z,
        );
        let regions = guard.regions(&location);
        if !regions.test_state(None, std::slice::from_ref(&*builtin::MOB_SPAWNING))
            || spawn_denied_by_list(
                regions.query_value(None, &builtin::DENY_SPAWN),
                &event.entity_type,
            )
        {
            event.cancelled = true;
        }
        event
    }
}

/// Register every listener, in the Java declaration order.
pub fn register_all(context: &Context) {
    let _ = context.register_event_handler::<
        pumpkin_plugin_api::events::entity::entity_damage::EntityDamageEvent,
        _,
    >(crate::damage::OnEntityDamage, EventPriority::High, true);
    let _ = context.register_event_handler::<BlockBreakEvent, _>(
        OnBlockBreak,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<BlockPlaceEvent, _>(
        OnBlockPlace,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<PlayerInteractEvent, _>(
        OnPlayerInteract,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<PlayerChatEvent, _>(
        OnPlayerChat,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<PlayerCommandSendEvent, _>(
        OnPlayerCommandSend,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<EntityExplodeEvent, _>(
        OnEntityExplode,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<BlockExplodeEvent, _>(
        OnBlockExplode,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<SignChangeEvent, _>(
        OnSignChange,
        EventPriority::High,
        true,
    );

    // `water-flow` and `lava-flow`, which the stub above could not reach.
    let _ = context.register_event_handler::<BlockFromToEvent, _>(
        crate::nature::OnBlockFromToFlow,
        EventPriority::High,
        true,
    );

    // Spawn exceptions still need information absent from this event's payload.
    let _ = context.register_event_handler::<EntitySpawnEvent, _>(
        OnEntitySpawn,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<CreatureSpawnEvent, _>(
        OnCreatureSpawn,
        EventPriority::High,
        true,
    );

    // `pvp`. The old comment here claimed the host exposes no way to reach a player by
    // entity id, which was wrong: `player.as-entity()` carries the numeric id the event
    // holds. See [`crate::damage`].
    let _ = context.register_event_handler::<EntityDamageByEntityEvent, _>(
        crate::damage::OnEntityDamageByEntity,
        EventPriority::High,
        true,
    );

    // `fall-damage`, and the bed branch of the interact listener as `sleep`.
    let _ = context.register_event_handler::<
        pumpkin_plugin_api::events::entity::entity_damage_by_block::EntityDamageByBlockEvent,
        _,
    >(
        crate::damage::OnEntityDamageByBlock,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<
        pumpkin_plugin_api::events::player::player_bed::PlayerBedEnterEvent,
        _,
    >(
        crate::damage::OnPlayerBedEnter,
        EventPriority::High,
        true,
    );

    // The block-growth and weather flags. See [`crate::nature`].
    let _ = context.register_event_handler::<
        pumpkin_plugin_api::events::block::block_ignite::BlockIgniteEvent,
        _,
    >(
        crate::nature::OnBlockIgnite,
        EventPriority::High,
        true,
    );
    let _ = context
        .register_event_handler::<pumpkin_plugin_api::events::block::block_form::BlockFormEvent, _>(
            crate::nature::OnBlockForm,
            EventPriority::High,
            true,
        );
    let _ = context
        .register_event_handler::<pumpkin_plugin_api::events::block::block_fade::BlockFadeEvent, _>(
            crate::nature::OnBlockFade,
            EventPriority::High,
            true,
        );
    let _ = context
        .register_event_handler::<pumpkin_plugin_api::events::block::block_grow::BlockGrowEvent, _>(
            crate::nature::OnBlockGrow,
            EventPriority::High,
            true,
        );
    let _ = context.register_event_handler::<
        pumpkin_plugin_api::events::block::block_spread::BlockSpreadEvent,
        _,
    >(
        crate::nature::OnBlockSpread,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<
        pumpkin_plugin_api::events::block::leaves_decay::LeavesDecayEvent,
        _,
    >(
        crate::nature::OnLeavesDecay,
        EventPriority::High,
        true,
    );
    let _ = context.register_event_handler::<
        pumpkin_plugin_api::events::block::moisture_change::MoistureChangeEvent,
        _,
    >(
        crate::nature::OnMoistureChange,
        EventPriority::High,
        true,
    );
}

#[cfg(test)]
mod event_tests {
    use super::*;
    use pumpkin_plugin_api::events_wit::InteractAction::*;
    use wg_core::protection::RegionResultSet;
    use wg_core::protection::flags::value::State;
    use wg_core::protection::regions::ProtectedRegion;
    use wg_core::util::vector::BlockVector3;

    #[test]
    fn command_filter_uses_client_payload_with_one_restored_slash() {
        let blocked = CommandFilter::new(None, Some(vec!["/spawn".into(), "//wand".into()]));
        assert!(!command_allowed(&blocked, "spawn home", false));
        assert!(!command_allowed(&blocked, "minecraft:spawn", false));
        assert!(!command_allowed(&blocked, "/wand", false));
        assert!(command_allowed(&blocked, "wand", false));
        assert!(command_allowed(&blocked, "spawn", true));

        let allowed = CommandFilter::new(Some(vec!["/spawn".into()]), None);
        assert!(command_allowed(&allowed, "minecraft:spawn", false));
        assert!(!command_allowed(&allowed, "home", false));
        assert!(command_allowed(&allowed, "home", true));
    }

    #[test]
    fn chat_uses_only_send_chat_not_build_or_bypass() {
        let region = ProtectedRegion::cuboid(
            "test",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        )
        .unwrap();
        region.set_flag(&builtin::BUILD, Some(FlagValue::State(State::Deny)));
        let set = RegionResultSet::new(vec![region.clone()], None);
        assert!(chat_allowed(&set, None));
        region.set_flag(&builtin::SEND_CHAT, Some(FlagValue::State(State::Deny)));
        assert!(!chat_allowed(&set, None));
        region.set_flag(&builtin::SEND_CHAT, Some(FlagValue::State(State::Allow)));
        assert!(chat_allowed(&set, None));
    }

    #[test]
    fn block_interactions_only_classify_known_targets() {
        assert!(interaction_flag(&LeftClickBlock, "chest").is_none());
        assert!(interaction_flag(&RightClickAir, "air").is_none());
        assert!(interaction_flag(&RightClickBlock, "stone").is_none());
        assert_eq!(
            interaction_flag(&RightClickBlock, "minecraft:chest")
                .unwrap()
                .name(),
            "chest-access"
        );
        assert_eq!(
            interaction_flag(&RightClickBlock, "oak_door")
                .unwrap()
                .name(),
            "use"
        );
    }

    #[test]
    fn absent_spawn_list_does_not_deny() {
        assert!(!spawn_denied_by_list(None, "minecraft:cow"));
        let list = || {
            Some(FlagValue::Set(vec![FlagValue::String(
                "minecraft:cow".into(),
            )]))
        };
        assert!(spawn_denied_by_list(list(), "cow"));
        assert!(spawn_denied_by_list(list(), "minecraft:cow"));
        assert!(!spawn_denied_by_list(list(), "pig"));
    }
}
