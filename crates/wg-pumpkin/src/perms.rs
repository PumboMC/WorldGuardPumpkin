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
pub(crate) async fn has_plugin_permission(sender: &CommandSender, perm: &str) -> bool {
    granted(sender, &format!("{PREFIX}{perm}")).await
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
async fn granted(sender: &CommandSender, node: &str) -> bool {
    if let Some(player) = sender.as_player()
        && let Some(value) =
            explicit_permission(node, |candidate| player.has_permission_set(candidate))
    {
        return value;
    }
    sender.has_permission(node.to_string()).await || is_op(sender)
}

// Match the host's exact, namespace wildcard, then parent traversal order.
pub(crate) fn explicit_permission(
    node: &str,
    lookup: impl Fn(&str) -> Option<bool>,
) -> Option<bool> {
    if let Some(value) = lookup(node) {
        return Some(value);
    }
    let (namespace, path) = node.split_once(':')?;
    if path.contains(':') {
        return None;
    }
    if let Some(value) = lookup(&format!("{namespace}:*")) {
        return Some(value);
    }
    let parts: Vec<_> = path.split('.').collect();
    let mut current = format!("{namespace}:");
    for (i, part) in parts.iter().enumerate() {
        current.push_str(part);
        if let Some(value) = lookup(&current) {
            return Some(value);
        }
        if i + 1 < parts.len() {
            if let Some(value) = lookup(&format!("{current}.*")) {
                return Some(value);
            }
            current.push('.');
        }
    }
    None
}

/// Where the sender stands with respect to a region.
///
/// Java's `hasPatternPermission` branches on this three ways, and the branch decides the
/// node, so it is spelled out rather than folded into a boolean pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// `region.isOwner(sender)`: offered the `.own.` node *and* the `.member.` one.
    Owner,
    /// `region.isMember(sender)`: offered the `.member.` node only.
    Member,
    /// Neither: offered the bare node.
    Stranger,
}

/// The sender's [`Role`] on `region`, or `None` for a sender who is not a player.
///
/// The `None` is Java's `!(getSender() instanceof Player)`, and it is why the ownership
/// questions are not asked of a console or a command block: there is nobody to ask them
/// about.
fn sender_role(
    sender: &CommandSender,
    server: &Arc<Server>,
    region: &Arc<ProtectedRegion>,
) -> Option<Role> {
    let handle = sender.as_player()?;
    let player = PumpkinPlayer::new(handle, Arc::clone(server));
    if region.is_owner(&player) {
        Some(Role::Owner)
    } else if region.is_member(&player) {
        Some(Role::Member)
    } else {
        Some(Role::Stranger)
    }
}

/// `hasPatternPermission` with the node lookup handed in.
///
/// The decision - which nodes, in which order - is separated from [`granted`] because
/// that leaf needs a `CommandSender`, which is a host handle with no constructor off the
/// server and so cannot be built in a test. Keeping the decision here lets it be driven
/// with a stand-in for the lookup.
///
/// The three arms are Java's (`RegionPermissionModel.java:195-204`) and the order is
/// observable: an owner is offered the `.own.` node before the `.member.` one.
#[cfg(test)]
fn pattern_permission(perm: &str, id: &str, role: Role, held: impl Fn(&str) -> bool) -> bool {
    pattern_nodes(perm, id, role).iter().any(|node| held(node))
}

/// The nodes `hasPatternPermission` offers, in the order it offers them.
fn pattern_nodes(perm: &str, id: &str, role: Role) -> Vec<String> {
    let node = |suffix: &str| format!("{PREFIX}{REGION}.{perm}{suffix}{id}");
    match role {
        Role::Owner => vec![node(".own."), node(".member.")],
        Role::Member => vec![node(".member.")],
        Role::Stranger => vec![node(".")],
    }
}

/// Whether `sender` holds any of `nodes`, asked in order.
async fn any_granted(sender: &CommandSender, nodes: Vec<String>) -> bool {
    for node in nodes {
        if granted(sender, &node).await {
            return true;
        }
    }
    false
}

