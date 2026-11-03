//! Player abstractions.
//!
//! [`LocalPlayer`] is the port of `com.sk89q.worldguard.LocalPlayer` — the
//! player-side surface WorldGuard's sessions, regions and domains need.
//! [`Actor`] is the command-sender surface from WorldEdit.

use std::sync::Arc;

use uuid::Uuid;

use crate::text::TextComponent;
use crate::util::locations::Location;

/// A player's game mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GameMode {
    Creative,
    Survival,
    Adventure,
    Spectator,
}

impl GameMode {
    /// The registry id used by the `game-mode` flag (`RegistryFlag<GameMode>`).
    pub fn id(&self) -> &'static str {
        match self {
            GameMode::Creative => "creative",
            GameMode::Survival => "survival",
            GameMode::Adventure => "adventure",
            GameMode::Spectator => "spectator",
        }
    }

    /// Look a game mode up by registry id.
    pub fn from_id(id: &str) -> Option<Self> {
        match id.to_ascii_lowercase().as_str() {
            "creative" => Some(GameMode::Creative),
            "survival" => Some(GameMode::Survival),
            "adventure" => Some(GameMode::Adventure),
            "spectator" => Some(GameMode::Spectator),
            _ => None,
        }
    }

    /// All game modes in registry order.
    pub fn values() -> [Self; 4] {
        [
            GameMode::Creative,
            GameMode::Survival,
            GameMode::Adventure,
            GameMode::Spectator,
        ]
    }
}

/// The weather a player is locked to by the `weather-lock` flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WeatherType {
    Clear,
    Downfall,
    Thunder,
}

impl WeatherType {
    /// The registry id used by the `weather-lock` flag.
    pub fn id(&self) -> &'static str {
        match self {
            WeatherType::Clear => "clear",
            WeatherType::Downfall => "rain",
            WeatherType::Thunder => "thunder",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.to_ascii_lowercase().as_str() {
            "clear" => Some(WeatherType::Clear),
            "rain" | "downfall" => Some(WeatherType::Downfall),
            "thunder" => Some(WeatherType::Thunder),
            _ => None,
        }
    }

    pub fn values() -> [Self; 3] {
        [
            WeatherType::Clear,
            WeatherType::Downfall,
            WeatherType::Thunder,
        ]
    }
}

/// The player-side surface WorldGuard needs.
///
/// `Location` is resolved by world *name* so that this trait stays free of
/// platform types; the Pumpkin implementation resolves the name against its
/// live worlds.
pub trait LocalPlayer: Send + Sync + std::fmt::Debug {
    fn name(&self) -> String;
    fn unique_id(&self) -> Uuid;

    /// The name of the world the player is currently in.
    fn world_name(&self) -> String;
    fn location(&self) -> Location;

    fn has_permission(&self, permission: &str) -> bool;
    fn has_group(&self, group: &str) -> bool;

    fn kick(&self, message: &str);
    fn ban(&self, message: &str);

    fn health(&self) -> f64;
    fn set_health(&self, health: f64);
    fn max_health(&self) -> f64;

    fn food_level(&self) -> i32;
    fn set_food_level(&self, level: i32);
    fn saturation(&self) -> f64;
    fn set_saturation(&self, saturation: f64);
    fn exhaustion(&self) -> f64;
    fn set_exhaustion(&self, exhaustion: f64);

    fn game_mode(&self) -> GameMode;
    fn set_game_mode(&self, mode: GameMode);

    fn fire_ticks(&self) -> i32;
    fn set_fire_ticks(&self, ticks: i32);
    fn reset_fall_distance(&self);

    fn player_weather(&self) -> WeatherType;
    fn player_weather_override(&self) -> Option<WeatherType> {
        Some(self.player_weather())
    }
    fn set_player_weather(&self, weather: WeatherType);
    fn reset_player_weather(&self);

    fn is_player_time_relative(&self) -> bool;
    fn player_time_offset(&self) -> i64;
    fn set_player_time(&self, time: i64, relative: bool);
    fn reset_player_time(&self);

    /// Teleport with the two messages WorldGuard shows on success/failure.
    fn teleport(&self, location: &Location, success: Option<&str>, fail: Option<&str>);

    /// Whether the player is a non-player "fake player" (a bot or NPC).
    fn is_npc(&self) -> bool {
        false
    }

