//! The `/rg claim` and `/rg define` commands, ported in Java's order.
//!
//! Java's two commands share `checkRegionFromSelection` and almost nothing else. `claim` is
//! gated on `region.claim`, adds the sender as owner, and obeys four world-configuration
//! limits. `define` is gated on `mayDefine`, takes a list of owners, and obeys none of them.
//! An earlier version of this plugin shared one body behind a boolean, which hid every one
//! of those limits and one of the two permission checks.

use std::sync::Arc;

use pumpkin_plugin_api::command::{CommandError, CommandSender, ConsumedArgs};
use pumpkin_plugin_api::commands::CommandHandler;
use wg_core::local_player::LocalPlayer;
use wg_core::protection::managers::{QueryOption, RegionManager};
use wg_core::protection::regions::ProtectedRegion;
use wg_core::util::vector::BlockVector3;

use crate::player::{PumpkinPlayer, legacy};
use crate::region_ops::NO_PERMISSION;
use crate::regions::{fail, manager_of, selection_of, warn_about_save_failures, word};

/// The sender as a `wg-core` player, or Java's `checkPlayer` complaint.
fn player_of(sender: &CommandSender) -> Option<Arc<PumpkinPlayer>> {
    Some(Arc::new(PumpkinPlayer::new(
        sender.as_player()?,
        crate::platform().server(),
    )))
}

/// The world configuration for the sender's world, which is where the claim limits live.
fn config_of(sender: &CommandSender) -> Arc<wg_core::config::WorldConfiguration> {
    let world = sender
        .world()
        .map(|world| crate::player::world_resource_name(&world))
        .unwrap_or_default();
    crate::platform().configuration().get(&world)
}

/// The cuboid the sender's selection describes, with its id unchecked.
///
/// Port of `RegionCommandsBase#checkRegionFromSelection`. Both `claim` and `define` want
/// exactly this, and neither adds a block to either corner: WorldGuard's regions are
/// inclusive on both ends, the same as a WorldEdit selection.
fn region_from_selection(
    sender: &CommandSender,
    id: &str,
) -> Result<Arc<ProtectedRegion>, CommandError> {
    let (min, max) = selection_bounds(sender)?;
    ProtectedRegion::cuboid(id, min, max)
        .map_err(|problem| CommandError::CommandFailed(legacy(&problem)))
}

/// The two corners of the sender's WorldEdit selection, as `checkRegionFromSelection`
/// reads them.
///
/// Shared with `/rg redefine`, which in 7.0.20 resizes a region to the sender's selection
/// and takes no position arguments (`RegionCommands.java:186-190`, `:208-212`). Java only
/// accepts a cuboid or a polygon there (`RegionCommandsBase.java:319-329`); a polygonal
/// selection is reduced to its bounding box, which is the one place this port is looser
/// than Java and it is left as it was rather than grown here.
pub(crate) fn selection_bounds(
    sender: &CommandSender,
) -> Result<(BlockVector3, BlockVector3), CommandError> {
    let selection = selection_of(sender)?;
    let ((x0, y0, z0), (x1, y1, z1)) = selection.cuboid_bounds();
    Ok((BlockVector3::new(x0, y0, z0), BlockVector3::new(x1, y1, z1)))
}

/// Java's `checkRegionDoesNotExist`: refuse rather than rename.
///
/// An earlier version picked the next free name (`spawn`, then `spawn2`) and said nothing.
/// Java refuses, and the difference is not cosmetic: a player who typed `/rg claim lobby`
/// and got `lobby2` back had no way to know which region was theirs, and a typo silently
/// created a second region instead of being reported.
fn check_region_does_not_exist(
    manager: &RegionManager,
    id: &str,
    may_redefine: bool,
) -> Result<(), CommandError> {
    if manager.get(id).is_none() {
        return Ok(());
    }
    let message = format!(
        "A region with that name already exists. Please choose another name.{}",
        if may_redefine {
            // Only `define` and `redefine` pass `true`, and this is the clause that tells
            // the player the shape is what is wrong rather than the name.
            format!(" To change the shape, use /region redefine {id}.")
        } else {
            String::new()
        }
    );
    // Reported as a plain error rather than through `fail`, whose `Ok` type is a command
    // result and not this function's `()`.
    Err(CommandError::CommandFailed(legacy(&message)))
}

/// `/rg claim <id>`
///
/// Port of `RegionCommands#claim`. Its guards run in Java's order and are kept in it, because
/// the order is observable: a player who is both over their region limit and picked a taken
/// name is told about the name, because `checkRegionDoesNotExist` runs first.
pub struct Claim;

