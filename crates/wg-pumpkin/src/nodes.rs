//! Permission nodes.
//!
//! Every node starts with `worldguard:`, and that is not a style choice.
//! `Context::register_permission` rejects any node outside the plugin's own
//! metadata name followed by a colon, and `register_command` turns whatever node
//! it is given into a requirement on `source.has_permission(...)`.
//!
//! A node that is never registered is denied at every op level, so the command
//! behind it reports *"Unknown command"* and looks like it does not exist -- to
//! operators included. That is exactly the failure this module exists to prevent.
//!
//! Note what `PluginMetadata::permissions` is *not*: it is the WASI capability
//! list (`fs.read.data` and friends). A node written there is a no-op.
//!
//! ## Relationship to the Java names
//!
//! WorldGuard's Java permission tree is `worldguard.region.claim` and so on,
//! dotted and case-insensitive. Pumpkin namespaces by colon and matches the
//! prefix case-sensitively, so the same nodes are spelled `worldguard:region` and
//! `worldguard:region.claim` here. The suffix after the colon is unchanged.
//!
//! `Context::register_command` expands a node that has no colon to
//! `{plugin}:{node}`, so command roots are registered by their bare suffix and
//! the host does the prefixing. Passing an already-prefixed name would produce
//! `worldguard:worldguard.region`, which nobody holds.

use pumpkin_plugin_api::Context;
use pumpkin_plugin_api::permission::{Permission, PermissionDefault, PermissionLevel};

/// The plugin name, which is also the permission namespace.
///
/// `Context::register_permission` matches this case-sensitively, so the two
/// must be identical.
pub const NAMESPACE: &str = crate::PLUGIN;

/// `/rg` and everything under it.
pub const REGION: &str = "worldguard:region";
/// `/rg list`.
pub const REGION_LIST: &str = "worldguard:region.list";
/// `/rg info`.
pub const REGION_INFO: &str = "worldguard:region.info";
/// `/rg delete`.
pub const REGION_DELETE: &str = "worldguard:region.delete";
/// `/rg claim`.
pub const REGION_CLAIM: &str = "worldguard:region.claim";
/// `/rg create`.
pub const REGION_CREATE: &str = "worldguard:region.create";
/// `/rg define`, and its `def` and `d` aliases.
///
/// A node of its own rather than a reuse of [`REGION_CLAIM`]: WorldGuard gates the two
/// separately (`RegionPermissionModel.mayDefine` against `mayClaim`), so a server owner who
/// follows the documentation and grants `worldguard:region.define` gets nothing unless this
/// node exists.
pub const REGION_DEFINE: &str = "worldguard:region.define";
/// `/rg expand`.
pub const REGION_EXPAND: &str = "worldguard:region.expand";
/// `/rg shrink`.
pub const REGION_SHRINK: &str = "worldguard:region.shrink";
/// `/rg setpriority`, `/rg setparent` and `/rg flag`.
pub const REGION_SET: &str = "worldguard:region.set";
/// `/rg addmember` and `/rg removemember`.
pub const REGION_MEMBER: &str = "worldguard:region.member";
/// `/rg addowner` and `/rg removeowner`.
pub const REGION_OWNER: &str = "worldguard:region.owner";
/// `/rg delete`.
///
/// Separate from the rest because Java gates removal on a *pattern* permission rather than
/// a plain one, so an operator who may define regions is still refused here.
pub const REGION_REMOVE: &str = "worldguard:region.remove";
/// `/wg` and everything under it.
pub const ADMIN: &str = "worldguard:admin";
/// `/wg reload`.
pub const ADMIN_RELOAD: &str = "worldguard:admin.reload";

/// The suffix `register_command` should be handed for `/rg`.
///
/// Without the namespace: the host prefixes it with the plugin name.
pub const REGION_ROOT: &str = "region";

/// The suffix `register_command` should be handed for `/wg`.
pub const ADMIN_ROOT: &str = "admin";

