//! Explosion protection.
//!
//! Java splits one explosion across four listeners, and the order is observable:
//!
//! 1. `RegionFlagsListener#onBreakBlock` (LOW) drops blocks in regions denying the
//!    source's flag (`creeper-explosion`, `enderdragon-block-damage`, end crystals'
//!    `other-explosion`), cancelling the whole explosion when
//!    `regions.explosion-flags-block-entity-damage` is set.
//! 2. `RegionProtectionListener#onBreakBlock` (NORMAL) drops blocks the cause may not
//!    build on. A non-player cause is associated with the regions at its own location,
//!    so an explosion outside a region does not damage the region.
//! 3. `WorldGuardEntityListener#onEntityExplode` (HIGH) applies the global
//!    configuration switches and the fireball, wither and other-explosion flags.
//!
//! Wind charges trigger blocks rather than destroying them, which Java models as a
//! block *use* with the charge's flag added.
//!
//! Creeper blasts can use the mob's player target. The host does not expose the TNT igniter.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use pumpkin_plugin_api::events::{
    BlockExplodeEvent, EntityExplodeEvent, EventHandler, EventPriority, EventRef,
};
use pumpkin_plugin_api::{Context, EntityType, Server};
use wg_core::config::WorldConfiguration;
use wg_core::protection::association::{RegionAssociable, subject};
use wg_core::protection::flags::{Flag, builtin};
use wg_core::util::locations::Location;

use crate::events::{Guard, block_location};
use crate::player::PumpkinPlayer;

/// What exploded, in the categories Java's listeners distinguish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Creeper,
    Tnt,
    Fireball,
    WitherSkull,
    WindCharge,
    BreezeWindCharge,
    Wither,
    EnderDragon,
    EndCrystal,
    /// An entity Java has no branch for.
    Other,
    /// No entity: beds, respawn anchors and plugin explosions.
    Block,
}

impl Source {
    pub(crate) fn of(entity: Option<EntityType>) -> Self {
        match entity {
            Some(EntityType::Creeper) => Self::Creeper,
            Some(EntityType::Tnt | EntityType::TntMinecart | EntityType::SulfurCube) => Self::Tnt,
            Some(EntityType::Fireball | EntityType::SmallFireball | EntityType::DragonFireball) => {
                Self::Fireball
            }
            Some(EntityType::WitherSkull) => Self::WitherSkull,
            Some(EntityType::WindCharge) => Self::WindCharge,
            Some(EntityType::BreezeWindCharge) => Self::BreezeWindCharge,
            Some(EntityType::Wither) => Self::Wither,
            Some(EntityType::EnderDragon) => Self::EnderDragon,
            Some(EntityType::EndCrystal) => Self::EndCrystal,
            _ => Self::Other,
        }
    }

    /// `Entities#getExplosionFlag`.
    pub(crate) fn explosion_flag(self) -> &'static Arc<dyn Flag> {
        match self {
            Self::BreezeWindCharge => &builtin::BREEZE_WIND_CHARGE,
            Self::WindCharge => &builtin::WIND_CHARGE_BURST,
            Self::Fireball | Self::WitherSkull => &builtin::GHAST_FIREBALL,
            Self::Wither => &builtin::WITHER_DAMAGE,
            Self::Creeper => &builtin::CREEPER_EXPLOSION,
            Self::Tnt => &builtin::TNT,
            Self::EnderDragon => &builtin::ENDERDRAGON_BLOCK_DAMAGE,
            Self::EndCrystal | Self::Other | Self::Block => &builtin::OTHER_EXPLOSION,
        }
    }

    /// Wind charges trigger the blocks they reach instead of breaking them.
    fn triggers_blocks(self) -> bool {
        matches!(self, Self::WindCharge | Self::BreezeWindCharge)
    }
}

/// The region questions an explosion asks about each affected block, by index.
pub(crate) trait ExplosionQuery {
    /// `testState(target, null, flag)`.
    fn state(&self, block: usize, flag: &Arc<dyn Flag>) -> bool;
    /// `testBuild(target, cause, flags)`.
    fn build(&self, block: usize, flags: &[Arc<dyn Flag>]) -> bool;
    /// The flags `RegionProtectionListener#onUseBlock` checks for this block.
    fn use_flags(&self, block: usize) -> Vec<Arc<dyn Flag>>;
}

