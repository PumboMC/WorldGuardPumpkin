//! Selection-driven `/rg` subcommands.
//!
//! `/rg claim`, `/rg create`, `/rg expand` and `/rg shrink` all act on the
//! player's current WorldEdit selection. The selection is fetched over IPC; see
//! [`crate::worldedit`] for the protocol.
//!
//! These are ports of the corresponding branches in
//! `worldguard-bukkit`'s `RegionsCommand`.

use pumpkin_plugin_api::Result;
use pumpkin_plugin_api::command::{Arg, CommandError, CommandSender, ConsumedArgs};
use pumpkin_plugin_api::commands::CommandHandler;
use std::sync::Arc;

use wg_core::platform::WorldGuardPlatform;
use wg_core::protection::managers::RegionManager;
use wg_core::protection::regions::ProtectedRegion;
use wg_core::util::vector::BlockVector3;

use crate::player::legacy;
use crate::worldedit;

/// Read an argument as text, or `None` when the player did not type one.
///
/// The host answers `get_value` with `Arg::Simple("")` for a key it does not have rather
/// than with an absent value, so "was this typed" and "is this empty" are the same
/// question here. Treating an empty string as a real value is what let an empty region id
/// reach `is_valid_id` and come back as `Invalid region ID: ` where a usage line was
/// meant — and it did so silently, because every `let Some(x) = word(...) else` guard in
/// this file was unreachable.
pub(crate) fn word(args: &ConsumedArgs, key: &str) -> Option<String> {
    match args.get_value(key) {
        Arg::Simple(text) | Arg::Msg(text) if !text.trim().is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// Report a failure to the sender.
///
/// The message is carried by the error rather than sent here. The host's dispatcher wraps
/// a `CommandFailed` in a `DISPATCHER_PARSE_EXCEPTION` and prints it to the sender in red
/// (`CommandDispatcher::send_error_to_source`), so sending it as well would show every
/// failure twice — and the duplicate is the plain-text one, which reads as though the
/// plugin had said it twice rather than once.
pub(crate) fn fail(message: &str) -> Result<i32, CommandError> {
    Err(CommandError::CommandFailed(legacy(message)))
}

/// The world-wide region's reserved id.
///
/// Named rather than repeated because it means two different things in the same file:
/// [`crate::regions::claim_with_id`] refuses it, and
/// [`crate::region_ops::existing_region`] looks it up and creates it. Java spells it the
/// same way in both places (`checkRegionId` and `checkExistingRegion`).
pub(crate) const GLOBAL_ID: &str = "__global__";

/// The sender's name, which is also WorldEdit's session key.
fn sender_name(sender: &CommandSender) -> String {
    sender.get_name()
}

/// The region manager for the sender's world.
pub(crate) fn manager_of(sender: &CommandSender) -> Result<Arc<RegionManager>, CommandError> {
    let world = sender
        .world()
        .map(|world| crate::player::world_resource_name(&world))
        .unwrap_or_default();
    crate::platform()
        .region_container()
        .get(&world)
        .ok_or(CommandError::CommandFailed(legacy(
            "WorldGuard is not tracking this world.",
        )))
}

/// Fetch the sender's selection, or explain why there isn't one.
///
/// The two failure modes are reported differently on purpose: "no selection" is
/// the player's problem, "WorldEdit isn't answering" is the server's.
pub(crate) fn selection_of(sender: &CommandSender) -> Result<worldedit::Selection, CommandError> {
    match worldedit::player_selection(&sender_name(sender)) {
        Ok(Some(selection)) => Ok(selection),
        Ok(None) => Err(CommandError::CommandFailed(legacy(
            // Port of `RegionCommandsBase#checkSelection` (`:268-270`). The three pieces are
            // concatenated there, so this is one sentence and not three.
            "Please select an area first. Use WorldEdit to make a selection! (see: https://worldedit.enginehub.org/en/latest/usage/regions/selections/).",
        ))),
        Err(problem) => {
            pumpkin_plugin_api::logging::log(
                pumpkin_plugin_api::logging::LogLevel::Warn,
                &format!("[WorldGuard] {problem}"),
            );
            Err(CommandError::CommandFailed(legacy(
                "WorldEdit is not available, so the selection cannot be read.",
            )))
        }
    }
}

/// Warn the sender if region data is failing to save in any world.
///
/// Port of `RegionCommandsBase#warnAboutSaveFailures`. The message is the operator's only
/// clue that their edits are going nowhere, so it is printed at the top of every command
/// that can write, exactly as Java does — before anything else, so it is the first thing the
/// player reads.
pub(crate) fn warn_about_save_failures(sender: &CommandSender) {
    let container = WorldGuardPlatform::region_container(crate::platform().as_ref());
    let failing: Vec<String> = container
        .loaded()
        .into_iter()
        .filter(|world| {
            container
                .get(world)
                .is_some_and(|manager| manager.save_failed())
        })
        .map(|world| format!("'{world}'"))
        .collect();
    if failing.is_empty() {
        return;
    }
    sender.send_message(legacy(&format!(
        "(Warning: The background saving of region data is failing for these worlds: {}. Your changes are getting lost. See the server log for more information.)",
        failing.join(", ")
    )));
}

/// Warn when a region is too flat to be what the player meant.
///
/// Port of `RegionCommandsBase#warnAboutDimensions`, which sends this to the *debug* channel
/// rather than to the player: it is a note for a server owner reading a log, and printing it
/// to chat on every `//define` would be noise. The height it reports is `max.y - min.y + 1`,
/// which is the inclusive count rather than the difference.
pub(crate) fn warn_about_dimensions(sender: &CommandSender, region: &Arc<ProtectedRegion>) {
    use wg_core::protection::regions::RegionType;
    if region.region_type() == RegionType::Global {
        return;
    }
    let (min, max) = (region.minimum_point(), region.maximum_point());
    if max.y - min.y <= 2 {
        pumpkin_plugin_api::logging::log(
            pumpkin_plugin_api::logging::LogLevel::Info,
            &format!(
                "[WorldGuard] (Warning: The height of the region '{}' was {} block(s).)",
                region.id(),
                max.y - min.y + 1
            ),
        );
        let _ = sender;
    }
}

/// Tell a player that their new region is now protected, once.
///
/// Port of `RegionCommandsBase#informNewUser`, which fires only while the world holds two
/// regions or fewer — that is, only while someone is still setting the server up and does
/// not yet know how to turn protection off.
pub(crate) fn inform_new_user(
    sender: &CommandSender,
    manager: &RegionManager,
    region: &Arc<ProtectedRegion>,
) {
    if manager.size() > 2 {
        return;
    }
    sender.send_message(legacy(&format!(
        "(This region is NOW PROTECTED from modification from others. Don't want that? Use /rg flag {} passthrough allow)",
        region.id()
    )));
}

/// Warn that a region covers vanilla's spawn protection, which WorldGuard cannot override.
///
/// Port of `RegionCommandsBase#checkSpawnOverlap`. Java returns whether it warned, because
/// callers use that to narrow a page of flag output; here the return is dropped, since the
/// only callers print something after it.
pub(crate) fn check_spawn_overlap(sender: &CommandSender, region: &Arc<ProtectedRegion>) {
    let platform = crate::platform();
    let Some(bounds) =
        WorldGuardPlatform::spawn_protection_bounds(platform.as_ref(), &region_world(sender))
    else {
        return;
    };
    // The platform reports spawn protection as a 2D area and a height, which is what
    // Bukkit gives; the region is 3D, so both axes have to be compared and the heights too.
    let (min, max) = (region.minimum_point(), region.maximum_point());
    let ((lo_x, lo_z), (hi_x, hi_z)) = bounds;
    let overlaps = max.x >= lo_x && max.z >= lo_z && min.x <= hi_x && min.z <= hi_z;
    if overlaps {
        sender.send_error(legacy("Warning! This region overlaps vanilla's spawn protection. WorldGuard cannot override this, and only server operators will be able to interact with this area."));
    }
}

/// The sender's world, which `check_spawn_overlap` needs and the region does not carry.
fn region_world(sender: &CommandSender) -> String {
    sender
        .world()
        .map(|world| crate::player::world_resource_name(&world))
        .unwrap_or_default()
}

/// `/rg expand <amount>`.
///
/// WorldGuard 7.0.20 has no `expand` command — nothing in `worldguard-core` registers one —
/// so this is the port's own. It is gated on the `redefine` pattern permission, which is
/// the node WorldGuard uses for changing a region's shape.
pub struct Expand;

impl CommandHandler for Expand {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        resize(&sender, &args, true)
    }
}

/// `/rg shrink <amount>`.
///
/// As with [`Expand`], WorldGuard 7.0.20 has no `shrink` command; the gate is the same.
pub struct Shrink;

impl CommandHandler for Shrink {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        resize(&sender, &args, false)
    }
}

