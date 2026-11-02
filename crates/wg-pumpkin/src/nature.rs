//! Nature events supported by the pinned host. Worldless events are only
//! evaluated when exactly one world is loaded. Unclassifiable events are left
//! untouched rather than combining unrelated flags.

use std::sync::Arc;

use pumpkin_plugin_api::Server;
use pumpkin_plugin_api::events::EventHandler;
use pumpkin_plugin_api::events::block::*;
use pumpkin_plugin_api::events_wit::*;
use wg_core::protection::flags::Flag;
use wg_core::protection::flags::builtin;

use crate::events::Guard;

/// A block-event handler that refuses when any of `flags` is denied.
///
/// `position` is the block Java consults, which is not always the only one on the record:
/// `block-spread` tests the block being spread *to* rather than the source it grows from, and
/// `block-from-to` tests the destination rather than the origin. Naming it at the call site is
/// what keeps that visible — getting it backwards silently guards the wrong block.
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
                let flags: Vec<Arc<dyn Flag>> = vec![$($flag.clone()),+];

                if !$guard.regions(&location).test_state(None, &flags) {
                    event.cancelled = true;
                }
                event
            }
        }
    };
}

// The pinned payloads omit world and cause. Flow cannot distinguish water from
// lava, and ignite cannot distinguish fire, lava, lightning or a fireball.
// Fade has no host call sites. Do not fabricate a classification.
macro_rules! unclassified {
    ($name:ident, $event:ty, $data:ty) => {
        pub struct $name;
        impl EventHandler<$event> for $name {
            fn handle(&self, _server: Server, event: $data) -> $data {
                event
            }
        }
    };
}
unclassified!(OnBlockIgnite, BlockIgniteEvent, BlockIgniteEventData);
unclassified!(OnBlockFromToFlow, BlockFromToEvent, BlockFromToEventData);
unclassified!(OnBlockFade, BlockFadeEvent, BlockFadeEventData);

// At the pinned host revision the sole form call site is basalt from lava.
block_guard!(
    OnBlockForm, BlockFormEvent, BlockFormEventData, e,
    position: e.block_pos,
    world: |g| g.default_world(),
    flags: [builtin::LAVA_HARDEN]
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