/// What is left of the explosion.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Decision {
    pub cancelled: bool,
    /// Indices of the affected blocks that may still be destroyed or triggered.
    pub kept: Vec<usize>,
}

/// Java's `AbstractDelegateEvent#filter`.
fn filter(decision: &mut Decision, test: impl Fn(usize) -> bool, cancel_on_false: bool) {
    if cancel_on_false {
        if decision.kept.iter().any(|block| !test(*block)) {
            decision.kept.clear();
            decision.cancelled = true;
        }
    } else {
        decision.kept.retain(|block| test(*block));
    }
}

pub(crate) fn decide(
    source: Source,
    config: &WorldConfiguration,
    blocks: usize,
    query: &dyn ExplosionQuery,
) -> Decision {
    let mut decision = Decision {
        cancelled: false,
        kept: (0..blocks).collect(),
    };
    let efc = config.explosion_flag_cancellation;

    if config.use_regions {
        if source.triggers_blocks() {
            filter(
                &mut decision,
                |block| {
                    let mut flags = query.use_flags(block);
                    flags.push(source.explosion_flag().clone());
                    query.build(block, &flags)
                },
                false,
            );
        } else {
            let flag = match source {
                Source::Creeper => Some(&builtin::CREEPER_EXPLOSION),
                Source::EnderDragon => Some(&builtin::ENDERDRAGON_BLOCK_DAMAGE),
                Source::EndCrystal => Some(&builtin::OTHER_EXPLOSION),
                _ => None,
            };
            if let Some(flag) = flag {
                filter(&mut decision, |block| query.state(block, flag), efc);
            }
            if !decision.cancelled {
                let flags: Vec<Arc<dyn Flag>> = match source {
                    Source::Tnt => vec![builtin::BLOCK_BREAK.clone(), builtin::TNT.clone()],
                    Source::Block => vec![
                        builtin::BLOCK_BREAK.clone(),
                        builtin::OTHER_EXPLOSION.clone(),
                    ],
                    _ => vec![builtin::BLOCK_BREAK.clone()],
                };
                filter(&mut decision, |block| query.build(block, &flags), false);
            }
        }
        if decision.cancelled {
            return decision;
        }
    }

    let cancel = |mut decision: Decision| {
        decision.cancelled = true;
        decision.kept.clear();
        decision
    };
    let clear = |mut decision: Decision| {
        decision.kept.clear();
        decision
    };
    // Port of the per-entity branches of `WorldGuardEntityListener#onEntityExplode`, and
    // of `WorldGuardBlockListener#onBlockExplode` for a source-less explosion.
    let region_flag_clears = |decision: &Decision, flag: &Arc<dyn Flag>| {
        config.use_regions && decision.kept.iter().any(|block| !query.state(*block, flag))
    };
    match source {
        Source::Creeper => {
            if config.block_creeper_explosions {
                return cancel(decision);
            }
            if config.block_creeper_block_damage {
                return clear(decision);
            }
        }
        Source::EnderDragon => {
            if config.block_enderdragon_block_damage {
                return clear(decision);
            }
        }
        Source::Tnt => {
            if config.block_tnt_explosions {
                return cancel(decision);
            }
            if config.block_tnt_block_damage {
                return clear(decision);
            }
        }
        Source::Fireball | Source::WitherSkull | Source::WindCharge | Source::BreezeWindCharge => {
            match source {
                Source::WitherSkull => {
                    if config.block_wither_skull_explosions {
                        return cancel(decision);
                    }
                    if config.block_wither_skull_block_damage {
                        return clear(decision);
                    }
                }
                Source::WindCharge | Source::BreezeWindCharge => {
                    if config.block_wind_charge_explosions {
                        return cancel(decision);
                    }
                }
                _ => {
                    if config.block_fireball_explosions {
                        return cancel(decision);
                    }
                    if config.block_fireball_block_damage {
                        return clear(decision);
                    }
                }
            }
            if source != Source::WindCharge
                && region_flag_clears(&decision, source.explosion_flag())
            {
                return if efc {
                    cancel(decision)
                } else {
                    clear(decision)
                };
            }
        }
        Source::Wither => {
            if config.block_wither_explosions {
                return cancel(decision);
            }
            if config.block_wither_block_damage {
                return clear(decision);
            }
            if region_flag_clears(&decision, source.explosion_flag()) {
                return cancel(decision);
            }
        }
        Source::EndCrystal | Source::Other => {
            if config.block_other_explosions {
                return cancel(decision);
            }
            if region_flag_clears(&decision, &builtin::OTHER_EXPLOSION) {
                return if efc {
                    cancel(decision)
                } else {
                    clear(decision)
                };
            }
        }
        Source::Block => {
            if config.block_other_explosions {
                return cancel(decision);
            }
        }
    }
    decision
}

