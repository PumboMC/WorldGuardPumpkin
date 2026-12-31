//! Adapters binding Pumpkin's player handles to the `wg-core` SPI.
//!
//! WorldGuard talks to players through `LocalPlayer` (a `BukkitPlayer` in the
//! Java version). Pumpkin's `player` resource is a WIT handle, so every method
//! here is a forwarding call plus whatever conversion the two type systems need.
//!
//! Status and entity accessors use the Pumpkin v0.2 plugin API.
//!
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use pumpkin_plugin_api::player::Player;
use pumpkin_plugin_api::server::Server;
use pumpkin_plugin_api::world::World;
use uuid::Uuid;
use wg_core::local_player::{Actor, GameMode, LocalPlayer, WeatherType};
use wg_core::text::TextComponent;
use wg_core::util::locations::Location;

use crate::text as wg_text;

/// Send `message` to every online player the host grants [`crate::nodes::NOTIFY`].
///
/// Each player's check is awaited in its own task, so the caller does not wait.
pub(crate) fn notify_players(
    server: &Server,
    message: impl Fn() -> pumpkin_plugin_api::text::TextComponent + Clone + 'static,
) {
    for player in server.get_all_players() {
        let message = message.clone();
        crate::spawn(async move {
            if player
                .has_permission(crate::nodes::NOTIFY.to_string())
                .await
            {
                player.send_system_message(message(), false);
            }
        });
    }
}

/// The world name Pumpkin reports for a player's current world.
fn world_name(player: &Player) -> String {
    world_resource_name(&player.get_world())
}

/// A stable region/config key for a live world.
///
/// On the public 0.2.1 host, `get_name` returns the same level name for every
/// dimension. Keep the existing overworld key, but distinguish the other
/// dimensions so `-w` never edits a different world's regions.
pub fn world_resource_name(world: &World) -> String {
    region_world_name(&world.get_name(), &world.get_dimension())
}

fn region_world_name(name: &str, dimension: &str) -> String {
    match dimension {
        "minecraft:overworld" => name.to_string(),
        "minecraft:the_nether" => format!("{name}_nether"),
        "minecraft:the_end" => format!("{name}_the_end"),
        _ => format!("{name}_{}", dimension.replace([':', '/'], "_")),
    }
}

pub(crate) fn world_by_name(server: &Server, name: &str) -> Option<World> {
    server
        .get_all_worlds()
        .into_iter()
        .find(|world| world_resource_name(world).eq_ignore_ascii_case(name))
        .or_else(|| server.get_world_by_name(name))
}

/// Translate a `wg-core` game mode into Pumpkin's.
fn to_pumpkin_gamemode(mode: GameMode) -> pumpkin_plugin_api::common::GameMode {
    match mode {
        GameMode::Survival => pumpkin_plugin_api::common::GameMode::Survival,
        GameMode::Creative => pumpkin_plugin_api::common::GameMode::Creative,
        GameMode::Adventure => pumpkin_plugin_api::common::GameMode::Adventure,
        GameMode::Spectator => pumpkin_plugin_api::common::GameMode::Spectator,
    }
}

/// Translate Pumpkin's game mode into `wg-core`'s.
///
/// The two enums differ only in that Pumpkin carries cases Bukkit has no
/// equivalent for; those fall back to Survival.
pub(crate) fn from_pumpkin_gamemode(mode: pumpkin_plugin_api::common::GameMode) -> GameMode {
    use pumpkin_plugin_api::common::GameMode as P;
    match mode {
        P::Survival => GameMode::Survival,
        P::Creative => GameMode::Creative,
        P::Adventure => GameMode::Adventure,
        P::Spectator => GameMode::Spectator,
    }
}

