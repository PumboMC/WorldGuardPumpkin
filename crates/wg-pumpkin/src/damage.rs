//! Entity-damage, player-damage configuration, and sleep listeners.
//!
//! Ports of the PvP and fall-damage branches of `RegionProtectionListener` and
//! `RegionFlagsListener`, and the bed branch of `WorldGuardPlayerListener`. Before this
//! module `pvp` could be set through `/rg flag`, showed up in `/rg info`, and did nothing:
//! the damage handler was a stub that returned the event untouched.
//!
//! ## Resolving the entity ids the host hands us
//!
//! The plugin API's damage records carry two numeric ids and no position:
//!
//! ```text
//! record entity-damage-by-entity-event-data {
//!     entity-id: s32, damager-id: s32, damage: f32, cause: string, cancelled: bool
//! }
//! ```
//!
//! and `player.get-id()` is a `uuid`, so the two cannot be compared directly. `player.as-
//! entity()` is what closes the gap: it returns the base `entity` resource, whose `get-id()`
//! is the `u32` the events carry.
//!
//! Player lookups walk `server.get-all-players()`. For direct mob damage and
//! animal victims, the by-entity listener also inspects live world entities.
//! Projectile ownership and tame state are not exposed by the pinned host, so
//! those cases cannot be classified safely and are intentionally left alone.

use std::sync::Arc;

use pumpkin_plugin_api::Server;
use pumpkin_plugin_api::events::EventHandler;
use pumpkin_plugin_api::events::EventPriority;
use pumpkin_plugin_api::events::entity::{
    entity_change_block::EntityChangeBlockEvent, entity_damage::EntityDamageEvent,
    entity_damage_by_block::EntityDamageByBlockEvent,
    entity_damage_by_entity::EntityDamageByEntityEvent,
};
use pumpkin_plugin_api::events::player::player_bed::PlayerBedEnterEvent;
use pumpkin_plugin_api::events_wit::{
    EntityChangeBlockEventData, EntityDamageByBlockEventData, EntityDamageByEntityEventData,
    EntityDamageEventData, PlayerBedEnterEventData,
};
use wg_core::local_player::LocalPlayer;
use wg_core::protection::ApplicableRegionSet;
use wg_core::protection::flags::builtin;

use crate::events::Guard;
use crate::player::PumpkinPlayer;

/// Register additional listeners; the existing damage and bed handlers remain
/// registered by the caller and must not be registered a second time.
pub fn register(context: &pumpkin_plugin_api::Context) {
    let _ = context.register_event_handler::<EntityChangeBlockEvent, _>(
        OnEntityChangeBlock,
        EventPriority::High,
        true,
    );
}

pub struct OnEntityChangeBlock;

impl EventHandler<EntityChangeBlockEvent> for OnEntityChangeBlock {
    fn handle(
        &self,
        server: Server,
        mut event: EntityChangeBlockEventData,
    ) -> EntityChangeBlockEventData {
        if event.cancelled {
            return event;
        }
        let mut found = None;
        for world in server.get_all_worlds() {
            if let Some(entity) = world
                .get_entities()
                .into_iter()
                .find(|e| i64::from(e.get_id()) == i64::from(event.entity_id))
            {
                if found.is_some() {
                    return event;
                }
                found = Some((
                    crate::player::world_resource_name(&world),
                    entity.get_type(),
                ));
            }
        }
        if let Some((world, pumpkin_plugin_api::EntityType::Enderman)) = found {
            let platform = crate::platform();
            let config = platform.configuration().get(&world);
            let at = crate::events::block_location(
                &world,
                event.block_pos.x,
                event.block_pos.y,
                event.block_pos.z,
            );
            event.cancelled =
                enderman_pickup_denied(&config, || Guard::new(&platform).regions(&at));
        }
        event
    }
}

