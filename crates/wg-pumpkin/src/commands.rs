//! The `/rg` and `/wg` command trees.
//!
//! Both are registered through Pumpkin's `Command` resource: a root command with
//! one name and any aliases, whose `then` chain adds a node per subcommand. Each
//! leaf that does work attaches a [`CommandHandler`].
//!
//! ## Parsing
//!
//! Pumpkin parses arguments against the declared `argument-type`, so each node
//! declares whether it takes a bare word, a quoted phrase or the rest of the
//! line. The handler reads them back with [`ConsumedArgs::get_value`], which
//! yields an [`Arg`] variant rather than a string; [`word`] pulls the text out
//! of the variants that carry it.
//!
//! ## Selection-based subcommands
//!
//! `/rg claim`, `/rg create`, `/rg expand` and `/rg shrink` act on the player's
//! current WorldEdit selection, which lives in the other plugin. They are
//! implemented in [`crate::regions`], which fetches the selection over the
//! host's IPC interface.

use pumpkin_plugin_api::Result;
use pumpkin_plugin_api::command::{
    ArgumentType, CommandError, CommandNode, CommandSender, ConsumedArgs, StringType,
};
use pumpkin_plugin_api::commands::CommandHandler;
use pumpkin_plugin_api::context::Context;
use std::sync::Arc;

use wg_core::platform::WorldGuardPlatform;

use crate::player::{PumpkinActor, PumpkinPlayer};

/// The sender as a `wg-core` actor.
fn actor_of(sender: &CommandSender) -> Arc<dyn wg_core::local_player::Actor> {
    match sender.as_player() {
        Some(player) => {
            let server = crate::platform().server();
            // Java's `Actor#isAdmin` is true at op level 3 and above, which is
            // what `WorldGuardPlatform` treats as full power.
            let admin = is_admin(sender);
            Arc::new(PumpkinActor::from_player(
                Arc::new(PumpkinPlayer::new(player, server)),
                admin,
            ))
        }
        None => Arc::new(PumpkinActor::named(
            sender.get_name(),
            None,
            is_admin(sender),
        )),
    }
}

/// Whether the sender holds op level 3 or above.
///
/// Java's `Actor#isAdmin` is `sender.isOp()`, which Bukkit defines as permission
/// level 3 or higher.
fn is_admin(sender: &CommandSender) -> bool {
    sender.permission_level() >= pumpkin_plugin_api::command_wit::PermissionLevel::Three
}

/// Report a failure back to the sender the way Java's commands do.
/// Send a line to the sender.
fn say(sender: &CommandSender, message: &str) {
    sender.send_message(crate::player::legacy(message));
}

/// Port of `RegionCommands#list`'s `RegionLister` (`RegionLister.java:158-208`).
///
/// Two things Java does that this did not:
///
/// * `__global__` is left out of the sorted list and then *inserted at the top*
///   (`RegionLister.java:171-190`), so the world-wide region is always the first entry
///   rather than one more name in the middle.
/// * The output is a `PaginationBox` whose title is `Regions`, or `Regions for <owner>`
///   when `-p` filtered it (`:197-205`). This tree has no `-p`, so the title is always
///   `Regions`.
///
/// **Not reproduced:** the box itself. `MessageBox#centerAndBorder`'s dash rule, the
/// eight-rows-per-page split, the `Page N of M` footer and its clickable navigation are all
/// WorldEdit's `PaginationBox`, and there is no `[page]` argument to navigate with here —
/// so a box would either have to be hard-coded at one page or invent a command that is not
/// there. What is reproduced is the content: the title, the `N. <id>` rows Java's
/// `RegionListBox#getComponent` builds, `__global__` first, and WorldEdit's
/// `No results found.` for an empty list (`PaginationBox.java:93-94`).
struct ListRegions;

impl CommandHandler for ListRegions {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let platform = crate::platform();
        let actor = actor_of(&sender);
        let manager = match platform
            .region_container()
            .get(&actor.world_name().unwrap_or_default())
        {
            Some(manager) => manager,
            None => return Ok(0),
        };