impl CommandHandler for Claim {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        warn_about_save_failures(&sender);

        let player = player_of(&sender)
            .ok_or_else(|| CommandError::CommandFailed(legacy("A player is expected.")))?;

        // `mayClaim`, a plain plugin node rather than a per-region pattern.
        let host = crate::platform().server();
        if !crate::perms::has_plugin_permission(&sender, &host, "region.claim") {
            return fail(NO_PERMISSION);
        }

        let Some(id) = word(&args, "id") else {
            return fail("<id>");
        };
        crate::region_ops::check_region_id(&id, false)?;

        let manager = manager_of(&sender)?;
        check_region_does_not_exist(&manager, &id, false)?;
        let region = region_from_selection(&sender, &id)?;

        let config = config_of(&sender);
        // `mayClaimRegionsUnbounded`, which skips both the count and the volume.
        let unbounded = crate::perms::has_plugin_permission(&sender, &host, "region.unlimited");

        if !unbounded {
            // Pumpkin has no permission groups, so this is always the plain default. It is
            // still read through the same call Java makes, so adding groups later does not
            // have to come back and change this.
            let limit = config.max_region_count(&[]);
            if limit >= 0 && manager.count_owned_by(&*player) as i32 >= limit {
                return fail("You own too many regions, delete one first to claim a new one.");
            }
        }

        // The overlap, with `COMPUTE_PARENTS` because Java's `getApplicableRegions(region)`
        // defaults to it — so a region whose *parent* belongs to someone else still refuses.
        let overlapping = manager.query_intersecting(&region, QueryOption::ComputeParents);
        if overlapping.is_empty() {
            if config.claim_only_inside_existing_regions {
                return fail(
                    "You may only claim regions inside existing regions that you or your group own.",
                );
            }
        } else if !overlapping.iter().all(|other| other.is_owner(&*player)) {
            return fail("This region overlaps with someone else's region.");
        }

        if !unbounded && region.volume() > config.max_claim_volume {
            // Two error lines and then a plain return, as Java does: `printError` twice and
            // `return`, not a thrown exception. The command reports success and creates
            // nothing, which is Java's behaviour rather than a slip here.
            sender.send_error(legacy("This region is too large to claim."));
            sender.send_error(legacy(&format!(
                "Max. volume: {}, your volume: {}",
                config.max_claim_volume,
                region.volume()
            )));
            return Ok(0);
        }

        // Inherit from a template region, so a server can stamp a standard flag set onto
        // every claim. An unknown template is ignored rather than reported: Java only
        // checks `templateRegion != null`.
        if !config.set_parent_on_claim.is_empty()
            && let Some(template) = manager.get(&config.set_parent_on_claim)
        {
            region.set_parent(Some(&template)).map_err(|_| {
                CommandError::CommandFailed(legacy("A region cannot be its own parent."))
            })?;
        }

        region.update_owners(|owners| {
            owners.add_player_uuid(player.unique_id());
        });

        manager.add(region);
        // Persist immediately: a claimed region lost on restart because the player never
        // typed `/rg save` is worse than useless.
        manager.save().map_err(|problem| {
            CommandError::CommandFailed(legacy(&format!("Could not save: {problem}")))
        })?;

        sender.send_message(legacy(&format!(
            "A new region has been claimed named '{id}'."
        )));
        Ok(0)
    }
}

/// `/rg define <id> [<owner1> ...]`
///
/// Aliases `define`, `def`, `d` and `create`. Java's usage is
/// `[-w <world>] <id> [<owner1> [<owner2> [<owners...>]]]` and its flags are `ngw:`; none
/// of the switches is expressible in this tree, so `-g` (make it a `__global__`-style
/// whole-world region) and `-n` (resolve owners by name only) are not offered.
///
/// Port of `RegionCommands#define`. Note that Java does *not* make the sender an owner, and
/// does not even give it the first name typed: `RegionAdder#addOwnersFromCommand(args, 2)`
/// starts at positional index 2, so `/rg define spawn alice` produces an ownerless region
/// and `/rg define spawn alice bob` one whose only owner is `bob`. See [`owner_names`].
/// That is reproduced rather than tidied up.
pub struct Define;

impl CommandHandler for Define {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        warn_about_save_failures(&sender);

        // `mayDefine`, which is a plain plugin permission rather than a per-region pattern.
        let host = crate::platform().server();
        if !crate::perms::has_plugin_permission(&sender, &host, "region.define") {
            return fail(NO_PERMISSION);
        }