fn enderman_pickup_denied(
    config: &wg_core::config::WorldConfiguration,
    regions: impl FnOnce() -> Box<dyn ApplicableRegionSet>,
) -> bool {
    config.disable_enderman_griefing
        || (config.use_regions
            && !regions().test_state(None, std::slice::from_ref(&*builtin::ENDER_BUILD)))
}

pub struct OnEntityDamage;

impl EventHandler<EntityDamageEvent> for OnEntityDamage {
    fn handle(&self, server: Server, mut event: EntityDamageEventData) -> EntityDamageEventData {
        let Some(player) = participant(&server, event.entity_id) else {
            return event;
        };
        let player: Arc<dyn LocalPlayer> = player;
        let guard = Guard::new(&crate::platform());
        let session = crate::sessions().get(&player);
        let location = player.location();
        let set = guard.regions(&location);
        let config = crate::platform().configuration().get(&location.extent);
        if global_damage_disabled(&event.damage_type, &config) {
            event.cancelled = true;
            if matches!(event.damage_type, pumpkin_plugin_api::DamageType::Lava) {
                player.set_fire_ticks(0);
            }
            if matches!(event.damage_type, pumpkin_plugin_api::DamageType::Drown)
                && let Some(handle) = server.get_all_players().into_iter().find(|candidate| {
                    i64::from(candidate.as_entity().get_id()) == i64::from(event.entity_id)
                })
            {
                let entity = handle.as_entity();
                entity.set_remaining_air(entity.get_max_air());
            }
        }
        if matches!(event.damage_type, pumpkin_plugin_api::DamageType::Wither)
            && (config.disable_mob_damage
                || (config.use_regions
                    && !set.test_state(
                        Some(&wg_core::protection::association::subject(player.as_ref())),
                        std::slice::from_ref(&*builtin::MOB_DAMAGE),
                    )))
        {
            event.cancelled = true;
        }
        if is_fall_damage(&event.damage_type)
            && set.query_state(
                Some(&wg_core::protection::association::subject(player.as_ref())),
                std::slice::from_ref(&*builtin::FALL_DAMAGE),
            ) == Some(wg_core::protection::flags::value::State::Deny)
        {
            event.cancelled = true;
        }
        if !session.is_initialized() {
            session.initialize(&player, set.as_ref());
        }
        if session.is_invincible() {
            event.cancelled = true;
        }
        event
    }
}

fn global_damage_disabled(
    kind: &pumpkin_plugin_api::DamageType,
    config: &wg_core::config::WorldConfiguration,
) -> bool {
    use pumpkin_plugin_api::DamageType as D;
    match kind {
        D::Fall => config.disable_fall_damage,
        D::Lava => config.disable_lava_damage,
        D::InFire | D::OnFire => config.disable_fire_damage,
        D::LightningBolt => config.disable_lightning_damage,
        D::Drown => config.disable_drowning_damage,
        D::InWall => config.disable_suffocation_damage,
        D::Cactus | D::SweetBerryBush => config.disable_contact_damage,
        D::OutOfWorld => config.disable_void_damage,
        D::Explosion | D::PlayerExplosion => config.disable_explosion_damage,
        _ => false,
    }
}

fn is_fall_damage(kind: &pumpkin_plugin_api::DamageType) -> bool {
    matches!(
        kind,
        pumpkin_plugin_api::DamageType::Fall | pumpkin_plugin_api::DamageType::FlyIntoWall
    )
}

fn is_non_hostile_animal(kind: &pumpkin_plugin_api::EntityType) -> bool {
    use pumpkin_plugin_api::EntityType as E;
    matches!(
        kind,
        E::Cow
            | E::Mooshroom
            | E::Pig
            | E::Sheep
            | E::Chicken
            | E::Rabbit
            | E::Horse
            | E::Donkey
            | E::Mule
            | E::Llama
            | E::TraderLlama
            | E::Cat
            | E::Wolf
            | E::Parrot
            | E::Fox
            | E::Turtle
            | E::Frog
            | E::Goat
            | E::Panda
            | E::Camel
            | E::Sniffer
            | E::Bee
            | E::Dolphin
            | E::Squid
            | E::GlowSquid
            | E::Cod
            | E::Salmon
            | E::TropicalFish
            | E::Pufferfish
            | E::Axolotl
            | E::Ocelot
            | E::PolarBear
            | E::Strider
            | E::Armadillo
            | E::Villager
            | E::WanderingTrader
    )
}

