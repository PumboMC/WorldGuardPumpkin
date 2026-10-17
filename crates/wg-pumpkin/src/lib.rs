//! WorldGuard for PumpkinMC.
//!
//! A port of EngineHub's WorldGuard to a Pumpkin WASM plugin. The port is
//! split in two crates:
//!
//! * [`wg_core`] — the whole of WorldGuard's behaviour, with no dependency on
//!   the host. This is where the flag table, the region geometry, the flag
//!   resolution algorithm, the YAML persistence and the session handlers live,
//!   and it is covered by unit tests that run natively.
//! * `wg-pumpkin` (this crate) — the seam. It adapts Pumpkin's player, world,
//!   text and event handles onto the `wg-core` SPI, and supplies the
//!   `/rg` and `/wg` command trees.
//!
//! ## Host constraints worth knowing before reading further
//!
//! Pumpkin's plugin system shapes what is possible here, and these are
//! properties of the host rather than choices made in this port:
//!
//! * Plugin code is **synchronous only**, and only one plugin root call runs
//!   at a time server-wide. There is no safe way to hand work to a background
//!   task and have the rest of the plugin observe the result.
//! * **Non-blocking event handlers have their return value discarded.** Every
//!   handler that needs to cancel an event registers with `blocking = true`.
//! * **`EventPriority` is recorded but not used for ordering.** Handlers run in
//!   registration order, so this port registers its listeners in the order the
//!   Java listeners are declared rather than relying on priorities.
//! * Several events declared in Pumpkin's WIT are never fired by `pumpkin-core`
//!   (`sign-change`, `block-physics`, `block-grow`, the `hanging-*` family and
//!   others). Listeners are still registered for them: they are correct, and
//!   they start working if the host ever fires them.
//! * Only the `data/` WASI preopen is reachable, which is the plugin's config
//!   directory.

mod claims;
mod commands;
mod damage;
mod events;
/// Selection-driven `/rg` subcommands.
mod members;
mod nature;
mod nodes;
mod perms;
mod platform;
mod player;
mod region_ops;
mod region_players;
mod regions;
mod text;
/// Talks to WorldEdit over the host's IPC interface.
mod worldedit;

use std::sync::{Arc, OnceLock};

use pumpkin_plugin_api::{Context, Plugin, PluginMetadata, Result};
use wg_core::protection::flags::registry::SimpleFlagRegistry;
use wg_core::world_guard::WorldGuard;

/// The plugin name.
///
/// Also the permission namespace: the host requires every registered permission
/// node to start with this followed by a colon, matched case-sensitively.
pub const PLUGIN: &str = "worldguard";

/// The loaded WorldGuard instance.
///
/// A plugin is constructed once by `register_plugin!` and every callback then
/// runs on `&self`, so the core lives behind a `OnceLock` rather than being
/// owned by the plugin struct.
static CORE: OnceLock<Arc<std::sync::Mutex<WorldGuard>>> = OnceLock::new();

/// The platform installed by `on_load`.
///
/// `wg-core` looks the platform up through its own global, so this is only
/// here so that event handlers can reach the same instance the core holds.
static PLATFORM: OnceLock<Arc<platform::PumpkinPlatform>> = OnceLock::new();

/// The per-player sessions, created by `on_load`.
///
/// `/rg toggle-bypass` writes through this and `Guard::allows` reads from it, which is
/// what makes the toggle do something: consulting the bypass permission on its own would
/// ignore a player who has turned their bypass off.
static SESSIONS: OnceLock<Arc<wg_core::session::SessionManager>> = OnceLock::new();

/// The shared WorldGuard core.
///
/// # Panics
/// If called before `on_load` has run.
pub fn core() -> Arc<std::sync::Mutex<WorldGuard>> {
    CORE.get()
        .expect("WorldGuard core is initialized in on_load")
        .clone()
}

/// The installed platform.
///
/// # Panics
/// If called before `on_load` has run.
pub fn platform() -> Arc<platform::PumpkinPlatform> {
    PLATFORM
        .get()
        .expect("WorldGuard platform is installed in on_load")
        .clone()
}

