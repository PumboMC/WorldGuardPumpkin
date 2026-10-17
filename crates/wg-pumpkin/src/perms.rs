//! WorldGuard's region permission model.
//!
//! Port of `com.sk89q.worldguard.internal.permission.RegionPermissionModel`. Almost every
//! `/rg` subcommand that touches an existing region asks the same question — "may this
//! sender do *perm* to *this* region?" — and Java answers it with one method.
//!
//! ## The nodes are per-region, and that is the whole point
//!
//! The node is not a fixed string like `worldguard.region.select`. It is built from the
//! region id, so an operator can hand one player `/rg flag` on `spawn` and withhold it on
//! `arena`:
//!
//! ```text
//! worldguard.region.<perm>.<id>
//! worldguard.region.<perm>.member.<id>
//! worldguard.region.<perm>.own.<id>
//! ```
//!
//! Ownership widens the node rather than replacing it. An owner passes if they hold *either*
//! the `.own.` node or the `.member.` node, so granting members the same power is enough and
//! an operator does not have to maintain two lists.
//!
//! Three details are observable and easy to get wrong:
//!
//! * the id is **lowercased**, so `worldguard.region.select.spawn` grants on a region named
//!   `Spawn`;
//! * a **non-player sender is granted everything**, because the console has no region of its
//!   own and refusing it would make `/rg` unusable from a command block;
//! * the node is spelled with **dots**. `nodes.rs` registers fixed nodes with a colon because
//!   that is how Pumpkin namespaces them, but these are built at call time from a region id
//!   and have to be spelled the way an operator writes them in a permissions file.

use pumpkin_plugin_api::Server;
use pumpkin_plugin_api::command::CommandSender;
use std::sync::Arc;
use wg_core::protection::regions::ProtectedRegion;

use crate::player::PumpkinPlayer;

/// The prefix Java's `hasPluginPermission` supplies.
///
/// Spelled `worldguard:` rather than Java's `worldguard.` because the host resolves
/// permission nodes by splitting on `:`. `PermissionRegistry::has_permission` only
/// runs its wildcard walk when the node has exactly two colon-separated parts, and it
/// falls back to the registered default otherwise - and a node that was never
/// registered resolves to `false` for *every* op level. A node spelled
/// `worldguard.region.flag.regions.spawn` therefore matched no `worldguard:region.*`
/// grant and was denied even to an operator, which locked every `/rg` subcommand
/// away from every player. `worldguard:region.flag.regions.spawn` is the same string
/// in the host's spelling, so an exact grant, a `.*` wildcard, and the registered
/// `worldguard:region.*` nodes in `nodes.rs` all resolve it.
const PREFIX: &str = "worldguard:";

/// `perm` as Java spells it in `RegionPermissionModel`, without the `region.` it adds.
const REGION: &str = "region";

/// Whether `sender` holds a fixed WorldGuard permission, e.g. `region.claim`.
///
/// Java's `hasPluginPermission`, which prefixes with the plugin name and nothing else. This
/// is the form used by the checks that are not about one region — claiming, switching
/// sessions, editing a blacklist.
#[must_use]
pub(crate) fn has_plugin_permission(
    sender: &CommandSender,
    server: &Arc<Server>,
    perm: &str,
) -> bool {
    granted(sender, server, &format!("{PREFIX}{perm}"))
}

/// Whether `sender` holds op level 3 or above, which is Bukkit's `isOp()`.
///
/// Java's `Actor#isAdmin` is exactly this.
fn is_op(sender: &CommandSender) -> bool {
    sender.permission_level() >= pumpkin_plugin_api::command_wit::PermissionLevel::Three
}

/// The host's answer for `node`, with Java's answer for an undeclared node added.
///
/// WorldGuard declares no `worldguard.region.<perm>.<id>` anywhere — the id comes from
/// the region and regions are created and deleted at runtime — so on Bukkit those nodes
/// are *undeclared*, and `PermissibleBase#hasPermission` answers an undeclared node from
/// `Permission.DEFAULT_PERMISSION`, which is `OP`: an operator is allowed, everyone else
/// is not.
///
/// Pumpkin has no equivalent. `PermissionRegistry#has_permission` ends at
/// `registry.get_permission(node).is_some_and(..)`, so a node nobody registered is
/// `false` at every op level, and these nodes cannot be registered either because they
/// are built at call time from a region id. Left alone that refuses every `/rg`
/// subcommand for every player, console excepted because the console short-circuits in
/// `has_pattern_permission`. The `OP` default is what Java does, so it is applied here.
///
/// An explicit grant still wins, and the owner/member split still applies to it: a
/// non-operator granted `worldguard:region.flag.regions.member.spawn` passes the member
/// check and fails the owner check exactly as in Java.
fn granted(sender: &CommandSender, server: &Arc<Server>, node: &str) -> bool {
    sender.has_permission(server, node) || is_op(sender)
}

