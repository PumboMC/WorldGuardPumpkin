//! The `/rg` member and owner subcommands.
//!
//! Ports of `com.sk89q.worldguard.commands.region.MemberCommands` in WorldGuard 7.0.20:
//! `addmember`, `addowner`, `removemember` and `removeowner`.
//!
//! ## The trailing list
//!
//! Java takes these with `@ArgList`, so `/rg addmember spawn alice bob carol` adds three
//! players in one command. That is what `ArgumentType::String(StringType::Greedy)` is for:
//! it takes the rest of the line, which is then split on whitespace. A fixed number of
//! `SingleWord` arguments cannot express the list at all, and a list of one name is the
//! common case, so a greedy tail is the better trade.
//!
//! The switches Java puts before the list (`-p` players, `-a` agent, `-g` groups, `-w`
//! world) cannot be expressed in this tree, so every name is treated as a player name.

use std::sync::Arc;

use pumpkin_plugin_api::Server;
use pumpkin_plugin_api::command::{CommandError, CommandSender, ConsumedArgs};
use pumpkin_plugin_api::commands::CommandHandler;
use wg_core::domains::DefaultDomain;
use wg_core::protection::managers::RegionManager;

use crate::player::{PumpkinPlayer, legacy};
use crate::region_ops::{existing_region, manager_of, save_regions, word};
use crate::regions::fail;

