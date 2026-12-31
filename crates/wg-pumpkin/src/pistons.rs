//! Piston protection, port of `EventAbstractionListener#onBlockPistonExtend` and
//! `#onBlockPistonRetract`.
//!
//! Java turns a piston move into a break of every moved block and a placement at every
//! destination, both caused by the piston block. `RegionFlagsListener` tests `pistons`
//! for each, and `RegionProtectionListener` tests `build` for a cause associated with the
//! regions the piston stands in, so a piston outside a region cannot move blocks inside
//! it. Any refused block cancels the whole move.
//!
//! The host reports pushed and destroyed blocks in one list, so each is checked at its
//! own position and one step along the move; Java skips the second check for destroyed
//! blocks.

use std::sync::Arc;

use pumpkin_plugin_api::common::BlockPos;
use pumpkin_plugin_api::events::{
    BlockPistonExtendEvent, BlockPistonRetractEvent, EventHandler, EventPriority, EventRef,
};
use pumpkin_plugin_api::{Context, Server};
use wg_core::protection::flags::{Flag, builtin};

use crate::events::{Guard, block_location};

/// The offset of one step in the host's `BlockDirection` debug spelling.
fn step(direction: &str) -> Option<(i32, i32, i32)> {
    Some(match direction {
        "Down" => (0, -1, 0),
        "Up" => (0, 1, 0),
        "North" => (0, 0, -1),
        "South" => (0, 0, 1),
        "West" => (-1, 0, 0),
        "East" => (1, 0, 0),
        _ => return None,
    })
}

fn offset(pos: BlockPos, (x, y, z): (i32, i32, i32)) -> BlockPos {
    BlockPos {
        x: pos.x + x,
        y: pos.y + y,
        z: pos.z + z,
    }
}

/// Whether every block may be broken where it is and placed one `step` further.
fn move_allowed(
    blocks: &[BlockPos],
    step: (i32, i32, i32),
    allowed: impl Fn(BlockPos, &Arc<dyn Flag>) -> bool,
) -> bool {
    blocks
        .iter()
        .all(|block| allowed(*block, &builtin::BLOCK_BREAK))
        && blocks
            .iter()
            .all(|block| allowed(offset(*block, step), &builtin::BLOCK_PLACE))
}

/// Whether the piston at `piston` may move `blocks` one `step`.
fn piston_may_move(
    world: &pumpkin_plugin_api::World,
    piston: BlockPos,
    blocks: &[BlockPos],
    step: (i32, i32, i32),
) -> bool {
    if blocks.is_empty() {
        return true;
    }
    let guard = Guard::new(&crate::platform());
    let world = crate::player::world_resource_name(world);
    if !guard.world_config(&world).use_regions {
        return true;
    }
    let cause = guard.overlap_at(&block_location(&world, piston.x, piston.y, piston.z));
    move_allowed(blocks, step, |pos, action| {
        let location = block_location(&world, pos.x, pos.y, pos.z);
        let set = guard.regions(&location);
        set.test_state(None, std::slice::from_ref(&*builtin::PISTONS))
            && wg_core::protection::managers::build_allowed(
                set.as_ref(),
                &cause,
                std::slice::from_ref(action),
            )
    })
}

struct OnPistonExtend;

impl EventHandler<BlockPistonExtendEvent> for OnPistonExtend {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockPistonExtendEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let Some(step) = step(&data.direction) else {
            return;
        };
        if !piston_may_move(&data.target_world, data.block_pos, &data.blocks, step) {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

struct OnPistonRetract;

impl EventHandler<BlockPistonRetractEvent> for OnPistonRetract {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockPistonRetractEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        // The direction is the piston's facing; pulled blocks move back towards it.
        let Some((x, y, z)) = step(&data.direction) else {
            return;
        };
        if !piston_may_move(
            &data.target_world,
            data.block_pos,
            &data.blocks,
            (-x, -y, -z),
        ) {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

pub fn register(context: &Context) {
    context.register_event_handler::<BlockPistonExtendEvent, _>(
        OnPistonExtend,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<BlockPistonRetractEvent, _>(
        OnPistonRetract,
        EventPriority::High,
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos { x, y, z }
    }

    #[test]
    fn every_host_direction_has_a_step() {
        for name in ["Down", "Up", "North", "South", "West", "East"] {
            assert!(step(name).is_some(), "{name}");
        }
        assert_eq!(step("East"), Some((1, 0, 0)));
        assert_eq!(step("east"), None);
    }

    #[test]
    fn a_refused_destination_or_source_blocks_the_whole_move() {
        let blocks = [pos(0, 0, 0), pos(1, 0, 0)];
        // The protected column is x = 2: only the destination of the second block.
        let protected = |pos: BlockPos, _: &Arc<dyn Flag>| pos.x != 2;
        assert!(!move_allowed(&blocks, (1, 0, 0), protected));
        // Moving the other way never reaches it.
        assert!(move_allowed(&blocks, (-1, 0, 0), protected));
        // A refused break is enough on its own.
        let no_break = |_: BlockPos, flag: &Arc<dyn Flag>| flag.name() != "block-break";
        assert!(!move_allowed(&blocks, (0, 1, 0), no_break));
    }
}