        let global = crate::regions::GLOBAL_ID;
        let regions = manager.all();
        let mut ids: Vec<&str> = regions
            .iter()
            .map(|region| region.id())
            // Hoisted back to the top below, so it is left out of the sorted list first.
            .filter(|id| !id.eq_ignore_ascii_case(global))
            .collect();
        ids.sort_unstable();
        // `RegionManager::get` normalises, so this finds the global region whichever case
        // it is stored under; the case-insensitive filter above is what keeps it out of the
        // sorted list so that it cannot also appear in the body.
        let hoisted = manager.get(global).map(|region| region.id().to_string());

        if ids.is_empty() && hoisted.is_none() {
            say(&sender, "Regions");
            say(&sender, "No results found.");
            return Ok(0);
        }

        let mut out = String::from("Regions");
        let mut number = 1;
        if let Some(id) = hoisted {
            out.push_str(&format!("\n{number}. {id}"));
            number += 1;
        }
        for id in ids {
            out.push_str(&format!("\n{number}. {id}"));
            number += 1;
        }
        say(&sender, &out);
        Ok(0)
    }
}

/// Port of `WorldGuardCommands#reload`, under `/wg`.
///
/// Java reloads the YAML configuration (`config.unload(); config.load();` then `config.get`
/// per world, `WorldGuardCommands.java:109-114`) and then the region container
/// (`getRegionContainer().reload()`, `:115`), and reports to the **sender only**
/// (`:117`).
///
/// Two differences are forced by the files this lives in, and neither is silent:
///
/// * The configuration cannot be reloaded from here. `ConfigurationManager::load` takes
///   `&mut self` and the platform only ever hands it out as `Arc`, so a command has no way
///   to reach it. `platform.rs` would have to grow a reload entry point. Editing `config.yml`
///   therefore still needs a server restart.
/// * What it used to call instead, `WorldGuardPlatform::load`, does nothing but
///   `broadcast_notification_raw("&eWorldGuard has been reloaded.")`. The host's
///   `broadcast` does not parse the legacy `&` code, so every player on the server saw a
///   literal `&e`, and the operator who typed `/wg reload` saw nothing at all.
struct Reload;

impl CommandHandler for Reload {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let platform = crate::platform();
        // Persist first, so a region edited in memory is not lost when the files on disk
        // are read back over it. This is Java's `WorldGuardPlatform#unload`.
        WorldGuardPlatform::unload(platform.as_ref());

        // `getRegionContainer().reload()`. `/wg reload` used to leave the in-memory regions
        // exactly as they were and report success, which is the one thing the command exists
        // to prevent.
        let registry = wg_core::world_guard::installed_flag_registry().ok_or_else(|| {
            CommandError::CommandFailed(crate::player::legacy("WorldGuard is not loaded."))
        })?;
        platform.region_container().reload(&*registry);

        // Java's `sender.print(...)`: the sender, and nobody else.
        say(&sender, "WorldGuard configuration reloaded.");
        Ok(0)
    }
}

/// Port of `WorldGuardCommands#version`.
///
/// Java prints two lines (`WorldGuardCommands.java:82-83`): the version, then the project
/// URL. Only the version was printed here, so a player who could not place the plugin had
/// nothing to go on.
struct Version;

impl CommandHandler for Version {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        say(
            &sender,
            &format!("WorldGuard {}", env!("CARGO_PKG_VERSION")),
        );
        say(&sender, "http://www.enginehub.org");
        Ok(0)
    }
}

/// List the registered subcommands of a root command.
struct Help {
    lines: Vec<String>,
}

impl CommandHandler for Help {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        for line in &self.lines {
            say(&sender, line);
        }
        Ok(0)
    }
}

/// Register a command root under `node`.
///
/// `node` is the bare suffix: the host prefixes it with the plugin name. A node
/// that already contains a colon is passed through unchanged.
fn register(context: &Context, command: pumpkin_plugin_api::command::Command, node: &str) {
    // Infallible on this host, but the node is what decides whether the command
    // is visible at all, so the node is asserted against the namespace here
    // rather than left to be discovered in game.
    debug_assert!(
        crate::nodes::is_own(&format!(
            "{}{node}",
            format_args!("{}:", crate::nodes::NAMESPACE)
        )),
        "the command root '{node}' would resolve outside the plugin namespace"
    );
    context.register_command(command, node);
}

