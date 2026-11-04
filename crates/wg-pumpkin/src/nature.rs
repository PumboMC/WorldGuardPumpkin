//! Nature events supported by the pinned host. Worldless events are only
//! evaluated when exactly one world is loaded. Unclassifiable events are left
//! untouched rather than combining unrelated flags.

use std::sync::Arc;

use pumpkin_plugin_api::Server;
use pumpkin_plugin_api::events::EventHandler;
use pumpkin_plugin_api::events::block::*;
use pumpkin_plugin_api::events_wit::*;
use wg_core::protection::ApplicableRegionSet;
use wg_core::protection::flags::Flag;
use wg_core::protection::flags::builtin;

use crate::events::Guard;

fn nature_allowed(regions: &dyn ApplicableRegionSet, flag: &Arc<dyn Flag>) -> bool {
    regions.test_state(None, std::slice::from_ref(flag))
}

/// A block-event handler that refuses when any of `flags` is denied.
///
/// `position` is the block Java consults, which is not always the only one on the record:
/// `block-spread` tests the block being spread *to* rather than the source it grows from, and
/// WorldGuard's fluid listener tests the source, not the destination; this host
/// does not expose a reliable source, so flow is deliberately not handled here.
macro_rules! block_guard {
    (
        $(#[$meta:meta])*
        $name:ident, $event:ty, $data:ty, $at:ident,
        position: $position:expr,
        world: |$guard:ident| $world:expr,
        flags: [$($flag:expr),+ $(,)?]
    ) => {
        $(#[$meta])*
        pub struct $name;

        impl EventHandler<$event> for $name {
            fn handle(&self, _server: Server, mut event: $data) -> $data {
                let platform = crate::platform();
                let $guard = Guard::new(&platform);
                // Borrowed, not moved: the record is rebuilt by writing cancelled back.
                let $at = &event;
                let position = $position;
                let Some(world) = $world else { return event; };
                let location = crate::events::block_location(
                    &world,
                    position.x,
                    position.y,
                    position.z,
                );
                let regions = $guard.regions(&location);
                if $( !nature_allowed(regions.as_ref(), &$flag) )||+ {
                    event.cancelled = true;
                }
                event
            }
        }
    };
}

// At the pinned host revision the sole form call site is basalt from lava.
block_guard!(
    OnBlockForm, BlockFormEvent, BlockFormEventData, e,
    position: e.block_pos,
    world: |g| g.default_world(),
    flags: [builtin::LAVA_HARDEN]
);

// The host fires this before replacing a burning block and respects cancellation.
block_guard!(
    OnBlockBurn, BlockBurnEvent, BlockBurnEventData, e,
    position: e.block_pos,
    world: |_g| Some(crate::player::world_resource_name(&e.target_world)),
    flags: [builtin::FIRE_SPREAD]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onBlockGrow`, which Java confines to crops. A tree
    /// growing is not a region flag.
    OnBlockGrow,
    BlockGrowEvent,
    BlockGrowEventData,
    e,
    position: e.block_pos,
    world: |_g| Some(crate::player::world_resource_name(&e.target_world)),
    flags: [builtin::CROP_GROWTH]
);

// At the pinned host revision the sole spread call site spreads fire.
block_guard!(
    OnBlockSpread, BlockSpreadEvent, BlockSpreadEventData, e,
    position: e.target_pos,
    world: |_g| Some(crate::player::world_resource_name(&e.target_world)),
    flags: [builtin::FIRE_SPREAD]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onLeavesDecay`.
    OnLeavesDecay,
    LeavesDecayEvent,
    LeavesDecayEventData,
    e,
    position: e.block_pos,
    world: |_g| Some(crate::player::world_resource_name(&e.target_world)),
    flags: [builtin::LEAF_DECAY]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onMoistureChange`, which covers farmland drying out.
    OnMoistureChange,
    MoistureChangeEvent,
    MoistureChangeEventData,
    e,
    position: e.block_pos,
    world: |_g| Some(crate::player::world_resource_name(&e.target_world)),
    flags: [builtin::MOISTURE_CHANGE]
);

#[cfg(test)]
mod tests {
    use super::*;
    use wg_core::protection::RegionResultSet;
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
}