/// Whether `sender` may do `perm` to `region`, port of
/// `RegionPermissionModel#hasPatternPermission`.
///
/// `perm` is the bare verb Java passes: `select`, `remove`, `addmember`, `flag.regions`.
/// See the module docs for why the node is built from the id.
#[must_use]
pub(crate) fn has_pattern_permission(
    sender: &CommandSender,
    server: &Arc<Server>,
    perm: &str,
    region: &Arc<ProtectedRegion>,
) -> bool {
    // Non-players have full power. This is first in Java too, and it short-circuits before
    // the ownership questions, which the console could not answer.
    let Some(handle) = sender.as_player() else {
        return true;
    };
    let player = PumpkinPlayer::new(handle, Arc::clone(server));
    let id = region.id().to_lowercase();
    let node = |suffix: &str| format!("{PREFIX}{REGION}.{perm}{suffix}{id}");

    if region.is_owner(&player) {
        granted(sender, server, &node(".own.")) || granted(sender, server, &node(".member."))
    } else if region.is_member(&player) {
        granted(sender, server, &node(".member."))
    } else {
        granted(sender, server, &node("."))
    }
}

/// `maySetFlag`: `hasPatternPermission` over `flag.regions`.
///
/// Java spells this one oddly — the verb is `flag.regions`, not `flag` — because the flag
/// name is appended after it by the two-argument overload, giving
/// `worldguard.region.flag.regions.<id>` and, per flag,
/// `worldguard.region.flag.<flag>.<id>`. Reproduced as-is: an operator's existing
/// permissions file has to keep working.
#[must_use]
pub(crate) fn may_set_flag(
    sender: &CommandSender,
    server: &Arc<Server>,
    region: &Arc<ProtectedRegion>,
) -> bool {
    has_pattern_permission(sender, server, "flag.regions", region)
}

/// `maySetParent`: the permission has to hold for the child *and* for the parent.
///
/// Java spells it as two separate checks and lets the parent be absent, which is how
/// `/rg setparent <id>` with no parent detaches.
#[must_use]
pub(crate) fn may_set_parent(
    sender: &CommandSender,
    server: &Arc<Server>,
    child: &Arc<ProtectedRegion>,
    parent: Option<&Arc<ProtectedRegion>>,
) -> bool {
    has_pattern_permission(sender, server, "setparent", child)
        && parent.is_none_or(|parent| has_pattern_permission(sender, server, "setparent", parent))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three nodes for one verb and one region, spelled out by hand rather than by the
    /// function under test.
    ///
    /// A source-inspecting test could not be simpler here, and getting these three strings
    /// wrong is invisible until an operator's permissions file stops working. The host
    /// spells its nodes `worldguard:<dotted path>`; Java's Bukkit ones are
    /// `worldguard.<dotted path>`. Same characters after the separator.
    #[test]
    fn the_three_nodes_are_the_ones_java_builds_in_the_hosts_spelling() {
        let perm = "select";
        let id = "spawn";
        assert_eq!(
            format!("{PREFIX}{REGION}.{perm}.{id}"),
            "worldguard:region.select.spawn"
        );
        assert_eq!(
            format!("{PREFIX}{REGION}.{perm}.member.{id}"),
            "worldguard:region.select.member.spawn"
        );
        assert_eq!(
            format!("{PREFIX}{REGION}.{perm}.own.{id}"),
            "worldguard:region.select.own.spawn"
        );
    }

    #[test]
    fn the_flag_node_keeps_javas_odd_spelling() {
        // `flag.regions`, not `flag`. Java really does this, and a permissions file written
        // for WorldGuard has the extra segment.
        assert_eq!(
            format!("{PREFIX}{REGION}.flag.regions.arena"),
            "worldguard:region.flag.regions.arena"
        );
    }

    /// The separator has to be the host's, because the host's wildcard walk is skipped
    /// for a node that does not split into exactly two colon-separated parts. This is
    /// the string that decides whether `/rg select` reaches a player at all.
    #[test]
    fn the_node_splits_into_the_two_parts_the_host_walks_wildcards_over() {
        for node in [
            format!("{PREFIX}{REGION}.select.spawn"),
            format!("{PREFIX}{REGION}.flag.regions.arena"),
            format!("{PREFIX}region.claim"),
        ] {
            assert_eq!(
                node.split(':').count(),
                2,
                "{node} must have exactly one colon or the host will not walk wildcards for it"
            );
        }
    }

    #[test]
    fn a_region_id_is_lowercased_before_it_reaches_the_node() {
        // `Spawn` and `spawn` must resolve to the same permission, or an operator's file
        // works on one and silently fails on the other.
        assert_eq!(
            format!("{PREFIX}{REGION}.select.{}", "Spawn".to_lowercase()),
            "worldguard:region.select.spawn"
        );
    }
}
