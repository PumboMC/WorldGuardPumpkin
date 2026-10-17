//! The `/rg` subcommands that need a player: `select`, `teleport` and `toggle-bypass`.
//!
//! Ports of the three branches of WorldGuard 7.0.20's `RegionCommands` that Java guards
//! with `worldGuard.checkPlayer(sender)`. They are separate from [`crate::region_ops`]
//! because they are the only commands here that reach WorldEdit or the host's player
//! movement, and both of those want an owned player rather than a sender.

use std::sync::Arc;

use pumpkin_plugin_api::Server;
use pumpkin_plugin_api::command::{CommandError, CommandSender, ConsumedArgs};
use pumpkin_plugin_api::commands::CommandHandler;
use wg_core::local_player::{GameMode, LocalPlayer};
use wg_core::protection::flags::value::FlagValue;
use wg_core::protection::flags::{Flag, builtin};
use wg_core::protection::regions::ProtectedRegion;
use wg_core::util::locations::Location;

use crate::player::PumpkinPlayer;
use crate::player::legacy;
use crate::region_ops::{existing_region, manager_of, region_here, word};
use crate::regions::fail;

/// The player behind a sender, or `None` for the console and the other non-players.
///
/// Java's `WorldGuard#checkPlayer` reports `"A player is expected."`; this returns the
/// answer instead so each caller can word its own failure around it.
fn player_of(sender: &CommandSender) -> Option<Arc<PumpkinPlayer>> {
    Some(Arc::new(PumpkinPlayer::new(
        sender.as_player()?,
        crate::platform().server(),
    )))
}

/// Refuse a non-player the way `worldGuard.checkPlayer(sender)` does.
fn require_player(sender: &CommandSender) -> Result<Arc<PumpkinPlayer>, CommandError> {
    player_of(sender).ok_or_else(|| CommandError::CommandFailed(legacy("A player is expected.")))
}

/// `/rg select [id]`
///
/// Aliases `select`, `sel` and `s`. Java's usage is `[-w <world>] [id]`: the world switch
/// is not expressible here, so the sender's own world is used, which is what `-w` defaults
/// to.
///
/// Port of `RegionCommands#select`, which ends in `RegionCommandsBase#setPlayerSelection`:
/// the region's bounds become the player's WorldEdit selection. Java also calls
/// `explainRegionAdjust`, which reports only when the selector had to move a point to fit; a
/// cuboid never does, so there is nothing for it to say.
pub struct Select;

impl CommandHandler for Select {
    fn handle(
        &self,
        sender: CommandSender,
        _server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let player = require_player(&sender)?;
        let manager = manager_of(&sender)?;
        let region = match word(&args, "id") {
            // Java passes `false` here: `/rg select __global__` is refused, because a
            // world-wide region has no selection it could sensibly become.
            Some(id) => existing_region(&manager, &id, false)?,
            None => region_here(&sender, &manager, false, Some("/rg select %id%"))?,
        };

        // Java checks this *after* the lookup, so a region you cannot see is reported as
        // missing rather than as forbidden. The order is kept.
        let server = crate::platform().server();
        if !crate::perms::has_pattern_permission(&sender, &server, "select", &region) {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let min = region.minimum_point();
        let max = region.maximum_point();
        if let Err(problem) = crate::worldedit::set_player_selection(
            &player.name(),
            &player.world_name(),
            (min.x, min.y, min.z),
            (max.x, max.y, max.z),
        ) {
            // A failed exchange is the server's problem rather than the player's, so it is
            // logged as well as reported.
            pumpkin_plugin_api::logging::log(
                pumpkin_plugin_api::logging::LogLevel::Warn,
                &format!("[WorldGuard] {problem}"),
            );
            return fail("WorldEdit is not available, so the selection cannot be set.");
        }

        sender.send_message(legacy(&format!(
            "Region selected as {}",
            region.region_type().name()
        )));
        Ok(0)
    }
}

/// Java's `FlagValueCalculator#getEffectiveFlagOf`: the nearest ancestor — starting with
/// `region` itself — that sets `flag`.
///
/// Java walks up the parent chain and returns the first hit. It does *not* fall back to the
/// global region, and it does not substitute the flag's default: a flag unset everywhere in
/// the chain is genuinely absent, which is what makes `/rg teleport` report "no teleport
/// point associated" instead of silently going somewhere.
fn effective_flag(region: &Arc<ProtectedRegion>, flag: &Arc<dyn Flag>) -> Option<FlagValue> {
    let mut current = Some(region.clone());
    while let Some(candidate) = current {
        if let Some(value) = candidate.flag(flag) {
            return Some(value);
        }
        current = candidate.parent();
    }
    None
}

/// Which of the three `/rg teleport` flavours to run.
///
/// Java expresses this with the `-c` and `-s` flags on one command. A flag cannot be
/// optional in this tree, so the three become separate nodes and `Mode` carries the
/// difference.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// No flag: the `teleport` location flag.
    Teleport,
    /// `-s`: the `spawn` location flag.
    Spawn,
    /// `-c`: the region's centre, which Java allows only in Spectator mode.
    Center,
}