/// Answers [`ExplosionQuery`] against the live world, resolving each block's
/// applicable regions at most once across state, build, and bypass passes.
struct WorldQuery<'a> {
    guard: &'a Guard,
    world: &'a pumpkin_plugin_api::World,
    world_name: &'a str,
    blocks: &'a [pumpkin_plugin_api::common::BlockPos],
    cause: &'a dyn RegionAssociable,
    bypass_build: bool,
    regions_cache: RefCell<Vec<Option<Box<dyn wg_core::protection::ApplicableRegionSet>>>>,
}

impl WorldQuery<'_> {
    fn location(&self, block: usize) -> Location {
        let pos = self.blocks[block];
        block_location(self.world_name, pos.x, pos.y, pos.z)
    }

    fn with_regions<R>(
        &self,
        block: usize,
        f: impl FnOnce(&dyn wg_core::protection::ApplicableRegionSet) -> R,
    ) -> R {
        let mut cache = self.regions_cache.borrow_mut();
        let entry = &mut cache[block];
        let set = entry.get_or_insert_with(|| self.guard.regions(&self.location(block)));
        f(set.as_ref())
    }
}

impl ExplosionQuery for WorldQuery<'_> {
    fn state(&self, block: usize, flag: &Arc<dyn Flag>) -> bool {
        self.with_regions(block, |set| {
            set.test_state(None, std::slice::from_ref(flag))
        })
    }

    fn build(&self, block: usize, flags: &[Arc<dyn Flag>]) -> bool {
        self.bypass_build
            || self.with_regions(block, |set| {
                wg_core::protection::managers::build_allowed(set, self.cause, flags)
            })
    }

    fn use_flags(&self, block: usize) -> Vec<Arc<dyn Flag>> {
        let name = self.world.get_block(self.blocks[block]).name;
        crate::events::interaction_flags(
            &pumpkin_plugin_api::events_wit::InteractAction::RightClickBlock,
            &name,
        )
        .unwrap_or_else(|| vec![builtin::INTERACT.clone()])
    }
}

/// Run [`decide`] for an explosion caused at `origin`, returning the new block list or
/// `None` when the explosion is cancelled.
async fn protect(
    source: Source,
    world: &pumpkin_plugin_api::World,
    origin: &Location,
    blocks: &[pumpkin_plugin_api::common::BlockPos],
    player: Option<&PumpkinPlayer>,
) -> Option<Vec<pumpkin_plugin_api::common::BlockPos>> {
    let guard = Guard::new(&crate::platform());
    let config = guard.world_config(&origin.extent);
    let overlap = guard.overlap_at(origin);
    let player_subject = player.map(|player| subject(player));
    let cause: &dyn RegionAssociable = match &player_subject {
        Some(player) => player,
        None => &overlap,
    };
    let mut query = WorldQuery {
        guard: &guard,
        world,
        world_name: &origin.extent,
        blocks,
        cause,
        bypass_build: false,
        regions_cache: RefCell::new((0..blocks.len()).map(|_| None).collect()),
    };
    let mut decision = decide(source, &config, blocks.len(), &query);
    if let Some(player) = player
        && !decision.cancelled
        && decision.kept.len() != blocks.len()
        && guard.has_bypass_in(player, &origin.extent).await
    {
        query.bypass_build = true;
        decision = decide(source, &config, blocks.len(), &query);
    }
    (!decision.cancelled).then(|| decision.kept.iter().map(|i| blocks[*i]).collect())
}