/// Whether `sender` may do `perm` to `region`, port of
/// `RegionPermissionModel#hasPatternPermission`.
///
/// `perm` is the bare verb Java passes: `select`, `remove`, `addmember`, `flag.regions`.
/// See the module docs for why the node is built from the id.
#[must_use]
pub(crate) async fn has_pattern_permission(
    sender: &CommandSender,
    server: &Arc<Server>,
    perm: &str,
    region: &Arc<ProtectedRegion>,
) -> bool {
    // Non-players have full power. This is first in Java too, and it short-circuits before
    // the ownership questions, which the console could not answer.
    let Some(role) = sender_role(sender, server, region) else {
        return true;
    };
    any_granted(
        sender,
        pattern_nodes(perm, &region.id().to_lowercase(), role),
    )
    .await
}

/// `maySetFlag`: `hasPatternPermission` over `flag.regions`.
///
/// Java spells this one oddly — the verb is `flag.regions`, not `flag` — because the flag
/// name is appended after it by the two-argument overload, giving
/// `worldguard.region.flag.regions.<id>` and, per flag,
/// `worldguard.region.flag.<flag>.<id>`. Reproduced as-is: an operator's existing
/// permissions file has to keep working.
#[must_use]
pub(crate) async fn may_set_flag(
    sender: &CommandSender,
    server: &Arc<Server>,
    region: &Arc<ProtectedRegion>,
) -> bool {
    has_pattern_permission(sender, server, "flag.regions", region).await
}

/// The value-specific `maySetFlag` with the node lookup handed in, i.e. [`pattern_permission`]
/// over [`flag_value_node`].
///
/// There is **no** fallback here to the bare flag node or to `flag.regions`: a sender
/// holding only `flag.regions.<id>` cannot set a flag to a value at all, which is the entire
/// difference between this overload and [`may_set_flag`].
#[cfg(test)]
fn flag_value_permission(
    flag_name: &str,
    value: Option<&str>,
    id: &str,
    role: Role,
    held: impl Fn(&str) -> bool,
) -> bool {
    pattern_permission(&flag_value_node(flag_name, value), id, role, held)
}

/// The verb both value-aware flag checks build on: `flag.flags.<flag name>`
/// (`RegionPermissionModel.java:144` and `:161`).
///
/// Shared with the FLAGS LIST's permission, which asks it with no value
/// (`RegionCommands.java:1274`), so the two call sites cannot drift apart and leave the list
/// offering flags the command would then refuse.
pub(crate) fn flag_node(flag_name: &str) -> String {
    format!("flag.flags.{}", flag_name.to_lowercase())
}

/// The verb for the value-specific check, `flag.flags.<flag name>.<sanitised value>`
/// (`RegionPermissionModel.java:160-161`).
///
/// Java's own comment calls this "a WTF permission", and the shape is worth keeping
/// exactly: the flag name comes first and the value is a *segment below* it, so
/// `flag.flags.pvp.deny` is not `flag.flags.pvp` with something appended to the flag.
fn flag_value_node(flag_name: &str, value: Option<&str>) -> String {
    format!("{}.{}", flag_node(flag_name), sanitised_flag_value(value))
}

