//! Vehicle, riding and item pickup protection.
//!
//! Ports of the `DestroyEntityEvent`, `DamageEntityEvent` and `EntityMountEvent` branches
//! of `RegionProtectionListener`. Java resolves who is responsible from the event's cause:
//! a player is tested as that player, any other entity as the regions it stands in, and an
//! unknown cause as a non-member.

use std::sync::Arc;

use pumpkin_plugin_api::events::{
    BlockExpEvent, EntityMountEvent, EntityPickupItemEvent, EventHandler, EventPriority, EventRef,
    VehicleDamageEvent, VehicleDestroyEvent,
};
use pumpkin_plugin_api::{Context, Server};
use wg_core::local_player::LocalPlayer;
use wg_core::protection::association::ConstantAssociable;
use wg_core::protection::flags::{Flag, builtin};
use wg_core::util::locations::Location;

use crate::events::Guard;
use crate::player::PumpkinPlayer;

/// Where the entity with this numeric id is, across every loaded world.
pub(crate) fn entity_location(server: &Server, id: i32) -> Option<Location> {
    server.get_all_worlds().into_iter().find_map(|world| {
        let (x, y, z) = world.get_entity_by_id(id)?.get_position();
        Some(Location::new(
            crate::player::world_resource_name(&world),
            x,
            y,
            z,
        ))
    })
}

/// Who an action is attributed to, as `AbstractListener#createRegionAssociable` sees it.
enum Cause {
    Player(Arc<PumpkinPlayer>),
    Entity(Location),
    Unknown,
}

async fn cause_of(server: &Server, id: Option<i32>) -> Cause {
    let Some(id) = id else {
        return Cause::Unknown;
    };
    if let Some(player) = crate::damage::participant(server, id).await {
        return Cause::Player(player);
    }
    entity_location(server, id).map_or(Cause::Unknown, Cause::Entity)
}

/// `testBuild(target, cause, flags)`, telling a player cause what was refused.
fn cause_allowed(
    guard: &Guard,
    cause: &Cause,
    target: &Location,
    flags: &[Arc<dyn Flag>],
    what: &str,
) -> bool {
    match cause {
        Cause::Player(player) => guard.check_flags(target, player, flags, what),
        Cause::Entity(at) => guard.build_allowed_for(target, &guard.overlap_at(at), flags),
        Cause::Unknown => guard.build_allowed_for(target, &ConstantAssociable::non_member(), flags),
    }
}

/// Whether `attacker` may damage or break the vehicle `vehicle`.
async fn vehicle_change_allowed(
    server: &Server,
    vehicle: i32,
    attacker: Option<i32>,
    what: &str,
) -> bool {
    let Some(target) = entity_location(server, vehicle) else {
        return true;
    };
    let cause = cause_of(server, attacker).await;
    cause_allowed(
        &Guard::new(&crate::platform()),
        &cause,
        &target,
        std::slice::from_ref(&builtin::DESTROY_VEHICLE),
        what,
    )
}

/// Port of the vehicle branch of `RegionProtectionListener#onDamageEntity`.
struct OnVehicleDamage;

impl EventHandler<VehicleDamageEvent> for OnVehicleDamage {
    async fn handle(&self, server: Server, event: EventRef<'_, VehicleDamageEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if !data.cancelled
            && !vehicle_change_allowed(&server, data.vehicle_id, data.attacker_id, "change that")
                .await
        {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// Port of the vehicle branch of `RegionProtectionListener#onDestroyEntity`.
struct OnVehicleDestroy;

impl EventHandler<VehicleDestroyEvent> for OnVehicleDestroy {
    async fn handle(&self, server: Server, event: EventRef<'_, VehicleDestroyEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if !data.cancelled
            && !vehicle_change_allowed(&server, data.vehicle_id, data.attacker_id, "break vehicles")
                .await
        {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// Port of `RegionProtectionListener#onEntityMount`: a player may only mount where they
/// pass `ride` and `interact`.
struct OnEntityMount;

impl EventHandler<EntityMountEvent> for OnEntityMount {
    async fn handle(&self, server: Server, event: EventRef<'_, EntityMountEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let Some(player) = crate::damage::participant(&server, data.entity_id).await else {
            return;
        };
        let Some(vehicle) = entity_location(&server, data.mounted_id) else {
            return;
        };
        let guard = Guard::new(&crate::platform());
        if !guard.check_flags(
            &vehicle,
            &player,
            &[builtin::RIDE.clone(), builtin::INTERACT.clone()],
            "ride that",
        ) {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// Port of the item branch of `RegionProtectionListener#onDestroyEntity`.
///
/// The event names the collector but not the item entity, so the collector's position
/// stands in for the item's; a collector only reaches items within about a block.
struct OnEntityPickupItem;

impl EventHandler<EntityPickupItemEvent> for OnEntityPickupItem {
    async fn handle(&self, server: Server, event: EventRef<'_, EntityPickupItemEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let guard = Guard::new(&crate::platform());
        let flags = std::slice::from_ref(&*builtin::ITEM_PICKUP);
        let allowed = match cause_of(&server, Some(data.entity_id)).await {
            Cause::Player(player) => {
                guard.check_flags(&player.location(), &player, flags, "pick up items")
            }
            Cause::Entity(at) => guard.build_allowed_for(&at, &guard.overlap_at(&at), flags),
            Cause::Unknown => true,
        };
        if !allowed {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// Port of `EventAbstractionListener#onBlockExp`: experience from a broken block is an
/// orb spawned by the block, so `exp-drops` removes it.
struct OnBlockExp;

impl EventHandler<BlockExpEvent> for OnBlockExp {
    async fn handle(&self, _server: Server, event: EventRef<'_, BlockExpEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.exp <= 0 {
            return;
        }
        let pos = data.block_pos;
        let location = crate::events::block_location(
            &crate::player::world_resource_name(&data.target_world),
            pos.x,
            pos.y,
            pos.z,
        );
        let guard = Guard::new(&crate::platform());
        if !guard.build_allowed_for(
            &location,
            &guard.overlap_at(&location),
            std::slice::from_ref(&*builtin::EXP_DROPS),
        ) {
            data.exp = 0;
            let _ = event.set(data);
        }
    }
}

pub fn register(context: &Context) {
    context.register_event_handler::<BlockExpEvent, _>(OnBlockExp, EventPriority::High, true);
    context.register_event_handler::<VehicleDamageEvent, _>(
        OnVehicleDamage,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<VehicleDestroyEvent, _>(
        OnVehicleDestroy,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<EntityMountEvent, _>(OnEntityMount, EventPriority::High, true);
    context.register_event_handler::<EntityPickupItemEvent, _>(
        OnEntityPickupItem,
        EventPriority::High,
        true,
    );
}
