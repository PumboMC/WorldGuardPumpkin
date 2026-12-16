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
//! prefix case-sensitively, so the same nodes are spelled
//! `worldguard:region.claim` and `worldguard:region.flag.regions.spawn` here. The
//! suffix after the colon is unchanged.
//!
//! Fixed permission nodes are registered at startup. Region-specific nodes
//! are registered when a command checks them so the host can apply their
//! operator default before firing its permission event.

use std::sync::OnceLock;

use pumpkin_plugin_api::Context;
use pumpkin_plugin_api::permission::{Permission, PermissionDefault, PermissionLevel};

/// The plugin name, which is also the permission namespace.
///
/// `Context::register_permission` matches this case-sensitively, so the two
/// must be identical.
pub const NAMESPACE: &str = crate::PLUGIN;

static CONTEXT: OnceLock<Context> = OnceLock::new();

/// The node both command roots are registered against.
///
/// Java puts no permission on `/rg` or `/wg` at all (`ProtectionCommands.java:38-44`), and
/// none on `/wg version` or `/wg help` either (`WorldGuardCommands.java:80`), so every
/// sender has to reach those. This host cannot express "no requirement", only "a
/// requirement"; `PermissionDefault::Allow` is the requirement every sender holds, and an
/// operator can still take the commands away from one player by granting them
/// `worldguard:use: false`, because an explicit attachment is read before the default.
///
/// This is the only node here that gates nothing but the root. Every subcommand behind it
/// asks for its own node in its handler, which is the shape the port already had.
pub const USE: &str = "worldguard:use";

/// `/wg reload`, `WorldGuardCommands.java:90`'s `@CommandPermissions({"worldguard.reload"})`.
///
/// Spelled Java's way, with no `region` segment: it is a plain plugin node rather than a
/// per-region one, so `perms::has_plugin_permission` asks for it under the name `"reload"`.
/// The `worldguard:admin.reload` this port used to register was not a node any WorldGuard
/// permissions file contains.
pub const RELOAD: &str = "worldguard:reload";

/// Region protection bypass; the host applies explicit denials before the operator default.
pub const BYPASS: &str = "worldguard:bypass";

/// Receiving blacklist and region notifications, Java's `worldguard.notify`.
pub const NOTIFY: &str = "worldguard:notify";

/// `/rg list`, `RegionPermissionModel.mayList` (`:121-123`).
pub const REGION_LIST: &str = "worldguard:region.list";

/// `/rg claim`, `RegionPermissionModel.mayClaim` (`:79-81`).
pub const REGION_CLAIM: &str = "worldguard:region.claim";

/// `/rg define`, `RegionPermissionModel.mayDefine` (`:71-73`).
///
/// A node of its own rather than a reuse of [`REGION_CLAIM`]: WorldGuard gates the two
/// separately (`RegionPermissionModel.mayDefine` against `mayClaim`), so a server owner who
/// follows the documentation and grants `worldguard:region.define` gets nothing unless this
/// node exists.
pub const REGION_DEFINE: &str = "worldguard:region.define";

/// `/rg save`. Java's `mayForceSaveRegions()` (`RegionCommands.java:930`), which resolves to
/// this node.
///
/// Checked in the handler, not on a node the host could gate: the root of a registered
/// command is the only place the host attaches a permission, and the root has to be the
/// node every sender holds. An operator grants this to delegate "save the region data"
/// without handing over anything else.
pub const REGION_SAVE: &str = "worldguard:region.save";

/// `/rg load`. Java's `mayForceLoadRegions()` (`RegionCommands.java:870`).
///
/// Worth a node of its own because a reload throws away every unsaved region edit, so it is
/// the most destructive thing in the command set.
pub const REGION_LOAD: &str = "worldguard:region.load";

/// Every node, as `(node, description)`.
///
/// Kept in one table so a subcommand cannot be added without its node existing — and,
/// the other half of that, so a node cannot be added without something *reaching* it
/// either. Registering a node nothing asks for is a false promise in the registry that an
/// operator reading the node list is entitled to take literally, and
/// `commands::tests::every_node_is_either_a_command_root_or_a_handler_check` is what
/// enforces the second half.
pub const ALL: [(&str, &str); 11] = [
    (
        USE,
        "Allows using /rg and /wg at all, and seeing their help.",
    ),
    (RELOAD, "Allows /wg reload."),
    (BYPASS, "Allows bypassing region protection."),
    (NOTIFY, "Receives WorldGuard notifications."),
    (
        "worldguard:region.unlimited",
        "Exempts region claims from ownership limits.",
    ),
    (
        "worldguard:region.toggle-bypass",
        "Allows toggling region bypass.",
    ),
    (REGION_LIST, "Allows /rg list."),
    (REGION_SAVE, "Allows /rg save."),
    (REGION_LOAD, "Allows /rg load."),
    (REGION_CLAIM, "Allows /rg claim."),
    (REGION_DEFINE, "Allows /rg define."),
];

