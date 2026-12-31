//! Nature events supported by the pinned host, ports of `WorldGuardBlockListener`.
//!
//! Each autonomous change is Java's usual pair: a global configuration switch that
//! refuses it everywhere, then a region flag tested with no actor. Unclassifiable events
//! are left untouched rather than combining unrelated flags.

use std::sync::Arc;

use pumpkin_plugin_api::common::BlockPos;
use pumpkin_plugin_api::events::{
    BlockBurnEvent, BlockFormEvent, BlockGrowEvent, BlockSpreadEvent, EntityBlockFormEvent,
    EventHandler, EventPriority, EventRef, LeavesDecayEvent, MoistureChangeEvent,
};
use pumpkin_plugin_api::{Context, EntityType, Server};
use wg_core::config::WorldConfiguration;
use wg_core::protection::flags::Flag;
use wg_core::protection::flags::builtin;
use wg_core::util::locations::Location;

use crate::events::{Guard, block_location};

/// Java's switch-then-flag pattern: refused if `disabled`, otherwise by `flag` when
/// region support is on.
fn autonomous_allowed(
    config: &WorldConfiguration,
    disabled: bool,
    flag: &Arc<dyn Flag>,
    state: impl FnOnce(&Arc<dyn Flag>) -> bool,
) -> bool {
    !disabled && (!config.use_regions || state(flag))
}