/// The mob is still present when the host reports its explosion or damages a victim.
pub(crate) fn creeper_target(
    server: &Server,
    creeper: &pumpkin_plugin_api::world::Entity,
) -> Option<PumpkinPlayer> {
    let target = creeper.as_mob()?.get_target()?;
    let handle = server.get_player_by_uuid(target.get_uuid())?;
    Some(PumpkinPlayer::new(handle, crate::platform().server()))
}

/// Bounded FIFO set of primed TNT entity ids with O(1) lookup, removal, and
/// eviction. Generation tags prevent stale queue entries from evicting a reused
/// entity id.
#[derive(Default)]
struct SpawnedTnt {
    order: VecDeque<(i32, u64)>,
    live: HashMap<i32, u64>,
    next_gen: u64,
}

impl SpawnedTnt {
    fn remember(&mut self, id: i32) {
        let generation = self.next_gen;
        self.next_gen = self.next_gen.wrapping_add(1);
        self.live.insert(id, generation);
        self.order.push_back((id, generation));
        while self.order.len() > SPAWNED_TNT_LIMIT {
            if let Some((old_id, old_gen)) = self.order.pop_front()
                && self.live.get(&old_id) == Some(&old_gen)
            {
                self.live.remove(&old_id);
            }
        }
    }

    fn take(&mut self, id: i32) -> bool {
        self.live.remove(&id).is_some()
    }
}

/// TNT removes itself before the explosion callback. Keep the runtime IDs supplied
/// by the spawn callback, which includes TNT primed from blocks and summoned TNT.
static SPAWNED_TNT: std::sync::Mutex<Option<SpawnedTnt>> = std::sync::Mutex::new(None);

/// How many primed TNT entities are remembered; older ones were unloaded or removed.
const SPAWNED_TNT_LIMIT: usize = 4096;

pub(crate) fn remember_spawned_tnt(entity_type: &str, id: i32) {
    // World::spawn_entity serializes the numeric registry ID in Pumpkin 6f6321a.
    const TNT_TYPE_ID: &str = "138";
    if entity_type != TNT_TYPE_ID {
        return;
    }
    let mut primed = SPAWNED_TNT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    primed.get_or_insert_with(SpawnedTnt::default).remember(id);
}

fn take_spawned_tnt(id: i32) -> bool {
    let mut primed = SPAWNED_TNT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    primed.as_mut().is_some_and(|table| table.take(id))
}

struct OnEntityExplode;

impl EventHandler<EntityExplodeEvent> for OnEntityExplode {
    async fn handle(&self, server: Server, event: EventRef<'_, EntityExplodeEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        let entity = data.target_world.get_entity_by_id(data.entity_id);
        let source = match &entity {
            Some(entity) => Source::of(Some(entity.get_type())),
            None if take_spawned_tnt(data.entity_id) => Source::Tnt,
            None => Source::Other,
        };
        if data.cancelled {
            return;
        }
        let player = entity
            .as_ref()
            .filter(|_| source == Source::Creeper)
            .and_then(|creeper| creeper_target(&server, creeper));
        let (x, y, z) = entity
            .as_ref()
            .map_or(data.position, |entity| entity.get_position());
        let origin = Location::new(
            crate::player::world_resource_name(&data.target_world),
            x,
            y,
            z,
        );
        match protect(
            source,
            &data.target_world,
            &origin,
            &data.affected_blocks,
            player.as_ref(),
        )
        .await
        {
            None => data.cancelled = true,
            Some(kept) if kept.len() != data.affected_blocks.len() => data.affected_blocks = kept,
            Some(_) => return,
        }
        let _ = event.set(data);
    }
}

struct OnBlockExplode;

impl EventHandler<BlockExplodeEvent> for OnBlockExplode {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockExplodeEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let origin = block_location(
            &crate::player::world_resource_name(&data.target_world),
            data.block_pos.x,
            data.block_pos.y,
            data.block_pos.z,
        );
        match protect(
            Source::Block,
            &data.target_world,
            &origin,
            &data.affected_blocks,
            None,
        )
        .await
        {
            None => data.cancelled = true,
            Some(kept) if kept.len() != data.affected_blocks.len() => data.affected_blocks = kept,
            Some(_) => return,
        }
        let _ = event.set(data);
    }
}