/// `/rg teleport <id>`
///
/// Aliases `teleport` and `tp`. Java's usage is `[-w world] [-c|s] <id>`; the world switch
/// is not expressible, so `-c` and `-s` are literals standing immediately before the id.
#[derive(Clone, Copy)]
pub struct Teleport {
    mode: Mode,
}

impl Teleport {
    /// The `/rg teleport <id>` form.
    pub const DEFAULT: Self = Self {
        mode: Mode::Teleport,
    };
    /// The `/rg teleport -s <id>` form.
    pub const SPAWN: Self = Self { mode: Mode::Spawn };
    /// The `/rg teleport -c <id>` form.
    pub const CENTER: Self = Self { mode: Mode::Center };

    /// The flag this mode reads, and what to say when it is unset.
    ///
    /// Java words the two unset cases differently rather than deriving one message from the
    /// flag name, so they are kept apart.
    fn location_flag(self) -> (&'static Arc<dyn Flag>, &'static str) {
        match self.mode {
            Mode::Teleport => (
                &builtin::TELE_LOC,
                "The region has no teleport point associated.",
            ),
            Mode::Spawn => (
                &builtin::SPAWN_LOC,
                "The region has no spawn point associated.",
            ),
            // Never read: the centre is computed, so it cannot be absent.
            Mode::Center => (&builtin::TELE_LOC, "The region has no center point."),
        }
    }
}