// A deliberately limited set of known non-tameable living attackers. The WIT
// entity resource exposes neither a living-entity predicate nor tame state.
fn is_non_tameable_mob(kind: &pumpkin_plugin_api::EntityType) -> bool {
    use pumpkin_plugin_api::EntityType as E;
    matches!(
        kind,
        E::Zombie
            | E::Husk
            | E::Drowned
            | E::ZombieVillager
            | E::Skeleton
            | E::Stray
            | E::WitherSkeleton
            | E::Creeper
            | E::Spider
            | E::CaveSpider
            | E::Enderman
            | E::Blaze
            | E::Ghast
            | E::Slime
            | E::MagmaCube
            | E::Witch
            | E::Pillager
            | E::Vindicator
            | E::Evoker
            | E::Ravager
            | E::Guardian
            | E::ElderGuardian
            | E::Shulker
            | E::Silverfish
            | E::Endermite
            | E::Phantom
            | E::Piglin
            | E::PiglinBrute
            | E::ZombifiedPiglin
            | E::Hoglin
            | E::Zoglin
            | E::Warden
            | E::Wither
            | E::EnderDragon
            | E::Breeze
            | E::Bogged
            | E::Vex
            | E::IronGolem
            | E::SnowGolem
    )
}

/// A player, found by the numeric entity id a damage event carries.
/// The online player whose numeric entity id is `id`.
///
/// The numeric id comes from `player.as-entity().get-id()`, which is the only route from a
/// `player` to the id the events carry: `player.get-id()` is a uuid.
fn participant(server: &Server, id: i32) -> Option<Arc<PumpkinPlayer>> {
    let shared = crate::platform().server();
    let handle = server
        .get_all_players()
        .into_iter()
        .find(|candidate| i64::from(candidate.as_entity().get_id()) == i64::from(id))?;
    Some(Arc::new(PumpkinPlayer::new(handle, shared)))
}

/// Port of `RegionProtectionListener#onDamageEntity`, the PvP branch.
///
/// Java's rule is three tests, not one, and all three are kept:
///
/// ```java
/// canDamage = query.testBuild(target, associable, combine(event, Flags.PVP))
///         && query.queryState(attacker.getLocation(), attacker, combine(event, Flags.PVP)) != DENY
///         && query.queryState(target, attacker, combine(event, Flags.PVP)) != DENY;
/// ```
///
/// * `test_build` at the **victim**, with `pvp` added to `build`. A region that denies
///   `build` therefore stops PvP too, which is why a `build deny` region is not a PvP arena.
/// * `pvp` not denied at the **attacker**, so you cannot hit out of a `pvp deny` region into
///   one that allows it.
/// * `pvp` not denied at the **victim**.
///
/// Java's comment above the branch explains the shape: PvP is blocked "even if the player has
/// an override permission", which is what `test_build` gives an operator and what the two
/// `query_state` calls deliberately bypass.
pub struct OnEntityDamageByEntity;

