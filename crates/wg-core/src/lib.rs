//! `wg-core` — the platform-independent core of the WorldGuard port for
//! PumpkinMC.
//!
//! This crate is a faithful Rust transcription of WorldGuard's
//! `worldguard-core` module. It deliberately contains no Pumpkin (or any other
//! server) types: everything that needs a live world, player or event source
//! goes through the [`platform::WorldGuardPlatform`] trait, which the
//! `wg-pumpkin` crate implements.
//!
//! The split exists so that the parts of WorldGuard with real algorithmic
//! content — region geometry, the flag precedence calculator, the session
//! handlers, the YAML region/config formats — can be built and unit-tested
//! natively on the host rather than only inside a WebAssembly sandbox.
//!
//! # Layout
//!
//! Mirroring the Java package tree:
//!
//! | Module | Java counterpart |
//! |---|---|
//! | [`util`] | `com.sk89q.worldguard.util` |
//! | [`yaml`] | `com.sk89q.util.yaml` (WorldEdit) |
//! | [`domains`] | `com.sk89q.worldguard.domains` |
//! | [`protection::flags`] | `com.sk89q.worldguard.protection.flags` |
//! | [`protection::regions`] | `com.sk89q.worldguard.protection.regions` |
//! | [`protection::managers`] | `com.sk89q.worldguard.protection.managers` |
//! | [`protection::association`] | `com.sk89q.worldguard.protection.association` |
//! | [`session`] | `com.sk89q.worldguard.session` |
//! | [`blacklist`] | `com.sk89q.worldguard.blacklist` |
//! | [`chest`] | `com.sk89q.worldguard.chest` |
//! | [`config`] | `com.sk89q.worldguard.config` |
//! | [`internal`] | `com.sk89q.worldguard.internal` |

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

pub mod blacklist;
pub mod chest;
pub mod config;
pub mod domains;
pub mod internal;
pub mod local_player;
pub mod platform;
pub mod protection;
pub mod session;
pub mod text;
pub mod util;
pub mod world_guard;
pub mod yaml;

pub use local_player::LocalPlayer;
pub use world_guard::WorldGuard;