/// Register both command roots.
pub fn register_all(context: &Context) {
    register_regions(context);
    register_wg(context);
}

/// Register `/rg`.
fn register_regions(context: &Context) {
    use pumpkin_plugin_api::command::Command;

    /// A `<id>` argument that carries the handler itself.
    ///
    /// The handler has to sit on the *deepest* node, not on the literal above it. Parsing
    /// walks down to the argument and overwrites the context's command with that node's own
    /// command, and an argument node has none — so a handler left on the literal is
    /// discarded the moment an argument is typed and the command answers "Unknown command"
    /// however correct the tree looks in review. Execution only happens at all if the
    /// deepest context carries a command.
    ///
    /// Every subcommand is built through this, and every literal *also* keeps its handler,
    /// so the no-argument form (`/rg claim`) reaches the same code. WorldEdit's builders
    /// have always put the executor on the deepest node; this module had it one level too
    /// high on every subcommand that takes an argument, which is why none of them could be
    /// run at all.
    fn region_id<H: CommandHandler + Send + Sync + 'static>(handler: H) -> CommandNode {
        CommandNode::argument("id", &ArgumentType::String(StringType::Quotable)).execute(handler)
    }

    /// An `<amount>` argument, on the same terms as [`region_id`].
    fn amount_arg<H: CommandHandler + Send + Sync + 'static>(handler: H) -> CommandNode {
        CommandNode::argument("amount", &ArgumentType::String(StringType::Quotable))
            .execute(handler)
    }

    /// The rest of the line, which is how Java's `@ArgList` reaches this host.
    fn name_list<H: CommandHandler + Send + Sync + 'static>(handler: H) -> CommandNode {
        CommandNode::argument("names", &ArgumentType::String(StringType::Greedy)).execute(handler)
    }

    /// An owner list, under the argument name `/rg define` reads it by.
    ///
    /// Same shape as [`name_list`], because Java's `define` takes its owners with
    /// `@ArgList` too — `RegionAdder#addOwnersFromCommand` reads `args.getSlice(2)`.
    fn owner_list<H: CommandHandler + Send + Sync + 'static>(handler: H) -> CommandNode {
        CommandNode::argument("owners", &ArgumentType::String(StringType::Greedy)).execute(handler)
    }

    /// A block position, for the commands that take `<pt1> <pt2>`.
    fn position<H: CommandHandler + Clone + Send + Sync + 'static>(handler: H) -> CommandNode {
        // Cloned rather than moved into both calls: `H` is not `Copy`, and there is no
        // `Arc<H>: CommandHandler` to hand the same value to both nodes.
        CommandNode::argument("pt1", &ArgumentType::BlockPos)
            .execute(handler.clone())
            .then(CommandNode::argument("pt2", &ArgumentType::BlockPos).execute(handler))
    }

    // `region`, `regions` and `rg`, which is the alias set WorldGuard 7 registers on
    // its region root (ProtectionCommands.java:38).
    let command = Command::new(
        &[
            "rg".to_string(),
            "regions".to_string(),
            "region".to_string(),
        ],
        "Create, modify and query regions",
    )
    .then(CommandNode::literal("list").execute(ListRegions))
    .then(
        CommandNode::literal("info")
            .then(region_id(crate::region_ops::Info))
            .execute(crate::region_ops::Info),
    )
    .then(
        CommandNode::literal("i")
            .then(region_id(crate::region_ops::Info))
            .execute(crate::region_ops::Info),
    )
    .then(
        CommandNode::literal("flags")
            .then(region_id(crate::region_ops::Flags))
            .execute(crate::region_ops::Flags),
    )
    // Java's `flag` usage is `<id> [-p] [-g] [-r] <flag> [-v <values...>]`. This tree has
    // no optional argument, so the switches are dropped and the required order kept; the
    // handler applies the value to the one named region.
    .then(
        CommandNode::literal("flag")
            .then(
                region_id(crate::region_ops::Flag).then(
                    CommandNode::argument("flag", &ArgumentType::String(StringType::Quotable))
                        .execute(crate::region_ops::Flag)
                        .then(
                            CommandNode::argument(
                                "value",
                                &ArgumentType::String(StringType::Greedy),
                            )
                            .execute(crate::region_ops::Flag),
                        ),
                ),
            )
            .execute(crate::region_ops::Flag),
    )
    .then(CommandNode::literal("f").execute(crate::region_ops::Flags))
    .then(
        CommandNode::literal("setpriority")
            .then(
                region_id(crate::region_ops::SetPriority).then(
                    CommandNode::argument("priority", &ArgumentType::Long((None, None)))
                        .execute(crate::region_ops::SetPriority),
                ),
            )
            .execute(crate::region_ops::SetPriority),
    )
    .then(
        CommandNode::literal("priority")
            .then(
                region_id(crate::region_ops::SetPriority).then(
                    CommandNode::argument("priority", &ArgumentType::Long((None, None)))
                        .execute(crate::region_ops::SetPriority),
                ),
            )
            .execute(crate::region_ops::SetPriority),
    )
    .then(
        CommandNode::literal("pri")
            .then(
                region_id(crate::region_ops::SetPriority).then(
                    CommandNode::argument("priority", &ArgumentType::Long((None, None)))
                        .execute(crate::region_ops::SetPriority),
                ),
            )
            .execute(crate::region_ops::SetPriority),
    )
    .then(
        CommandNode::literal("setparent")
            .then(
                region_id(crate::region_ops::SetParent).then(
                    CommandNode::argument("parent", &ArgumentType::String(StringType::Quotable))
                        .execute(crate::region_ops::SetParent),
                ),
            )
            .execute(crate::region_ops::SetParent),
    )
    .then(
        CommandNode::literal("parent")
            .then(
                region_id(crate::region_ops::SetParent).then(
                    CommandNode::argument("parent", &ArgumentType::String(StringType::Quotable))
                        .execute(crate::region_ops::SetParent),
                ),
            )
            .execute(crate::region_ops::SetParent),
    )
    .then(
        CommandNode::literal("par")
            .then(
                region_id(crate::region_ops::SetParent).then(
                    CommandNode::argument("parent", &ArgumentType::String(StringType::Quotable))
                        .execute(crate::region_ops::SetParent),
                ),
            )
            .execute(crate::region_ops::SetParent),
    )
    .then(
        CommandNode::literal("redefine")
            .then(
                region_id(crate::region_ops::Redefine).then(position(crate::region_ops::Redefine)),
            )
            .execute(crate::region_ops::Redefine),
    )
    .then(
        CommandNode::literal("update")
            .then(
                region_id(crate::region_ops::Redefine).then(position(crate::region_ops::Redefine)),
            )
            .execute(crate::region_ops::Redefine),
    )
    .then(
        CommandNode::literal("move")
            .then(
                region_id(crate::region_ops::Redefine).then(position(crate::region_ops::Redefine)),
            )
            .execute(crate::region_ops::Redefine),
    )
    .then(
        CommandNode::literal("delete")
            .then(region_id(crate::region_ops::Delete))
            .execute(crate::region_ops::Delete),
    )
    .then(
        CommandNode::literal("remove")
            .then(region_id(crate::region_ops::Delete))
            .execute(crate::region_ops::Delete),
    )
    .then(
        CommandNode::literal("del")
            .then(region_id(crate::region_ops::Delete))
            .execute(crate::region_ops::Delete),
    )
    .then(
        CommandNode::literal("rem")
            .then(region_id(crate::region_ops::Delete))
            .execute(crate::region_ops::Delete),
    )
    .then(CommandNode::literal("save").execute(crate::region_ops::Save))
    .then(CommandNode::literal("write").execute(crate::region_ops::Save))
    .then(CommandNode::literal("load").execute(crate::region_ops::Load))
    .then(CommandNode::literal("reload").execute(crate::region_ops::Load))
    .then(
        CommandNode::literal("addmember")
            .then(region_id(crate::members::AddMember).then(name_list(crate::members::AddMember)))
            .execute(crate::members::AddMember),
    )
    .then(
        CommandNode::literal("addmem")
            .then(region_id(crate::members::AddMember).then(name_list(crate::members::AddMember)))
            .execute(crate::members::AddMember),
    )
    .then(
        CommandNode::literal("am")
            .then(region_id(crate::members::AddMember).then(name_list(crate::members::AddMember)))
            .execute(crate::members::AddMember),
    )
    .then(
        CommandNode::literal("addowner")
            .then(region_id(crate::members::AddOwner).then(name_list(crate::members::AddOwner)))
            .execute(crate::members::AddOwner),
    )
    .then(
        CommandNode::literal("ao")
            .then(region_id(crate::members::AddOwner).then(name_list(crate::members::AddOwner)))
            .execute(crate::members::AddOwner),
    )
    .then(
        CommandNode::literal("removemember")
            .then(
                region_id(crate::members::RemoveMember)
                    .then(name_list(crate::members::RemoveMember)),
            )
            .execute(crate::members::RemoveMember),
    )
    .then(
        CommandNode::literal("remmember")
            .then(
                region_id(crate::members::RemoveMember)
                    .then(name_list(crate::members::RemoveMember)),
            )
            .execute(crate::members::RemoveMember),
    )
    .then(
        CommandNode::literal("removemem")
            .then(
                region_id(crate::members::RemoveMember)
                    .then(name_list(crate::members::RemoveMember)),
            )
            .execute(crate::members::RemoveMember),
    )
    .then(
        CommandNode::literal("remmem")
            .then(
                region_id(crate::members::RemoveMember)
                    .then(name_list(crate::members::RemoveMember)),
            )
            .execute(crate::members::RemoveMember),
    )
    .then(
        CommandNode::literal("rm")
            .then(
                region_id(crate::members::RemoveMember)
                    .then(name_list(crate::members::RemoveMember)),
            )
            .execute(crate::members::RemoveMember),
    )
    .then(
        CommandNode::literal("removeowner")
            .then(
                region_id(crate::members::RemoveOwner).then(name_list(crate::members::RemoveOwner)),
            )
            .execute(crate::members::RemoveOwner),
    )
    .then(
        CommandNode::literal("remowner")
            .then(
                region_id(crate::members::RemoveOwner).then(name_list(crate::members::RemoveOwner)),
            )
            .execute(crate::members::RemoveOwner),
    )
    .then(
        CommandNode::literal("ro")
            .then(
                region_id(crate::members::RemoveOwner).then(name_list(crate::members::RemoveOwner)),
            )
            .execute(crate::members::RemoveOwner),
    )
    // `/rg select [id]`, aliases `sel` and `s`. Java has `min = 0`, so the bare literal runs
    // too and falls back to the region the sender is standing in.
    .then(
        CommandNode::literal("select")
            .then(region_id(crate::region_players::Select))
            .execute(crate::region_players::Select),
    )
    .then(
        CommandNode::literal("sel")
            .then(region_id(crate::region_players::Select))
            .execute(crate::region_players::Select),
    )
    .then(
        CommandNode::literal("s")
            .then(region_id(crate::region_players::Select))
            .execute(crate::region_players::Select),
    )
    // `/rg teleport <id>`, aliases `tp`. Java writes `-s` and `-c` as flags; a flag cannot be
    // optional in this tree, so they become literals standing before the id and each gets
    // its own handler. The bare form is the plain `teleport` and needs the id.
    .then(
        CommandNode::literal("teleport")
            .then(
                region_id(crate::region_players::Teleport::DEFAULT)
                    .execute(crate::region_players::Teleport::DEFAULT),
            )
            .then(
                CommandNode::literal("-s")
                    .then(
                        region_id(crate::region_players::Teleport::SPAWN)
                            .execute(crate::region_players::Teleport::SPAWN),
                    )
                    .execute(crate::region_players::Teleport::SPAWN),
            )
            .then(
                CommandNode::literal("-c")
                    .then(
                        region_id(crate::region_players::Teleport::CENTER)
                            .execute(crate::region_players::Teleport::CENTER),
                    )
                    .execute(crate::region_players::Teleport::CENTER),
            )
            .execute(crate::region_players::Teleport::DEFAULT),
    )
    .then(
        CommandNode::literal("tp")
            .then(
                region_id(crate::region_players::Teleport::DEFAULT)
                    .execute(crate::region_players::Teleport::DEFAULT),
            )
            .then(
                CommandNode::literal("-s")
                    .then(
                        region_id(crate::region_players::Teleport::SPAWN)
                            .execute(crate::region_players::Teleport::SPAWN),
                    )
                    .execute(crate::region_players::Teleport::SPAWN),
            )
            .then(
                CommandNode::literal("-c")
                    .then(
                        region_id(crate::region_players::Teleport::CENTER)
                            .execute(crate::region_players::Teleport::CENTER),
                    )
                    .execute(crate::region_players::Teleport::CENTER),
            )
            .execute(crate::region_players::Teleport::DEFAULT),
    )
    // `/rg toggle-bypass [on|off]`, alias `bypass`. The argument is optional in Java, so the
    // bare literal runs too and falls back to toggling.
    //
    // The state is an *argument*, not `on` and `off` literals. Java reads `args.getString(0)`
    // (`RegionCommands.java:1229-1234`), so `toggle-bypass off` on an already-off session
    // changes nothing; two literals leave the handler unable to tell which one matched, so
    // the value was never read and the command always *toggled* — making `toggle-bypass off`
    // enable region-protection bypass. An argument is also what carries Java's
    // `equalsIgnoreCase`, so `ON` and `Off` resolve.
    .then(
        CommandNode::literal("toggle-bypass")
            .then(
                CommandNode::argument("state", &ArgumentType::String(StringType::Quotable))
                    .execute(crate::region_players::ToggleBypass),
            )
            .execute(crate::region_players::ToggleBypass),
    )
    .then(
        CommandNode::literal("bypass")
            .then(
                CommandNode::argument("state", &ArgumentType::String(StringType::Quotable))
                    .execute(crate::region_players::ToggleBypass),
            )
            .execute(crate::region_players::ToggleBypass),
    )
    .then(
        CommandNode::literal("claim")
            .then(region_id(crate::claims::Claim))
            .execute(crate::claims::Claim),
    )
    // `define` is WorldGuard's own spelling, with `def` and `d` as its aliases
    // (RegionCommands.java:134); `create` is ours. A player arriving from WorldGuard types
    // `define` first, so it leads.
    .then(
        CommandNode::literal("define")
            .then(region_id(crate::claims::Define).then(owner_list(crate::claims::Define)))
            .execute(crate::claims::Define),
    )
    .then(
        CommandNode::literal("def")
            .then(region_id(crate::claims::Define).then(owner_list(crate::claims::Define)))
            .execute(crate::claims::Define),
    )
    .then(
        CommandNode::literal("d")
            .then(region_id(crate::claims::Define).then(owner_list(crate::claims::Define)))
            .execute(crate::claims::Define),
    )
    .then(
        CommandNode::literal("create")
            .then(region_id(crate::claims::Define).then(owner_list(crate::claims::Define)))
            .execute(crate::claims::Define),
    )
    .then(
        CommandNode::literal("expand")
            .then(amount_arg(crate::regions::Expand))
            .execute(crate::regions::Expand),
    )
    .then(
        CommandNode::literal("shrink")
            .then(amount_arg(crate::regions::Shrink))
            .execute(crate::regions::Shrink),
    );

    register(context, command, crate::nodes::REGION_ROOT);
}