/// A Pumpkin player seen as a `wg-core` [`LocalPlayer`].
///
/// The server handle is kept alongside the player because `teleport` needs a
/// `world` reference and the `world` resource does not carry one back.
pub struct PumpkinPlayer {
    player: Player,
    /// `Server` is a WIT handle and is not `Clone`, so it is shared by `Arc`.
    server: Arc<Server>,
    /// The parsed UUID, computed once per wrapper.
    uuid: OnceLock<Uuid>,
    /// Permission answers awaited from the host before entering `wg-core`.
    permissions: Mutex<HashMap<String, bool>>,
    /// The world name, resolved once. A wrapper lives for one callback, and a
    /// world change only happens through a teleport, which clears this.
    world: Mutex<Option<String>>,
    /// The last location read, for the several reads one event can make.
    /// Cleared by [`LocalPlayer::teleport`], so a correction inside a callback
    /// is never read back as the old position.
    location: Mutex<Option<Location>>,
}

impl PumpkinPlayer {
    /// Wrap a Pumpkin player handle without awaiting any permission.
    pub fn new(player: Player, server: Arc<Server>) -> Self {
        Self {
            player,
            server,
            uuid: OnceLock::new(),
            permissions: Mutex::new(HashMap::new()),
            world: Mutex::new(None),
            location: Mutex::new(None),
        }
    }

    /// Restore remaining air to maximum, avoiding a second player lookup on drown cancellation.
    pub(crate) fn refill_air(&self) {
        let entity = self.player.as_entity();
        entity.set_remaining_air(entity.get_max_air());
    }

    /// Check a node once for this callback's player handle.
    pub async fn check_permission(&self, node: &str) -> bool {
        if let Some(granted) = self.permission_answer(node) {
            return granted;
        }
        let granted = self.player.has_permission(node.to_string()).await;
        self.permissions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(node.to_string(), granted);
        granted
    }

    fn permission_answer(&self, node: &str) -> Option<bool> {
        self.permissions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(node)
            .copied()
    }

    /// Resolve independent blacklist exemptions before evaluating the rules.
    pub async fn resolve_permissions(&self, nodes: &[String]) {
        let mut pending: Vec<_> = nodes
            .iter()
            .filter(|node| self.permission_answer(node).is_none())
            .map(|node| Box::pin(self.check_permission(node)))
            .collect();
        std::future::poll_fn(|cx| {
            use std::future::Future;
            pending.retain_mut(|check| check.as_mut().poll(cx).is_pending());
            if pending.is_empty() {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .await;
    }

    /// A second, owned handle to the same player, for a spawned host call.
    fn owned_handle(&self) -> Option<Player> {
        self.server.get_player_by_uuid(self.player.get_id())
    }

    /// Take the handle back.
    ///
    /// A Pumpkin `player` owns its target and cannot be cloned out, so an event
    /// handler that moved one out of a record has to hand it back before
    /// returning that record. Callers that need a second reference use
    /// [`wg_core::session::SessionManager::has_bypass_for`], which asks about a
    /// player's bypass by uuid and so never needs a second handle.
    pub fn into_handle(self) -> Player {
        self.player
    }
}

impl std::fmt::Debug for PumpkinPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PumpkinPlayer")
            .field("name", &self.player.get_name())
            .finish()
    }
}

impl LocalPlayer for PumpkinPlayer {
    fn name(&self) -> String {
        self.player.get_name()
    }

    fn unique_id(&self) -> Uuid {
        *self.uuid.get_or_init(|| {
            pumpkin_plugin_api::uuid::to_string(self.player.get_id())
                .parse()
                .unwrap_or(Uuid::nil())
        })
    }

    fn world_name(&self) -> String {
        let mut cached = self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(name) = cached.as_ref() {
            return name.clone();
        }
        let name = world_name(&self.player);
        *cached = Some(name.clone());
        name
    }

    fn location(&self) -> Location {
        if let Some(cached) = self
            .location
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            return cached;
        }
        let (x, y, z) = self.player.get_position();
        let location = Location {
            extent: self.world_name(),
            x,
            y,
            z,
            yaw: self.player.get_yaw(),
            pitch: self.player.get_pitch(),
        };
        *self
            .location
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(location.clone());
        location
    }

    fn has_permission(&self, permission: &str) -> bool {
        self.permission_answer(permission).unwrap_or(false)
    }