fn unnamespaced(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

/// Whether a configured block list names `block`, with or without its namespace.
fn listed(list: &[String], block: &str) -> bool {
    list.iter()
        .any(|entry| unnamespaced(entry).eq_ignore_ascii_case(unnamespaced(block)))
}

fn world_and_location(world: &pumpkin_plugin_api::World, pos: BlockPos) -> (String, Location) {
    let name = crate::player::world_resource_name(world);
    let location = block_location(&name, pos.x, pos.y, pos.z);
    (name, location)
}

/// Cancel `event` and write it back.
macro_rules! cancel {
    ($event:ident, $data:ident) => {{
        $data.cancelled = true;
        let _ = $event.set($data);
    }};
}

/// What a `BlockFormEvent` forms, judged from the block it replaces.
///
/// The host does not report the new block. Its three form paths are ice from water,
/// snow on air or snow, and basalt from lava; water beside blue ice becomes brittle ice,
/// which Java has no flag for.
#[derive(Debug, PartialEq, Eq)]
enum Formed {
    Ice,
    Snow,
    LavaHarden,
    Unclassified,
}

fn formed(old: &str, beside_blue_ice: impl FnOnce() -> bool) -> Formed {
    match unnamespaced(old) {
        "water" if beside_blue_ice() => Formed::Unclassified,
        "water" => Formed::Ice,
        "air" | "snow" => Formed::Snow,
        "lava" => Formed::LavaHarden,
        _ => Formed::Unclassified,
    }
}

/// Port of `WorldGuardBlockListener#onBlockForm`.
struct OnBlockForm;

impl EventHandler<BlockFormEvent> for OnBlockForm {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockFormEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let pos = data.block_pos;
        let (world, location) = world_and_location(&data.target_world, pos);
        let guard = Guard::new(&crate::platform());
        let config = guard.world_config(&world);
        let block = |x, y, z| {
            data.target_world
                .get_block(BlockPos {
                    x: pos.x + x,
                    y: pos.y + y,
                    z: pos.z + z,
                })
                .name
        };
        let state = |flag: &Arc<dyn Flag>| guard.state_allows(&location, flag);
        let allowed = match formed(&block(0, 0, 0), || {
            [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .any(|(x, z)| unnamespaced(&block(*x, 0, *z)) == "blue_ice")
        }) {
            Formed::Ice => autonomous_allowed(
                &config,
                config.disable_ice_formation,
                &builtin::ICE_FORM,
                state,
            ),
            Formed::Snow => autonomous_allowed(
                &config,
                config.disable_snow_formation
                    || (!config.allowed_snow_fall_over.is_empty()
                        && !listed(&config.allowed_snow_fall_over, &block(0, -1, 0))),
                &builtin::SNOW_FALL,
                state,
            ),
            Formed::LavaHarden => autonomous_allowed(
                &config,
                config.disable_lava_harden,
                &builtin::LAVA_HARDEN,
                state,
            ),
            Formed::Unclassified => true,
        };
        if !allowed {
            cancel!(event, data);
        }
    }
}

/// Port of the snow golem branch of `WorldGuardBlockListener#onBlockForm` and of the
/// `snowman-trails` filter in `RegionFlagsListener#onPlaceBlock`.
///
/// The golem places the snow, so the placement is also tested as a build by a cause in
/// the golem's regions.
struct OnEntityBlockForm;

impl EventHandler<EntityBlockFormEvent> for OnEntityBlockForm {
    async fn handle(&self, _server: Server, event: EventRef<'_, EntityBlockFormEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let Some(golem) = data
            .target_world
            .get_entity_by_id(data.entity_id)
            .filter(|entity| entity.get_type() == EntityType::SnowGolem)
        else {
            return;
        };
        let (world, location) = world_and_location(&data.target_world, data.block_pos);
        let guard = Guard::new(&crate::platform());
        let config = guard.world_config(&world);
        let allowed = autonomous_allowed(
            &config,
            config.disable_snowman_trails,
            &builtin::SNOWMAN_TRAILS,
            |flag| {
                let (x, y, z) = golem.get_position();
                let cause = guard.overlap_at(&Location::new(&world, x, y, z));
                let set = guard.regions(&location);
                set.test_state(None, std::slice::from_ref(flag))
                    && wg_core::protection::managers::build_allowed(
                        set.as_ref(),
                        &cause,
                        std::slice::from_ref(&*builtin::BLOCK_PLACE),
                    )
            },
        );
        if !allowed {
            cancel!(event, data);
        }
    }
}

/// Port of `WorldGuardBlockListener#onBlockBurn`.
struct OnBlockBurn;

impl EventHandler<BlockBurnEvent> for OnBlockBurn {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockBurnEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let (world, location) = world_and_location(&data.target_world, data.block_pos);
        let guard = Guard::new(&crate::platform());
        let config = guard.world_config(&world);
        if config.disable_fire_spread {
            cancel!(event, data);
            return;
        }
        if config.fire_spread_disable_toggle
            || listed(&config.disable_fire_spread_blocks, &data.block)
            || (config.use_regions && !guard.state_allows(&location, &builtin::FIRE_SPREAD))
        {
            extinguish_adjacent(&data.target_world, data.block_pos).await;
            cancel!(event, data);
        }
    }
}

/// Clear fire neighboring a block whose burn was refused.
async fn extinguish_adjacent(world: &pumpkin_plugin_api::World, pos: BlockPos) {
    use pumpkin_plugin_api::world::BlockFlags;

    for (x, y, z) in [
        (0, 0, 1),
        (0, 0, -1),
        (0, 1, 0),
        (0, -1, 0),
        (1, 0, 0),
        (-1, 0, 0),
    ] {
        let neighbor = BlockPos {
            x: pos.x + x,
            y: pos.y + y,
            z: pos.z + z,
        };
        if matches!(
            unnamespaced(&world.get_block(neighbor).name),
            "fire" | "soul_fire"
        ) {
            world
                .set_block_state(
                    neighbor,
                    0,
                    BlockFlags::NOTIFY_NEIGHBORS | BlockFlags::NOTIFY_LISTENERS,
                )
                .await;
        }
    }
}

/// Fire spreading to a new block, which Java sees as a `SPREAD` ignition.
///
/// Port of `WorldGuardBlockListener#onBlockIgnite` for that cause, then of
/// `RegionProtectionListener#onPlaceBlock` for fire placed by a fire block: `build` for a
/// cause in the source fire's regions, with `block-place`, `lighter` and `fire-spread`.
/// The host fires this event only for fire.
struct OnBlockSpread;