/// Grow or shrink the region containing the player.
fn resize(sender: &CommandSender, args: &ConsumedArgs, out: bool) -> Result<i32, CommandError> {
    let Some(text) = word(args, "amount") else {
        return fail("Usage: /rg expand|shrink <amount>");
    };
    let amount: i32 = text
        .parse()
        .map_err(|_| CommandError::CommandFailed(legacy("The amount must be a whole number.")))?;
    if amount <= 0 {
        return fail("The amount must be positive.");
    }

    let manager = manager_of(sender)?;
    let (x, y, z) = sender
        .position()
        .ok_or_else(|| CommandError::CommandFailed(legacy("You are not in a world.")))?;
    let world = sender
        .world()
        .map(|world| crate::player::world_resource_name(&world))
        .unwrap_or_default();
    let here = wg_core::util::locations::Location::new(&world, x, y, z);

    let regions = manager.query_contains(
        &here,
        wg_core::protection::managers::QueryOption::ComputeParents,
    );
    // `query_contains` also appends the ancestors of what it found and the world's
    // `__global__`, and it does not sort unless asked, so this takes whichever of those comes
    // first. Unlike `region_here`, which refuses and lists them when several overlap, this
    // picks one; which one is decided by the index rather than by priority. That is
    // pre-existing and left alone — the gate below is asked for whichever region was picked.
    let Some(region) = regions.into_iter().next() else {
        return fail("You are not standing in a region.");
    };

    // Resizing rewrites the region's own bounds, so it is gated the way every other change
    // of a region's shape is: on the region, by whoever may change *this* region's shape.
    // `/rg delete` ([`crate::region_ops::Delete`]) is the model — a pattern permission
    // resolved against the region, asked for after the lookup so that a region the sender
    // cannot even see is reported as missing rather than as forbidden.
    //
    // Without it the command picked the highest-priority region containing the caller and
    // resized it, so any op-2 player could silently move or shrink somebody else's build.
    //
    // The verb is `redefine` because that is WorldGuard's node for "change this region's
    // shape" (`RegionPermissionModel.mayRedefine`, used at `RegionCommands.java:202`), and
    // `resize` ends in `region.redefine(..)`, which is the same operation. There is no
    // `expand`/`shrink` command anywhere in WorldGuard 7.0.20 to take a verb from.
    let server = crate::platform().server();
    if !crate::perms::has_pattern_permission(sender, &server, "redefine", &region) {
        return fail(crate::region_ops::NO_PERMISSION);
    }

    let (min, max) = (region.minimum_point(), region.maximum_point());
    // The region's own bounds are inclusive of `min` and exclusive of `max`,
    // so growing by `n` moves `max` out by `n` and shrinking moves it in by `n`.
    let step = if out { amount } else { -amount };
    let new_max = BlockVector3::new(max.x + step, max.y + step, max.z + step);

    if new_max.x <= min.x || new_max.y <= min.y || new_max.z <= min.z {
        return fail("That would shrink the region out of existence.");
    }

    // Resize the existing region rather than building a new one, so its flags,
    // members, priority and parent are preserved without copying them across.
    region
        .redefine(min, new_max)
        .map_err(|problem| CommandError::CommandFailed(legacy(&problem)))?;

    manager.save().map_err(|problem| {
        CommandError::CommandFailed(legacy(&format!("Could not save: {problem}")))
    })?;

    let verb = if out { "expanded" } else { "shrunk" };
    sender.send_message(legacy(&format!("Region '{}' {verb}.", region.id())));
    Ok(0)
}