impl CommandHandler for Teleport {
    fn handle(
        &self,
        sender: CommandSender,
        _server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let player = require_player(&sender)?;
        let manager = manager_of(&sender)?;

        let Some(id) = word(&args, "id") else {
            return fail("Usage: /rg teleport [-c|-s] <id>");
        };
        // `true`: Java lets `/rg teleport __global__` through, so a player with nowhere to
        // go can still be sent to the world-wide region's teleport point.
        let region = existing_region(&manager, &id, true)?;

        let server = crate::platform().server();
        // `mayTeleportTo` runs first, and for *every* mode
        // (`RegionCommands.java:1169-1171`). Checking only `teleportcenter` for `-c` meant
        // `worldguard.region.teleportcenter.<id>` on its own was enough to move a player
        // into a region they held no `teleport` right on at all.
        if !crate::perms::has_pattern_permission(&sender, &server, "teleport", &region) {
            return fail(crate::region_ops::NO_PERMISSION);
        }
        // `mayTeleportToCenter` is checked *in addition*, and only for `-c`
        // (`RegionCommands.java:1182-1185`).
        if self.mode == Mode::Center
            && !crate::perms::has_pattern_permission(&sender, &server, "teleportcenter", &region)
        {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let destination = match self.mode {
            Mode::Center => {
                // Java refuses a centre teleport outside Spectator, because the middle of a
                // region is usually solid and there is no safe-spot search to fall back on.
                if player.game_mode() != GameMode::Spectator {
                    return fail("Center teleport is only available in Spectator gamemode.");
                }
                centre_of(&player.world_name(), &region)
            }
            _ => {
                let (flag, missing) = self.location_flag();
                let Some(value) = effective_flag(&region, flag) else {
                    return fail(missing);
                };
                let Some(location) = value.as_location() else {
                    return fail(missing);
                };
                // The flag's own facing is kept, as Java's `Location` carries it. The world
                // comes from the flag too, but the sender's is what the command acted on,
                // and the two are the same unless the flag names another world.
                let mut location = location.clone();
                if location.extent.is_empty() {
                    location.extent = player.world_name();
                }
                location
            }
        };

        // `teleport-message` has a default, so Java's `message == null` branch means the
        // flag was *removed*, not that it was never set. Reading the flag alone would
        // therefore make a removed flag look like the default, so the default is spelled out
        // rather than taken off the flag.
        let message = effective_flag(&region, &builtin::TELE_MESSAGE)
            .and_then(|value| match value {
                FlagValue::String(text) => Some(text),
                other => other.as_str().map(str::to_owned),
            })
            .unwrap_or_else(|| builtin::TELE_MESSAGE_DEFAULT.to_string())
            .replace("%id%", region.id());

        player.teleport(
            &destination,
            Some(&message),
            Some(&format!("Unable to teleport to region '{}'.", region.id())),
        );
        Ok(0)
    }
}

/// The centre of a cuboid, as `Region#getCenter` computes it.
///
/// Java's default is three operations and no rounding:
///
/// ```java
/// default Vector3 getCenter() {
///     return getMinimumPoint().add(getMaximumPoint()).toVector3().divide(2);
/// }
/// ```
///
/// The `add` happens in block coordinates and the division in doubles, so the result is the
/// plain midpoint and is **fractional** whenever the region is an odd number of blocks long —
/// a region from 0 to 9 centres on 4.5, not on 4 or 5. WorldGuard then puts that into
/// `new Location(world, region.getCenter(), 0, 0)`, which takes a `Vector3`, so a fractional
/// centre is what a player is actually teleported to.
///
/// Flooring to a block would put them half a block short on every axis at once, which is
/// enough to land them inside the wall next to the region on a build of any thickness.
fn centre_of(world: &str, region: &Arc<ProtectedRegion>) -> Location {
    let min = region.minimum_point();
    let max = region.maximum_point();
    // Widened before the halving: `min + max` can overflow an i32 for a region spanning most
    // of the world, and Java does the addition in doubles too.
    Location::new(
        world,
        (f64::from(min.x) + f64::from(max.x)) / 2.0,
        (f64::from(min.y) + f64::from(max.y)) / 2.0,
        (f64::from(min.z) + f64::from(max.z)) / 2.0,
    )
}

/// What `/rg toggle-bypass` should do with what the sender typed.
///
/// Port of the `argsLength() > 0` branch of `RegionCommands#toggleBypass`
/// (`RegionCommands.java:1229-1237`). `None` is the no-argument case, which Java resolves
/// against the session rather than against the argument list.
///
/// Returns the refusal as a plain message rather than as a [`CommandError`] so that the
/// branch can be stated directly; the caller wraps it.
fn requested_bypass(text: Option<&str>) -> Result<Option<bool>, &'static str> {
    match text {
        // `equalsIgnoreCase`, so `ON` and `Off` behave as they do in Java.
        Some(text) if text.eq_ignore_ascii_case("on") => Ok(Some(true)),
        Some(text) if text.eq_ignore_ascii_case("off") => Ok(Some(false)),
        Some(_) => Err("Allowed optional arguments are: on, off"),
        None => Ok(None),
    }
}

/// `/rg toggle-bypass [on|off]`
///
/// Aliases `toggle-bypass` and `bypass`. Java's usage is `[on|off]` and the argument is
/// optional, so with no argument the state is toggled rather than set.
///
/// The state is registered as an **argument**, not as `on` and `off` literals. Java reads
/// `args.getString(0)`, so `/rg toggle-bypass off` on an already-off session sets bypass
/// off again and changes nothing; with literals the handler cannot tell which one matched,
/// `word(args, "state")` is permanently `None`, and the command always *toggles* — which
/// makes `toggle-bypass off` enable region-protection bypass.
pub struct ToggleBypass;