        let Some(id) = word(&args, "id") else {
            return fail("[-w <world>] <id> [<owner1> [<owner2> [<owners...>]]]");
        };
        crate::region_ops::check_region_id(&id, false)?;

        let manager = manager_of(&sender)?;
        // `mayRedefine` is true here, which is what appends "To change the shape, ..." to the
        // refusal: reaching `/rg define` on a name that exists means the shape is what is
        // wrong.
        check_region_does_not_exist(&manager, &id, true)?;
        let region = region_from_selection(&sender, &id)?;

        for name in owners_of(&args) {
            region.update_owners(|owners| {
                // Java resolves the name through its profile service with
                // `UserLocatorPolicy.UUID_ONLY` by default, so an online player is stored
                // by uuid. An offline name is stored as a name, which is what
                // `NAME_ONLY` does and what still matches once they join.
                match player_of_named(&name) {
                    Some(player) => owners.add_player_uuid(player.unique_id()),
                    None => owners.add_player_name(&name),
                }
            });
        }

        manager.add(region.clone());
        manager.save().map_err(|problem| {
            CommandError::CommandFailed(legacy(&format!("Could not save: {problem}")))
        })?;

        sender.send_message(legacy(&format!(
            "A new region has been made named '{}'.",
            region.id()
        )));
        crate::regions::warn_about_dimensions(&sender, &region);
        crate::regions::inform_new_user(&sender, &manager, &region);
        crate::regions::check_spawn_overlap(&sender, &region);
        Ok(0)
    }
}

/// The owner names after the id, split the way Java's `@ArgList` splits them.
fn owners_of(args: &ConsumedArgs) -> Vec<String> {
    owner_names(word(args, "owners").as_deref())
}

/// The owner names `/rg define` actually resolves, given this tree's greedy tail.
///
/// Java reads them *positionally*, and the position is one higher than it looks.
/// `RegionCommands#define` takes the id at index 0 (`RegionCommands.java:147`) and then
/// calls `task.addOwnersFromCommand(args, 2)` (`:163`), which is
/// `if (args.argsLength() >= namesIndex) setOwnersInput(args.getSlice(namesIndex))`
/// (`RegionAdder.java:66-71`). `getSlice(2)` is everything from index 2 on, so the name
/// at index 1 — the first name after the id — is never read.
///
/// This tree's greedy `owners` argument begins at index 1, so losing its first name is
/// what lands it in the same place. The consequence is reproduced rather than corrected:
/// `/rg define spawn alice` makes an OWNERLESS region, because the slice is empty,
/// `DomainInputResolver#call` iterates an empty input and returns an empty domain, and
/// `RegionAdder#call` adds nothing to it. `/rg define spawn alice bob` makes one with
/// `bob` as its only owner. There is no error on either path.
///
/// `MemberCommands` is *not* affected: it uses `getParsedPaddedSlice(1, 0)`
/// (`MemberCommands.java:57,89,166,209`), which does start at index 1.
fn owner_names(tail: Option<&str>) -> Vec<String> {
    tail.map(|rest| rest.split_whitespace().skip(1).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The online player with this name, if there is one.
fn player_of_named(name: &str) -> Option<Arc<PumpkinPlayer>> {
    let server = crate::platform().server();
    let handle = server
        .get_all_players()
        .into_iter()
        .find(|player| player.get_name() == name)?;
    Some(Arc::new(PumpkinPlayer::new(handle, server)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `/rg define` reads its owners from positional index **2**, so the first name
    /// after the id is silently dropped.
    ///
    /// `RegionCommands#define` takes the id at index 0 (`RegionCommands.java:147`) and
    /// then calls `task.addOwnersFromCommand(args, 2)` (`:163`), which is
    /// `if (args.argsLength() >= namesIndex) setOwnersInput(args.getSlice(namesIndex))`
    /// (`RegionAdder.java:66-71`). `getSlice(2)` is everything from index 2 on, so the
    /// name at index 1 is never looked at. This tree's greedy `owners` argument begins
    /// at index 1, so it has to lose its first name to land in the same place.
    #[test]
    fn define_drops_the_first_owner_because_java_starts_at_index_two() {
        // No owners at all: the slice is empty and the region comes out ownerless.
        assert_eq!(owner_names(None), Vec::<String>::new());
        assert_eq!(owner_names(Some("alice")), Vec::<String>::new());
        // One name: java reads `alice bob` as `[bob]`, never `[alice, bob]`.
        assert_eq!(owner_names(Some("alice bob")), vec!["bob"]);
        assert_eq!(owner_names(Some("alice bob carol")), vec!["bob", "carol"]);
    }
}