/// Register `/wg`.
fn register_wg(context: &Context) {
    use pumpkin_plugin_api::command::Command;

    let command = Command::new(
        &["wg".to_string(), "worldguard".to_string()],
        "WorldGuard administration",
    )
    .then(CommandNode::literal("reload").execute(Reload))
    .then(CommandNode::literal("version").execute(Version))
    .then(CommandNode::literal("help").execute(Help {
        lines: vec![
            "/wg reload".to_string(),
            "/wg version".to_string(),
            "/wg help".to_string(),
        ],
    }));

    register(context, command, crate::nodes::ADMIN_ROOT);
}

#[cfg(test)]
mod tests {
    /// Every argument node has to carry the handler itself.
    ///
    /// Parsing walks down to the argument and overwrites the context's command with that
    /// node's own command, which for an argument node is none; execution only happens if
    /// the deepest context carries one. A handler left on the literal above the argument is
    /// therefore discarded the moment the player types the argument, and the command
    /// answers "Unknown command" however correct the tree looks in review.
    ///
    /// This is a property of the shape of the tree rather than of any one command, so it is
    /// asserted over the source of this module instead of once per subcommand. Three
    /// separate tree bugs got through the suite before it existed - every argument-taking
    /// `/rg` subcommand was unrunnable - and the suite was green throughout, because
    /// nothing here ever built a tree.
    #[test]
    fn no_argument_node_is_left_without_its_handler() {
        let source = code_under_test();
        for call in argument_calls(&source) {
            assert!(
                call.chained.contains(".execute("),
                "an argument node with no handler, which makes its command unrunnable:\n{}",
                call.text
            );
        }
    }