impl EventHandler<EntityDamageByEntityEvent> for OnEntityDamageByEntity {
    fn handle(
        &self,
        server: Server,
        mut event: EntityDamageByEntityEventData,
    ) -> EntityDamageByEntityEventData {
        let attacker = participant(&server, event.damager_id);
        let defender = participant(&server, event.entity_id);
        if let (None, Some(defender)) = (&attacker, &defender) {
            let at = defender.location();
            let platform = crate::platform();
            let config = platform.configuration().get(&at.extent);
            if let Some(world) = crate::player::world_by_name(&server, &at.extent)
                && let Some(source) = world
                    .get_entities()
                    .into_iter()
                    .find(|entity| i64::from(entity.get_id()) == i64::from(event.damager_id))
                && is_non_tameable_mob(&source.get_type())
            {
                let guard = Guard::new(&platform);
                if config.disable_mob_damage
                    || (config.use_regions && guard.denied_at(&at, defender, &builtin::MOB_DAMAGE))
                {
                    event.cancelled = true;
                }
            }
        }
        if let (Some(attacker), None) = (&attacker, &defender) {
            // Only classify entity types known to be non-hostile. Unknown entities and
            // projectiles are left untouched rather than guessed from numeric IDs.
            if let Some(world) = crate::player::world_by_name(&server, &attacker.world_name())
                && let Some(entity) = world
                    .get_entities()
                    .into_iter()
                    .find(|entity| i64::from(entity.get_id()) == i64::from(event.entity_id))
                && is_non_hostile_animal(&entity.get_type())
            {
                let (x, y, z) = entity.get_position();
                let at = wg_core::util::locations::Location::new(
                    crate::player::world_resource_name(&world),
                    x,
                    y,
                    z,
                );
                let platform = crate::platform();
                let guard = Guard::new(&platform);
                if platform.configuration().get(&at.extent).use_regions
                    && !guard.allows(&at, attacker, &builtin::DAMAGE_ANIMALS)
                {
                    guard.deny_with(&at, attacker, "harm that");
                    event.cancelled = true;
                }
            }
        }
        let (Some(attacker), Some(defender)) = (attacker, defender) else {
            return event;
        };
        // `!playerAttacker.equals(event.getEntity())`. A player cannot PvP themselves, which
        // arrives this way from a scoreboard team or a plugin reporting self-damage.
        if attacker.unique_id() == defender.unique_id() {
            return event;
        }

        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let attacker_at = attacker.location();
        let defender_at = defender.location();

        let permitted = guard.allows(&defender_at, &attacker, &builtin::PVP)
            && !guard.denied_at(&attacker_at, &attacker, &builtin::PVP)
            && !guard.denied_at(&defender_at, &attacker, &builtin::PVP);

        if !permitted {
            guard.deny_with(&defender_at, &attacker, "PvP");
            event.cancelled = true;
        }
        event
    }
}

/// Port of `RegionFlagsListener#onEntityDamage`, the fall-damage branch.
///
/// Generic damage handles ordinary fall and fly-into-wall damage. This additional
/// block-specific event checks a fall cause when the host actually emits one.
/// Every other cause falls through,
/// because Java's chain has no other branch here — drowning, cactus and starvation are not
/// region flags.
pub struct OnEntityDamageByBlock;

impl EventHandler<EntityDamageByBlockEvent> for OnEntityDamageByBlock {
    fn handle(
        &self,
        server: Server,
        mut event: EntityDamageByBlockEventData,
    ) -> EntityDamageByBlockEventData {
        if !event.cause.eq_ignore_ascii_case("fall") {
            return event;
        }
        let Some(victim) = participant(&server, event.entity_id) else {
            return event;
        };

        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let at = victim.location();
        if !guard.denied_at(&at, &victim, &builtin::FALL_DAMAGE) {
            return event;
        }
        guard.deny_with(&at, &victim, "take that kind of damage");
        event.cancelled = true;
        event
    }
}

/// Port of the bed branch of `WorldGuardPlayerListener#onPlayerInteract`: the `sleep` flag.
///
/// Java checks the block the player is entering rather than the block they stand in, so a bed
/// whose head is inside a `sleep deny` region is refused even when the foot is not. The event
/// carries the bed position, which is what makes this one cheap.
pub struct OnPlayerBedEnter;

