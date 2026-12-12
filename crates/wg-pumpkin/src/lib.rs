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
//! * Callbacks are **async** and may overlap: a suspended callback can be
//!   re-entered by another one. `wg-core` stays synchronous, so no lock is ever
//!   held across an `.await`, and host calls that the API made async are either
//!   awaited by the callback or started with [`spawn`] from synchronous code.
//! * Permission checks are async on the host. [`player::PumpkinPlayer`]
//!   resolves the nodes a callback needs before it enters `wg-core`; see there.
//! * **Only blocking handlers may edit an event.** Every handler that needs to
//!   cancel an event registers with `blocking = true`.
//! * Declared events do not guarantee live coverage. Several are never fired,
//!   and some lack enough world or cause information for independent flags.
//! * Only the `data/` WASI preopen is reachable, which is the plugin's config
//!   directory.

mod capabilities;
mod claims;
mod commands;
mod damage;
mod entities;
mod events;
mod explosion;
mod flag_args;
mod flag_helper;
/// Selection-driven `/rg` subcommands.
mod members;
mod nature;
mod nodes;
mod perms;
mod pistons;
mod platform;
mod player;
mod region_ops;
mod region_players;
mod regions;
mod sessions;
mod text;
/// Talks to WorldEdit over the host's IPC interface.
mod worldedit;

use std::sync::{Arc, OnceLock};

use pumpkin_plugin_api::{Context, Plugin, PluginMetadata, Result};
use wg_core::world_guard::WorldGuard;

/// The plugin name.
///
/// Also the permission namespace: the host requires every registered permission
/// node to start with this followed by a colon, matched case-sensitively.
pub const PLUGIN: &str = "worldguard";

static CORE: OnceLock<Arc<std::sync::Mutex<WorldGuard>>> = OnceLock::new();

static PLATFORM: OnceLock<Arc<platform::PumpkinPlatform>> = OnceLock::new();

static SESSIONS: OnceLock<Arc<wg_core::session::SessionManager>> = OnceLock::new();

pub fn core() -> Arc<std::sync::Mutex<WorldGuard>> {
    CORE.get()
        .expect("WorldGuard core is initialized in on_load")
        .clone()
}

pub fn platform() -> Arc<platform::PumpkinPlatform> {
    PLATFORM
        .get()
        .expect("WorldGuard platform is installed in on_load")
        .clone()
}

pub fn sessions() -> Arc<wg_core::session::SessionManager> {
    SESSIONS
        .get()
        .expect("the session manager is created in on_load")
        .clone()
}

/// Start a host call from synchronous code without waiting for it.
///
/// The future runs on the current callback's task and may finish after the
/// callback has returned its result to the host.
pub(crate) fn spawn(future: impl std::future::Future<Output = ()> + 'static) {
    drop(wit_bindgen::spawn_local(future));
}

struct WorldGuardPumpkin;

impl Plugin for WorldGuardPumpkin {
    fn new() -> Self {
        Self
    }

    async fn handle_ipc_message(
        &self,
        sender: pumpkin_plugin_api::ipc::PluginId,
        message: pumpkin_plugin_api::ipc::IpcMessage,
    ) -> Result<pumpkin_plugin_api::ipc::IpcMessage> {
        if sender != worldedit::WORLDEDIT {
            return Err("Only WorldEdit may request edit authorization".into());
        }
        if PLATFORM.get().is_none() || SESSIONS.get().is_none() {
            return Err("WorldGuard is not initialized; edit refused".into());
        }
        worldedit::authorize_edit(&message).await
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
            dependencies: vec![worldedit::WORLDEDIT.to_string()],
            permissions: vec![
                // The `data/` preopen is the plugin's only filesystem, and it
                // holds config, `regions.yml` and the blacklists.
                pumpkin_plugin_api::permissions::FS_READ_DATA.into(),
                pumpkin_plugin_api::permissions::FS_WRITE_DATA.into(),
            ],
        }
    }

    async fn on_load(&self, context: Context) -> Result<()> {
        // Activate before storage loading. The write guard stays required if this
        // plugin later fails/unloads, and IPC errors then refuse edits.
        let activated =
            pumpkin_plugin_api::ipc::send_ipc_message(worldedit::WORLDEDIT.to_string(), vec![1, 3])
                .await;
        if !matches!(activated, Ok(Ok(answer)) if answer == [1, 2]) {
            return Err("WorldEdit's protection bridge is missing/incompatible. Install matching WorldEdit and WorldGuard builds.".into());
        }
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
            for player in server
                .get_all_players()
                .into_iter()
                .filter(player::receives_notifications)
            {
                player.send_system_message(text::to_pumpkin(component), false);
            }
        }));

        // Commands and persistence must use the same registry. A separate empty
        // registry silently omitted every flag saved in a brand-new world.
        let mut guard = WorldGuard::new();
        let flags = Arc::clone(guard.flag_registry());
        let platform = Arc::new(platform::PumpkinPlatform::new(
            context.get_server(),
            std::path::PathBuf::from(&data_folder),
            flags.clone(),
        )?);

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
        commands::register_all(&context).await;
        sessions::register(&context);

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

    async fn on_unload(&self, _context: Context) -> Result<()> {
        sessions::stop();
        if let Some(platform) = PLATFORM.get() {
            use wg_core::platform::WorldGuardPlatform;
            platform.unload();
        }
        Ok(())
    }
}

pumpkin_plugin_api::register_plugin!(WorldGuardPumpkin);