    /// Whether the player is an operator (OP level 3+).
    fn is_op(&self) -> bool {
        false
    }

    // ------------------------------------------------------------- messaging

    /// Send a message, applying colour macros and macros.
    fn print_raw(&self, message: &str);

    /// Send a pre-built component.
    fn print_component(&self, component: &TextComponent);

    /// Send a debug message (only visible with debug output enabled).
    fn print_debug(&self, message: &str);

    fn print_info(&self, message: &str);
    fn print_warning(&self, message: &str);
    fn print_error(&self, message: &str);

    /// Show a title with an optional subtitle.
    fn send_title(&self, title: &str, subtitle: Option<&str>);
}

/// The command-sender surface, ported from WorldEdit's `Actor`.
///
/// WorldGuard branches on whether the sender is a player in several places
/// (`hasPatternPermission` grants the console full power, `tryMonoSpacing`
/// degrades output for non-players), so the distinction is explicit here.
pub trait Actor: Send + Sync + std::fmt::Debug {
    fn name(&self) -> String;
    fn is_player(&self) -> bool;

    /// The sender's UUID, when it has one.
    fn unique_id(&self) -> Option<Uuid>;

    fn world_name(&self) -> Option<String>;
    fn location(&self) -> Option<Location>;

    fn has_permission(&self, permission: &str) -> bool;

    /// Whether the sender bypasses ordinary permission checks (console, ops).
    fn is_admin(&self) -> bool {
        !self.is_player()
    }

    fn as_player(&self) -> Option<Arc<dyn LocalPlayer>>;

    fn print_raw(&self, message: &str);
    fn print_component(&self, component: &TextComponent);
    fn print_info(&self, message: &str);
    fn print_warning(&self, message: &str);
    fn print_error(&self, message: &str);

    /// Raise a permission failure, mirroring `Actor#checkPermission`.
    ///
    /// Implementations are expected to return the user-facing
    /// `"You don't have permission to do that."`.
    fn check_permission(&self, permission: &str) -> Result<(), String> {
        if self.has_permission(permission) {
            Ok(())
        } else {
            Err(format!(
                "You don't have permission to do that. ({permission})"
            ))
        }
    }
}

/// A console or command-block sender, useful for tests and for the Pumpkin
/// platform's non-player command sources.
#[derive(Clone, Debug)]
pub struct ConsoleActor {
    name: String,
}

impl ConsoleActor {
    pub fn named_actor(name: impl Into<String>) -> Arc<dyn Actor> {
        Arc::new(Self { name: name.into() })
    }
}

impl Actor for ConsoleActor {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn is_player(&self) -> bool {
        false
    }

    fn unique_id(&self) -> Option<Uuid> {
        None
    }

    fn world_name(&self) -> Option<String> {
        None
    }

    fn location(&self) -> Option<Location> {
        None
    }

    fn has_permission(&self, _permission: &str) -> bool {
        true
    }

    fn as_player(&self) -> Option<Arc<dyn LocalPlayer>> {
        None
    }

    fn print_raw(&self, message: &str) {
        println!("{message}");
    }

    fn print_component(&self, component: &TextComponent) {
        println!("{component}");
    }

    fn print_info(&self, message: &str) {
        println!("{message}");
    }

    fn print_warning(&self, message: &str) {
        println!("{message}");
    }

    fn print_error(&self, message: &str) {
        println!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_mode_ids_round_trip() {
        for mode in GameMode::values() {
            assert_eq!(GameMode::from_id(mode.id()), Some(mode));
        }
        assert_eq!(GameMode::from_id("nope"), None);
        assert_eq!(GameMode::from_id("CREATIVE"), Some(GameMode::Creative));
    }

    #[test]
    fn weather_type_ids_round_trip() {
        for weather in WeatherType::values() {
            assert_eq!(WeatherType::from_id(weather.id()), Some(weather));
        }
        assert_eq!(
            WeatherType::from_id("downfall"),
            Some(WeatherType::Downfall)
        );
    }

    #[test]
    fn console_has_full_permission() {
        let console = ConsoleActor::named_actor("CONSOLE");
        assert!(console.has_permission("worldguard.region.define"));
        assert!(!console.is_player());
        assert!(console.is_admin());
        assert!(console.check_permission("anything").is_ok());
    }
}
