//! Connects region sessions to Pumpkin movement and scheduled callbacks.

use std::sync::{Arc, OnceLock};

use pumpkin_plugin_api::events::{
    EventHandler, EventPriority, EventRef, PlayerChangeWorldEvent, PlayerLeaveEvent,
    PlayerMoveEvent, PlayerSpawnLocationEvent, PlayerTeleportEvent,
};
use pumpkin_plugin_api::{Context, Server};
use wg_core::local_player::LocalPlayer;
use wg_core::protection::association::subject;
use wg_core::protection::flags::builtin;
use wg_core::session::{MoveDenial, MoveType, RUN_DELAY_TICKS};
use wg_core::util::locations::{Location, is_different_block};

use crate::events::Guard;
use crate::player::PumpkinPlayer;

static TASK: OnceLock<u32> = OnceLock::new();

/// A second handle to the player, so the event retains its own handle.
fn wrap(player: &pumpkin_plugin_api::player::Player) -> Option<Arc<PumpkinPlayer>> {
    let server = crate::platform().server();
    let handle = server.get_player_by_uuid(player.get_id())?;
    Some(Arc::new(PumpkinPlayer::new(handle, server)))
}

pub fn register(context: &Context) {
    context.register_event_handler::<PlayerMoveEvent, _>(OnMove, EventPriority::High, true);
    context.register_event_handler::<PlayerLeaveEvent, _>(OnLeave, EventPriority::Normal, true);
    context.register_event_handler::<PlayerTeleportEvent, _>(OnTeleport, EventPriority::High, true);
    context.register_event_handler::<PlayerSpawnLocationEvent, _>(
        OnSpawnLocation,
        EventPriority::High,
        true,
    );
    context.register_event_handler::<PlayerChangeWorldEvent, _>(
        OnChangeWorld,
        EventPriority::High,
        true,
    );
    let _ = TASK.set(pumpkin_plugin_api::scheduler::schedule_repeating_task(
        1,
        RUN_DELAY_TICKS,
        tick,
    ));
}

fn should_refresh_stationary(
    initialized: bool,
    last_valid: &Location,
    location: &Location,
    session_needs_refresh: bool,
) -> bool {
    !initialized || session_needs_refresh || is_different_block(last_valid, location)
}

async fn tick(server: Server) {
    let platform = crate::platform();
    let guard = Guard::new(&platform);
    let manager = crate::sessions();
    let revision = wg_core::protection::regions::region_revision();
    for handle in server.get_all_players() {
        let player: Arc<dyn LocalPlayer> = Arc::new(PumpkinPlayer::new(handle, platform.server()));
        let session = manager.get(&player);
        let location = player.location();
        let initialized = session.is_initialized();
        let refresh = if initialized {
            should_refresh_stationary(
                initialized,
                &session.last_valid(),
                &location,
                session.should_refresh_for_revision(revision),
            )
        } else {
            true
        };
        let set = guard.regions(&location);
        if !initialized {
            session.initialize(&player, set.as_ref());
        } else if refresh {
            // Also refresh flags changed while the player is stationary.
            session.test_move_to(
                &player,
                &location,
                set.as_ref(),
                MoveType::OtherNonCancellable,
                true,
            );
        }
        session.tick(&player, set.as_ref());
    }
    manager.purge_expired();
}

struct OnMove;

async fn test_move(
    handle: &pumpkin_plugin_api::player::Player,
    destination: Location,
    move_type: MoveType,
) -> bool {
    let Some(wrapped) = wrap(handle) else {
        return true;
    };
    let player: Arc<dyn LocalPlayer> = wrapped.clone();
    let guard = Guard::new(&crate::platform());
    let session = crate::sessions().get(&player);
    if !session.is_initialized() {
        let current = player.location();
        session.initialize(&player, guard.regions(&current).as_ref());
    }
    let forced = move_type != MoveType::Move;
    let actual = player.location();
    let last_valid = session.last_valid();
    let need_refresh = session.needs_refresh();
    let actual_changed = is_different_block(&last_valid, &actual);
    let dest_changed = is_different_block(&last_valid, &destination);
    if !forced && !need_refresh && !actual_changed && !dest_changed {
        return true;
    }
    // A later listener may have cancelled or redirected the previous event.
    // Reconcile before validating the next move using the host's actual position.
    let actual_set = if actual_changed || need_refresh {
        let set = guard.regions(&actual);
        session.test_move_to(
            &player,
            &actual,
            set.as_ref(),
            MoveType::OtherNonCancellable,
            false,
        );
        Some(set)
    } else {
        None
    };
    let updated_valid = session.last_valid();
    if !forced && !need_refresh && !is_different_block(&updated_valid, &destination) {
        return true;
    }
    let set = match actual_set {
        Some(set) if !is_different_block(&actual, &destination) => set,
        _ => guard.regions(&destination),
    };
    match session.check_move(
        &player,
        &destination,
        set.as_ref(),
        move_type,
        forced || need_refresh,
    ) {
        MoveDenial::Allowed => true,
        MoveDenial::Denied => false,
        MoveDenial::Bypassable => {
            if guard.has_bypass_in(&wrapped, &destination.extent).await {
                true
            } else {
                session.announce_boundary_denial(&player, &destination, set.as_ref(), move_type);
                false
            }
        }
    }
}