    fn has_group(&self, group: &str) -> bool {
        // The pinned host has no group-membership API. Do not infer membership
        // from permission wildcards or operator status.
        static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            wg_core::world_guard::log_warning(
                "WorldGuard cannot resolve region owner/member permission groups on this host. \
                 Stored group-domain snapshots are refused at load; \
                 use explicit player UUIDs until a group provider is integrated.",
            );
        }
        let _ = group;
        false
    }

    fn kick(&self, message: &str) {
        use pumpkin_plugin_api::player::{
            BedrockDisconnectReason, BedrockKickOptions, JavaKickOptions, SocketTeardownPolicy,
        };
        if let Some(java) = self.player.as_java() {
            let options = JavaKickOptions {
                reason: legacy(message),
                log_to_console: true,
                teardown_policy: SocketTeardownPolicy::Graceful,
            };
            crate::spawn(async move { java.kick(options).await });
        } else if let Some(bedrock) = self.player.as_bedrock() {
            let options = BedrockKickOptions {
                reason: BedrockDisconnectReason::Kicked,
                message: message.to_string(),
                skip_message: false,
                filtered_message: String::new(),
                log_to_console: true,
                teardown_policy: SocketTeardownPolicy::Graceful,
            };
            crate::spawn(async move { bedrock.kick(options).await });
        }
    }

    fn ban(&self, message: &str) {
        let Some(player) = self.owned_handle() else {
            return;
        };
        let options = pumpkin_plugin_api::player::BanPlayerOptions {
            reason: Some(legacy(message)),
            source: Some("WorldGuard".to_string()),
            expires_at_utc: None,
            duration_seconds: None,
            kick_if_online: true,
            log_to_console: true,
        };
        crate::spawn(async move { player.ban(options).await });
    }

    fn health(&self) -> f64 {
        f64::from(self.player.get_health())
    }

    fn set_health(&self, health: f64) {
        self.player.set_health(health as f32);
    }

    fn max_health(&self) -> f64 {
        f64::from(self.player.get_max_health())
    }

    fn food_level(&self) -> i32 {
        i32::from(self.player.get_food_level())
    }

    fn set_food_level(&self, level: i32) {
        let Some(player) = self.owned_handle() else {
            return;
        };
        let level = level.clamp(0, 20) as u8;
        crate::spawn(async move { player.set_food_level(level).await });
    }

    fn saturation(&self) -> f64 {
        f64::from(self.player.get_saturation())
    }

    fn set_saturation(&self, saturation: f64) {
        self.player.set_saturation(saturation as f32);
    }

    fn exhaustion(&self) -> f64 {
        f64::from(self.player.get_exhaustion())
    }

    fn set_exhaustion(&self, exhaustion: f64) {
        self.player.set_exhaustion(exhaustion as f32);
    }

    fn fire_ticks(&self) -> i32 {
        self.player.as_entity().get_fire_ticks()
    }

    fn set_fire_ticks(&self, ticks: i32) {
        self.player.as_entity().set_fire_ticks(ticks);
    }

    fn reset_fall_distance(&self) {
        self.player.as_entity().set_fall_distance(0.0);
    }

    fn player_weather(&self) -> WeatherType {
        self.player_weather_override().unwrap_or(WeatherType::Clear)
    }

    fn player_weather_override(&self) -> Option<WeatherType> {
        self.player
            .get_player_weather()
            .map(|weather| match weather {
                pumpkin_plugin_api::player::PlayerWeather::Clear => WeatherType::Clear,
                pumpkin_plugin_api::player::PlayerWeather::Downfall => WeatherType::Downfall,
            })
    }

    fn set_player_weather(&self, weather: WeatherType) {
        use pumpkin_plugin_api::player::PlayerWeather;
        self.player.set_player_weather(match weather {
            WeatherType::Clear => PlayerWeather::Clear,
            // The v0.1 API has no separate thunder override.
            WeatherType::Downfall | WeatherType::Thunder => PlayerWeather::Downfall,
        });
    }

    fn reset_player_weather(&self) {
        self.player.reset_player_weather();
    }

    fn is_player_time_relative(&self) -> bool {
        self.player.is_player_time_relative()
    }

    fn player_time_offset(&self) -> i64 {
        self.player.get_player_time().unwrap_or(0) as i64
    }

    fn set_player_time(&self, time: i64, relative: bool) {
        // WIT uses u64; wrapping a negative offset would overflow the host's addition.
        self.player
            .set_player_time(time.rem_euclid(24_000) as u64, relative);
    }

    fn reset_player_time(&self) {
        self.player.reset_player_time();
    }

    fn is_op(&self) -> bool {
        self.player.get_permission_level() >= pumpkin_plugin_api::permission::PermissionLevel::Three
    }

    // ------------------------------------------------------------------------

    fn game_mode(&self) -> GameMode {
        from_pumpkin_gamemode(self.player.get_gamemode())
    }

    fn set_game_mode(&self, mode: GameMode) {
        let Some(player) = self.owned_handle() else {
            return;
        };
        let mode = to_pumpkin_gamemode(mode);
        crate::spawn(async move {
            player.set_gamemode(mode).await;
        });
    }

    fn teleport(&self, location: &Location, success: Option<&str>, fail: Option<&str>) {
        // The position (and possibly the world) is about to change, so nothing
        // read before this call may be reused after it.
        *self
            .location
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        *self
            .world
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        let (Some(world), Some(player)) = (
            world_by_name(&self.server, &location.extent),
            self.owned_handle(),
        ) else {
            if let Some(fail) = fail {
                self.print_raw(fail);
            }
            return;
        };
        let position = (location.x, location.y, location.z);
        let (yaw, pitch) = (location.yaw, location.pitch);
        let success = success.map(legacy);
        crate::spawn(async move {
            player
                .teleport(position, Some(yaw), Some(pitch), world)
                .await;
            if let Some(success) = success {
                player.send_system_message(success, false);
            }
        });
    }

    fn print_raw(&self, message: &str) {
        self.player.send_system_message(legacy(message), false);
    }

    fn print_component(&self, component: &TextComponent) {
        self.player
            .send_system_message(wg_text::to_pumpkin(component), false);
    }

    fn print_debug(&self, message: &str) {
        log_with_prefix(
            pumpkin_plugin_api::logging::LogLevel::Debug,
            &self.player.get_name(),
            message,
        );
    }

    fn print_info(&self, message: &str) {
        log_with_prefix(
            pumpkin_plugin_api::logging::LogLevel::Info,
            &self.player.get_name(),
            message,
        );
    }

    fn print_warning(&self, message: &str) {
        log_with_prefix(
            pumpkin_plugin_api::logging::LogLevel::Warn,
            &self.player.get_name(),
            message,
        );
    }

    fn print_error(&self, message: &str) {
        log_with_prefix(
            pumpkin_plugin_api::logging::LogLevel::Error,
            &self.player.get_name(),
            message,
        );
    }

    fn send_title(&self, title: &str, subtitle: Option<&str>) {
        self.player.show_title(legacy(title));
        if let Some(subtitle) = subtitle {
            self.player.show_subtitle(legacy(subtitle));
        }
    }
}

