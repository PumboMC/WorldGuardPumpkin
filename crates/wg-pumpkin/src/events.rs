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
//! Every handler registers with `blocking = true`. Only a blocking handler may
//! write the event back, so a non-blocking registration would silently let
//! every protected action through.
//!
//! ## Reading and writing events
//!
//! A handler reads the record once with [`EventRef::get`], wraps the player
//! handle it carries for the duration of the check, and writes the record back
//! with [`EventRef::set`] only when it cancels the event. A Pumpkin `player`
//! owns its target and is not `Clone`, so the handle is moved out of the record
//! and put back before the record is written.
//!
//! Event coverage and remaining host limitations are recorded in `CAPABILITIES.md`.

use std::sync::Arc;

use pumpkin_plugin_api::events::{
    BlockBreakEvent, BlockPlaceEvent, CreatureSpawnEvent, EntitySpawnEvent, EventHandler,
    EventPriority, EventRef, InventoryOpenEvent, PlayerChatEvent, PlayerCommandPreprocessEvent,
    PlayerDropItemEvent, PlayerInteractEvent, SignChangeEvent,
};
use pumpkin_plugin_api::{Context, Server};
use wg_core::blacklist::{BlacklistEvent, EventType as BlacklistEventType, Target};
use wg_core::config::ConfigurationManager;
use wg_core::local_player::{Actor, LocalPlayer};
use wg_core::platform::WorldGuardPlatform;
use wg_core::protection::ApplicableRegionSet;
use wg_core::protection::association::{RegionAssociable, RegionOverlapAssociation, subject};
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

/// `RegionProtectionListener.LAST_MESSAGE_DELAY`.
const LAST_MESSAGE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

