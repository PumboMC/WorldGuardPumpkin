//! Nature events supported by the pinned host. Unclassifiable events are left
//! untouched rather than combining unrelated flags.

use std::sync::Arc;

use pumpkin_plugin_api::Server;
use pumpkin_plugin_api::events::{
    BlockBurnEvent, BlockFormEvent, BlockGrowEvent, BlockSpreadEvent, EventHandler, EventRef,
    LeavesDecayEvent, MoistureChangeEvent,
};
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
        $name:ident, $event:ty, $at:ident,
        position: $position:expr,
        flags: [$($flag:expr),+ $(,)?]
    ) => {
        $(#[$meta])*
        pub struct $name;

        impl EventHandler<$event> for $name {
            async fn handle(&self, _server: Server, event: EventRef<'_, $event>) {
                let Ok(mut data) = event.get() else {
                    return;
                };
                if data.cancelled {
                    return;
                }
                let guard = Guard::new(&crate::platform());
                let $at = &data;
                let position = $position;
                let location = crate::events::block_location(
                    &crate::player::world_resource_name(&$at.target_world),
                    position.x,
                    position.y,
                    position.z,
                );
                let regions = guard.regions(&location);
                if $( !nature_allowed(regions.as_ref(), &$flag) )||+ {
                    data.cancelled = true;
                    let _ = event.set(data);
                }
            }
        }
    };
}

// At the pinned host revision the sole form call site is basalt from lava.
block_guard!(
    OnBlockForm, BlockFormEvent, e,
    position: e.block_pos,
    flags: [builtin::LAVA_HARDEN]
);

// The host fires this before replacing a burning block and respects cancellation.
block_guard!(
    OnBlockBurn, BlockBurnEvent, e,
    position: e.block_pos,
    flags: [builtin::FIRE_SPREAD]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onBlockGrow`, which Java confines to crops. A tree
    /// growing is not a region flag.
    OnBlockGrow,
    BlockGrowEvent,
    e,
    position: e.block_pos,
    flags: [builtin::CROP_GROWTH]
);

// At the pinned host revision the sole spread call site spreads fire.
block_guard!(
    OnBlockSpread, BlockSpreadEvent, e,
    position: e.target_pos,
    flags: [builtin::FIRE_SPREAD]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onLeavesDecay`.
    OnLeavesDecay,
    LeavesDecayEvent,
    e,
    position: e.block_pos,
    flags: [builtin::LEAF_DECAY]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onMoistureChange`, which covers farmland drying out.
    OnMoistureChange,
    MoistureChangeEvent,
    e,
    position: e.block_pos,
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