/// Log a message prefixed with the sender's name.
fn log_with_prefix(level: pumpkin_plugin_api::logging::LogLevel, name: &str, message: &str) {
    pumpkin_plugin_api::logging::log(level, &format!("{name}: {message}"));
}

/// Build a Pumpkin text component from a legacy section-sign string.
pub fn legacy(message: &str) -> pumpkin_plugin_api::text::TextComponent {
    pumpkin_plugin_api::text::TextComponent::from_legacy_string(message)
}

/// A command sender seen as a `wg-core` [`Actor`].
///
/// Console and command blocks are not players, so they get a separate adapter
/// rather than an uninhabited `PumpkinPlayer`.
pub struct PumpkinActor {
    name: String,
    /// `None` for console, command blocks and other non-player senders.
    player: Option<Arc<dyn LocalPlayer>>,
    /// Kept separately so a non-player sender can still report a world, which
    /// `%world%` macro expansion needs.
    world: Option<String>,
    is_admin: bool,
}

impl PumpkinActor {
    /// A named sender with no player behind it.
    ///
    /// Used where an `Actor` is needed only for message expansion -- the deny
    /// path, for instance -- and where the underlying handle cannot be lent
    /// out, because a Pumpkin `player` owns its target and is not `Clone`.
    pub fn named(name: impl Into<String>, world: Option<String>, is_admin: bool) -> Self {
        Self {
            name: name.into(),
            player: None,
            world,
            is_admin,
        }
    }