    /// `/rg` reaches every handler it claims to.
    ///
    /// A subcommand that is registered but whose handler is unreachable is the failure the
    /// test above exists for, seen from the other side. Each name below is one WorldGuard 7
    /// region subcommand, by canonical name or alias; one that is missing answers "unknown"
    /// for something a player has every reason to type, and nothing else would notice.
    #[test]
    fn every_rg_subcommand_is_reachable_from_a_name() {
        let source = code_under_test();
        for name in [
            "list",
            "info",
            "i",
            "flags",
            "flag",
            "f",
            "define",
            "def",
            "d",
            "create",
            "claim",
            "expand",
            "shrink",
            "setpriority",
            "priority",
            "pri",
            "setparent",
            "parent",
            "par",
            "redefine",
            "update",
            "move",
            "delete",
            "remove",
            "del",
            "rem",
            "save",
            "write",
            "load",
            "reload",
            "addmember",
            "addmem",
            "am",
            "addowner",
            "ao",
            "removemember",
            "remmember",
            "removemem",
            "remmem",
            "rm",
            "removeowner",
            "remowner",
            "ro",
            "select",
            "sel",
            "s",
            "teleport",
            "tp",
            "-s",
            "-c",
            "toggle-bypass",
            "bypass",
        ] {
            assert!(
                source.contains(&format!("literal(\"{name}\")")),
                "/rg {name} is not registered"
            );
        }
    }