/// `value.trim().toLowerCase().replaceAll("[^a-z0-9]", "")`, cut to twenty characters,
/// with Java's literal `unset` standing in for an absent value
/// (`RegionPermissionModel.java:148-157`).
///
/// Reproduced step for step, because a subtly different normalisation here is the same
/// hole as not checking at all: it would ask about a node an operator never granted and so
/// refuse a legitimate use, or ask about one they did and let the other through. Two
/// details are easy to get wrong and are therefore asserted in the tests:
///
/// * `unset` is Java's `else` branch — it stands for **no value given**, not for a value
///   that sanitises away to nothing. A value of `!!!` leaves the node's value segment
///   *empty* in Java, which is a node nobody can write in a permissions file and so falls to
///   the operator default (`RegionPermissionModel.java:151` produces `""`, and the length
///   check that follows does not replace it).
/// * The cut is by *sanitised* characters and happens last, so a 30-character value whose
///   first 20 characters survive asks about those 20 (`RegionPermissionModel.java:152-154`).
///
/// `wg_core::internal` carries a second, faithful reading of the same Java method, kept as a
/// reading rather than used: `wg-pumpkin` needs the Bukkit undeclared-node `OP` fallback that
/// `wg-core` does not model. It once answered `unset` for the empty case, which would have
/// let a player granted the `unset` node set a flag to a punctuation-only value; it now agrees
/// with the rule above. This function is still the one the commands use.
fn sanitised_flag_value(value: Option<&str>) -> String {
    let Some(value) = value else {
        return UNSET.to_string();
    };
    let cleaned: String = value
        .trim()
        .to_lowercase()
        .chars()
        .filter(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
        .collect();
    // Java guards the cut with `length() > 20`; `take` is the same thing either way.
    cleaned.chars().take(FLAG_VALUE_NODE_LIMIT).collect()
}

/// Java's `sanitizedValue.length() > 20` (`RegionPermissionModel.java:152`).
const FLAG_VALUE_NODE_LIMIT: usize = 20;

/// What a value of no value sanitises to (`RegionPermissionModel.java:156`).
const UNSET: &str = "unset";

/// `maySetFlag(region, flag, value)`: the check `RegionCommands.java:572` makes, once the
/// flag has been resolved and before it is set, removed, or given a group.
///
/// It is a *second* permission, not a refinement of [`may_set_flag`], and Java asks for both
/// in that order (`RegionCommands.java:538` then `:572`). On Bukkit the node is undeclared —
/// `plugin.yml` has no `permissions:` block at all — so it answers from
/// `Permission.DEFAULT_PERMISSION`, which is `OP`; [`granted`] supplies that same default
/// here, which is what makes the check worth making rather than merely tidy.
///
/// `flag_name` is the flag's **canonical** name, because Java asks with `foundFlag.getName()`
/// and not with what the player typed, and `value` is the value **as typed**, because Java
/// checks the permission at `:572` before `setFlag` has parsed it into a `FlagValue` at
/// `:600`. `None` is both "remove this flag" and Java's `-e`.
#[must_use]
pub(crate) async fn may_set_flag_with_value(
    sender: &CommandSender,
    server: &Arc<Server>,
    region: &Arc<ProtectedRegion>,
    flag_name: &str,
    value: Option<&str>,
) -> bool {
    let Some(role) = sender_role(sender, server, region) else {
        return true;
    };
    any_granted(
        sender,
        pattern_nodes(
            &flag_value_node(flag_name, value),
            &region.id().to_lowercase(),
            role,
        ),
    )
    .await
}

/// `maySetParent`: the permission has to hold for the child *and* for the parent.
///
/// Java spells it as two separate checks and lets the parent be absent, which is how
/// `/rg setparent <id>` with no parent detaches.
#[must_use]
pub(crate) async fn may_set_parent(
    sender: &CommandSender,
    server: &Arc<Server>,
    child: &Arc<ProtectedRegion>,
    parent: Option<&Arc<ProtectedRegion>>,
) -> bool {
    if !has_pattern_permission(sender, server, "setparent", child).await {
        return false;
    }
    match parent {
        Some(parent) => has_pattern_permission(sender, server, "setparent", parent).await,
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_exact_and_wildcard_denials_precede_operator_fallback() {
        let node = "worldguard:region.flag.spawn";
        for denied in [
            node,
            "worldguard:*",
            "worldguard:region",
            "worldguard:region.*",
            "worldguard:region.flag.*",
        ] {
            assert_eq!(
                explicit_permission(node, |candidate| (candidate == denied).then_some(false)),
                Some(false)
            );
        }
        assert_eq!(explicit_permission(node, |_| None), None);
        assert_eq!(
            explicit_permission(node, |candidate| match candidate {
                "worldguard:region.flag.spawn" => Some(true),
                "worldguard:*" => Some(false),
                _ => None,
            }),
            Some(true)
        );
    }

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

    /// Whether a sender holding exactly `held` may set `flag` to `value` on `spawn`.
    ///
    /// This drives the decision the live path makes, with the node lookup replaced by the
    /// grants written out here, so what is asserted is the answer and not the shape of a
    /// string: the node the code asks about is built by the code, and the node it has to
    /// match is written out by hand.
    fn may_set<S: AsRef<str>>(
        held: &[S],
        role: Role,
        flag_name: &str,
        value: Option<&str>,
    ) -> bool {
        flag_value_permission(flag_name, value, "spawn", role, |node| {
            held.iter().any(|grant| grant.as_ref() == node)
        })
    }

    /// The value is sanitised before it reaches the node, so `Deny!` and `deny` are one
    /// permission and not two.
    ///
    /// `RegionPermissionModel.java:151` is `value.trim().toLowerCase().replaceAll("[^a-z0-9]",
    /// "")`. Without it, an operator would have to grant one node per spelling of every
    /// value, and — the other way round, which is worse — the value a player typed would
    /// decide which node is asked, so a grant written for `deny` would not answer `Deny!`.
    #[test]
    fn a_value_is_sanitised_before_the_node_is_asked() {
        let deny = ["worldguard:region.flag.flags.block-break.deny.spawn"];

        assert!(may_set(&deny, Role::Stranger, "block-break", Some("deny")));
        assert!(may_set(&deny, Role::Stranger, "block-break", Some("Deny!")));
        assert!(may_set(
            &deny,
            Role::Stranger,
            "block-break",
            Some("  DENY  ")
        ));
        assert!(may_set(
            &deny,
            Role::Stranger,
            "block-break",
            Some("d-e-n-y")
        ));

        // The node asked about is not the value as it was typed, so a *different* value is
        // still refused against a `deny` grant.
        assert!(!may_set(
            &deny,
            Role::Stranger,
            "block-break",
            Some("allow")
        ));
        assert!(!may_set(
            &deny,
            Role::Stranger,
            "block-break",
            Some("denied")
        ));
    }

    /// Java cuts the sanitised value at twenty characters
    /// (`RegionPermissionModel.java:152-154`), so a long value and its own twenty-character
    /// prefix are one permission.
    #[test]
    fn a_long_value_is_cut_to_twenty_sanitised_characters() {
        let prefix = "abcdefghijklmnopqrst";
        assert_eq!(
            prefix.len(),
            20,
            "the cut has to be twenty characters to be a test"
        );
        let held = [format!("worldguard:region.flag.flags.pvp.{prefix}.spawn")];

        assert!(
            may_set(
                &held,
                Role::Stranger,
                "pvp",
                Some(&format!("{prefix}and-more"))
            ),
            "a value longer than twenty characters must answer to the node its prefix builds"
        );
        assert!(may_set(&held, Role::Stranger, "pvp", Some(prefix)));
        assert!(
            may_set(&held, Role::Stranger, "pvp", Some(&format!("{prefix}x"))),
            "the twenty-first sanitised character is past the cut, so it cannot matter"
        );
        assert!(
            !may_set(&held, Role::Stranger, "pvp", Some(&"z".repeat(21))),
            "a value whose first twenty sanitised characters differ is a different node"
        );
    }

    /// Removing a flag is a value of no value, and Java spells that `unset`
    /// (`RegionPermissionModel.java:156`) rather than leaving the node's value empty.
    #[test]
    fn removing_a_flag_asks_for_the_literal_unset() {
        let unset = ["worldguard:region.flag.flags.pvp.unset.spawn"];
        assert!(may_set(&unset, Role::Stranger, "pvp", None));

        // A value grant does not answer a removal.
        let valued = ["worldguard:region.flag.flags.pvp.deny.spawn"];
        assert!(!may_set(&valued, Role::Stranger, "pvp", None));
    }

    /// The flag name is lowercased into the node
    /// (`RegionPermissionModel.java:161`), and the host matches the namespace
    /// case-sensitively, so a node spelled any other way is not this node.
    #[test]
    fn the_flag_name_is_lowercased_into_the_node() {
        let held = ["worldguard:region.flag.flags.block-break.deny.spawn"];
        assert!(may_set(&held, Role::Stranger, "Block-Break", Some("deny")));
        assert!(!may_set(
            &["worldguard:region.flag.flags.BLOCK-BREAK.deny.spawn"],
            Role::Stranger,
            "Block-Break",
            Some("deny")
        ));
    }

    /// The check this whole port was missing: `flag.regions.<id>` is the *first* of the two
    /// permissions and does not imply the second.
    ///
    /// Java asks both — `maySetFlag(existing)` and then
    /// `maySetFlag(existing, foundFlag, value)` (`RegionCommands.java:538` and `:572`) — and
    /// the second is an undeclared node on Bukkit, so it falls to `DEFAULT_PERMISSION` and
    /// only an operator holds it. Asking only the first lets anybody granted
    /// `flag.regions.spawn` set *any* flag to *any* value on that region.
    #[test]
    fn holding_only_the_regions_node_does_not_allow_any_flag_or_value() {
        let held = ["worldguard:region.flag.regions.spawn"];
        for flag_name in ["block-break", "pvp", "build", "teleport", "entry"] {
            for value in [
                None,
                Some("deny"),
                Some("allow"),
                Some("-1"),
                Some("  ALLOW  "),
            ] {
                assert!(
                    !may_set(&held, Role::Stranger, flag_name, value),
                    "worldguard:region.flag.regions.spawn must not by itself allow \
                     {flag_name} = {value:?}"
                );
            }
        }
    }

    /// Ownership still widens the *value* node, because it widens whichever node the check
    /// is about (`hasPatternPermission` is the same method either way).
    #[test]
    fn ownership_widens_the_value_node_as_it_does_any_other() {
        let own = ["worldguard:region.flag.flags.pvp.allow.own.spawn"];
        assert!(may_set(&own, Role::Owner, "pvp", Some("allow")));
        assert!(!may_set(&own, Role::Member, "pvp", Some("allow")));

        let member = ["worldguard:region.flag.flags.pvp.allow.member.spawn"];
        assert!(may_set(&member, Role::Owner, "pvp", Some("allow")));
        assert!(may_set(&member, Role::Member, "pvp", Some("allow")));
        assert!(!may_set(&member, Role::Stranger, "pvp", Some("allow")));
    }

    /// The two flag permissions are different nodes and neither stands in for the other.
    ///
    /// `maySetFlag` is overloaded in Java: the flag name is appended to `flag.flags.` by the
    /// *value* overload and by the flag overload alike, and the value adds one more segment
    /// on top (`RegionPermissionModel.java:141-162`). The FLAGS LIST uses the flag-only
    /// form (`RegionCommands.java:1274`), so the two call sites must not be merged, and
    /// neither may fall back to the other.
    #[test]
    fn the_flag_node_and_the_value_node_are_not_each_other() {
        let flag_only = ["worldguard:region.flag.flags.pvp.spawn"];
        let value_only = ["worldguard:region.flag.flags.pvp.allow.spawn"];
        let value = Some("allow");

        assert!(
            pattern_permission("flag.flags.pvp", "spawn", Role::Stranger, |node| {
                flag_only.contains(&node)
            }),
            "the flag-only form is the node the FLAGS LIST asks about"
        );
        assert!(
            !flag_value_permission("pvp", value, "spawn", Role::Stranger, |node| {
                flag_only.contains(&node)
            }),
            "holding the flag node must not set a value"
        );
        assert!(
            !pattern_permission("flag.flags.pvp", "spawn", Role::Stranger, |node| {
                value_only.contains(&node)
            }),
            "holding a value node must not answer the FLAGS LIST's flag-only node"
        );
    }

    /// The spellings, so a change to either is visible on its own and not only through a
    /// grant list that happens to contain the answer.
    #[test]
    fn the_value_node_is_the_one_java_builds() {
        assert_eq!(
            flag_value_node("block-break", Some("Deny!")),
            "flag.flags.block-break.deny"
        );
        assert_eq!(
            flag_value_node("Block-Break", None),
            "flag.flags.block-break.unset"
        );
        assert_eq!(
            format!(
                "{PREFIX}{REGION}.{}.spawn",
                flag_value_node("pvp", Some("deny"))
            ),
            "worldguard:region.flag.flags.pvp.deny.spawn"
        );
    }
}
