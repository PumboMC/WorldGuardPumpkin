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
use pumpkin_plugin_api::events::{
    EntityChangeBlockEvent, EntityDamageByBlockEvent, EntityDamageByEntityEvent, EntityDamageEvent,
    EventHandler, EventPriority, EventRef, FoodLevelChangeEvent, PlayerBedEnterEvent,
};
use wg_core::local_player::LocalPlayer;
use wg_core::protection::ApplicableRegionSet;
use wg_core::protection::flags::builtin;

use crate::events::Guard;
use crate::player::PumpkinPlayer;

/// Register additional listeners; the existing damage and bed handlers remain
/// registered by the caller and must not be registered a second time.
pub fn register(context: &pumpkin_plugin_api::Context) {
    context.register_event_handler::<EntityChangeBlockEvent, _>(
        OnEntityChangeBlock,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<FoodLevelChangeEvent, _>(
        OnFoodLevelChange,
        EventPriority::Normal,
        true,
    );
}

/// Port of `WorldGuardEntityListener#onFoodChange`: `natural-hunger-drain` stops a
/// player's food level from falling.
///
/// Java skips changes caused by eating; the host does not say what caused the change,
/// but eating only ever raises the level, which is never refused.
struct OnFoodLevelChange;

impl EventHandler<FoodLevelChangeEvent> for OnFoodLevelChange {
    async fn handle(&self, server: Server, event: EventRef<'_, FoodLevelChangeEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let Some(player) = participant(&server, data.entity_id) else {
            return;
        };
        if i32::from(data.food_level) >= player.food_level() {
            return;
        }
        let location = player.location();
        if crate::platform()
            .configuration()
            .get(&location.extent)
            .use_regions
            && !Guard::new(&crate::platform())
                .regions(&location)
                .test_state(
                    Some(&wg_core::protection::association::subject(player.as_ref())),
                    std::slice::from_ref(&*builtin::HUNGER_DRAIN),
                )
        {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

pub struct OnEntityChangeBlock;

impl EventHandler<EntityChangeBlockEvent> for OnEntityChangeBlock {
    async fn handle(&self, server: Server, event: EventRef<'_, EntityChangeBlockEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let mut found = None;
        for world in server.get_all_worlds() {
            if let Some(entity) = world
                .get_entities()
                .into_iter()
                .find(|e| i64::from(e.get_id()) == i64::from(data.entity_id))
            {
                if found.is_some() {
                    return;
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
                data.block_pos.x,
                data.block_pos.y,
                data.block_pos.z,
            );
            if enderman_pickup_denied(&config, || Guard::new(&platform).regions(&at)) {
                data.cancelled = true;
                let _ = event.set(data);
            }
        }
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
    async fn handle(&self, server: Server, event: EventRef<'_, EntityDamageEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        let mut players = PlayerIndex::new(&server);
        let Some(player) = players.get(&data.target_world, data.entity_id) else {
            return;
        };
        let player: Arc<dyn LocalPlayer> = player;
        let guard = Guard::new(&crate::platform());
        let session = crate::sessions().get(&player);
        let location = player.location();
        let set = guard.regions(&location);
        let config = crate::platform().configuration().get(&location.extent);
        let mut cancel = false;
        if global_damage_disabled(&data.damage_type, &config) {
            cancel = true;
            if matches!(data.damage_type, pumpkin_plugin_api::DamageType::Lava) {
                player.set_fire_ticks(0);
            }
            if matches!(data.damage_type, pumpkin_plugin_api::DamageType::Drown)
                && let Some(handle) = server.get_all_players().into_iter().find(|candidate| {
                    i64::from(candidate.as_entity().get_id()) == i64::from(data.entity_id)
                })
            {
                let entity = handle.as_entity();
                entity.set_remaining_air(entity.get_max_air());
            }
        }
        if matches!(data.damage_type, pumpkin_plugin_api::DamageType::Wither)
            && (config.disable_mob_damage
                || (config.use_regions
                    && !set.test_state(
                        Some(&wg_core::protection::association::subject(player.as_ref())),
                        std::slice::from_ref(&*builtin::MOB_DAMAGE),
                    )))
        {
            cancel = true;
        }
        if is_fall_damage(&data.damage_type)
            && set.query_state(
                Some(&wg_core::protection::association::subject(player.as_ref())),
                std::slice::from_ref(&*builtin::FALL_DAMAGE),
            ) == Some(wg_core::protection::flags::value::State::Deny)
        {
            cancel = true;
        }
        if !session.is_initialized() {
            session.initialize(&player, set.as_ref());
        }
        if session.is_invincible() {
            cancel = true;
        }
        if cancel && !data.cancelled {
            data.cancelled = true;
            let _ = event.set(data);
        }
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

/// Bukkit's `Enemy`: the hostile mobs `Entities#isHostile` matches.
pub(crate) fn is_hostile(kind: &pumpkin_plugin_api::EntityType) -> bool {
    use pumpkin_plugin_api::EntityType as E;
    matches!(
        kind,
        E::Blaze
            | E::Bogged
            | E::Breeze
            | E::CaveSpider
            | E::Creaking
            | E::Creeper
            | E::Drowned
            | E::ElderGuardian
            | E::EnderDragon
            | E::Enderman
            | E::Endermite
            | E::Evoker
            | E::Ghast
            | E::Giant
            | E::Guardian
            | E::Hoglin
            | E::Husk
            | E::Illusioner
            | E::MagmaCube
            | E::Phantom
            | E::Piglin
            | E::PiglinBrute
            | E::Pillager
            | E::Ravager
            | E::Shulker
            | E::Silverfish
            | E::Skeleton
            | E::Slime
            | E::Spider
            | E::Stray
            | E::Vex
            | E::Vindicator
            | E::Warden
            | E::Witch
            | E::Wither
            | E::WitherSkeleton
            | E::Zoglin
            | E::Zombie
            | E::ZombieVillager
            | E::ZombifiedPiglin
    )
}

// Concrete Bukkit Tameable types for the pinned Minecraft generation.
fn is_tameable(kind: &pumpkin_plugin_api::EntityType) -> bool {
    use pumpkin_plugin_api::EntityType as E;
    matches!(
        kind,
        E::Camel
            | E::CamelHusk
            | E::Cat
            | E::Donkey
            | E::Horse
            | E::Llama
            | E::Mule
            | E::Nautilus
            | E::Parrot
            | E::SkeletonHorse
            | E::TraderLlama
            | E::Wolf
            | E::ZombieHorse
            | E::ZombieNautilus
    )
}

fn direct_mob_damage_denied(
    config: &wg_core::config::WorldConfiguration,
    source: &pumpkin_plugin_api::EntityType,
    living: bool,
    region_denies: impl FnOnce() -> bool,
) -> bool {
    living
        && *source != pumpkin_plugin_api::EntityType::Player
        && (config.disable_mob_damage
            || (config.use_regions && !is_tameable(source) && region_denies()))
}

/// A player, found by the numeric entity id a damage event carries.
/// The online player whose numeric entity id is `id`.
///
/// The numeric id comes from `player.as-entity().get-id()`, which is the only route from a
/// `player` to the id the events carry: `player.get-id()` is a uuid.
///
/// Prefer [`PlayerIndex::get`] where the event carries a world: this scans every online
/// player.
pub(crate) fn participant(server: &Server, id: i32) -> Option<Arc<PumpkinPlayer>> {
    let shared = crate::platform().server();
    let handle = server
        .get_all_players()
        .into_iter()
        .find(|candidate| i64::from(candidate.as_entity().get_id()) == i64::from(id))?;
    Some(Arc::new(PumpkinPlayer::new(handle, shared)))
}

/// Online players, fetched at most once per event, for resolving numeric entity ids.
///
/// The id has to be matched against every player because the host exposes no
/// player-by-entity-id lookup. The world can say whether an id belongs to a player at all,
/// though, so the scan only runs for ids that are players: a mob-versus-mob hit asks the
/// world twice and touches no player list.
struct PlayerIndex<'a> {
    server: &'a Server,
    handles: Option<Vec<Option<pumpkin_plugin_api::player::Player>>>,
}

impl<'a> PlayerIndex<'a> {
    const fn new(server: &'a Server) -> Self {
        Self {
            server,
            handles: None,
        }
    }

    /// The player with this numeric entity id, if `world` reports that entity as a player.
    fn get(&mut self, world: &pumpkin_plugin_api::World, id: i32) -> Option<Arc<PumpkinPlayer>> {
        if world.get_entity_by_id(id)?.get_type() != pumpkin_plugin_api::EntityType::Player {
            return None;
        }
        let handles = self.handles.get_or_insert_with(|| {
            self.server
                .get_all_players()
                .into_iter()
                .map(Some)
                .collect()
        });
        for slot in handles.iter_mut() {
            let Some(candidate) = slot else { continue };
            if i64::from(candidate.as_entity().get_id()) == i64::from(id) {
                let handle = slot.take().expect("matched above");
                return Some(Arc::new(PumpkinPlayer::new(
                    handle,
                    crate::platform().server(),
                )));
            }
        }
        None
    }
}

/// Refuse damage from a firework or creeper where its source-specific flag denies it.
fn explosive_damage_denied(
    server: &Server,
    event: &pumpkin_plugin_api::events::EntityDamageByEntityEvent,
    shooter: Option<&PumpkinPlayer>,
) -> bool {
    let Some(explosive) = event.target_world.get_entity_by_id(event.damager_id) else {
        return false;
    };
    let (flag, creeper_target) = match explosive.get_type() {
        pumpkin_plugin_api::EntityType::FireworkRocket => (&builtin::FIREWORK_DAMAGE, None),
        pumpkin_plugin_api::EntityType::Creeper => (
            &builtin::CREEPER_EXPLOSION,
            crate::explosion::creeper_target(server, &explosive),
        ),
        _ => return false,
    };
    let Some(target) = crate::entities::entity_location(server, event.entity_id) else {
        return false;
    };
    let guard = Guard::new(&crate::platform());
    let flags = std::slice::from_ref(&**flag);
    let regions = guard.regions(&target);
    let state = match shooter.or(creeper_target.as_ref()) {
        Some(player) => regions.query_state(
            Some(&wg_core::protection::association::subject(player)),
            flags,
        ),
        None => {
            let (x, y, z) = explosive.get_position();
            let cause = guard.overlap_at(&wg_core::util::locations::Location::new(
                target.extent.clone(),
                x,
                y,
                z,
            ));
            regions.query_state(Some(&cause), flags)
        }
    };
    state == Some(wg_core::protection::flags::value::State::Deny)
}

/// Port of `WorldGuardEntityListener#onEntityDamageByProjectile` for a projectile a mob
/// shot at a player. `denied` answers whether a flag is denied for the player where they
/// stand.
fn mob_projectile_denied(
    config: &wg_core::config::WorldConfiguration,
    projectile: Option<crate::explosion::Source>,
    denied: impl Fn(&Arc<dyn wg_core::protection::flags::Flag>) -> bool,
) -> bool {
    use crate::explosion::Source;
    if config.disable_mob_damage || (config.use_regions && denied(&builtin::MOB_DAMAGE)) {
        return true;
    }
    let Some(
        source @ (Source::Fireball
        | Source::WitherSkull
        | Source::WindCharge
        | Source::BreezeWindCharge),
    ) = projectile
    else {
        return false;
    };
    let blocked = match source {
        Source::WitherSkull => config.block_wither_skull_explosions,
        Source::WindCharge | Source::BreezeWindCharge => config.block_wind_charge_explosions,
        _ => config.block_fireball_explosions,
    };
    blocked
        || (config.use_regions
            && config.explosion_flag_cancellation
            && denied(source.explosion_flag()))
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
    async fn handle(&self, server: Server, event: EventRef<'_, EntityDamageByEntityEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        if damage_by_entity_denied(&server, &data).await {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

async fn damage_by_entity_denied(
    server: &Server,
    event: &pumpkin_plugin_api::events::EntityDamageByEntityEvent,
) -> bool {
    let mut denied = false;
    let mut players = PlayerIndex::new(server);
    // A projectile's shooter is the attacker, as Java's cause chain makes it.
    let attacker = players
        .get(&event.target_world, event.damager_id)
        .or_else(|| {
            let handle = server.get_player_by_uuid(event.shooter_uuid?)?;
            Some(Arc::new(PumpkinPlayer::new(
                handle,
                crate::platform().server(),
            )))
        });
    // The index hands each player out once, so a player hurting themselves reuses the
    // attacker rather than reading as a non-player victim.
    let defender = if event.damager_id == event.entity_id {
        attacker.clone()
    } else {
        players.get(&event.target_world, event.entity_id)
    };
    if explosive_damage_denied(server, event, attacker.as_deref()) {
        return true;
    }
    if let (None, Some(defender), Some(shooter)) = (&attacker, &defender, event.shooter_uuid) {
        let at = defender.location();
        let config = crate::platform().configuration().get(&at.extent);
        let projectile = event
            .target_world
            .get_entity_by_id(event.damager_id)
            .map(|entity| crate::explosion::Source::of(Some(entity.get_type())));
        if event
            .target_world
            .get_entity_by_uuid(shooter)
            .is_some_and(|entity| entity.is_living())
            && mob_projectile_denied(&config, projectile, |flag| {
                Guard::new(&crate::platform()).denied_at(&at, defender, flag)
            })
        {
            denied = true;
        }
    } else if let (None, Some(defender)) = (&attacker, &defender) {
        let at = defender.location();
        let platform = crate::platform();
        let config = platform.configuration().get(&at.extent);
        if let Some(source) = event.target_world.get_entity_by_id(event.damager_id) {
            let guard = Guard::new(&platform);
            denied |=
                direct_mob_damage_denied(&config, &source.get_type(), source.is_living(), || {
                    guard.denied_at(&at, defender, &builtin::MOB_DAMAGE)
                });
        }
    }
    if let (Some(attacker), None) = (&attacker, &defender) {
        // Only classify entity types known to be non-hostile. Unknown entities and
        // projectiles are left untouched rather than guessed from numeric IDs.
        if let Some(world) = crate::player::world_by_name(server, &attacker.world_name())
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
                && !guard
                    .allows(
                        &at,
                        attacker,
                        std::slice::from_ref(&*builtin::DAMAGE_ANIMALS),
                    )
                    .await
            {
                guard.deny_with(&at, attacker, "harm that");
                denied = true;
            }
        }
    }
    let (Some(attacker), Some(defender)) = (attacker, defender) else {
        return denied;
    };
    // `!playerAttacker.equals(event.getEntity())`. A player cannot PvP themselves, which
    // arrives this way from a scoreboard team or a plugin reporting self-damage.
    if attacker.unique_id() == defender.unique_id() {
        return denied;
    }

    let platform = crate::platform();
    let guard = Guard::new(&platform);
    let attacker_at = attacker.location();
    let defender_at = defender.location();

    let permitted = !guard.denied_at(&attacker_at, &attacker, &builtin::PVP)
        && !guard.denied_at(&defender_at, &attacker, &builtin::PVP)
        && guard.allows_without_bypass(
            &defender_at,
            &attacker,
            std::slice::from_ref(&*builtin::PVP),
        );

    if !permitted {
        guard.deny_with(&defender_at, &attacker, "PvP");
        denied = true;
    }
    denied
}

/// Whether the host's damage-cause debug string names `message_id`.
///
/// `EntityDamageByBlockEvent.cause` is `format!("{damage_type:?}")` of a
/// `pumpkin_data::damage::DamageType`, whose derived `Debug` prints the whole struct, e.g.
/// `DamageType { death_message_type: FallVariants, ..., message_id: "fall", ... }`. The
/// variant name is not in the string at all, so the `message_id` field is the only stable
/// part to match on.
fn damage_cause_is(cause: &str, message_id: &str) -> bool {
    cause.contains(&format!("message_id: \"{message_id}\""))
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
    async fn handle(&self, server: Server, event: EventRef<'_, EntityDamageByBlockEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled || !damage_cause_is(&data.cause, "fall") {
            return;
        }
        let mut players = PlayerIndex::new(&server);
        let Some(victim) = players.get(&data.target_world, data.entity_id) else {
            return;
        };

        let platform = crate::platform();
        let guard = Guard::new(&platform);
        let at = victim.location();
        if !guard.denied_at(&at, &victim, &builtin::FALL_DAMAGE) {
            return;
        }
        guard.deny_with(&at, &victim, "take that kind of damage");
        data.cancelled = true;
        let _ = event.set(data);
    }
}

/// Port of the bed branch of `WorldGuardPlayerListener#onPlayerInteract`: the `sleep` flag.
///
/// Java checks the block the player is entering rather than the block they stand in, so a bed
/// whose head is inside a `sleep deny` region is refused even when the foot is not. The event
/// carries the bed position, which is what makes this one cheap.
pub struct OnPlayerBedEnter;

impl EventHandler<PlayerBedEnterEvent> for OnPlayerBedEnter {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerBedEnterEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        let location = wg_core::util::locations::Location::new(
            player.world_name(),
            f64::from(data.bed_pos.x),
            f64::from(data.bed_pos.y),
            f64::from(data.bed_pos.z),
        );
        let allowed = guard
            .allows(&location, &player, std::slice::from_ref(&*builtin::SLEEP))
            .await;
        data.player = player.into_handle();
        if !allowed {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host's by-block cause is a `DamageType` debug dump, not the variant name.
    #[test]
    fn the_fall_cause_is_matched_by_its_message_id() {
        let fall = "DamageType { death_message_type: FallVariants, exhaustion: 0.0, \
                    effects: None, message_id: \"fall\", scaling: \
                    WhenCausedByLivingNonPlayer, id: 10 }";
        assert!(damage_cause_is(fall, "fall"));
        let anvil = "DamageType { death_message_type: Default, exhaustion: 0.1, \
                     effects: None, message_id: \"anvil\", scaling: \
                     WhenCausedByLivingNonPlayer, id: 11 }";
        assert!(!damage_cause_is(anvil, "fall"));
        assert!(!damage_cause_is("FALL", "fall"));
    }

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
    fn mob_projectiles_follow_mob_damage_and_the_fireball_switches() {
        use crate::explosion::Source;
        let mut config =
            wg_core::config::WorldConfiguration::new("test", std::path::Path::new("."));
        config.use_regions = true;
        config.explosion_flag_cancellation = true;
        let none = |_: &Arc<dyn wg_core::protection::flags::Flag>| false;
        let mob_damage =
            |flag: &Arc<dyn wg_core::protection::flags::Flag>| flag.name() == "mob-damage";
        let fireball =
            |flag: &Arc<dyn wg_core::protection::flags::Flag>| flag.name() == "ghast-fireball";
        assert!(!mob_projectile_denied(&config, Some(Source::Other), none));
        assert!(mob_projectile_denied(
            &config,
            Some(Source::Other),
            mob_damage
        ));
        assert!(!mob_projectile_denied(
            &config,
            Some(Source::Other),
            fireball
        ));
        assert!(mob_projectile_denied(
            &config,
            Some(Source::Fireball),
            fireball
        ));
        config.explosion_flag_cancellation = false;
        assert!(!mob_projectile_denied(
            &config,
            Some(Source::Fireball),
            fireball
        ));
        config.block_wither_skull_explosions = true;
        assert!(mob_projectile_denied(
            &config,
            Some(Source::WitherSkull),
            none
        ));
        config.use_regions = false;
        assert!(!mob_projectile_denied(&config, None, mob_damage));
    }

    #[test]
    fn classification_does_not_confuse_projectiles_with_mobs_or_animals() {
        use pumpkin_plugin_api::EntityType as E;
        assert!(is_non_hostile_animal(&E::Cow));
        assert!(!is_non_hostile_animal(&E::Zombie));
        let mut config =
            wg_core::config::WorldConfiguration::new("world", std::path::Path::new("."));
        config.use_regions = true;
        assert!(direct_mob_damage_denied(&config, &E::Zombie, true, || true));
        assert!(direct_mob_damage_denied(
            &config,
            &E::Pufferfish,
            true,
            || true
        ));
        assert!(!direct_mob_damage_denied(
            &config,
            &E::Wolf,
            true,
            || unreachable!()
        ));
        assert!(!direct_mob_damage_denied(
            &config,
            &E::Nautilus,
            true,
            || unreachable!()
        ));
        assert!(!direct_mob_damage_denied(
            &config,
            &E::Arrow,
            false,
            || unreachable!()
        ));
        assert!(!direct_mob_damage_denied(
            &config,
            &E::Player,
            true,
            || unreachable!()
        ));
        config.disable_mob_damage = true;
        assert!(direct_mob_damage_denied(
            &config,
            &E::Wolf,
            true,
            || unreachable!()
        ));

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