/// Every node, as `(node, description)`.
///
/// Kept in one table so a subcommand cannot be added to the tree without its
/// node existing, which is the failure that makes a command silently invisible.
pub const ALL: [(&str, &str); 15] = [
    (REGION, "Allows using /rg and every /rg subcommand."),
    (REGION_LIST, "Allows /rg list."),
    (REGION_INFO, "Allows /rg info."),
    (REGION_DELETE, "Allows /rg delete."),
    (REGION_CLAIM, "Allows /rg claim."),
    (REGION_CREATE, "Allows /rg create."),
    (REGION_DEFINE, "Allows /rg define."),
    (REGION_EXPAND, "Allows /rg expand."),
    (REGION_SHRINK, "Allows /rg shrink."),
    (
        REGION_SET,
        "Allows /rg setpriority, /rg setparent and /rg flag.",
    ),
    (REGION_MEMBER, "Allows /rg addmember and /rg removemember."),
    (REGION_OWNER, "Allows /rg addowner and /rg removeowner."),
    (REGION_REMOVE, "Allows /rg delete."),
    (ADMIN, "Allows using /wg and every /wg subcommand."),
    (ADMIN_RELOAD, "Allows /wg reload."),
];

/// Whether `node` is inside this plugin's namespace, and so registerable.
#[must_use]
pub fn is_own(node: &str) -> bool {
    node.starts_with(&format!("{NAMESPACE}:"))
}

/// The default for a node an operator should hold.
///
/// Operator level two, matching WorldEdit: a plain survival player gets none of
/// them, because every one of these can hand out the ability to rewrite or
/// delete somebody's build.
#[must_use]
pub fn op_two() -> PermissionDefault {
    PermissionDefault::Op(PermissionLevel::Two)
}

/// Register one node, reporting whether it is live.
///
/// Returns `Err("Permission ... is already registered")` when the plugin is
/// loaded twice. That is not fatal, so it counts as success.
fn register(context: &Context, node: &str, description: &str, default: PermissionDefault) -> bool {
    match context.register_permission(&Permission {
        node: node.to_string(),
        description: description.to_string(),
        default,
        // Always empty on purpose. The host only reads `children` while walking a
        // player's *attachment* parents; the registry-default path reads `default`
        // and nothing else, so declaring children would have no effect on any
        // default and would read as if it did.
        children: Vec::new(),
    }) {
        Ok(()) => true,
        Err(message) if message.contains("already registered") => true,
        Err(message) => {
            // A namespace mistake lands here, and every command behind the node
            // becomes invisible to everybody. Loud is the only safe response.
            pumpkin_plugin_api::logging::log(
                pumpkin_plugin_api::logging::LogLevel::Error,
                &format!("[WorldGuard] could not register {node}: {message}"),
            );
            false
        }
    }
}

/// Register every node in [`ALL`], returning how many are live.
///
/// The namespace has to match the plugin's metadata name or the host refuses
/// every one of them, which is why this runs in `on_load` rather than lazily.
#[must_use]
pub fn register_all(context: &Context) -> usize {
    ALL.iter()
        .filter(|(node, description)| register(context, node, description, op_two()))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every node is inside the plugin's own namespace.
    ///
    /// The host enforces this with an error, and the failure is invisible in
    /// game: the command reports "Unknown command" for everybody, operators
    /// included.
    #[test]
    fn every_node_is_in_the_plugin_namespace() {
        assert_eq!(NAMESPACE, crate::PLUGIN);
        for (node, _) in ALL {
            assert!(is_own(node), "{node} is outside the {NAMESPACE}: namespace");
        }
    }

    /// The command roots are bare, so the host does the prefixing.
    ///
    /// Passing a prefixed name makes the host build
    /// `worldguard:worldguard.region`, which nobody holds.
    #[test]
    fn the_command_roots_are_bare_suffixes() {
        assert!(!REGION_ROOT.contains(':'));
        assert!(!ADMIN_ROOT.contains(':'));
        assert_eq!(format!("{NAMESPACE}:{REGION_ROOT}"), REGION);
        assert_eq!(format!("{NAMESPACE}:{ADMIN_ROOT}"), ADMIN);
    }

    /// Every subcommand this port implements has a node behind it.
    #[test]
    fn every_implemented_subcommand_has_a_node() {
        for node in [
            REGION,
            REGION_LIST,
            REGION_INFO,
            REGION_DELETE,
            REGION_CLAIM,
            REGION_CREATE,
            REGION_DEFINE,
            REGION_EXPAND,
            REGION_SHRINK,
            REGION_SET,
            REGION_MEMBER,
            REGION_OWNER,
            REGION_REMOVE,
            ADMIN,
            ADMIN_RELOAD,
        ] {
            assert!(
                ALL.iter().any(|(declared, _)| *declared == node),
                "{node} is used but not declared in ALL"
            );
        }
    }
}