/// The session manager, which owns each player's bypass state.
///
/// Java's `AbstractSessionManager` is reached through the platform
/// (`getPlatform().getSessionManager()`); here it is a plugin global, which is
/// the same lifetime — `on_load` creates it and nothing tears it down.
pub fn sessions() -> Arc<wg_core::session::SessionManager> {
    SESSIONS
        .get()
        .expect("the session manager is created in on_load")
        .clone()
}

struct WorldGuardPumpkin;

impl Plugin for WorldGuardPumpkin {
    fn new() -> Self {
        Self
    }

    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            name: PLUGIN.to_string(),
            version: env!("CARGO_PKG_VERSION").into(),
            authors: vec!["Rennex07".into()],
            description: "Region-based building protection.".into(),
            // `/rg claim`, `/rg create`, `/rg expand` and `/rg shrink` act on
            // the player's WorldEdit selection, which is fetched over IPC. The
            // dependency is load-order only -- it does not grant API access --
            // so it guarantees WorldEdit is loaded before this plugin is, which
            // is what the IPC round trip needs.
            dependencies: vec!["WorldEditPumpkin".to_string()],
            permissions: vec![
                // The `data/` preopen is the plugin's only filesystem, and it
                // holds config, `regions.yml` and the blacklists.
                pumpkin_plugin_api::permissions::FS_READ_DATA.into(),
                pumpkin_plugin_api::permissions::FS_WRITE_DATA.into(),
            ],
        }
    }

    fn on_load(&self, context: Context) -> Result<()> {
        let data_folder = context.get_data_folder();

        // Warnings are routed to Pumpkin's logger rather than to stdout, which
        // the WASI sandbox does not surface.
        wg_core::world_guard::set_warning_sink(Box::new(|message| {
            pumpkin_plugin_api::logging::log(
                pumpkin_plugin_api::logging::LogLevel::Warn,
                &format!("[WorldGuard] {message}"),
            );
        }));
        // Clone the handle out of `context` so the sink does not borrow it.
        let server = context.get_server();
        wg_core::world_guard::set_notification_sink(Box::new(move |component| {
            for player in server.get_all_players() {
                player.send_system_message(text::to_pumpkin(component), false);
            }
        }));

        let flags = Arc::new(SimpleFlagRegistry::new());
        let platform = Arc::new(platform::PumpkinPlatform::new(
            context.get_server(),
            std::path::PathBuf::from(&data_folder),
            flags.clone(),
        ));

        let mut guard = WorldGuard::new();
        guard.setup(platform.clone());

        let core = Arc::new(std::sync::Mutex::new(guard));
        let _ = CORE.set(core);
        let _ = PLATFORM.set(platform);

        // The session manager, which `/rg bypass` writes to and the listeners read from.
        // `regions.disable-bypass-by-default` is read here rather than at each lookup
        // because it seeds every new session, which is what `Session`'s Java constructor
        // does with it.
        let sessions = Arc::new(wg_core::session::SessionManager::new());
        sessions.set_disable_default_bypass(
            crate::platform()
                .configuration()
                .global()
                .read_boolean("regions.disable-bypass-by-default", false),
        );
        let _ = SESSIONS.set(sessions);

        // Permissions first: `register_command` attaches a `has_permission`
        // requirement, and an unregistered node hides the command from
        // everyone.
        let node_count = nodes::register_all(&context);

        events::register_all(&context);
        commands::register_all(&context);

        pumpkin_plugin_api::logging::log(
            pumpkin_plugin_api::logging::LogLevel::Info,
            &format!("WorldGuard: {node_count} permission node(s) registered"),
        );

        pumpkin_plugin_api::logging::log(
            pumpkin_plugin_api::logging::LogLevel::Info,
            &format!("WorldGuard {} enabled", env!("CARGO_PKG_VERSION")),
        );
        Ok(())
    }

    fn on_unload(&self, _context: Context) -> Result<()> {
        if let Some(platform) = PLATFORM.get() {
            use wg_core::platform::WorldGuardPlatform;
            platform.unload();
        }
        Ok(())
    }
}

pumpkin_plugin_api::register_plugin!(WorldGuardPumpkin);