impl CommandHandler for ToggleBypass {
    fn handle(
        &self,
        sender: CommandSender,
        _server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let player = require_player(&sender)?;

        // Java checks a plain plugin node here rather than a per-region pattern, and spells
        // it with a dot, so it is checked through `has_plugin_permission` rather than
        // taken from `crate::nodes`.
        if !crate::perms::has_plugin_permission(
            &sender,
            &crate::platform().server(),
            "region.toggle-bypass",
        ) {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let as_local = Arc::clone(&player) as Arc<dyn LocalPlayer>;
        let session = crate::sessions().get(&as_local);

        let enable = match requested_bypass(word(&args, "state").as_deref())
            .map_err(|message| CommandError::CommandFailed(legacy(message)))?
        {
            Some(enable) => enable,
            // No argument: toggle. `hasBypassDisabled` is the inverse, which is why the
            // session's own state is the answer rather than a hard-coded `true`.
            None => session.has_bypass_disabled(),
        };

        session.set_bypass_disabled(!enable);
        sender.send_message(legacy(if enable {
            "You are now bypassing region protection (as long as you have permission)."
        } else {
            "You are no longer bypassing region protection."
        }));
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wg_core::util::vector::BlockVector3;

    /// The arithmetic, separated from the region lookup so it can be stated directly.
    fn centre(min: BlockVector3, max: BlockVector3) -> (f64, f64, f64) {
        let region = ProtectedRegion::cuboid("r", min, max).expect("a cuboid");
        let at = centre_of("world", &region);
        (at.x, at.y, at.z)
    }

    #[test]
    fn an_odd_length_region_centres_between_blocks() {
        // 0..=9 is ten blocks, so its midpoint is 4.5. Rounding either way would move the
        // player half a block on all three axes.
        assert_eq!(
            centre(BlockVector3::new(0, 0, 0), BlockVector3::new(9, 9, 9)),
            (4.5, 4.5, 4.5)
        );
    }

    #[test]
    fn an_even_length_region_centres_on_a_block() {
        // 0..=10 is eleven blocks, so 5 exactly.
        assert_eq!(
            centre(BlockVector3::new(0, 0, 0), BlockVector3::new(10, 10, 10)),
            (5.0, 5.0, 5.0)
        );
    }

    #[test]
    fn a_single_block_centres_on_itself() {
        assert_eq!(
            centre(BlockVector3::new(7, 64, -3), BlockVector3::new(7, 64, -3)),
            (7.0, 64.0, -3.0)
        );
    }

    #[test]
    fn a_region_across_the_origin_keeps_its_sign() {
        // The case an integer division gets wrong in both directions: -5..=4 has midpoint
        // -0.5, and `div_euclid` would report -1 while a truncating `/` would report 0.
        assert_eq!(
            centre(BlockVector3::new(-5, -5, -5), BlockVector3::new(4, 4, 4)),
            (-0.5, -0.5, -0.5)
        );
    }

    #[test]
    fn a_world_spanning_region_does_not_overflow() {
        // min + max in i32 overflows here: i32::MIN + i32::MAX wraps to -1 and would
        // report a centre of 0. Java adds in doubles, so the true midpoint is -0.5.
        let at = centre(
            BlockVector3::new(i32::MIN, 0, i32::MIN),
            BlockVector3::new(i32::MAX, 319, i32::MAX),
        );
        assert_eq!(at.0, -0.5, "x should be the true midpoint");
        assert_eq!(at.1, 159.5);
    }

    /// `toggle-bypass` has to honour the word it was given.
    ///
    /// While the command was registered as `on`/`off` *literals*, nothing read the value,
    /// so every invocation fell through to the toggle branch: `/rg toggle-bypass off` on a
    /// session that had not enabled bypass turned it **on**, which is a protection bypass
    /// for anyone holding `worldguard.region.toggle-bypass`. Java's
    /// `arg1.equalsIgnoreCase("on")` (`:1234`) is the whole difference.
    #[test]
    fn toggle_bypass_honours_the_state_it_is_given() {
        assert_eq!(
            requested_bypass(Some("off")),
            Ok(Some(false)),
            "`off` must switch bypass off, not toggle it"
        );
        assert_eq!(
            requested_bypass(Some("on")),
            Ok(Some(true)),
            "`on` must switch bypass on, not toggle it"
        );
    }

    /// Java compares with `equalsIgnoreCase` (`:1231-1234`), which a literal could not do.
    #[test]
    fn toggle_bypass_state_is_case_insensitive_like_javas_equals_ignore_case() {
        for text in ["ON", "On", "oN", "on"] {
            assert_eq!(requested_bypass(Some(text)), Ok(Some(true)), "{text}");
        }
        for text in ["OFF", "Off", "oFf", "off"] {
            assert_eq!(requested_bypass(Some(text)), Ok(Some(false)), "{text}");
        }
    }

    /// No argument is a toggle, which Java resolves against the session
    /// (`:1235-1237`) rather than against the argument list.
    #[test]
    fn toggle_bypass_without_an_argument_is_a_toggle() {
        assert_eq!(requested_bypass(None), Ok(None));
    }

    /// Anything else is refused with Java's sentence (`:1232`).
    #[test]
    fn toggle_bypass_refuses_a_state_that_is_neither_on_nor_off() {
        for text in ["maybe", "", "o", "onn"] {
            let refused = requested_bypass(Some(text));
            assert!(refused.is_err(), "{text:?} should be refused");
        }
    }
}
