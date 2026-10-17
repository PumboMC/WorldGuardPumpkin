//! The block-growth and weather listeners: twenty region flags, one event each.
//!
//! Ports of `WorldGuardBlockListener` in WorldGuard 7.0.20. Each of Java's handlers is a
//! two-line predicate over a block position, so they are written here as one macro rather
//! than twenty near-identical structs. The macro's job is to make the table auditable: every
//! arm names exactly one event and the flags that event consults, so nothing can end up
//! checked somewhere other than where Java checks it.
//!
//! | event | flags |
//! |---|---|
//! | `block-ignite` | `fire-spread`, `ghast-fireball`, `lava-fire`, `lightning` |
//! | `block-burn` | `fire-spread` |
//! | `block-from-to` | `water-flow`, `lava-flow` |
//! | `block-form` | `ice-form`, `snow-fall`, `lava-harden`, `copper-fade` |
//! | `block-fade` | `snow-melt`, `ice-melt`, `fristed-ice-melt`, `soil-dry`, `coral-fade` |
//! | `block-grow` | `crop-growth` |
//! | `block-spread` | `grass-spread`, `mycelium-spread`, `vine-growth`, `rock-growth`, `mushrooms`, `sculk-growth` |
//! | `leaves-decay` | `leaf-decay` |
//! | `moisture-change` | `moisture-change` |
//!
//! ## No player, so no subject
//!
//! None of these events carries a player. Java passes `null` as the region associable, so a
//! `deny` applies whoever triggered it — a bone-meal fertiliser cannot grow wheat in a
//! `crop-growth deny` region, and neither can a player's hoe. These handlers therefore call
//! `test_state` with no subject rather than `Guard::allows`, which is the player-carrying
//! variant and would consult `build` as well.
//!
//! ## What these cannot tell apart
//!
//! `block-form` fires for ice forming, snow falling, lava hardening *and* copper weathering,
//! with no cause on the record. Java has the same information and the same consequence: it
//! tests all four flags against one event, so a region that denies `ice-form` but allows
//! `lava-harden` stops lava hardening too. Reproduced rather than guessed at, because
//! operators' `regions.yml` files are written against it.
//!
//! ## The world on four of the events
//!
//! `block-ignite`, `block-from-to`, `block-form` and `block-fade` carry no world at all — only
//! a block position. [`Guard::default_world`] stands in for it, the same choice the explosion
//! listeners in [`crate::events`] already make. On a single-world server that is exactly
//! right; on a multi-world one it consults the primary world, so a region in a second world
//! would not be seen. The five events that *do* carry `target-world` use it, which is where
//! the limitation is avoidable.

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
                let world = $world;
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

block_guard!(
    /// Port of `WorldGuardBlockListener#onBlockIgnite`.
    ///
    /// Java tests four flags because the event names no cause: fire spreading, a ghast
    /// fireball, lava and lightning all ignite through this one event, and only the flags
    /// tell them apart.
    OnBlockIgnite,
    BlockIgniteEvent,
    BlockIgniteEventData,
    e,
    position: e.block_pos,
    world: |g| g.default_world(),
    flags: [
        builtin::FIRE_SPREAD,
        builtin::GHAST_FIREBALL,
        builtin::LAVA_FIRE,
        builtin::LIGHTNING
    ]
);

// `OnBlockBurn` is gone, and that is the release API's doing rather than a choice.
//
// Java guards fire with its own `onBlockBurn` listener. The release WIT's
// `block-burn-event-data` is `{igniting-block, block, cancelled}` - no position and
// no world - so there is nothing to test a region against; master widened it to
// carry `block-pos` and `target-world`, which is why this compiled there before.
//
// `block-spread-event-data` carries `source-pos`, `target-pos` and `target-world` on
// both lines, and the host fires it for fire: `block/blocks/fire/fire.rs` builds
// `BlockSpreadEvent::new(*pos, offset_pos, world, new_state_id)` on the spread branch
// and skips the `set_block_state` when the event is cancelled. So `FIRE_SPREAD` is
// tested by the `OnBlockSpread` handler further down, against the destination, which
// is the block that was about to catch.
//
// The cost: one event with no cause means one flag set, so a region denying
// `grass-spread` now also stops fire, and one denying `fire-spread` also stops vines.
// It fails closed - a protected region can never be burned through - but it cannot be
// told apart without checking `new-state-id` against fire first, which `block_guard!`
// has no way to express.