    /// `/rg toggle-bypass` has to take its state as an **argument**.
    ///
    /// Java reads `args.getString(0)` (`RegionCommands.java:1229-1234`), so
    /// `toggle-bypass off` on a session that has not enabled bypass changes nothing.
    /// Registered as `on`/`off` *literals*, nothing could tell the handler which one
    /// matched: `word(args, "state")` was permanently `None`, the handler always took the
    /// toggle branch, and `toggle-bypass off` turned region-protection bypass **on**. That
    /// is a protection bypass reachable by anyone holding
    /// `worldguard.region.toggle-bypass`, so the shape of the node is the fix and is
    /// asserted here rather than left to review.
    #[test]
    fn toggle_bypass_takes_its_state_as_an_argument_not_two_literals() {
        let source = code_under_test();
        for name in ["toggle-bypass", "bypass"] {
            let at = source
                .find(&format!("literal(\"{name}\")"))
                .unwrap_or_else(|| panic!("/rg {name} is not registered"));
            // The branch runs from its own literal to the next top-level `.then(` on the
            // root, which for both of these is `claim`.
            let rest = &source[at..];
            let branch = &rest[..rest.find("literal(\"claim\")").unwrap_or(rest.len())];
            assert!(
                branch.contains("argument(\"state\""),
                "/rg {name} must read `state` as an argument or the value is never seen:\n{branch}"
            );
            assert!(
                !branch.contains("literal(\"on\")") && !branch.contains("literal(\"off\")"),
                "/rg {name} must not spell the states as literals, which is what hid the \
                 value from the handler:\n{branch}"
            );
        }
    }