/// Whether a deny message may be shown to `player` at `now`, recording it if so.
fn deny_message_due(player: uuid::Uuid, now: std::time::Instant) -> bool {
    static LAST: std::sync::Mutex<
        Option<std::collections::HashMap<uuid::Uuid, std::time::Instant>>,
    > = std::sync::Mutex::new(None);
    let mut last = LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let last = last.get_or_insert_with(std::collections::HashMap::new);
    if last
        .get(&player)
        .is_some_and(|shown| now.saturating_duration_since(*shown) < LAST_MESSAGE_DELAY)
    {
        return false;
    }
    last.retain(|_, shown| now.saturating_duration_since(*shown) < LAST_MESSAGE_DELAY);
    last.insert(player, now);
    true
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

    pub(crate) fn player(&self, handle: pumpkin_plugin_api::player::Player) -> PumpkinPlayer {
        PumpkinPlayer::new(handle, self.platform.server())
    }

    /// Whether `player` may perform the action governed by `flag` at `location`.
    ///
    /// This is `RegionQuery#testBuild` with the action's flag added to `build`,
    /// which is how Java composes them: `build` alone is the region-wide gate,
    /// and each listener adds the one flag it cares about so a region can deny
    /// just that action while leaving the rest alone.
    pub(crate) async fn allows(
        &self,
        location: &Location,
        player: &PumpkinPlayer,
        flags: &[Arc<dyn Flag>],
    ) -> bool {
        self.query
            .test_build(location, player, flags, &self.config.get(&location.extent))
            || self.has_bypass_in(player, &location.extent).await
    }

    /// Whether the region rules allow the action, ignoring bypass.
    ///
    /// PvP asks this rather than [`Self::allows`]: Java deliberately blocks PvP "even if
    /// the player has an override permission" (`RegionProtectionListener#onDamageEntity`),
    /// which is why bypass is checked by the listener and not by `testBuild`.
    pub(crate) fn allows_without_bypass(
        &self,
        location: &Location,
        player: &PumpkinPlayer,
        flags: &[Arc<dyn Flag>],
    ) -> bool {
        self.query
            .test_build(location, player, flags, &self.config.get(&location.extent))
    }

    /// Allow the action, or tell the player what was refused and report false.
    async fn check(
        &self,
        location: &Location,
        player: &PumpkinPlayer,
        flag: &Arc<dyn Flag>,
        what: &str,
    ) -> bool {
        self.check_flags(location, player, std::slice::from_ref(flag), what)
            .await
    }

    pub(crate) async fn check_flags(
        &self,
        location: &Location,
        player: &PumpkinPlayer,
        flags: &[Arc<dyn Flag>],
        what: &str,
    ) -> bool {
        if self.allows(location, player, flags).await {
            return true;
        }
        self.deny_with(location, player, what);
        false
    }

    async fn blacklist_allows(
        &self,
        location: &Location,
        player: &PumpkinPlayer,
        kind: BlacklistEventType,
        target: Target,
    ) -> bool {
        let event = BlacklistEvent::new(kind, target, location.to_block_point(), Some(player));
        let config = self.config.get(&location.extent);
        let blacklist = &config.blacklist;
        player
            .resolve_permissions(&blacklist.exemption_permissions(&event))
            .await;
        blacklist.check_for_player(&event, Some(player), false, false)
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

    /// Refuse an action with the `deny-message` flag.
    ///
    /// Port of `RegionProtectionListener#tellErrorMessage`, which reads `Flags.DENY_MESSAGE`
    /// and substitutes `%what%` ? "PvP", "sleep here" ? for the thing that was refused, at
    /// most once every 500 milliseconds per player.
    pub(crate) fn deny_with(&self, location: &Location, player: &PumpkinPlayer, what: &str) {
        if deny_message_due(player.unique_id(), std::time::Instant::now()) {
            self.send_deny_message(location, player, what);
        }
    }

    /// Port of `RegionProtectionListener#formatAndSendDenyMessage`, without the rate limit.
    ///
    /// An empty `deny-message` prints nothing, as Java does: the flag exists so an operator
    /// can silence a denial entirely.
    pub(crate) fn send_deny_message(
        &self,
        location: &Location,
        player: &PumpkinPlayer,
        what: &str,
    ) {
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
        let expanded =
            wg_core::util::format::replace_color_macros(&self.platform.replace_macros(&actor, raw));
        player.print_raw(&expanded.replace("%what%", what));
    }

    pub(crate) async fn has_bypass(&self, player: &PumpkinPlayer) -> bool {
        self.has_bypass_in(player, &player.world_name()).await
    }

    pub(crate) async fn has_bypass_in(&self, player: &PumpkinPlayer, world: &str) -> bool {
        let id = player.unique_id();
        let sessions = crate::sessions();
        if let Some(cached) = sessions.cached_bypass(id, world) {
            return cached;
        }
        let granted = player.check_permission(crate::nodes::BYPASS).await;
        sessions.cache_bypass(id, world, granted);
        granted
    }

    /// The configuration of `world`.
    pub(crate) fn world_config(&self, world: &str) -> Arc<wg_core::config::WorldConfiguration> {
        self.config.get(world)
    }

    /// A non-player cause at `location`, associated with the regions it stands in.
    ///
    /// Java's `DelayedRegionOverlapAssociation` for an entity or block cause.
    pub(crate) fn overlap_at(&self, location: &Location) -> RegionOverlapAssociation {
        let config = self.config.get(&location.extent);
        let source = self
            .query
            .applicable_regions(location, QueryOption::None, &config);
        RegionOverlapAssociation::new(source.regions(), config.use_max_priority_association)
    }

    /// `RegionQuery#testBuild` for any cause.
    pub(crate) fn build_allowed_for(
        &self,
        location: &Location,
        subject: &dyn RegionAssociable,
        flags: &[Arc<dyn Flag>],
    ) -> bool {
        self.query
            .test_build_with(location, subject, flags, &self.config.get(&location.extent))
    }

    /// `testState(location, null, flag)`, for autonomous events.
    pub(crate) fn state_allows(&self, location: &Location, flag: &Arc<dyn Flag>) -> bool {
        self.regions(location)
            .test_state(None, std::slice::from_ref(flag))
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
}

/// Port of `RegionEventsListener#onBlockBreak`.
struct OnBlockBreak;

impl EventHandler<BlockBreakEvent> for OnBlockBreak {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockBreakEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        // Without an actor the break is not subject to region protection.
        let Some(handle) = data.player.take() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let guard = Guard::new(&crate::platform());
        let player = guard.player(handle);
        let location = block_location(
            &crate::player::world_resource_name(&data.target_world),
            data.block_pos.x,
            data.block_pos.y,
            data.block_pos.z,
        );
        if !guard
            .blacklist_allows(
                &location,
                &player,
                BlacklistEventType::Break,
                Target::Block {
                    type_id: data.block.clone(),
                },
            )
            .await
            || !guard
                .check(
                    &location,
                    &player,
                    &builtin::BLOCK_BREAK,
                    "break that block",
                )
                .await
        {
            data.player = Some(player.into_handle());
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// The host's earlier buildability event has no target position, so region
/// authorization is deferred to this target-aware placement event.
struct OnBlockPlace;

impl EventHandler<BlockPlaceEvent> for OnBlockPlace {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockPlaceEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        let location = block_location(
            &player.world_name(),
            data.block_pos.x,
            data.block_pos.y,
            data.block_pos.z,
        );
        let cancelled = !guard
            .blacklist_allows(
                &location,
                &player,
                BlacklistEventType::Place,
                Target::Block {
                    type_id: data.block_placed.clone(),
                },
            )
            .await
            || !guard
                .check(
                    &location,
                    &player,
                    &builtin::BLOCK_PLACE,
                    "place that block",
                )
                .await;
        data.player = player.into_handle();
        if cancelled {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// Port of `RegionEventsListener#onPlayerInteract`.
struct OnPlayerInteract;

impl EventHandler<PlayerInteractEvent> for OnPlayerInteract {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerInteractEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        // Java handles spectators separately before the sneak/held-item branch.
        let skip_region_use = matches!(
            data.action,
            pumpkin_plugin_api::events_wit::InteractAction::RightClickBlock
        ) && !matches!(
            data.player.get_gamemode(),
            pumpkin_plugin_api::common::GameMode::Spectator
        ) && data.player.is_sneaking()
            && skip_block_use_for_held_item(
                true,
                data.player
                    .get_item_in_hand(pumpkin_plugin_api::common::Hand::Right)
                    .is_some(),
                data.player
                    .get_item_in_hand(pumpkin_plugin_api::common::Hand::Left)
                    .is_some(),
            );
        let held_item = match data.action {
            pumpkin_plugin_api::events_wit::InteractAction::RightClickBlock
                if !matches!(
                    data.player.get_gamemode(),
                    pumpkin_plugin_api::common::GameMode::Spectator
                ) =>
            {
                match data.player.get_item_in_hand(data.hand) {
                    Some(stack) => Some(stack.get_registry_key().await),
                    None => None,
                }
            }
            _ => None,
        };
        let world = data.player.get_world();
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        // Java uses the block that was clicked when the client sent one, and
        // falls back to the player's own position otherwise (air clicks).
        let location = match data.clicked_pos {
            Some(pos) => block_location(&player.world_name(), pos.x, pos.y, pos.z),
            None => player.location(),
        };
        let allowed = interaction_allowed(
            &data.action,
            &data.block,
            skip_region_use,
            async || {
                guard
                    .blacklist_allows(
                        &location,
                        &player,
                        BlacklistEventType::Interact,
                        Target::Block {
                            type_id: data.block.clone(),
                        },
                    )
                    .await
            },
            async |flags| {
                guard
                    .check_flags(&location, &player, flags, use_what(flags))
                    .await
            },
        )
        .await
            && match (
                held_item
                    .as_deref()
                    .and_then(|item| held_item_use(item, &data.block)),
                data.clicked_pos,
                data.clicked_face,
            ) {
                (Some(usage), Some(clicked), Some(face)) => {
                    let target = match usage.target {
                        ItemTarget::Clicked => clicked,
                        ItemTarget::PlacedUnlessWaterloggable if waterloggable(&world, clicked) => {
                            clicked
                        }
                        ItemTarget::Placed | ItemTarget::PlacedUnlessWaterloggable => {
                            relative(clicked, face)
                        }
                    };
                    guard
                        .check_flags(
                            &block_location(&player.world_name(), target.x, target.y, target.z),
                            &player,
                            &usage.flags,
                            usage.what,
                        )
                        .await
                }
                _ => true,
            };
        data.player = player.into_handle();
        if !allowed {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// Where an item used on a block takes effect.
#[derive(Debug, PartialEq, Eq)]
enum ItemTarget {
    Clicked,
    /// The block against the clicked face.
    Placed,
    /// The clicked block if it can hold water, as for a bucket.
    PlacedUnlessWaterloggable,
}

/// The region check for an item used on a block.
struct ItemUse {
    target: ItemTarget,
    flags: Vec<Arc<dyn Flag>>,
    what: &'static str,
}

/// Port of `EventAbstractionListener#handleBlockRightClick`, the bucket handler and the
/// lighter path of `RegionProtectionListener#onPlaceBlock`, keyed by item.
///
/// Minecarts, boats, armor stands, end crystals, item frames, paintings and spawn eggs
/// spawn an entity (`vehicle-place` for vehicles, `build` for the rest); filled buckets place their fluid;
/// flint and steel and fire charges place fire, or light the clicked campfire or candle.
fn held_item_use(item: &str, clicked: &str) -> Option<ItemUse> {
    let item = item.strip_prefix("minecraft:").unwrap_or(item);
    let clicked = clicked.strip_prefix("minecraft:").unwrap_or(clicked);
    let (target, flags, what) = if item.ends_with("minecart") {
        (
            ItemTarget::Clicked,
            vec![builtin::PLACE_VEHICLE.clone()],
            "place vehicles",
        )
    } else if item.ends_with("_boat") || item.ends_with("_raft") {
        (
            ItemTarget::Placed,
            vec![builtin::PLACE_VEHICLE.clone()],
            "place vehicles",
        )
    } else if matches!(
        item,
        "armor_stand" | "end_crystal" | "item_frame" | "glow_item_frame" | "painting"
    ) || item.ends_with("_spawn_egg")
    {
        (ItemTarget::Placed, Vec::new(), "place things")
    } else if matches!(item, "flint_and_steel" | "fire_charge") {
        if clicked == "tnt" {
            return None;
        }
        let target = if clicked.contains("campfire") || clicked.contains("candle") {
            ItemTarget::Clicked
        } else {
            ItemTarget::Placed
        };
        (
            target,
            vec![builtin::BLOCK_PLACE.clone(), builtin::LIGHTER.clone()],
            "place fire",
        )
    } else if item.ends_with("_bucket") && item != "milk_bucket" {
        (
            ItemTarget::PlacedUnlessWaterloggable,
            vec![builtin::BLOCK_PLACE.clone()],
            "place that block",
        )
    } else {
        return None;
    };
    Some(ItemUse {
        target,
        flags,
        what,
    })
}

fn relative(
    pos: pumpkin_plugin_api::common::BlockPos,
    face: pumpkin_plugin_api::BlockDirection,
) -> pumpkin_plugin_api::common::BlockPos {
    use pumpkin_plugin_api::BlockDirection as D;
    let (x, y, z) = match face {
        D::Down => (0, -1, 0),
        D::Up => (0, 1, 0),
        D::North => (0, 0, -1),
        D::South => (0, 0, 1),
        D::West => (-1, 0, 0),
        D::East => (1, 0, 0),
    };
    pumpkin_plugin_api::common::BlockPos {
        x: pos.x + x,
        y: pos.y + y,
        z: pos.z + z,
    }
}

/// Whether the block at `pos` has a `waterlogged` property.
fn waterloggable(
    world: &pumpkin_plugin_api::World,
    pos: pumpkin_plugin_api::common::BlockPos,
) -> bool {
    pumpkin_plugin_api::world::block_state_to_info(world.get_block_state_id(pos)).is_some_and(
        |info| {
            info.properties
                .iter()
                .any(|(name, _)| name == "waterlogged")
        },
    )
}

/// What `RegionProtectionListener#onUseBlock` says was refused, from the flags it tested.
fn use_what(flags: &[Arc<dyn Flag>]) -> &'static str {
    match flags.last().map(|flag| flag.name()) {
        Some("chest-access") => "open that",
        Some("sleep") => "sleep",
        Some("respawn-anchors") => "use anchors",
        Some("tnt") => "use explosives",
        _ => "use that",
    }
}

/// Blacklist checks apply to every right-clicked block, independently of the
/// smaller set of blocks whose region-use semantics we can classify.
async fn interaction_allowed(
    action: &pumpkin_plugin_api::events_wit::InteractAction,
    block: &str,
    skip_region_use: bool,
    blacklist_check: impl AsyncFnOnce() -> bool,
    region_check: impl AsyncFnOnce(&[Arc<dyn Flag>]) -> bool,
) -> bool {
    use pumpkin_plugin_api::events_wit::InteractAction;
    if !matches!(action, InteractAction::RightClickBlock) {
        return true;
    }
    if !blacklist_check().await {
        return false;
    }
    if !skip_region_use && let Some(flags) = interaction_flags(action, block) {
        return region_check(&flags).await;
    }
    true
}

fn skip_block_use_for_held_item(sneaking: bool, main_hand: bool, off_hand: bool) -> bool {
    sneaking && (main_hand || off_hand)
}

pub(crate) fn interaction_flags(
    action: &pumpkin_plugin_api::events_wit::InteractAction,
    block: &str,
) -> Option<Vec<Arc<dyn Flag>>> {
    use pumpkin_plugin_api::events_wit::InteractAction;
    if !matches!(action, InteractAction::RightClickBlock) {
        return None;
    }
    let name = block.strip_prefix("minecraft:").unwrap_or(block);
    if !modified_on_right_click(name) {
        return None;
    }
    Some(if considered_building_if_used(name) {
        Vec::new()
    } else if inventory_block(name) {
        vec![builtin::CHEST_ACCESS.clone()]
    } else if is_anvil(name) {
        vec![builtin::USE_ANVIL.clone()]
    } else if name.ends_with("_bed") {
        vec![builtin::INTERACT.clone(), builtin::SLEEP.clone()]
    } else if name == "respawn_anchor" {
        vec![builtin::INTERACT.clone(), builtin::RESPAWN_ANCHORS.clone()]
    } else if name == "tnt" {
        vec![builtin::INTERACT.clone(), builtin::TNT.clone()]
    } else if use_flag_applicable(name) {
        vec![builtin::INTERACT.clone(), builtin::USE.clone()]
    } else {
        vec![builtin::INTERACT.clone()]
    })
}

/// The blocks Java's `Materials` marks `MODIFIED_ON_RIGHT`, directly or by tag.
///
/// Java also treats a block missing from its material table as modified; the table is
/// not ported, so only these blocks are checked when right-clicked.
fn modified_on_right_click(name: &str) -> bool {
    matches!(
        name,
        "dispenser"
            | "note_block"
            | "tnt"
            | "bookshelf"
            | "spawner"
            | "chest"
            | "redstone_wire"
            | "furnace"
            | "lever"
            | "jukebox"
            | "cake"
            | "repeater"
            | "enchanting_table"
            | "brewing_stand"
            | "dragon_egg"
            | "command_block"
            | "beacon"
            | "anvil"
            | "chipped_anvil"
            | "damaged_anvil"
            | "trapped_chest"
            | "comparator"
            | "daylight_detector"
            | "hopper"
            | "dropper"
            | "structure_block"
            | "repeating_command_block"
            | "chain_command_block"
            | "barrel"
            | "bell"
            | "blast_furnace"
            | "campfire"
            | "composter"
            | "jigsaw"
            | "smoker"
            | "sweet_berry_bush"
            | "beehive"
            | "bee_nest"
            | "respawn_anchor"
            | "soul_campfire"
            | "light"
            | "cave_vines"
            | "cave_vines_plant"
            | "chiseled_bookshelf"
            | "decorated_pot"
            | "vault"
            | "test_block"
            | "test_instance_block"
            | "flower_pot"
            | "candle"
            | "candle_cake"
            | "cauldron"
            | "water_cauldron"
            | "lava_cauldron"
            | "powder_snow_cauldron"
    ) || name.ends_with("shulker_box")
        || name.ends_with("_button")
        || name.starts_with("potted_")
        || name.ends_with("_bed")
        || name.ends_with("_fence_gate")
        || name.ends_with("_candle")
        || name.ends_with("_candle_cake")
        || name.ends_with("copper_chest")
        || name.ends_with("copper_golem_statue")
        || wooden_shelf(name)
        || name.ends_with("_door")
        || name.ends_with("_trapdoor")
}

/// `Tag.WOODEN_SHELVES`: the wood-type shelves, not the iron or copper ones.
fn wooden_shelf(name: &str) -> bool {
    name.strip_suffix("_shelf").is_some_and(|wood| {
        matches!(
            wood,
            "oak"
                | "spruce"
                | "birch"
                | "jungle"
                | "acacia"
                | "dark_oak"
                | "mangrove"
                | "cherry"
                | "pale_oak"
                | "bamboo"
                | "crimson"
                | "warped"
        )
    })
}

/// `Materials#isConsideredBuildingIfUsed`, for the blocks a right click can reach.
fn considered_building_if_used(name: &str) -> bool {
    matches!(
        name,
        "repeater" | "comparator" | "cake" | "dragon_egg" | "flower_pot" | "candle" | "candle_cake"
    ) || name.starts_with("potted_")
        || name.ends_with("_candle")
        || name.ends_with("_candle_cake")
}

/// `Materials#isInventoryBlock`.
fn is_anvil(name: &str) -> bool {
    matches!(name, "anvil" | "chipped_anvil" | "damaged_anvil")
}

fn inventory_block(name: &str) -> bool {
    matches!(
        name,
        "chest"
            | "jukebox"
            | "dispenser"
            | "furnace"
            | "brewing_stand"
            | "trapped_chest"
            | "hopper"
            | "dropper"
            | "barrel"
            | "blast_furnace"
            | "smoker"
            | "chiseled_bookshelf"
            | "crafter"
            | "decorated_pot"
    ) || wooden_shelf(name)
        || name.ends_with("copper_chest")
        || name.ends_with("shulker_box")
}

/// `Materials#isUseFlagApplicable`.
fn use_flag_applicable(name: &str) -> bool {
    name.ends_with("_button")
        || name.ends_with("_door")
        || name.ends_with("_trapdoor")
        || name.ends_with("_fence_gate")
        || name.ends_with("_pressure_plate")
        || matches!(
            name,
            "lever"
                | "lectern"
                | "enchanting_table"
                | "bell"
                | "loom"
                | "cartography_table"
                | "stonecutter"
                | "grindstone"
                | "vault"
        )
}

/// Both Java and Bedrock can open a container without a right-click callback.
struct OnInventoryOpen;

impl EventHandler<InventoryOpenEvent> for OnInventoryOpen {
    async fn handle(&self, _server: Server, event: EventRef<'_, InventoryOpenEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        let Some(pos) = data.block_pos else {
            return;
        };
        if data.cancelled {
            return;
        }
        let block = data.target_world.get_block(pos).name;
        let name = block.strip_prefix("minecraft:").unwrap_or(&block);
        let flag = if is_anvil(name) {
            &builtin::USE_ANVIL
        } else if inventory_block(name) {
            &builtin::CHEST_ACCESS
        } else {
            return;
        };
        let location = block_location(
            &crate::player::world_resource_name(&data.target_world),
            pos.x,
            pos.y,
            pos.z,
        );
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        if !guard.check(&location, &player, flag, "open that").await {
            data.player = player.into_handle();
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

struct OnPlayerDropItem;

impl EventHandler<PlayerDropItemEvent> for OnPlayerDropItem {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerDropItemEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        let location = player.location();
        let cancelled = !guard
            .blacklist_allows(
                &location,
                &player,
                BlacklistEventType::Drop,
                Target::Item {
                    type_id: data.item_name.clone(),
                },
            )
            .await
            || !guard
                .check(&location, &player, &builtin::ITEM_DROP, "drop items")
                .await;
        data.player = player.into_handle();
        if cancelled {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// Port of `RegionEventsListener#onPlayerChat`.
struct OnPlayerChat;

impl EventHandler<PlayerChatEvent> for OnPlayerChat {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerChatEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        let location = player.location();
        let regions = guard.regions(&location);
        let allowed = chat_allowed(regions.as_ref(), Some(&subject(&player)));
        if !allowed {
            guard.send_deny_message(&location, &player, "chat");
        }
        data.player = player.into_handle();
        if !allowed {
            data.cancelled = true;
            let _ = event.set(data);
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
struct OnPlayerCommandPreprocess;

impl EventHandler<PlayerCommandPreprocessEvent> for OnPlayerCommandPreprocess {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerCommandPreprocessEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        let location = player.location();
        let set = guard.regions(&location);
        let subject = subject(&player as &dyn LocalPlayer);

        let filter = CommandFilter::new(
            command_list(set.query_value(Some(&subject), &builtin::ALLOWED_CMDS)),
            command_list(set.query_value(Some(&subject), &builtin::BLOCKED_CMDS)),
        );

        // `CommandFilter#test` returns true when the command is allowed.
        let allowed =
            command_allowed(&filter, &data.command, false) || guard.has_bypass(&player).await;
        if !allowed {
            // Java's `"use " + event.getMessage()`, whose message keeps the slash.
            guard.send_deny_message(&location, &player, &format!("use /{}", data.command));
        }
        data.player = player.into_handle();
        if !allowed {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// Port of `EventAbstractionListener#onSignChange`, which Java treats as placing the sign
/// block again: `block-place`, not `use`.
struct OnSignChange;

impl EventHandler<SignChangeEvent> for OnSignChange {
    async fn handle(&self, _server: Server, event: EventRef<'_, SignChangeEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        let location = block_location(
            &crate::player::world_resource_name(&data.target_world),
            data.block_pos.x,
            data.block_pos.y,
            data.block_pos.z,
        );
        let allowed = guard
            .check(
                &location,
                &player,
                &builtin::BLOCK_PLACE,
                "place that block",
            )
            .await;
        data.player = player.into_handle();
        if !allowed {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// Whether `entity_type` is in a configured list such as `mobs.block-creature-spawn`.
fn spawn_denied_by_names(names: &[String], entity_type: &str) -> bool {
    let entity_type = entity_type
        .strip_prefix("minecraft:")
        .unwrap_or(entity_type);
    names.iter().any(|name| {
        name.strip_prefix("minecraft:")
            .unwrap_or(name)
            .eq_ignore_ascii_case(entity_type)
    })
}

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

/// Mobs the host also inserts through the generic spawn callback after it has
/// already committed a change it does not undo on cancellation.
///
/// Pumpkin 6f6321a's `convert_to` removes the original mob whether or not the
/// converted one was inserted, and golem and wither patterns are cleared before
/// their spawn. The callback carries no reason, so cancelling one of these types
/// there would delete a mob or consume the materials. Spawn eggs and buckets of
/// these types are still checked through `CreatureSpawnEvent`.
fn cancelling_spawn_loses_data(kind: &str) -> bool {
    matches!(
        kind,
        // Conversion results.
        "witch"
            | "frog"
            | "zombified_piglin"
            | "cow"
            | "villager"
            | "zombie_villager"
            | "stray"
            | "drowned"
            | "zombie"
            | "frostbite"
            // Built from block patterns.
            | "iron_golem"
            | "snow_golem"
            | "copper_golem"
            | "wither"
    )
}

/// Mob IDs from Pumpkin 6f6321a's assets/entities.json, where `mob` is true.
/// The generic spawn callback serializes the numeric registry ID as text.
fn spawned_mob_name(host_type: &str) -> Option<&'static str> {
    Some(match host_type.parse::<u16>().ok()? {
        2 => "allay",
        4 => "armadillo",
        7 => "axolotl",
        10 => "bat",
        11 => "bee",
        14 => "blaze",
        16 => "bogged",
        17 => "breeze",
        19 => "camel",
        20 => "camel_husk",
        21 => "cat",
        22 => "cave_spider",
        26 => "chicken",
        27 => "cod",
        28 => "copper_golem",
        30 => "cow",
        31 => "creaking",
        32 => "creeper",
        36 => "dolphin",
        37 => "donkey",
        39 => "drowned",
        41 => "elder_guardian",
        42 => "enderman",
        43 => "endermite",
        44 => "ender_dragon",
        47 => "evoker",
        55 => "fox",
        56 => "frog",
        57 => "frostbite",
        59 => "ghast",
        60 => "happy_ghast",
        61 => "giant",
        63 => "glow_squid",
        64 => "goat",
        65 => "guardian",
        66 => "hoglin",
        68 => "horse",
        69 => "husk",
        71 => "illusioner",
        73 => "iron_golem",
        81 => "llama",
        83 => "magma_cube",
        89 => "mooshroom",
        90 => "mule",
        91 => "nautilus",
        94 => "ocelot",
        99 => "panda",
        100 => "parched",
        101 => "parrot",
        102 => "phantom",
        103 => "pig",
        104 => "piglin",
        105 => "piglin_brute",
        106 => "pillager",
        107 => "polar_bear",
        112 => "pufferfish",
        113 => "rabbit",
        114 => "ravager",
        115 => "salmon",
        116 => "sheep",
        117 => "shulker",
        119 => "silverfish",
        120 => "skeleton",
        121 => "skeleton_horse",
        122 => "slime",
        124 => "sniffer",
        126 => "snow_golem",
        129 => "spider",
        132 => "squid",
        133 => "stray",
        134 => "strider",
        135 => "sulfur_cube",
        136 => "tadpole",
        140 => "trader_llama",
        142 => "tropical_fish",
        143 => "turtle",
        144 => "vex",
        145 => "villager",
        146 => "vindicator",
        147 => "wandering_trader",
        148 => "warden",
        150 => "witch",
        151 => "wither",
        152 => "wither_skeleton",
        154 => "wolf",
        155 => "zoglin",
        156 => "zombie",
        157 => "zombie_horse",
        158 => "zombie_nautilus",
        159 => "zombie_villager",
        160 => "zombified_piglin",
        _ => return None,
    })
}

fn creature_spawn_denied(guard: &Guard, location: &Location, entity_type: &str) -> bool {
    let config = guard.world_config(&location.extent);
    let use_spawn_event = guard
        .config
        .global()
        .read_boolean("regions.use-creature-spawn-event", true);
    spawn_denied_by_names(&config.block_creature_spawn, entity_type)
        || (config.use_regions && use_spawn_event && {
            let regions = guard.regions(location);
            !regions.test_state(None, std::slice::from_ref(&*builtin::MOB_SPAWNING))
                || spawn_denied_by_list(
                    regions.query_value(None, &builtin::DENY_SPAWN),
                    entity_type,
                )
        })
}

fn lightning_spawn_denied(
    guard: &Guard,
    world: &pumpkin_plugin_api::World,
    location: &Location,
) -> bool {
    let config = guard.world_config(&location.extent);
    if !config.disallowed_lightning_blocks.is_empty() {
        use pumpkin_plugin_api::common::BlockPos;
        let point = location.to_block_point();
        let mut pos = BlockPos {
            x: point.x(),
            y: point.y(),
            z: point.z(),
        };
        let mut block = world.get_block(pos).name;
        if block == "air" || block == "minecraft:air" {
            pos.y = pos.y.saturating_sub(1);
            block = world.get_block(pos).name;
        }
        if spawn_denied_by_names(&config.disallowed_lightning_blocks, &block) {
            return true;
        }
    }
    config.use_regions && !guard.state_allows(location, &builtin::LIGHTNING)
}

struct OnEntitySpawn;

impl EventHandler<EntitySpawnEvent> for OnEntitySpawn {
    async fn handle(&self, _server: Server, event: EventRef<'_, EntitySpawnEvent>) {
        // Both scripted and weather-driven lightning pass through this world-aware hook.
        const LIGHTNING_TYPE_ID: &str = "80";
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        crate::explosion::remember_spawned_tnt(&data.entity_type, data.entity_id);
        let mob = spawned_mob_name(&data.entity_type);
        if data.entity_type != LIGHTNING_TYPE_ID && mob.is_none() {
            return;
        }

        let guard = Guard::new(&crate::platform());
        let (x, y, z) = data.position;
        let location = Location::new(
            crate::player::world_resource_name(&data.target_world),
            x,
            y,
            z,
        );
        let denied = match mob {
            Some(kind) if cancelling_spawn_loses_data(kind) => false,
            Some(kind) => creature_spawn_denied(&guard, &location, kind),
            None => lightning_spawn_denied(&guard, &data.target_world, &location),
        };
        if denied {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

// The creature event covers eggs and buckets before they reach the generic spawn callback.
struct OnCreatureSpawn;

impl EventHandler<CreatureSpawnEvent> for OnCreatureSpawn {
    async fn handle(&self, _server: Server, event: EventRef<'_, CreatureSpawnEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled || data.entity_type.ends_with("armor_stand") {
            return;
        }
        let guard = Guard::new(&crate::platform());
        let (x, y, z) = data.position;
        let location = Location::new(
            crate::player::world_resource_name(&data.target_world),
            x,
            y,
            z,
        );
        if creature_spawn_denied(&guard, &location, &data.entity_type) {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// Register every listener, in the Java declaration order.
pub fn register_all(context: &Context) {
    let optional_flags = crate::platform().optional_flags();
    crate::damage::register(context);
    crate::explosion::register(context);
    crate::pistons::register(context);
    crate::entities::register(context, optional_flags.ride);
    context.register_event_handler::<InventoryOpenEvent, _>(
        OnInventoryOpen,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<PlayerDropItemEvent, _>(
        OnPlayerDropItem,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<pumpkin_plugin_api::events::EntityDamageEvent, _>(
        crate::damage::OnEntityDamage,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<BlockBreakEvent, _>(OnBlockBreak, EventPriority::High, true);
    context.register_event_handler::<BlockPlaceEvent, _>(OnBlockPlace, EventPriority::High, true);
    context.register_event_handler::<PlayerInteractEvent, _>(
        OnPlayerInteract,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<PlayerChatEvent, _>(OnPlayerChat, EventPriority::High, true);
    context.register_event_handler::<PlayerCommandPreprocessEvent, _>(
        OnPlayerCommandPreprocess,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<SignChangeEvent, _>(OnSignChange, EventPriority::High, true);

    // Spawn exceptions still need information absent from this event's payload.
    context.register_event_handler::<EntitySpawnEvent, _>(OnEntitySpawn, EventPriority::High, true);
    context.register_event_handler::<CreatureSpawnEvent, _>(
        OnCreatureSpawn,
        EventPriority::High,
        true,
    );

    // `pvp`. `player.as-entity()` carries the numeric id the event holds.
    // See [`crate::damage`].
    context.register_event_handler::<pumpkin_plugin_api::events::EntityDamageByEntityEvent, _>(
        crate::damage::OnEntityDamageByEntity,
        EventPriority::High,
        true,
    );

    // `fall-damage`, and the bed branch of the interact listener as `sleep`.
    context.register_event_handler::<pumpkin_plugin_api::events::EntityDamageByBlockEvent, _>(
        crate::damage::OnEntityDamageByBlock,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<pumpkin_plugin_api::events::PlayerBedEnterEvent, _>(
        crate::damage::OnPlayerBedEnter,
        EventPriority::High,
        true,
    );

    crate::nature::register(context, optional_flags.snowman_trails);
}

#[cfg(test)]
mod event_tests {
    fn interaction_allowed(
        action: &pumpkin_plugin_api::events_wit::InteractAction,
        block: &str,
        skip_region_use: bool,
        blacklist_check: impl FnOnce() -> bool,
        region_check: impl FnOnce(&[Arc<dyn wg_core::protection::flags::Flag>]) -> bool,
    ) -> bool {
        use std::future::Future;
        use std::task::{Context, Poll, Waker};
        let mut check = std::pin::pin!(super::interaction_allowed(
            action,
            block,
            skip_region_use,
            async move || blacklist_check(),
            async move |flags| region_check(flags),
        ));
        match check.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(allowed) => allowed,
            Poll::Pending => panic!("test interaction checks should complete immediately"),
        }
    }

    use super::*;
    use pumpkin_plugin_api::events_wit::InteractAction::*;
    use wg_core::protection::RegionResultSet;
    use wg_core::protection::flags::value::State;
    use wg_core::protection::regions::ProtectedRegion;
    use wg_core::util::vector::BlockVector3;

    #[test]
    fn generic_spawn_ids_identify_mobs_without_catching_non_creatures() {
        assert_eq!(spawned_mob_name("103"), Some("pig"));
        assert_eq!(spawned_mob_name("156"), Some("zombie"));
        assert_eq!(spawned_mob_name("5"), None);
        assert_eq!(spawned_mob_name("80"), None);
        assert_eq!(spawned_mob_name("138"), None);
        assert_eq!(spawned_mob_name("minecraft:pig"), None);
    }

    #[test]
    fn generic_spawns_that_follow_a_committed_change_are_never_cancelled() {
        for id in [
            "150", "56", "160", "30", "145", "159", "133", "39", "156", "57",
        ] {
            let kind = spawned_mob_name(id).unwrap();
            assert!(
                cancelling_spawn_loses_data(kind),
                "conversion result {kind}"
            );
        }
        for id in ["73", "126", "28", "151"] {
            let kind = spawned_mob_name(id).unwrap();
            assert!(cancelling_spawn_loses_data(kind), "built mob {kind}");
        }
        assert!(!cancelling_spawn_loses_data("pig"));
        assert!(!cancelling_spawn_loses_data("creeper"));
        assert!(!cancelling_spawn_loses_data("skeleton"));
    }

    #[test]
    fn right_clicked_blocks_follow_javas_material_classes() {
        let names = |block| {
            interaction_flags(&RightClickBlock, block).map(|flags| {
                flags
                    .iter()
                    .map(|flag| flag.name().to_string())
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(names("minecraft:repeater"), Some(vec![]));
        assert_eq!(names("potted_poppy"), Some(vec![]));
        assert_eq!(names("oak_shelf"), Some(vec!["chest-access".into()]));
        assert_eq!(
            names("waxed_copper_chest"),
            Some(vec!["chest-access".into()])
        );
        assert_eq!(
            names("red_bed"),
            Some(vec!["interact".into(), "sleep".into()])
        );
        assert_eq!(names("bell"), Some(vec!["interact".into(), "use".into()]));
        assert_eq!(names("note_block"), Some(vec!["interact".into()]));
        assert_eq!(names("water_cauldron"), Some(vec!["interact".into()]));
        // Java's material table marks these as unchanged by a right click.
        for block in [
            "ender_chest",
            "crafting_table",
            "lectern",
            "crafter",
            "stone",
        ] {
            assert_eq!(names(block), None, "{block}");
        }
    }

    #[test]
    fn held_items_check_the_block_they_act_on() {
        let flags = |usage: ItemUse| {
            usage
                .flags
                .iter()
                .map(|flag| flag.name().to_string())
                .collect::<Vec<_>>()
        };
        let minecart = held_item_use("minecraft:hopper_minecart", "rail").unwrap();
        assert_eq!(minecart.target, ItemTarget::Clicked);
        assert_eq!(flags(minecart), ["vehicle-place"]);
        let boat = held_item_use("minecraft:oak_boat", "stone").unwrap();
        assert_eq!(boat.target, ItemTarget::Placed);
        assert_eq!(flags(boat), ["vehicle-place"]);
        assert!(flags(held_item_use("zombie_spawn_egg", "stone").unwrap()).is_empty());
        for item in ["minecraft:item_frame", "glow_item_frame", "painting"] {
            let hanging = held_item_use(item, "stone").unwrap();
            assert_eq!(hanging.target, ItemTarget::Placed);
            assert!(flags(hanging).is_empty());
        }
        let fire = held_item_use("flint_and_steel", "stone").unwrap();
        assert_eq!(fire.target, ItemTarget::Placed);
        assert_eq!(flags(fire), ["block-place", "lighter"]);
        assert_eq!(
            held_item_use("fire_charge", "soul_campfire")
                .unwrap()
                .target,
            ItemTarget::Clicked
        );
        assert!(held_item_use("flint_and_steel", "tnt").is_none());
        assert_eq!(
            held_item_use("minecraft:lava_bucket", "stone")
                .unwrap()
                .target,
            ItemTarget::PlacedUnlessWaterloggable
        );
        assert!(held_item_use("milk_bucket", "stone").is_none());
        assert!(held_item_use("bucket", "water").is_none());
        assert!(held_item_use("diamond_sword", "stone").is_none());
    }

    #[test]
    fn deny_messages_are_rate_limited_per_player() {
        let start = std::time::Instant::now();
        let (alice, bob) = (uuid::Uuid::from_u128(1), uuid::Uuid::from_u128(2));
        assert!(deny_message_due(alice, start));
        assert!(!deny_message_due(alice, start + LAST_MESSAGE_DELAY / 2));
        assert!(deny_message_due(bob, start + LAST_MESSAGE_DELAY / 2));
        assert!(deny_message_due(alice, start + LAST_MESSAGE_DELAY));
    }

    #[test]
    fn use_denials_name_what_was_refused_as_java_does() {
        let what = |block| use_what(&interaction_flags(&RightClickBlock, block).unwrap());
        assert_eq!(what("chest"), "open that");
        assert_eq!(what("respawn_anchor"), "use anchors");
        assert_eq!(what("tnt"), "use explosives");
        assert_eq!(what("oak_door"), "use that");
    }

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
        assert!(interaction_flags(&LeftClickBlock, "chest").is_none());
        assert!(interaction_flags(&RightClickAir, "air").is_none());
        assert!(interaction_flags(&RightClickBlock, "stone").is_none());
        assert_eq!(
            interaction_flags(&RightClickBlock, "minecraft:chest").unwrap()[0].name(),
            "chest-access"
        );
        assert_eq!(
            interaction_flags(&RightClickBlock, "oak_door").unwrap()[1].name(),
            "use"
        );
    }

    #[test]
    fn interaction_blacklist_checks_stone_independently_of_region_classifier() {
        let path =
            std::env::temp_dir().join(format!("wg-interact-blacklist-{}.txt", std::process::id()));
        std::fs::write(&path, "[stone]\non-interact=deny\n").unwrap();
        let mut blacklist = wg_core::blacklist::Blacklist::new(false);
        blacklist.load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let event = BlacklistEvent::new(
            BlacklistEventType::Interact,
            Target::Block {
                type_id: "minecraft:stone".into(),
            },
            BlockVector3::new(1, 2, 3),
            None,
        );
        assert!(interaction_flags(&RightClickBlock, "stone").is_none());
        assert!(!interaction_allowed(
            &RightClickBlock,
            "stone",
            false,
            || blacklist.check(&event, false, false),
            |_| panic!("stone has no region classifier")
        ));
        assert!(interaction_allowed(
            &LeftClickBlock,
            "stone",
            false,
            || panic!("not a right click"),
            |_| panic!("not a right click")
        ));
        assert!(interaction_allowed(
            &RightClickAir,
            "air",
            false,
            || panic!("not a block click"),
            |_| panic!("not a block click")
        ));
        assert!(!interaction_allowed(
            &RightClickBlock,
            "chest",
            false,
            || true,
            |_| false
        ));
        assert!(interaction_allowed(
            &RightClickBlock,
            "chest",
            false,
            || true,
            |_| true
        ));
    }

    #[test]
    fn sneaking_with_either_item_skips_region_use_but_not_blacklist() {
        for sneaking in [false, true] {
            for main in [false, true] {
                for off in [false, true] {
                    let skip = skip_block_use_for_held_item(sneaking, main, off);
                    assert_eq!(skip, sneaking && (main || off));
                    assert_eq!(
                        interaction_allowed(&RightClickBlock, "chest", skip, || true, |_| false),
                        skip
                    );
                    assert!(!interaction_allowed(
                        &RightClickBlock,
                        "chest",
                        skip,
                        || false,
                        |_| panic!("blacklist denial must short circuit")
                    ));
                }
            }
        }
    }

    #[test]
    fn interaction_decisions_combine_specific_and_interact_flags() {
        let region = ProtectedRegion::cuboid(
            "test",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        )
        .unwrap();
        let set = RegionResultSet::new(vec![region.clone()], None);
        let door = interaction_flags(&RightClickBlock, "oak_door").unwrap();
        let anchor = interaction_flags(&RightClickBlock, "respawn_anchor").unwrap();
        let anvil = interaction_flags(&RightClickBlock, "anvil").unwrap();
        for flag in [
            &builtin::INTERACT,
            &builtin::USE,
            &builtin::RESPAWN_ANCHORS,
            &builtin::USE_ANVIL,
        ] {
            region.set_flag(flag, Some(FlagValue::State(State::Allow)));
        }
        assert!(set.test_state(None, &door));
        region.set_flag(&builtin::INTERACT, Some(FlagValue::State(State::Deny)));
        assert!(!set.test_state(None, &door));
        assert!(!set.test_state(None, &anchor));
        assert!(set.test_state(None, &anvil));
        region.set_flag(&builtin::INTERACT, Some(FlagValue::State(State::Allow)));
        region.set_flag(
            &builtin::RESPAWN_ANCHORS,
            Some(FlagValue::State(State::Deny)),
        );
        assert!(!set.test_state(None, &anchor));
        assert!(set.test_state(None, &door));
        region.set_flag(&builtin::USE_ANVIL, Some(FlagValue::State(State::Deny)));
        assert!(!set.test_state(None, &anvil));
    }

    #[test]
    fn configured_spawn_blocks_match_with_or_without_a_namespace() {
        let names = vec!["minecraft:creeper".to_string(), "Zombie".to_string()];
        assert!(spawn_denied_by_names(&names, "creeper"));
        assert!(spawn_denied_by_names(&names, "minecraft:zombie"));
        assert!(!spawn_denied_by_names(&names, "pig"));
        assert!(!spawn_denied_by_names(&[], "pig"));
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