block_guard!(
    /// Port of `WorldGuardBlockListener#onBlockFromTo`, for the **destination**.
    ///
    /// Java's predicate is on the target block, because that is the one that becomes
    /// something else. Checking the source would guard the wrong block entirely.
    OnBlockFromToFlow,
    BlockFromToEvent,
    BlockFromToEventData,
    e,
    position: e.to_pos,
    world: |g| g.default_world(),
    flags: [builtin::WATER_FLOW, builtin::LAVA_FLOW]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onBlockForm`.
    ///
    /// One event covers ice forming, snow falling, lava hardening and copper fading, and the
    /// record names none of them — see the module docs.
    OnBlockForm,
    BlockFormEvent,
    BlockFormEventData,
    e,
    position: e.block_pos,
    world: |g| g.default_world(),
    flags: [
        builtin::ICE_FORM,
        builtin::SNOW_FALL,
        builtin::LAVA_HARDEN,
        builtin::COPPER_FADE
    ]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onBlockFade`.
    OnBlockFade,
    BlockFadeEvent,
    BlockFadeEventData,
    e,
    position: e.block_pos,
    world: |g| g.default_world(),
    flags: [
        builtin::SNOW_MELT,
        builtin::ICE_MELT,
        builtin::FROSTED_ICE_MELT,
        builtin::SOIL_DRY,
        builtin::CORAL_FADE
    ]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onBlockGrow`, which Java confines to crops. A tree
    /// growing is not a region flag.
    OnBlockGrow,
    BlockGrowEvent,
    BlockGrowEventData,
    e,
    position: e.block_pos,
    world: |_g| crate::player::world_resource_name(&e.target_world),
    flags: [builtin::CROP_GROWTH]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onBlockSpread`, for the **destination**.
    ///
    /// Six flags against one event with no cause, so a region that denies `grass-spread`
    /// stops vines and mushrooms as well. See the module docs.
    OnBlockSpread,
    BlockSpreadEvent,
    BlockSpreadEventData,
    e,
    position: e.target_pos,
    world: |_g| crate::player::world_resource_name(&e.target_world),
    flags: [
        builtin::GRASS_SPREAD,
        builtin::MYCELIUM_SPREAD,
        builtin::VINE_GROWTH,
        builtin::ROCK_GROWTH,
        builtin::MUSHROOMS,
        builtin::SCULK_GROWTH,
        // `FIRE_SPREAD` lives here rather than on its own listener, and that is
        // forced by the release API rather than chosen. Java separates
        // `onBlockBurn` from `onBlockSpread`; on the release WIT
        // `block-burn-event-data` is `{igniting-block, block, cancelled}` - no
        // position, no world - so a region plugin cannot tell where the fire is and
        // cannot guard it. (Master widened it to carry `block-pos` and
        // `target-world`, which is why this compiled against master before.)
        //
        // `block-spread-event-data` carries `source-pos`, `target-pos` and
        // `target-world` on both lines, and the host fires it for fire:
        // `block/blocks/fire/fire.rs` builds
        // `BlockSpreadEvent::new(*pos, offset_pos, world, new_state_id)` on the
        // spread branch and skips the `set_block_state` when it is cancelled. So
        // fire is guarded here and cancelling does stop it.
        //
        // The cost is real and worth stating: one event with no cause means one
        // region flag set. A region denying `grass-spread` now also stops fire, and
        // one denying `fire-spread` also stops vines. It fails closed - regions
        // block more, never less - so a protected region cannot be burned through.
        // Distinguishing them would need the `new-state-id` checked against fire
        // before the flags are tested, which this macro has no way to express.
        builtin::FIRE_SPREAD
    ]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onLeavesDecay`.
    OnLeavesDecay,
    LeavesDecayEvent,
    LeavesDecayEventData,
    e,
    position: e.block_pos,
    world: |_g| crate::player::world_resource_name(&e.target_world),
    flags: [builtin::LEAF_DECAY]
);

block_guard!(
    /// Port of `WorldGuardBlockListener#onMoistureChange`, which covers farmland drying out.
    OnMoistureChange,
    MoistureChangeEvent,
    MoistureChangeEventData,
    e,
    position: e.block_pos,
    world: |_g| crate::player::world_resource_name(&e.target_world),
    flags: [builtin::MOISTURE_CHANGE]
);