impl EventHandler<PlayerMoveEvent> for OnMove {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerMoveEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let (x, y, z) = data.to_position;
        let destination = Location::new(
            crate::player::world_resource_name(&data.player.get_world()),
            x,
            y,
            z,
        );
        if !test_move(&data.player, destination, MoveType::Move).await {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

struct OnTeleport;

impl EventHandler<PlayerTeleportEvent> for OnTeleport {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerTeleportEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let (x, y, z) = data.to_position;
        let destination = Location::new(
            crate::player::world_resource_name(&data.player.get_world()),
            x,
            y,
            z,
        );
        if !test_move(&data.player, destination, MoveType::Teleport).await {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

struct OnChangeWorld;

impl EventHandler<PlayerChangeWorldEvent> for OnChangeWorld {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerChangeWorldEvent>) {
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled {
            return;
        }
        let (x, y, z) = data.position;
        let destination =
            Location::new(crate::player::world_resource_name(&data.new_world), x, y, z);
        if !test_move(&data.player, destination, MoveType::Teleport).await {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

/// The pre-respawn callback exposes coordinates. Limit overrides to the overworld
/// when the saved point and the host fallback both resolve to that dimension.
struct OnSpawnLocation;

impl EventHandler<PlayerSpawnLocationEvent> for OnSpawnLocation {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerSpawnLocationEvent>) {
        const OVERWORLD: &str = "minecraft:overworld";
        let Ok(mut data) = event.get() else {
            return;
        };
        if data.cancelled
            || data.player.get_health() > 0.0
            || data.player.get_world().get_dimension() != OVERWORLD
            || data
                .player
                .get_respawn_location_full()
                .is_some_and(|(dimension, _, _, _)| dimension != OVERWORLD)
        {
            return;
        }
        let guard = Guard::new(&crate::platform());
        let player = guard.player(data.player);
        let death = player.location();
        let value = guard
            .regions(&death)
            .query_value(Some(&subject(&player)), &builtin::SPAWN_LOC);
        let Some(spawn) = value.as_ref().and_then(|value| value.as_location()) else {
            return;
        };
        if spawn.extent != death.extent
            || ![spawn.x, spawn.y, spawn.z].iter().all(|v| v.is_finite())
        {
            return;
        }
        data.player = player.into_handle();
        data.spawn_pos = (spawn.x, spawn.y, spawn.z);
        let _ = event.set(data);
    }
}

struct OnLeave;

impl EventHandler<PlayerLeaveEvent> for OnLeave {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerLeaveEvent>) {
        let Ok(data) = event.get() else {
            return;
        };
        let local: Arc<dyn LocalPlayer> =
            Arc::new(PumpkinPlayer::new(data.player, crate::platform().server()));
        if let Some(session) = crate::sessions().get_if_present(&local)
            && session.is_initialized()
        {
            let guard = Guard::new(&crate::platform());
            session.uninitialize(&local, guard.regions(&local.location()).as_ref());
        }
    }
}

pub fn stop() {
    if let Some(task) = TASK.get() {
        pumpkin_plugin_api::scheduler::cancel_task(*task);
    }
    let platform = crate::platform();
    let guard = Guard::new(&platform);
    for player in crate::player::online_players(&platform.server()) {
        if let Some(session) = crate::sessions().get_if_present(&player)
            && session.is_initialized()
        {
            session.uninitialize(&player, guard.regions(&player.location()).as_ref());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stationary_tick_skips_refresh_until_moved_or_flagged() {
        let a = Location::new("world", 10.1, 64.0, 20.1);
        let same_block = Location::new("world", 10.9, 64.5, 20.8);
        let next_block = Location::new("world", 11.0, 64.0, 20.1);
        let other_world = Location::new("world_nether", 10.1, 64.0, 20.1);

        assert!(!should_refresh_stationary(true, &a, &same_block, false));
        assert!(should_refresh_stationary(true, &a, &same_block, true));
        assert!(should_refresh_stationary(true, &a, &next_block, false));
        assert!(should_refresh_stationary(true, &a, &other_world, false));
        assert!(should_refresh_stationary(false, &a, &same_block, false));
    }
}
