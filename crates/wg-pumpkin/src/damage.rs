//! The entity-damage listeners: `pvp`, `fall-damage` and `sleep`.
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
//! So the lookup walks `server.get-all-players()`. That is O(players) per event rather than
//! O(entities), which matters: the only way to find a *mob's* position would be
//! `world.get-entities()` across every world, and none of the three flags here care about
//! one. Every branch Java guards in these events starts with `defender instanceof Player`, so
//! a victim that does not resolve to a player is out of scope by construction.
//!
//! A victim or attacker that does not resolve to a player is therefore left alone. That is
//! Java's behaviour too, and the branches Java does have for the rest — `mob-damage`,
//! `damage-animals`, `interact`, `destroy-vehicle` — are not ports here.

use std::sync::Arc;

use pumpkin_plugin_api::Server;
use pumpkin_plugin_api::events::EventHandler;
use pumpkin_plugin_api::events::entity::{
    entity_damage::EntityDamageEvent, entity_damage_by_block::EntityDamageByBlockEvent,
    entity_damage_by_entity::EntityDamageByEntityEvent,
};
use pumpkin_plugin_api::events::player::player_bed::PlayerBedEnterEvent;
use pumpkin_plugin_api::events_wit::{
    EntityDamageByBlockEventData, EntityDamageByEntityEventData, EntityDamageEventData,
    PlayerBedEnterEventData,
};
use wg_core::local_player::LocalPlayer;
use wg_core::protection::flags::builtin;

use crate::events::Guard;
use crate::player::PumpkinPlayer;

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

fn is_fall_damage(kind: &pumpkin_plugin_api::DamageType) -> bool {
    matches!(
        kind,
        pumpkin_plugin_api::DamageType::Fall | pumpkin_plugin_api::DamageType::FlyIntoWall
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
        let (Some(attacker), Some(defender)) = (
            participant(&server, event.damager_id),
            participant(&server, event.entity_id),
        ) else {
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
}
