//! The `WorldGuard` singleton, ported from `com.sk89q.worldguard.WorldGuard`.
//!
//! Java reaches for `WorldGuard.getInstance()` from static initialisers
//! throughout the codebase. Rather than a global mutable singleton (which
//! cannot be expressed soundly in Rust across WASM threads), the port keeps an
//! explicitly installed instance that the platform layer sets once at load
//! time; everything else takes `&WorldGuard` explicitly.

use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use crate::local_player::LocalPlayer;
use crate::platform::WorldGuardPlatform;
use crate::protection::flags::registry::SimpleFlagRegistry;
use crate::util::format::replace_color_macros;

/// Warnings raised by `wg-core` itself.
///
/// The plugin host owns the logging pipeline, so `wg-core` forwards its
/// warnings here instead of depending on a logging crate.
type WarningSink = Box<dyn Fn(&str) + Send + Sync>;
static WARNING_SINK: OnceLock<WarningSink> = OnceLock::new();

/// Install the sink that receives `wg-core` warnings.
pub fn set_warning_sink(sink: Box<dyn Fn(&str) + Send + Sync>) {
    let _ = WARNING_SINK.set(sink);
}

/// Emit a warning through the installed sink.
pub fn log_warning(message: &str) {
    match WARNING_SINK.get() {
        Some(sink) => sink(message),
        None => eprintln!("[WorldGuard] {message}"),
    }
}

/// The core object graph.
///
/// Port of `com.sk89q.worldguard.WorldGuard`.
pub struct WorldGuard {
    platform: Option<std::sync::Arc<dyn WorldGuardPlatform>>,
    flag_registry: std::sync::Arc<SimpleFlagRegistry>,
    config_dir: Option<std::path::PathBuf>,
    /// Set once `setup()` has run, mirroring the `load`/`unload` lifecycle.
    loaded: std::sync::atomic::AtomicBool,
}

impl std::fmt::Debug for WorldGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldGuard")
            .field("loaded", &self.loaded.load(Ordering::Acquire))
            .field("config_dir", &self.config_dir)
            .finish()
    }
}