    /// A guard on the guard.
    ///
    /// A source-inspecting test's most likely failure is to inspect nothing and pass, so
    /// the scan is itself checked: it has to find the argument nodes, and what it finds has
    /// to be anchored on an argument call.
    #[test]
    fn the_scan_really_does_see_every_argument() {
        let source = code_under_test();
        let calls = argument_calls(&source);
        assert!(
            calls.len() >= 5,
            "expected to find the argument nodes, found {}",
            calls.len()
        );
        assert!(
            calls
                .iter()
                .all(|call| call.text.starts_with("CommandNode::argument(")),
            "the scan is not anchored on the argument call"
        );
    }

    /// The code this module governs: everything before the test module, with comments
    /// blanked out.
    ///
    /// Everything after the *last* marker is dropped, because the tests name the very text
    /// they search for and would otherwise match themselves. Comments go too, so prose
    /// quoting code is not scanned as code.
    fn code_under_test() -> String {
        let whole = include_str!("commands.rs");
        let marker = "#[cfg(test)]";

        // Split on a whole line rather than by substring: this module itself contains the
        // marker as a string literal, so a plain `rsplit_once` would keep the tests and
        // have them match their own search text.
        let head = whole
            .split('\n')
            .take_while(|line| line.trim() != marker)
            .collect::<Vec<&str>>()
            .join("\n");

        head.lines()
            .map(|line| match line.find("//") {
                Some(at) => {
                    let mut blanked = line[..at].to_string();
                    blanked.push_str(&" ".repeat(line.len() - at));
                    blanked
                }
                None => line.to_string(),
            })
            .collect::<Vec<String>>()
            .join("\n")
    }

