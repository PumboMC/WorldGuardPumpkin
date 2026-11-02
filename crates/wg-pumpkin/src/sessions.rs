//! Connects region sessions to Pumpkin movement and scheduled callbacks.

use std::sync::{Arc, OnceLock};

use pumpkin_plugin_api::events::player::{
    player_change_world::PlayerChangeWorldEvent, player_leave::PlayerLeaveEvent,
    player_move::PlayerMoveEvent, player_respawn::PlayerRespawnEvent,
    player_teleport::PlayerTeleportEvent,
};
use pumpkin_plugin_api::events::{EventHandler, EventPriority};
use pumpkin_plugin_api::events_wit::{
    PlayerChangeWorldEventData, PlayerLeaveEventData, PlayerMoveEventData, PlayerRespawnEventData,
    PlayerTeleportEventData,
};
use pumpkin_plugin_api::scheduler::SchedulerExt;
use pumpkin_plugin_api::{Context, Server};
use wg_core::local_player::LocalPlayer;
use wg_core::platform::WorldGuardPlatform;
use wg_core::session::{MoveType, RUN_DELAY_TICKS};
use wg_core::util::locations::Location;

use crate::events::Guard;
use crate::player::PumpkinPlayer;

static TASK: OnceLock<u32> = OnceLock::new();

fn wrap(player: &pumpkin_plugin_api::player::Player) -> Option<Arc<dyn LocalPlayer>> {
    let server = crate::platform().server();
    server
        .get_player_by_uuid(player.get_id())
        .map(|handle| Arc::new(PumpkinPlayer::new(handle, server)) as Arc<dyn LocalPlayer>)
}

pub fn register(context: &Context) -> pumpkin_plugin_api::Result<()> {
    context.register_event_handler::<PlayerMoveEvent, _>(OnMove, EventPriority::High, true)?;
    context.register_event_handler::<PlayerLeaveEvent, _>(OnLeave, EventPriority::Normal, true)?;
    context.register_event_handler::<PlayerTeleportEvent, _>(
        OnTeleport,
        EventPriority::High,
        true,
    )?;
    context.register_event_handler::<PlayerChangeWorldEvent, _>(
        OnChangeWorld,
        EventPriority::High,
        true,
    )?;
    context.register_event_handler::<PlayerRespawnEvent, _>(
        OnRespawn,
        EventPriority::Normal,
        true,
    )?;
    let _ = TASK.set(context.schedule_repeating_task(1, RUN_DELAY_TICKS, tick));
    Ok(())
}

fn tick(server: Server) {
    let platform = crate::platform();
    let guard = Guard::new(&platform);
    let manager = crate::sessions();
    for handle in server.get_all_players() {
        let player: Arc<dyn LocalPlayer> = Arc::new(PumpkinPlayer::new(handle, platform.server()));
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

fn test_move(
    handle: &pumpkin_plugin_api::player::Player,
    destination: Location,
    move_type: MoveType,
) -> bool {
    let Some(player) = wrap(handle) else {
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
        .test_move_to_with_bypass(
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
    fn handle(&self, _server: Server, mut event: PlayerMoveEventData) -> PlayerMoveEventData {
        if event.cancelled {
            return event;
        }
        let (x, y, z) = event.to_position;
        let destination = Location::new(
            crate::player::world_resource_name(&event.player.get_world()),
            x,
            y,
            z,
        );
        event.cancelled = !test_move(&event.player, destination, MoveType::Move);
        event
    }
}

struct OnTeleport;

impl EventHandler<PlayerTeleportEvent> for OnTeleport {
    fn handle(
        &self,
        _server: Server,
        mut event: PlayerTeleportEventData,
    ) -> PlayerTeleportEventData {
        if !event.cancelled {
            let (x, y, z) = event.to_position;
            let destination = Location::new(
                crate::player::world_resource_name(&event.player.get_world()),
                x,
                y,
                z,
            );
            event.cancelled = !test_move(&event.player, destination, MoveType::Teleport);
        }
        event
    }
}

struct OnChangeWorld;

impl EventHandler<PlayerChangeWorldEvent> for OnChangeWorld {
    fn handle(
        &self,
        _server: Server,
        mut event: PlayerChangeWorldEventData,
    ) -> PlayerChangeWorldEventData {
        if !event.cancelled {
            let (x, y, z) = event.position;
            let destination = Location::new(
                crate::player::world_resource_name(&event.new_world),
                x,
                y,
                z,
            );
            event.cancelled = !test_move(&event.player, destination, MoveType::Teleport);
        }
        event
    }
}

struct OnRespawn;

impl EventHandler<PlayerRespawnEvent> for OnRespawn {
    fn handle(&self, _server: Server, event: PlayerRespawnEventData) -> PlayerRespawnEventData {
        let (x, y, z) = event.position;
        let destination = Location::new(
            crate::player::world_resource_name(&event.respawned_world),
            x,
            y,
            z,
        );
        test_move(&event.player, destination, MoveType::Respawn);
        event
    }
}

struct OnLeave;

impl EventHandler<PlayerLeaveEvent> for OnLeave {
    fn handle(&self, _server: Server, event: PlayerLeaveEventData) -> PlayerLeaveEventData {
        let PlayerLeaveEventData {
            player,
            leave_message,
            cancelled,
        } = event;
        let player = Arc::new(PumpkinPlayer::new(player, crate::platform().server()));
        let local: Arc<dyn LocalPlayer> = player.clone();
        if let Some(session) = crate::sessions().get_if_present(&local)
            && session.is_initialized()
        {
            let guard = Guard::new(&crate::platform());
            session.uninitialize(&local, guard.regions(&local.location()).as_ref());
        }
        drop(local);
        PlayerLeaveEventData {
            player: Arc::try_unwrap(player)
                .expect("session cleanup does not retain the player")
                .into_handle(),
            leave_message,
            cancelled,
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