pub fn register(context: &Context) {
    context.register_event_handler::<EntityExplodeEvent, _>(
        OnEntityExplode,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<BlockExplodeEvent, _>(
        OnBlockExplode,
        EventPriority::High,
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Blocks 0..n, each with a set of denied flags and whether the cause may build there.
    #[derive(Default)]
    struct Fake {
        denied: HashMap<usize, Vec<&'static str>>,
        no_build: Vec<usize>,
    }

    impl ExplosionQuery for Fake {
        fn state(&self, block: usize, flag: &Arc<dyn Flag>) -> bool {
            !self
                .denied
                .get(&block)
                .is_some_and(|flags| flags.contains(&flag.name()))
        }

        fn build(&self, block: usize, flags: &[Arc<dyn Flag>]) -> bool {
            !self.no_build.contains(&block) && flags.iter().all(|flag| self.state(block, flag))
        }

        fn use_flags(&self, _block: usize) -> Vec<Arc<dyn Flag>> {
            vec![builtin::INTERACT.clone()]
        }
    }

    fn config() -> WorldConfiguration {
        let mut config = WorldConfiguration::new("test", std::path::Path::new("."));
        config.use_regions = true;
        config.explosion_flag_cancellation = true;
        config
    }

    #[test]
    fn creeper_flag_cancels_whole_explosion_only_with_flag_cancellation() {
        let fake = Fake {
            denied: HashMap::from([(1, vec!["creeper-explosion"])]),
            ..Fake::default()
        };
        let mut config = config();
        assert_eq!(
            decide(Source::Creeper, &config, 3, &fake),
            Decision {
                cancelled: true,
                kept: vec![]
            }
        );
        config.explosion_flag_cancellation = false;
        assert_eq!(
            decide(Source::Creeper, &config, 3, &fake),
            Decision {
                cancelled: false,
                kept: vec![0, 2]
            }
        );
    }

    #[test]
    fn blocks_the_cause_may_not_build_on_are_spared_without_cancelling() {
        let fake = Fake {
            no_build: vec![0],
            ..Fake::default()
        };
        for source in [Source::Creeper, Source::Tnt, Source::Other, Source::Block] {
            assert_eq!(
                decide(source, &config(), 2, &fake),
                Decision {
                    cancelled: false,
                    kept: vec![1]
                },
                "{source:?}"
            );
        }
    }

    #[test]
    fn tnt_flag_spares_only_blocks_in_denying_regions() {
        let fake = Fake {
            denied: HashMap::from([(0, vec!["tnt"])]),
            ..Fake::default()
        };
        assert_eq!(decide(Source::Tnt, &config(), 2, &fake).kept, vec![1]);
        // A creeper does not consult `tnt`.
        assert_eq!(
            decide(Source::Creeper, &config(), 2, &fake).kept,
            vec![0, 1]
        );
    }

    #[test]
    fn fireball_and_other_flags_clear_everything_when_any_block_is_denied() {
        let fake = Fake {
            denied: HashMap::from([(2, vec!["ghast-fireball", "other-explosion"])]),
            ..Fake::default()
        };
        let mut config = config();
        for source in [Source::Fireball, Source::WitherSkull, Source::Other] {
            assert!(decide(source, &config, 3, &fake).cancelled, "{source:?}");
        }
        config.explosion_flag_cancellation = false;
        assert_eq!(
            decide(Source::Fireball, &config, 3, &fake),
            Decision {
                cancelled: false,
                kept: vec![]
            }
        );
        // Bed and anchor explosions only consult `other-explosion` through the build test.
        assert_eq!(decide(Source::Block, &config, 3, &fake).kept, vec![0, 1]);
    }

    #[test]
    fn wither_flag_always_cancels() {
        let fake = Fake {
            denied: HashMap::from([(0, vec!["wither-damage"])]),
            ..Fake::default()
        };
        let mut config = config();
        config.explosion_flag_cancellation = false;
        let wither = Source::of(Some(EntityType::Wither));
        assert!(decide(wither, &config, 1, &fake).cancelled);
        assert!(!decide(Source::of(Some(EntityType::WitherSkull)), &config, 1, &fake).cancelled);
    }

    #[test]
    fn wind_charges_test_use_with_their_own_flag() {
        let fake = Fake {
            denied: HashMap::from([(0, vec!["wind-charge-burst"]), (1, vec!["interact"])]),
            ..Fake::default()
        };
        assert_eq!(
            decide(Source::WindCharge, &config(), 3, &fake),
            Decision {
                cancelled: false,
                kept: vec![2]
            }
        );
        let breeze = Fake {
            denied: HashMap::from([(0, vec!["breeze-charge-explosion"])]),
            ..Fake::default()
        };
        // The breeze flag is also tested in the entity listener, which cancels.
        assert_eq!(
            decide(Source::BreezeWindCharge, &config(), 2, &breeze).kept,
            vec![1]
        );
    }

    #[test]
    fn global_switches_apply_without_region_support() {
        let fake = Fake::default();
        let mut config = config();
        config.use_regions = false;
        config.block_tnt_block_damage = true;
        assert_eq!(
            decide(Source::Tnt, &config, 2, &fake),
            Decision {
                cancelled: false,
                kept: vec![]
            }
        );
        config.block_creeper_explosions = true;
        assert!(decide(Source::Creeper, &config, 2, &fake).cancelled);
        config.block_other_explosions = true;
        assert!(decide(Source::Block, &config, 2, &fake).cancelled);
        assert!(decide(Source::EndCrystal, &config, 2, &fake).cancelled);
    }

    #[test]
    fn a_cause_outside_a_region_may_not_break_inside_it() {
        use wg_core::protection::RegionResultSet;
        use wg_core::protection::association::RegionOverlapAssociation;
        use wg_core::protection::managers::build_allowed;
        use wg_core::protection::regions::ProtectedRegion;
        use wg_core::util::vector::BlockVector3;

        let home = ProtectedRegion::cuboid(
            "home",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        )
        .unwrap();
        let target = RegionResultSet::new(vec![home.clone()], None);
        let flags = [builtin::BLOCK_BREAK.clone()];
        let outside = RegionOverlapAssociation::new(Vec::new(), false);
        let inside = RegionOverlapAssociation::new(vec![home.clone()], false);
        assert!(!build_allowed(&target, &outside, &flags));
        assert!(build_allowed(&target, &inside, &flags));
        // Wilderness, with no region at the target, stays breakable.
        let wilderness = RegionResultSet::new(Vec::new(), None);
        assert!(build_allowed(&wilderness, &outside, &flags));
    }

    #[test]
    fn primed_tnt_is_recognised_once() {
        remember_spawned_tnt("138", -42);
        remember_spawned_tnt("80", -43);
        assert!(take_spawned_tnt(-42));
        assert!(!take_spawned_tnt(-42));
        assert!(!take_spawned_tnt(-43));
    }

    #[test]
    fn sources_are_classified_like_bukkit_entity_classes() {
        assert_eq!(Source::of(Some(EntityType::TntMinecart)), Source::Tnt);
        assert_eq!(Source::of(Some(EntityType::SulfurCube)), Source::Tnt);
        assert_eq!(
            Source::of(Some(EntityType::DragonFireball)),
            Source::Fireball
        );
        assert_eq!(Source::of(Some(EntityType::Zombie)), Source::Other);
        assert_eq!(Source::of(None), Source::Other);
        assert_eq!(
            Source::WitherSkull.explosion_flag().name(),
            "ghast-fireball"
        );
    }

    #[test]
    fn spawned_tnt_evicts_oldest_and_handles_reused_ids() {
        let mut table = SpawnedTnt::default();
        table.remember(10);
        assert!(table.take(10));
        // Re-inserting an ID whose stale entry is still queued must not be evicted
        // when the stale entry ages out.
        table.remember(10);
        for id in 100..(100 + SPAWNED_TNT_LIMIT as i32) {
            table.remember(id);
        }
        // The second insertion of 10 was pushed before the 4096 new IDs, so it
        // should be evicted cleanly.
        assert!(!table.take(10));

        // Now insert a fresh ID, take it, re-insert it, and push SPAWNED_TNT_LIMIT - 1
        // others so the stale entry is popped while the live entry is still within limit.
        let mut table = SpawnedTnt::default();
        table.remember(7);
        assert!(table.take(7));
        table.remember(7);
        for id in 1..(SPAWNED_TNT_LIMIT as i32) {
            table.remember(id);
        }
        assert!(table.take(7));
        assert!(!table.take(7));
        assert!(table.live.len() <= SPAWNED_TNT_LIMIT);
    }
}