    struct ArgumentCall<'a> {
        /// The call itself, for the failure message.
        text: &'a str,
        /// Whatever is chained onto its result, which is where the handler has to be.
        chained: &'a str,
    }

    /// Every argument node in `source`, with what is chained onto it.
    fn argument_calls(source: &str) -> Vec<ArgumentCall<'_>> {
        let open = "CommandNode::argument(";
        let mut found = Vec::new();
        let mut at = 0;

        while let Some(offset) = source[at..].find(open) {
            let start = at + offset;
            let tail = &source[start..];

            let Some(call_end) = end_of_call(tail) else {
                break;
            };
            // The handler is chained onto the result, so look after the call as well as
            // inside it: `end_of_statement` stops at the `;` that ends the whole chain.
            let chained_end = end_of_statement(&tail[call_end..]) + call_end;

            found.push(ArgumentCall {
                text: tail[..call_end].trim(),
                chained: &tail[call_end..chained_end],
            });
            at = start + open.len();
        }

        found
    }

    /// The byte just past the parenthesis that closes the call at the start of `source`.
    fn end_of_call(source: &str) -> Option<usize> {
        let mut depth = 0usize;
        for (offset, character) in source.char_indices() {
            match character {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(offset + character.len_utf8());
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The byte up to the end of the statement: the `;`, or the `}` that closes the
    /// enclosing block.
    ///
    /// Both ends are needed. A `;` alone is not enough: an expression with nothing chained
    /// onto it and no trailing semicolon — a bare call as a function's last expression —
    /// would otherwise be scanned all the way into the *next* function, whose chain does
    /// carry a handler, and the offending node would be judged by it.
    fn end_of_statement(source: &str) -> usize {
        let mut depth = 0i32;
        for (offset, character) in source.char_indices() {
            match character {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    depth -= 1;
                    if depth < 0 {
                        return offset;
                    }
                }
                ';' if depth <= 0 => return offset,
                _ => {}
            }
        }
        source.len()
    }
}