impl EventHandler<BlockSpreadEvent> for OnBlockSpread {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockSpreadEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let spreads_fire = pumpkin_plugin_api::world::block_state_to_info(data.new_state_id)
            .is_some_and(|info| unnamespaced(&info.name).ends_with("fire"));
        if !spreads_fire {
            return;
        }
        let target = data.target_pos;
        let (world, location) = world_and_location(&data.target_world, target);
        let guard = Guard::new(&crate::platform());
        let config = guard.world_config(&world);
        let near_blocked = !config.disable_fire_spread_blocks.is_empty()
            && [(0, -1, 0), (1, 0, 0), (-1, 0, 0), (0, 0, -1), (0, 0, 1)]
                .iter()
                .any(|(x, y, z)| {
                    let name = data
                        .target_world
                        .get_block(BlockPos {
                            x: target.x + x,
                            y: target.y + y,
                            z: target.z + z,
                        })
                        .name;
                    listed(&config.disable_fire_spread_blocks, &name)
                });
        let source = data.source_pos;
        let allowed = autonomous_allowed(
            &config,
            config.disable_fire_spread || config.fire_spread_disable_toggle || near_blocked,
            &builtin::FIRE_SPREAD,
            |flag| {
                let cause = guard.overlap_at(&block_location(&world, source.x, source.y, source.z));
                let set = guard.regions(&location);
                set.test_state(None, std::slice::from_ref(flag))
                    && wg_core::protection::managers::build_allowed(
                        set.as_ref(),
                        &cause,
                        &[
                            builtin::BLOCK_PLACE.clone(),
                            builtin::LIGHTER.clone(),
                            flag.clone(),
                        ],
                    )
            },
        );
        if !allowed {
            cancel!(event, data);
        }
    }
}

/// Port of `WorldGuardBlockListener#onBlockGrow`, which Java confines to crops. The host
/// fires it only for crops.
struct OnBlockGrow;

impl EventHandler<BlockGrowEvent> for OnBlockGrow {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockGrowEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let (world, location) = world_and_location(&data.target_world, data.block_pos);
        let guard = Guard::new(&crate::platform());
        let config = guard.world_config(&world);
        if !autonomous_allowed(
            &config,
            config.disable_crop_growth,
            &builtin::CROP_GROWTH,
            |flag| guard.state_allows(&location, flag),
        ) {
            cancel!(event, data);
        }
    }
}

/// Port of `WorldGuardBlockListener#onLeavesDecay`.
struct OnLeavesDecay;

impl EventHandler<LeavesDecayEvent> for OnLeavesDecay {
    async fn handle(&self, _server: Server, event: EventRef<'_, LeavesDecayEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let (world, location) = world_and_location(&data.target_world, data.block_pos);
        let guard = Guard::new(&crate::platform());
        let config = guard.world_config(&world);
        if !autonomous_allowed(
            &config,
            config.disable_leaf_decay,
            &builtin::LEAF_DECAY,
            |flag| guard.state_allows(&location, flag),
        ) {
            cancel!(event, data);
        }
    }
}

/// Port of `WorldGuardBlockListener#onMoistureChange`, which covers farmland drying out.
struct OnMoistureChange;

impl EventHandler<MoistureChangeEvent> for OnMoistureChange {
    async fn handle(&self, _server: Server, event: EventRef<'_, MoistureChangeEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let (world, location) = world_and_location(&data.target_world, data.block_pos);
        let guard = Guard::new(&crate::platform());
        let config = guard.world_config(&world);
        if !autonomous_allowed(
            &config,
            config.disable_soil_moisture_change,
            &builtin::MOISTURE_CHANGE,
            |flag| guard.state_allows(&location, flag),
        ) {
            cancel!(event, data);
        }
    }
}

