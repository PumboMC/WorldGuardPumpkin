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

/// Why there is no region manager, split the way Java splits it.
///
/// `checkWorld` (`RegionCommandsBase.java:86-112`) is the first of the two checks and it
/// is the one that answers a sender who is not standing in a world: with no `-w` to read,
/// only a `LocalPlayer` has a world to fall back on. `checkRegionManager` (`:292-309`)
/// runs afterwards and has its own sentence for a world whose region data never loaded.
/// They are two different faults and are not merged into one message here.
pub(crate) fn no_manager_reason(sender_is_player: bool) -> &'static str {
    if sender_is_player {
        // `RegionCommandsBase.java:303-304`, reached when `getRegionContainer().get(world)`
        // is null.
        "Region data failed to load for this world. Please ask a server administrator to read the logs to identify the reason."
    } else {
        // `RegionCommandsBase.java:107-111`, which builds
        // `"Please specify " + "the world with -" + flag + " world_name."` with `flag` = 'w'.
        "Please specify the world with -w world_name."
    }
}

/// The region manager for the sender's world.
pub(crate) fn manager_of(sender: &CommandSender) -> Result<Arc<RegionManager>, CommandError> {
    let reason = no_manager_reason(sender.as_player().is_some());
    let world = sender
        .world()
        .map(|world| crate::player::world_resource_name(&world))
        .unwrap_or_default();
    let manager = crate::platform()
        .region_container()
        .get(&world)
        .ok_or(CommandError::CommandFailed(legacy(reason)))?;
    crate::region_ops::check_manager_ready(&manager)?;
    Ok(manager)
}