/// Whether `node` is inside this plugin's namespace, and so registerable.
#[must_use]
pub fn is_own(node: &str) -> bool {
    node.starts_with(&format!("{NAMESPACE}:"))
}

/// The node the host will actually check for `node`.
///
/// `Context::register_command` prefixes a bare suffix with the plugin's metadata name and
/// passes a name that already contains a colon through unchanged
/// (`plugin/api/context.rs:167-173`), so the two spellings reach *different* registry
/// entries and a caller that guesses which one applies registers a node nobody holds.
#[must_use]
pub fn resolved(node: &str) -> String {
    if node.contains(':') {
        node.to_string()
    } else {
        format!("{NAMESPACE}:{node}")
    }
}

/// The host's default for WorldGuard operator permissions.
fn operator_default() -> PermissionDefault {
    PermissionDefault::Op(PermissionLevel::Three)
}

/// The default for one entry of [`ALL`].
///
/// [`USE`] is the exception and is deliberate: it is the root, and Java's root asks for
/// nothing, so it has to be a node every sender holds rather than an operator one.
fn default_for(node: &str) -> PermissionDefault {
    match node {
        USE => PermissionDefault::Allow,
        _ => operator_default(),
    }
}

/// Register the specific node a region command is about to check.
pub(crate) fn register_command_node(node: &str) {
    static SEEN: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    if ALL.iter().any(|(registered, _)| *registered == node) {
        return;
    }
    if SEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(node.to_string())
    {
        let context = CONTEXT.get().expect("permission context installed on load");
        register(
            context,
            node,
            "WorldGuard region command",
            operator_default(),
        );
    }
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
pub fn register_all(context: Context) -> (&'static Context, usize) {
    let context = CONTEXT.get_or_init(|| context);
    let count = ALL
        .iter()
        .filter(|(node, description)| register(context, node, description, default_for(node)))
        .count();
    (context, count)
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

    /// A node listed twice is registered once and described twice, and the second
    /// description is the one an operator reads.
    #[test]
    fn no_node_is_declared_twice() {
        let mut seen: Vec<&str> = Vec::new();
        for (node, _) in ALL {
            assert!(!seen.contains(&node), "{node} is declared more than once");
            seen.push(node);
        }
    }

    /// `resolved` has to mirror the host, because the two spellings resolve to
    /// different registry entries and only one of them is ever held.
    ///
    /// `Context::register_command` prefixes a bare suffix with the plugin name and
    /// passes a colon-bearing name through unchanged
    /// (`plugin/api/context.rs:167-173`). Passing an already-prefixed name as a
    /// suffix would produce `worldguard:worldguard.use`, which nobody holds.
    #[test]
    fn resolved_mirrors_the_hosts_prefixing() {
        assert_eq!(resolved("use"), format!("{NAMESPACE}:use"));
        assert_eq!(resolved(USE), USE);
        assert_eq!(resolved("worldguard:use"), USE);
    }

    /// The root is the one node every sender holds.
    ///
    /// Java declares no permission on `/rg`, `/wg`, `/wg version` or `/wg help`, so
    /// anything else leaves those unreachable for the players who most need to be
    /// able to type `/wg version`. Every other node here can rewrite or delete a
    /// region, and stays operator-only.
    ///
    #[test]
    fn the_root_is_the_one_node_everybody_holds() {
        assert!(matches!(default_for(USE), PermissionDefault::Allow));
        for (node, _) in ALL {
            if node != USE {
                assert!(
                    matches!(
                        default_for(node),
                        PermissionDefault::Op(PermissionLevel::Three)
                    ),
                    "{node} must stay operator-only, and at Java's OP level"
                );
            }
        }
    }

    /// The per-region nodes must not creep into this table.
    ///
    /// Their region IDs are resolved when commands run.
    #[test]
    fn no_per_region_node_is_declared() {
        for (node, _) in ALL {
            for verb in [
                "select",
                "teleport",
                "teleportcenter",
                "flag",
                "addmember",
                "addowner",
                "removemember",
                "removeowner",
                "setpriority",
                "setparent",
                "redefine",
                "remove",
                "info",
            ] {
                assert!(
                    !node.starts_with(&format!("{NAMESPACE}:region.{verb}.")),
                    "{node} looks like a per-region `{verb}` node, which should be registered at use time"
                );
            }
        }
    }
}