impl Default for WorldGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl WorldGuard {
    pub fn new() -> Self {
        Self {
            platform: None,
            flag_registry: std::sync::Arc::new(SimpleFlagRegistry::new()),
            config_dir: None,
            loaded: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Register the built-in flags and load the platform.
    ///
    /// Port of `WorldGuard#setup`. Java also creates the SQLite profile cache
    /// and profile service here; the Pumpkin plugin API exposes no profile
    /// lookup, so those steps are omitted.
    pub fn setup(&mut self, platform: std::sync::Arc<dyn WorldGuardPlatform>) {
        crate::protection::flags::builtin::register_all(self.flag_registry.as_ref());

        if let Err(parent) = std::fs::create_dir_all(platform.config_dir().join("cache")) {
            log_warning(&format!(
                "Failed to create the profile cache directory: {parent}"
            ));
        }

        self.config_dir = Some(platform.config_dir());
        let weak = std::sync::Arc::downgrade(&platform);
        platform.load();
        self.platform = Some(platform);
        self.loaded
            .store(true, std::sync::atomic::Ordering::Release);
        // The notification and session hooks read the installed platform, so
        // the weak handle is published after `load()` succeeds.
        *INSTALLED_PLATFORM
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(weak);
        *FLAG_REGISTRY
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(Arc::downgrade(&self.flag_registry));
    }

    /// The platform, or `None` when `setup` has not run.
    pub fn platform(&self) -> Option<&std::sync::Arc<dyn WorldGuardPlatform>> {
        self.platform.as_ref()
    }

    /// The platform, panicking with Java's own message when absent.
    pub fn require_platform(&self) -> &std::sync::Arc<dyn WorldGuardPlatform> {
        self.platform
            .as_ref()
            .expect("WorldGuard is not enabled, unable to access the platform.")
    }

    pub fn flag_registry(&self) -> &std::sync::Arc<SimpleFlagRegistry> {
        &self.flag_registry
    }

    pub fn config_dir(&self) -> Option<&std::path::PathBuf> {
        self.config_dir.as_ref()
    }

    /// Mirror `WorldGuardPlugin.onEnable`'s final step: freeze the registry so
    /// no further flags can be registered.
    pub fn freeze_flag_registry(&self) {
        self.flag_registry.set_initialized(true);
    }

    /// Port of `WorldGuard#checkPlayer`.
    pub fn check_player(
        &self,
        sender: &std::sync::Arc<dyn crate::local_player::Actor>,
    ) -> Result<std::sync::Arc<dyn LocalPlayer>, String> {
        sender
            .as_player()
            .ok_or_else(|| "A player is expected.".to_string())
    }

    /// Tear down, mirroring `WorldGuard#disable`.
    ///
    /// Java also shuts down the bounded task pool and cancels its queued
    /// tasks; the plugin API has no equivalent, so those steps are omitted.
    pub fn disable(&self) {
        if let Some(platform) = &self.platform {
            platform.unload();
        }
        self.loaded
            .store(false, std::sync::atomic::Ordering::Release);
    }

    /// Broadcast a notification with colour macros applied, matching
    /// `WorldGuardPlatform#broadcastNotification(String)`.
    pub fn broadcast_notification(&self, message: &str) {
        if let Some(platform) = &self.platform {
            platform.broadcast_notification_raw(&replace_color_macros(message));
        }
    }

    /// The version string WorldGuard reports from `/wg version`.
    ///
    /// The Java implementation reads the plugin jar's manifest; the Pumpkin
    /// plugin API exposes no equivalent, so the build version is returned.
    pub fn version() -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
}

/// Styled notifications raised by `wg-core`.
type NotificationSink = Box<dyn Fn(&crate::text::TextComponent) + Send + Sync>;
static NOTIFICATION_SINK: OnceLock<NotificationSink> = OnceLock::new();

/// Install the sink that receives styled notifications.
pub fn set_notification_sink(sink: Box<dyn Fn(&crate::text::TextComponent) + Send + Sync>) {
    let _ = NOTIFICATION_SINK.set(sink);
}

/// Send a styled notification to every holder of `worldguard.notify`.
///
/// Port of `WorldGuardPlatform#broadcastNotification(TextComponent)`.
pub fn broadcast_component(component: &crate::text::TextComponent) {
    if let Some(sink) = NOTIFICATION_SINK.get() {
        sink(component);
    }
}

/// The flag registry installed by [`WorldGuard::setup`], for the persistence
/// layer.
pub fn installed_flag_registry() -> Option<Arc<SimpleFlagRegistry>> {
    FLAG_REGISTRY
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .and_then(|r| r.upgrade())
}

/// The platform installed by [`WorldGuard::setup`], if any.
pub fn installed_platform() -> Option<std::sync::Arc<dyn WorldGuardPlatform>> {
    INSTALLED_PLATFORM
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .and_then(|p| p.upgrade())
}

// Process-wide rather than thread-local: under WASIp3 each async host callback runs as
// its own task with its own thread-local storage, so a value installed while loading
// would be invisible to every later command and event.
static INSTALLED_PLATFORM: std::sync::RwLock<Option<std::sync::Weak<dyn WorldGuardPlatform>>> =
    std::sync::RwLock::new(None);
static FLAG_REGISTRY: std::sync::RwLock<Option<std::sync::Weak<SimpleFlagRegistry>>> =
    std::sync::RwLock::new(None);

/// The session of `player`, if one exists, so the shared-state helpers can
/// reach it without threading a manager through every call site.
type SessionLookup =
    Box<dyn Fn(&Arc<dyn LocalPlayer>) -> Option<Arc<crate::session::Session>> + Send + Sync>;
static SESSION_LOOKUP: OnceLock<SessionLookup> = OnceLock::new();

/// Install the hook the session handlers use to check invincibility.
pub fn set_session_lookup(hook: SessionLookup) {
    let _ = SESSION_LOOKUP.set(hook);
}

/// Whether `player` is currently invincible.
///
/// Java reaches this through `WorldGuard.getInstance().getGlobalStateManager()
/// .hasGodMode(player)`, which is a session lookup; the plugin layer installs
/// the hook at startup.
pub fn session_invincible(player: &Arc<dyn LocalPlayer>) -> bool {
    SESSION_LOOKUP
        .get()
        .is_some_and(|lookup| lookup(player).is_some_and(|s| s.is_invincible()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protection::flags::registry::FlagRegistry;
    use std::sync::Arc;

    #[derive(Debug)]
    struct NoPlatform;

    impl WorldGuardPlatform for NoPlatform {
        fn platform_name(&self) -> &'static str {
            "Test"
        }
        fn platform_version(&self) -> String {
            "0".to_string()
        }
        fn config_dir(&self) -> std::path::PathBuf {
            std::env::temp_dir()
        }
        fn load(&self) {}
        fn unload(&self) {}
        fn default_game_mode(&self) -> crate::local_player::GameMode {
            crate::local_player::GameMode::Survival
        }
        fn broadcast_notification_raw(&self, _message: &str) {}
        fn broadcast_notification_component(&self, _component: &crate::text::TextComponent) {}
        fn world_names(&self) -> Vec<String> {
            Vec::new()
        }
        fn world_min_y(&self, _world: &str) -> i32 {
            -64
        }
        fn world_max_y(&self, _world: &str) -> i32 {
            320
        }
        fn spawn_protection_bounds(&self, _world: &str) -> Option<((i32, i32), (i32, i32))> {
            None
        }
        fn check_bypass(&self, _player: &dyn LocalPlayer, _world: &str) -> bool {
            false
        }
        fn match_players(
            &self,
            _source: &Arc<dyn crate::local_player::Actor>,
            _filter: &str,
        ) -> Result<Vec<Arc<dyn LocalPlayer>>, String> {
            Ok(Vec::new())
        }
        fn replace_macros(
            &self,
            _actor: &Arc<dyn crate::local_player::Actor>,
            message: &str,
        ) -> String {
            message.to_string()
        }
        fn region_container(&self) -> Arc<crate::protection::managers::RegionContainer> {
            Arc::new(crate::protection::managers::RegionContainer::new())
        }
    }

    #[test]
    fn setup_registers_the_builtin_flags() {
        let mut wg = WorldGuard::new();
        assert_eq!(wg.flag_registry().size(), 0);
        wg.setup(Arc::new(NoPlatform));
        assert_eq!(wg.flag_registry().size(), 103);
    }

    #[test]
    fn freezing_blocks_further_registration() {
        let mut wg = WorldGuard::new();
        wg.setup(Arc::new(NoPlatform));
        wg.freeze_flag_registry();
        use crate::protection::flags::Flag;
        let extra: Arc<dyn Flag> =
            Arc::new(crate::protection::flags::BooleanFlag::new("extra", None));
        assert!(wg.flag_registry().register(extra).is_err());
    }

    #[test]
    fn disable_unloads_the_platform() {
        let mut wg = WorldGuard::new();
        wg.setup(Arc::new(NoPlatform));
        wg.disable();
        assert!(!wg.loaded.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn check_player_rejects_non_players() {
        let wg = WorldGuard::new();
        let console = crate::local_player::ConsoleActor::named_actor("CONSOLE");
        assert!(wg.check_player(&console).is_err());
    }
}
