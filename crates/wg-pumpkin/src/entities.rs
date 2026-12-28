//! Vehicle, riding and item pickup protection.
//!
//! Ports of the `DestroyEntityEvent`, `DamageEntityEvent` and `EntityMountEvent` branches
//! of `RegionProtectionListener`. Java resolves who is responsible from the event's cause:
//! a player is tested as that player, any other entity as the regions it stands in, and an
//! unknown cause as a non-member.

use std::sync::Arc;

use pumpkin_plugin_api::events::{
    BlockExpEvent, EntityMountEvent, EntityPickupItemEvent, EventHandler, EventPriority, EventRef,
    PlayerInteractEntityEvent, PlayerPickupArrowEvent, VehicleDamageEvent, VehicleDestroyEvent,
};
use pumpkin_plugin_api::events_wit::EntityInteractionAction;
use pumpkin_plugin_api::{Context, EntityType, Server};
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

fn cause_of(server: &Server, id: Option<i32>) -> Cause {
    let Some(id) = id else {
        return Cause::Unknown;
    };
    if let Some(player) = crate::damage::participant(server, id) {
        return Cause::Player(player);
    }
    entity_location(server, id).map_or(Cause::Unknown, Cause::Entity)
}

/// `testBuild(target, cause, flags)`, telling a player cause what was refused.
async fn cause_allowed(
    guard: &Guard,
    cause: &Cause,
    target: &Location,
    flags: &[Arc<dyn Flag>],
    what: &str,
) -> bool {
    match cause {
        Cause::Player(player) => guard.check_flags(target, player, flags, what).await,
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
    let cause = cause_of(server, attacker);
    cause_allowed(
        &Guard::new(&crate::platform()),
        &cause,
        &target,
        std::slice::from_ref(&builtin::DESTROY_VEHICLE),
        what,
    )
    .await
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
        let Some(player) = crate::damage::participant(&server, data.entity_id) else {
            return;
        };
        let Some(vehicle) = entity_location(&server, data.mounted_id) else {
            return;
        };
        let guard = Guard::new(&crate::platform());
        if !guard
            .check_flags(
                &vehicle,
                &player,
                &[builtin::RIDE.clone(), builtin::INTERACT.clone()],
                "ride that",
            )
            .await
        {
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
        let allowed = match cause_of(&server, Some(data.entity_id)) {
            Cause::Player(player) => {
                guard
                    .check_flags(&player.location(), &player, flags, "pick up items")
                    .await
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

/// The host fires this for arrows and tridents before inventory insertion.
struct OnProjectilePickup;

impl EventHandler<PlayerPickupArrowEvent> for OnProjectilePickup {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerPickupArrowEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let world = data.player.get_world();
        let Some(projectile) = world.get_entity_by_id(data.arrow_id) else {
            return;
        };
        let (x, y, z) = projectile.get_position();
        let location = Location::new(crate::player::world_resource_name(&world), x, y, z);
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        if !guard
            .check_flags(
                &location,
                &player,
                std::slice::from_ref(&*builtin::ITEM_PICKUP),
                "pick up items",
            )
            .await
        {
            data.player = player.into_handle();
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

/// How `RegionProtectionListener#onUseEntity` treats a right-clicked entity.
#[derive(Debug, PartialEq, Eq)]
enum EntityUse {
    /// Hostile and ambient mobs and players: never refused without extra flags.
    Free,
    /// Hanging entities, armor stands and the like: `build`. Java adds
    /// `item-frame-rotation` for a frame holding an item, but the host does not expose
    /// a frame's contents.
    Building,
    /// Ridden on use; the mount check decides.
    Ridden,
    /// Everything else: `interact`.
    Interact,
}

fn entity_use(kind: EntityType) -> EntityUse {
    use EntityType as E;
    match kind {
        E::Player | E::Bat => EntityUse::Free,
        kind if crate::damage::is_hostile(&kind) => EntityUse::Free,
        E::ItemFrame
        | E::GlowItemFrame
        | E::Painting
        | E::LeashKnot
        | E::ArmorStand
        | E::EndCrystal
        | E::Allay
        | E::ChestMinecart
        | E::HopperMinecart => EntityUse::Building,
        E::Minecart
        | E::FurnaceMinecart
        | E::TntMinecart
        | E::SpawnerMinecart
        | E::CommandBlockMinecart
        | E::Horse
        | E::Donkey
        | E::Mule
        | E::SkeletonHorse
        | E::ZombieHorse
        | E::Llama
        | E::TraderLlama
        | E::Camel
        | E::CamelHusk => EntityUse::Ridden,
        kind if is_boat(&kind) => EntityUse::Ridden,
        _ => EntityUse::Interact,
    }
}

fn is_boat(kind: &EntityType) -> bool {
    use EntityType as E;
    matches!(
        kind,
        E::OakBoat
            | E::OakChestBoat
            | E::SpruceBoat
            | E::SpruceChestBoat
            | E::BirchBoat
            | E::BirchChestBoat
            | E::JungleBoat
            | E::JungleChestBoat
            | E::AcaciaBoat
            | E::AcaciaChestBoat
            | E::CherryBoat
            | E::CherryChestBoat
            | E::DarkOakBoat
            | E::DarkOakChestBoat
            | E::PaleOakBoat
            | E::PaleOakChestBoat
            | E::MangroveBoat
            | E::MangroveChestBoat
            | E::PoplarBoat
            | E::PoplarChestBoat
            | E::BambooRaft
            | E::BambooChestRaft
    )
}

/// The flags and denial message for a player's click on an entity, or `None` when this
/// listener does not decide it.
///
/// Attacks follow the building branch of `RegionProtectionListener#onDamageEntity`. They
/// are refused here because the host fires no damage event for entities that are not
/// living, such as item frames. Vehicles, animals and players have their own listeners.
fn click_check(kind: EntityType, attack: bool) -> Option<(Vec<Arc<dyn Flag>>, &'static str)> {
    if attack && matches!(kind, EntityType::ChestMinecart | EntityType::HopperMinecart) {
        return None;
    }
    match entity_use(kind) {
        EntityUse::Building => Some((Vec::new(), "change that")),
        EntityUse::Interact if !attack => Some((vec![builtin::INTERACT.clone()], "use that")),
        EntityUse::Free | EntityUse::Ridden | EntityUse::Interact => None,
    }
}

/// Port of `RegionProtectionListener#onUseEntity` for a player's right click, and of the
/// building branch of `#onDamageEntity` for a left click.
struct OnPlayerInteractEntity;

impl EventHandler<PlayerInteractEntityEvent> for OnPlayerInteractEntity {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerInteractEntityEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let Some(entity) = data.player.get_world().get_entity_by_id(data.entity_id) else {
            return;
        };
        let attack = matches!(data.action, EntityInteractionAction::Attack);
        let Some((flags, what)) = click_check(entity.get_type(), attack) else {
            return;
        };
        let (x, y, z) = entity.get_position();
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        let target = Location::new(player.world_name(), x, y, z);
        let allowed = guard.check_flags(&target, &player, &flags, what).await;
        data.player = player.into_handle();
        if !allowed {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

pub fn register(context: &Context, ride: bool) {
    context.register_event_handler::<PlayerInteractEntityEvent, _>(
        OnPlayerInteractEntity,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<BlockExpEvent, _>(OnBlockExp, EventPriority::High, true);
    context.register_event_handler::<PlayerPickupArrowEvent, _>(
        OnProjectilePickup,
        EventPriority::High,
        true,
    );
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
    if ride {
        context.register_event_handler::<EntityMountEvent, _>(
            OnEntityMount,
            EventPriority::High,
            true,
        );
    }
    context.register_event_handler::<EntityPickupItemEvent, _>(
        OnEntityPickupItem,
        EventPriority::High,
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_clicked_entities_follow_javas_entity_classes() {
        assert_eq!(entity_use(EntityType::Zombie), EntityUse::Free);
        assert_eq!(entity_use(EntityType::Player), EntityUse::Free);
        assert_eq!(entity_use(EntityType::ArmorStand), EntityUse::Building);
        assert_eq!(entity_use(EntityType::HopperMinecart), EntityUse::Building);
        assert_eq!(entity_use(EntityType::Minecart), EntityUse::Ridden);
        assert_eq!(entity_use(EntityType::BambooRaft), EntityUse::Ridden);
        assert_eq!(entity_use(EntityType::Villager), EntityUse::Interact);
        assert_eq!(entity_use(EntityType::Cow), EntityUse::Interact);
    }

    #[test]
    fn attacks_on_building_entities_need_build() {
        for kind in [
            EntityType::ItemFrame,
            EntityType::GlowItemFrame,
            EntityType::Painting,
            EntityType::LeashKnot,
            EntityType::ArmorStand,
            EntityType::EndCrystal,
        ] {
            let (flags, what) = click_check(kind, true).unwrap();
            assert!(flags.is_empty());
            assert_eq!(what, "change that");
        }
    }

    #[test]
    fn attacks_with_their_own_listener_are_left_alone() {
        for kind in [
            EntityType::Player,
            EntityType::Zombie,
            EntityType::Cow,
            EntityType::Villager,
            EntityType::Minecart,
            EntityType::ChestMinecart,
            EntityType::HopperMinecart,
            EntityType::OakBoat,
        ] {
            assert!(click_check(kind, true).is_none());
        }
        assert!(click_check(EntityType::ChestMinecart, false).is_some());
        assert!(click_check(EntityType::Cow, false).is_some());
    }
}