/// The names after the region id, split the way Java's `@ArgList` splits them.
fn names(args: &ConsumedArgs) -> Vec<String> {
    word(args, "names")
        .map(|rest| {
            rest.split_whitespace()
                .map(str::to_owned)
                .filter(|name| !name.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Java's `usage` for one of the four commands.
///
/// The framework renders this itself when the argument count is too low, so it is the
/// bare annotation and never carries a `Usage:` prefix — Java contains no such string.
/// `removemember` (`:148`) and `removeowner` (`:191`) both say `<owners...>`; that is a
/// copy-and-paste slip in Java's own annotations and is reproduced rather than corrected.
fn usage(owners: bool, add: bool) -> &'static str {
    if add && !owners {
        "<id> <members...>"
    } else {
        "<id> <owners...>"
    }
}

/// What the remove pair says when it is given no names to remove.
///
/// `MemberCommands.java:169-171` and `:212-214` throw
/// `"List some names to remove, or use -a to remove all."` The add pair has no such
/// sentence: `min = 2` (`:47`, `:79`) means the framework never lets the handler run
/// without a name, and answers the short line with its usage annotation instead.
fn missing_names_message(owners: bool, add: bool) -> &'static str {
    if add {
        usage(owners, add)
    } else {
        "List some names to remove, or use -a to remove all."
    }
}

/// Shared body of the four commands.
///
/// `owners` picks the domain and `add` the direction. The four differ in nothing else, so
/// writing them once is what keeps the four permission checks and the four messages from
/// drifting apart — which is how the remove pair came to be missing a check the add pair
/// had.
fn apply(
    sender: &CommandSender,
    server: &Arc<Server>,
    args: &ConsumedArgs,
    owners: bool,
    add: bool,
) -> Result<i32, CommandError> {
    let Some(id) = word(args, "id") else {
        return fail(usage(owners, add));
    };
    let wanted = names(args);
    if wanted.is_empty() {
        return fail(missing_names_message(owners, add));
    }
    let manager = manager_of(sender)?;
    // Java passes `true` in all four commands (`MemberCommands.java:59`, `:93`, `:158`,
    // `:201`), so `__global__` is a legal id here and `/rg addmember __global__ alice`
    // edits the world-wide region. Passing `false` made `checkRegionId` refuse it with
    // "Sorry, you can't use __global__ here." before anything else happened.
    let region = existing_region(&manager, &id, true)?;

    // Java's four branches use four different pattern permissions, and the verb differs from
    // the command name for the remove pair: `removeowner`, not `remove`.
    let perm = match (add, owners) {
        (true, true) => "addowner",
        (true, false) => "addmember",
        (false, true) => "removeowner",
        (false, false) => "removemember",
    };
    if !crate::perms::has_pattern_permission(sender, server, perm, &region) {
        return fail(crate::region_ops::NO_PERMISSION);
    }

    // Only `addowner` has a region-count ceiling, so the guard is not hoisted into the
    // shared body. Java runs it inside the async owner resolver, after the names resolve
    // and before the write; here the names are already plain strings, so it runs at the same
    // point.
    if owners && add {
        check_owner_limit(sender, server, &manager, &wanted)?;
    }

    if owners {
        region.update_owners(|domain| {
            for name in &wanted {
                if add {
                    domain.add_player_name(name);
                } else {
                    domain.remove_player_name(name);
                }
            }
        });
    } else {
        region.update_members(|domain| {
            for name in &wanted {
                if add {
                    domain.add_player_name(name);
                } else {
                    domain.remove_player_name(name);
                }
            }
        });
    }

    save_regions(&manager)?;

    // Java's four confirmations, one per command, and none of them mentions the names it
    // just resolved: `MemberCommands.java:75`, `:109`, `:185`, `:228`. The list of names
    // printed here invented that detail, and read as though the command had enumerated
    // everything it changed.
    let outcome = match (add, owners) {
        (true, true) => "updated with new owners.",
        (true, false) => "updated with new members.",
        (false, true) => "updated with owners removed.",
        (false, false) => "updated with members removed.",
    };
    sender.send_message(legacy(&format!("Region '{}' {outcome}", region.id())));
    Ok(0)
}

/// Port of the region-count half of `MemberCommands#checkedAddOwners`.
///
/// Java's four conditions are conjunctive (`MemberCommands.java:119-127`): the sender is a
/// player, the owner set they are adding contains *them*, they lack
/// `worldguard.region.unlimited`, and the world's `max-region-count` is not negative while
/// the sender already holds at least that many regions. Failing all four is
/// `You already own the maximum allowed amount of regions.`
fn check_owner_limit(
    sender: &CommandSender,
    server: &Arc<Server>,
    manager: &RegionManager,
    wanted: &[String],
) -> Result<(), CommandError> {
    // `sender instanceof LocalPlayer`.
    let Some(handle) = sender.as_player() else {
        return Ok(());
    };
    let player = PumpkinPlayer::new(handle, Arc::clone(server));

    // `owners.contains(player)`. Java compares the UUID its resolver produced; this port
    // stores the name the sender typed, and `DefaultDomain` matches names
    // case-insensitively, so the name is the same test.
    let mut added = DefaultDomain::new();
    for name in wanted {
        added.add_player_name(name);
    }
    if !added.contains(&player) {
        return Ok(());
    }

    if crate::perms::has_plugin_permission(sender, server, "region.unlimited") {
        return Ok(());
    }

    let world = sender
        .world()
        .map(|world| crate::player::world_resource_name(&world))
        .unwrap_or_default();
    // Pumpkin has no permission groups, so this is always the plain default. It is read
    // through the same call Java makes so that groups, if they are ever added, do not have
    // to come back and change this.
    let limit = crate::platform()
        .configuration()
        .get(&world)
        .max_region_count(&[]);
    if limit >= 0 && manager.count_owned_by(&player) as i32 >= limit {
        return Err(CommandError::CommandFailed(legacy(
            "You already own the maximum allowed amount of regions.",
        )));
    }
    Ok(())
}

/// `/rg addmember <id> <name>...`
///
/// Aliases `addmember`, `addmem` and `am`.
pub struct AddMember;

impl CommandHandler for AddMember {
    fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let server = Arc::new(server);
        apply(&sender, &server, &args, false, true)
    }
}

/// `/rg addowner <id> <name>...`
///
/// Aliases `addowner` and `ao`.
pub struct AddOwner;

impl CommandHandler for AddOwner {
    fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let server = Arc::new(server);
        apply(&sender, &server, &args, true, true)
    }
}

/// `/rg removemember <id> <name>...`
///
/// Aliases `removemember`, `remmember`, `removemem`, `remmem` and `rm`.
pub struct RemoveMember;

impl CommandHandler for RemoveMember {
    fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let server = Arc::new(server);
        apply(&sender, &server, &args, false, false)
    }
}

/// `/rg removeowner <id> <name>...`
///
/// Aliases `removeowner`, `remowner` and `ro`.
pub struct RemoveOwner;

impl CommandHandler for RemoveOwner {
    fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let server = Arc::new(server);
        apply(&sender, &server, &args, true, false)
    }
}