pub fn register(context: &Context, snowman_trails: bool) {
    context.register_event_handler::<BlockBurnEvent, _>(OnBlockBurn, EventPriority::High, true);
    context.register_event_handler::<BlockFormEvent, _>(OnBlockForm, EventPriority::High, true);
    if snowman_trails {
        context.register_event_handler::<EntityBlockFormEvent, _>(
            OnEntityBlockForm,
            EventPriority::High,
            true,
        );
    }
    context.register_event_handler::<BlockGrowEvent, _>(OnBlockGrow, EventPriority::High, true);
    context.register_event_handler::<BlockSpreadEvent, _>(OnBlockSpread, EventPriority::High, true);
    context.register_event_handler::<LeavesDecayEvent, _>(OnLeavesDecay, EventPriority::High, true);
    context.register_event_handler::<MoistureChangeEvent, _>(
        OnMoistureChange,
        EventPriority::High,
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use wg_core::protection::{ApplicableRegionSet, RegionResultSet};

    fn nature_allowed(regions: &dyn ApplicableRegionSet, flag: &Arc<dyn Flag>) -> bool {
        regions.test_state(None, std::slice::from_ref(flag))
    }
    use wg_core::protection::flags::value::{FlagValue, State};
    use wg_core::protection::regions::ProtectedRegion;
    use wg_core::util::vector::BlockVector3;

    #[test]
    fn autonomous_fire_uses_only_fire_spread_and_no_actor() {
        let region = ProtectedRegion::cuboid(
            "test",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        )
        .unwrap();
        region.set_flag(&builtin::BUILD, Some(FlagValue::State(State::Deny)));
        region.set_flag(&builtin::LAVA_FIRE, Some(FlagValue::State(State::Deny)));
        let regions = RegionResultSet::new(vec![region.clone()], None);
        assert!(nature_allowed(&regions, &builtin::FIRE_SPREAD));
        region.set_flag(&builtin::FIRE_SPREAD, Some(FlagValue::State(State::Deny)));
        assert!(!nature_allowed(&regions, &builtin::FIRE_SPREAD));
        region.set_flag(&builtin::FIRE_SPREAD, Some(FlagValue::State(State::Allow)));
        assert!(nature_allowed(&regions, &builtin::FIRE_SPREAD));
    }

    #[test]
    fn global_switches_refuse_before_regions_are_asked() {
        let mut config = WorldConfiguration::new("test", std::path::Path::new("."));
        config.use_regions = true;
        let flag = &builtin::LEAF_DECAY;
        assert!(autonomous_allowed(&config, false, flag, |_| true));
        assert!(!autonomous_allowed(&config, false, flag, |_| false));
        assert!(!autonomous_allowed(&config, true, flag, |_| panic!(
            "not asked"
        )));
        config.use_regions = false;
        assert!(autonomous_allowed(&config, false, flag, |_| panic!(
            "not asked"
        )));
    }

    #[test]
    fn formed_blocks_are_judged_from_what_they_replace() {
        assert_eq!(formed("minecraft:water", || false), Formed::Ice);
        assert_eq!(formed("water", || true), Formed::Unclassified);
        assert_eq!(
            formed("minecraft:air", || panic!("not asked")),
            Formed::Snow
        );
        assert_eq!(formed("snow", || panic!("not asked")), Formed::Snow);
        assert_eq!(formed("lava", || panic!("not asked")), Formed::LavaHarden);
        assert_eq!(
            formed("stone", || panic!("not asked")),
            Formed::Unclassified
        );
    }

    #[test]
    fn block_lists_match_with_or_without_a_namespace() {
        let list = vec![
            "minecraft:netherrack".to_string(),
            "Grass_Block".to_string(),
        ];
        assert!(listed(&list, "netherrack"));
        assert!(listed(&list, "minecraft:grass_block"));
        assert!(!listed(&list, "minecraft:stone"));
    }
}
