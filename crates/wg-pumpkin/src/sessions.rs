//! Connects region sessions to Pumpkin movement and scheduled callbacks.

use std::sync::{Arc, OnceLock};

use pumpkin_plugin_api::events::{
    EventHandler, EventPriority, EventRef, PlayerChangeWorldEvent, PlayerLeaveEvent,
    PlayerMoveEvent, PlayerTeleportEvent,
};
use pumpkin_plugin_api::{Context, Server};
use wg_core::local_player::LocalPlayer;
use wg_core::platform::WorldGuardPlatform;
use wg_core::session::{MoveType, RUN_DELAY_TICKS};
use wg_core::util::locations::Location;

use crate::events::Guard;
use crate::player::PumpkinPlayer;

static TASK: OnceLock<u32> = OnceLock::new();

/// A second handle to `player`, with the permissions sessions ask about.
async fn wrap(player: &pumpkin_plugin_api::player::Player) -> Option<Arc<dyn LocalPlayer>> {
    let server = crate::platform().server();
    let handle = server.get_player_by_uuid(player.get_id())?;
    Some(Arc::new(PumpkinPlayer::resolved(handle, server).await) as Arc<dyn LocalPlayer>)
}

pub fn register(context: &Context) {
    context.register_event_handler::<PlayerMoveEvent, _>(OnMove, EventPriority::High, true);
    context.register_event_handler::<PlayerLeaveEvent, _>(OnLeave, EventPriority::Normal, true);
    context.register_event_handler::<PlayerTeleportEvent, _>(OnTeleport, EventPriority::High, true);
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

async fn tick(server: Server) {
    let platform = crate::platform();
    let guard = Guard::new(&platform);
    let manager = crate::sessions();
    for handle in server.get_all_players() {
        let player: Arc<dyn LocalPlayer> =
            Arc::new(PumpkinPlayer::resolved(handle, platform.server()).await);
        let session = manager.get(&player);
        let location = player.location();
        let set = guard.regions(&location);
        if !session.is_initialized() {
            session.initialize(&player, set.as_ref());
        } else {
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
    let Some(player) = wrap(handle).await else {
        return true;
    };
    let guard = Guard::new(&crate::platform());
    let session = crate::sessions().get(&player);
    if !session.is_initialized() {
        session.initialize(&player, guard.regions(&player.location()).as_ref());
    }
    // A later listener may have cancelled or redirected the previous event.
    // Reconcile before validating the next move using the host's actual position.
    let actual = player.location();
    session.test_move_to(
        &player,
        &actual,
        guard.regions(&actual).as_ref(),
        MoveType::OtherNonCancellable,
        false,
    );
    let platform = crate::platform();
    let bypass = crate::sessions().has_bypass(&player, &destination.extent, |player, world| {
        platform.check_bypass(player.as_ref(), world)
    });
    session
        .validate_move_with_bypass(
            &player,
            &destination,
            guard.regions(&destination).as_ref(),
            move_type,
            move_type != MoveType::Move,
            bypass,
        )
        .is_none()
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