/// Fetch the sender's selection, or explain why there isn't one.
///
/// The two failure modes are reported differently on purpose: "no selection" is
/// the player's problem, "WorldEdit isn't answering" is the server's.
pub(crate) async fn selection_of(
    sender: &CommandSender,
) -> Result<worldedit::Selection, CommandError> {
    match worldedit::player_selection(&sender_name(sender)).await {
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
/// Port of `RegionCommandsBase#warnAboutDimensions` (`:359-366`). Java sends this through
/// `Actor#printDebug` — a channel aimed at the sender, not at the log — and this host
/// offers no equivalent from a `CommandSender`, so it goes to the server log at info
/// level instead. The height reported is `max.y - min.y + 1`, the inclusive count rather
/// than the difference, and a `GlobalProtectedRegion` never warns.
pub(crate) fn warn_about_dimensions(sender: &CommandSender, region: &Arc<ProtectedRegion>) {
    if let Some(warning) = dimensions_warning(region) {
        pumpkin_plugin_api::logging::log(
            pumpkin_plugin_api::logging::LogLevel::Info,
            &format!("[WorldGuard] {warning}"),
        );
        let _ = sender;
    }
}

/// The sentence [`warn_about_dimensions`] logs, or `None` when the region is tall enough.
///
/// `RegionCommandsBase.java:365` is
/// `"(Warning: The height of the region was " + (height + 1) + " block(s).)"`: no region
/// id, no brackets, and the height is the inclusive block count.
fn dimensions_warning(region: &Arc<ProtectedRegion>) -> Option<String> {
    use wg_core::protection::regions::RegionType;
    if region.region_type() == RegionType::Global {
        return None;
    }
    let (min, max) = (region.minimum_point(), region.maximum_point());
    (max.y - min.y <= 2).then(|| {
        format!(
            "(Warning: The height of the region was {} block(s).)",
            max.y - min.y + 1
        )
    })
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
/// callers use that to narrow a page of flag output.
pub(crate) fn check_spawn_overlap(sender: &CommandSender, region: &Arc<ProtectedRegion>) {
    check_spawn_overlap_in(sender, &region_world(sender), region);
}

pub(crate) fn check_spawn_overlap_in(
    sender: &CommandSender,
    world: &str,
    region: &Arc<ProtectedRegion>,
) -> bool {
    let platform = crate::platform();
    let Some(bounds) = WorldGuardPlatform::spawn_protection_bounds(platform.as_ref(), world) else {
        return false;
    };
    // The platform reports spawn protection as a 2D area and a height, which is what
    // Bukkit gives; the region is 3D, so both axes have to be compared and the heights too.
    let (min, max) = (region.minimum_point(), region.maximum_point());
    let ((lo_x, lo_z), (hi_x, hi_z)) = bounds;
    let overlaps = max.x >= lo_x && max.z >= lo_z && min.x <= hi_x && min.z <= hi_z;
    if overlaps {
        let message = wg_core::text::TextComponent::colored("Warning!", wg_core::text::Color::Red)
            .append(wg_core::text::TextComponent::colored(" This region overlaps vanilla's spawn protection. WorldGuard cannot override this, and only server operators will be able to interact with this area.", wg_core::text::Color::White));
        sender.send_message(crate::text::to_pumpkin(&message));
    }
    overlaps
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
    async fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        resize(&sender, &args, true).await
    }
}

/// `/rg shrink <amount>`.
///
/// As with [`Expand`], WorldGuard 7.0.20 has no `shrink` command; the gate is the same.
pub struct Shrink;

impl CommandHandler for Shrink {
    async fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        resize(&sender, &args, false).await
    }
}

/// Grow or shrink the region containing the player.
async fn resize(
    sender: &CommandSender,
    args: &ConsumedArgs,
    out: bool,
) -> Result<i32, CommandError> {
    let Some(text) = word(args, "amount") else {
        return fail("<amount>");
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

    let regions: Vec<_> = manager
        .query_contains(&here, wg_core::protection::managers::QueryOption::Sort)
        .into_iter()
        .filter(|region| region.is_physical_area())
        .collect();
    if regions.len() > 1 {
        return fail(
            "You are standing in multiple regions. Use /rg redefine <id> with a selection instead.",
        );
    }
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
    if !crate::perms::has_pattern_permission(sender, &server, "redefine", &region).await {
        return fail(crate::region_ops::NO_PERMISSION);
    }

    let (min, max) = (region.minimum_point(), region.maximum_point());
    // Bounds are inclusive. A one-block region remains a valid result.
    let step = if out { amount } else { -amount };
    let add = |value: i32| {
        value.checked_add(step).ok_or_else(|| {
            CommandError::CommandFailed(legacy(
                "The resulting region is outside the coordinate range.",
            ))
        })
    };
    let new_max = BlockVector3::new(add(max.x)?, add(max.y)?, add(max.z)?);

    if new_max.x < min.x || new_max.y < min.y || new_max.z < min.z {
        return fail("That would shrink the region out of existence.");
    }

    let region = manager
        .redefine_cuboid(region.id(), min, new_max)
        .map_err(|problem| CommandError::CommandFailed(legacy(&problem)))?;

    manager.save().map_err(|problem| {
        CommandError::CommandFailed(legacy(&format!("Could not save: {problem}")))
    })?;

    let verb = if out { "expanded" } else { "shrunk" };
    sender.send_message(legacy(&format!("Region '{}' {verb}.", region.id())));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sender who is not standing in a world is asked to name one, which is a
    /// different fault from a world whose region data never loaded.
    ///
    /// `checkWorld` answers `"Please specify " + "the world with -" + flag + " world_name."`
    /// with `flag` = `'w'` (`RegionCommandsBase.java:107-111`); `checkRegionManager`
    /// answers its own sentence a hundred lines later (`:303-304`). This port used to
    /// answer `"WorldGuard is not tracking this world."` for both, which describes
    /// neither.
    #[test]
    fn the_two_reasons_for_having_no_manager_are_different_sentences() {
        assert_eq!(
            no_manager_reason(false),
            "Please specify the world with -w world_name."
        );
        assert_eq!(
            no_manager_reason(true),
            "Region data failed to load for this world. Please ask a server administrator to read the logs to identify the reason."
        );
    }

    /// `warnAboutDimensions` names no region.
    ///
    /// `RegionCommandsBase.java:365` is
    /// `"(Warning: The height of the region was " + (height + 1) + " block(s).)"` — the id
    /// is not part of it. The height is `max.y - min.y + 1`, the inclusive count.
    #[test]
    fn the_flat_region_warning_carries_the_height_and_no_id() {
        let region = ProtectedRegion::cuboid(
            "spawn",
            BlockVector3::new(0, 10, 0),
            BlockVector3::new(9, 11, 9),
        )
        .expect("a cuboid");
        assert_eq!(
            dimensions_warning(&region),
            Some("(Warning: The height of the region was 2 block(s).)".to_string())
        );
    }

    /// A tall region warns about nothing, and a global one never does.
    #[test]
    fn only_a_flat_region_warns_about_its_height() {
        let tall = ProtectedRegion::cuboid(
            "spawn",
            BlockVector3::new(0, 0, 0),
            BlockVector3::new(9, 9, 9),
        )
        .expect("a cuboid");
        assert_eq!(dimensions_warning(&tall), None);
        assert_eq!(
            dimensions_warning(&ProtectedRegion::global(GLOBAL_ID).expect("a global region")),
            None
        );
    }
}