    /// A player sender.
    pub fn from_player(player: Arc<dyn LocalPlayer>, is_admin: bool) -> Self {
        let world = player.world_name();
        let name = player.name();
        Self {
            name,
            player: Some(player),
            world: Some(world),
            is_admin,
        }
    }
}

impl std::fmt::Debug for PumpkinActor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PumpkinActor")
            .field("name", &self.name)
            .field("player", &self.player.is_some())
            .finish()
    }
}

impl Actor for PumpkinActor {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn is_player(&self) -> bool {
        self.player.is_some()
    }

    fn unique_id(&self) -> Option<Uuid> {
        self.player.as_ref().map(|p| p.unique_id())
    }

    fn world_name(&self) -> Option<String> {
        self.world.clone()
    }

    fn location(&self) -> Option<Location> {
        self.player.as_ref().map(|p| p.location())
    }

    fn has_permission(&self, permission: &str) -> bool {
        self.player
            .as_ref()
            .is_some_and(|p| p.has_permission(permission))
    }

    fn is_admin(&self) -> bool {
        self.is_admin
    }

    fn as_player(&self) -> Option<Arc<dyn LocalPlayer>> {
        self.player.clone()
    }

    fn print_raw(&self, message: &str) {
        match &self.player {
            Some(player) => player.print_raw(message),
            None => log_with_prefix(
                pumpkin_plugin_api::logging::LogLevel::Info,
                &self.name,
                message,
            ),
        }
    }

    fn print_component(&self, component: &TextComponent) {
        match &self.player {
            Some(player) => player.print_component(component),
            None => log_with_prefix(
                pumpkin_plugin_api::logging::LogLevel::Info,
                &self.name,
                &wg_text::to_legacy_string(component),
            ),
        }
    }

    fn print_info(&self, message: &str) {
        log_with_prefix(
            pumpkin_plugin_api::logging::LogLevel::Info,
            &self.name,
            message,
        );
    }

    fn print_warning(&self, message: &str) {
        log_with_prefix(
            pumpkin_plugin_api::logging::LogLevel::Warn,
            &self.name,
            message,
        );
    }

    fn print_error(&self, message: &str) {
        log_with_prefix(
            pumpkin_plugin_api::logging::LogLevel::Error,
            &self.name,
            message,
        );
    }
}

/// Build a `LocalPlayer` for every online player on `server`.
pub fn online_players(server: &Arc<Server>) -> Vec<Arc<dyn LocalPlayer>> {
    server
        .get_all_players()
        .into_iter()
        .map(|p| Arc::new(PumpkinPlayer::new(p, server.clone())) as Arc<dyn LocalPlayer>)
        .collect()
}

#[cfg(test)]
mod world_name_tests {
    use super::region_world_name;

    #[test]
    fn dimensions_with_the_same_host_level_name_have_separate_region_keys() {
        assert_eq!(region_world_name("world", "minecraft:overworld"), "world");
        assert_eq!(
            region_world_name("world", "minecraft:the_nether"),
            "world_nether"
        );
        assert_eq!(
            region_world_name("world", "minecraft:the_end"),
            "world_the_end"
        );
        assert_eq!(region_world_name("other", "minecraft:overworld"), "other");
        assert_eq!(
            region_world_name("world", "plugin:moon/base"),
            "world_plugin_moon_base"
        );
    }
}