impl EventHandler<PlayerBedEnterEvent> for OnPlayerBedEnter {
    fn handle(&self, _server: Server, event: PlayerBedEnterEventData) -> PlayerBedEnterEventData {
        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let PlayerBedEnterEventData {
            player: handle,
            bed_pos,
            cancelled,
        } = event;
        let player = guard.player(handle);
        let location = wg_core::util::locations::Location::new(
            player.world_name(),
            f64::from(bed_pos.x),
            f64::from(bed_pos.y),
            f64::from(bed_pos.z),
        );

        let cancelled = cancelled || !guard.allows(&location, &player, &builtin::SLEEP);
        PlayerBedEnterEventData {
            player: player.into_handle(),
            bed_pos,
            cancelled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fall_damage_types_are_distinct() {
        assert!(is_fall_damage(&pumpkin_plugin_api::DamageType::Fall));
        assert!(is_fall_damage(&pumpkin_plugin_api::DamageType::FlyIntoWall));
        assert!(!is_fall_damage(
            &pumpkin_plugin_api::DamageType::FallingAnvil
        ));
    }

    #[test]
    fn global_damage_switches_only_match_their_causes() {
        use pumpkin_plugin_api::DamageType as D;
        let mut config =
            wg_core::config::WorldConfiguration::new("test", std::path::Path::new("."));
        config.disable_fire_damage = true;
        config.disable_contact_damage = true;
        assert!(global_damage_disabled(&D::InFire, &config));
        assert!(global_damage_disabled(&D::OnFire, &config));
        assert!(global_damage_disabled(&D::Cactus, &config));
        assert!(!global_damage_disabled(&D::Lava, &config));
        assert!(!global_damage_disabled(&D::Fireball, &config));
        assert!(!global_damage_disabled(&D::PlayerAttack, &config));
    }

    #[test]
    fn classification_does_not_confuse_projectiles_with_mobs_or_animals() {
        use pumpkin_plugin_api::EntityType as E;
        assert!(is_non_hostile_animal(&E::Cow));
        assert!(!is_non_hostile_animal(&E::Zombie));
        assert!(is_non_tameable_mob(&E::Zombie));
        assert!(!is_non_tameable_mob(&E::Wolf));
        assert!(!is_non_tameable_mob(&E::Arrow));
        assert!(!is_non_hostile_animal(&E::Arrow));
        // Java treats allays as building-like, not damage-animals targets.
        assert!(!is_non_hostile_animal(&E::Allay));
    }

    #[test]
    fn enderman_pickup_combines_global_and_autonomous_region_policy() {
        use wg_core::protection::RegionResultSet;
        use wg_core::protection::flags::value::{FlagValue, State};
        use wg_core::protection::regions::ProtectedRegion;
        use wg_core::util::vector::BlockVector3;

        let region = ProtectedRegion::cuboid(
            "test",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(10, 10, 10),
        )
        .unwrap();
        let set = RegionResultSet::new(vec![region.clone()], None);
        let mut config =
            wg_core::config::WorldConfiguration::new("test", std::path::Path::new("."));
        let query = || Box::new(set.clone()) as Box<dyn ApplicableRegionSet>;
        assert!(!enderman_pickup_denied(&config, query));
        region.set_flag(&builtin::BUILD, Some(FlagValue::State(State::Deny)));
        assert!(!enderman_pickup_denied(&config, query));
        region.set_flag(&builtin::ENDER_BUILD, Some(FlagValue::State(State::Deny)));
        assert!(enderman_pickup_denied(&config, query));
        config.use_regions = false;
        assert!(!enderman_pickup_denied(&config, query));
        config.disable_enderman_griefing = true;
        assert!(enderman_pickup_denied(&config, query));
        config.use_regions = true;
        region.set_flag(&builtin::ENDER_BUILD, Some(FlagValue::State(State::Allow)));
        assert!(enderman_pickup_denied(&config, query));
        config.disable_enderman_griefing = false;
        assert!(!enderman_pickup_denied(&config, query));
    }
}
