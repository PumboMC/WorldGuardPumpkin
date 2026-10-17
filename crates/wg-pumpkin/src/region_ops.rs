//! The `/rg` subcommands that act on a named region rather than on a selection.
//!
//! Ports of `com.sk89q.worldguard.commands.region.RegionCommands` in WorldGuard 7.0.20,
//! excluding the selection-driven branches (`define`, `claim`, `expand`, `shrink`), which
//! live in [`crate::regions`], and the member and owner branches, which live in
//! [`crate::members`].
//!
//! ## Why the arguments are not read positionally
//!
//! Java takes these with `@Arg`, `@Optional` and `@ArgList`, so it can accept a flag in any
//! position and a variable-length tail. This host has no optional argument: a node either
//! requires its argument or the line fails to parse. Every command here therefore takes its
//! required arguments in Java's order and nothing else, and the handler applies Java's
//! defaults for the flags it cannot express. Where Java's `usage` puts a flag before the
//! arguments (`/rg flag -s <id> <flag>`), the flag is dropped and the rest keeps its order —
//! which is the closest this tree can get, and is documented on each command.

use std::sync::Arc;

use pumpkin_plugin_api::command::{Arg, CommandError, CommandSender, ConsumedArgs};
use pumpkin_plugin_api::command_wit::Number;
use pumpkin_plugin_api::commands::CommandHandler;
use wg_core::domains::DefaultDomain;
use wg_core::platform::WorldGuardPlatform;
use wg_core::protection::flags::registry::FlagRegistry;
use wg_core::protection::flags::value::{FlagContext, FlagValue};
use wg_core::protection::managers::{QueryOption, RegionManager};
use wg_core::protection::regions::ProtectedRegion;
use wg_core::util::locations::Location;

use crate::player::legacy;
use crate::regions::fail;

/// Java's WorldGuardExceptionConverter turns every AuthorizationException into this
/// one sentence, so a refused permission reads the same whichever command refused it.
pub(crate) const NO_PERMISSION: &str = "You don't have permission to do that.";

/// The region manager for the sender's world, or the reason there isn't one.
///
/// Java's `checkWorld` (`RegionCommandsBase.java:86-112`) and `checkRegionManager`
/// (`:292-309`) are two checks and this is both of them, in Java's order; the two
/// sentences are kept apart by [`crate::regions::no_manager_reason`].
pub(crate) fn manager_of(sender: &CommandSender) -> Result<Arc<RegionManager>, CommandError> {
    let reason = crate::regions::no_manager_reason(sender.as_player().is_some());
    let world = sender
        .world()
        .map(|world| crate::player::world_resource_name(&world))
        .unwrap_or_default();
    WorldGuardPlatform::region_container(crate::platform().as_ref())
        .get(&world)
        .ok_or(CommandError::CommandFailed(legacy(reason)))
}

/// Port of `RegionCommandsBase#checkRegionId`.
///
/// The two failures are in this order because Java checks them in this order, and the
/// order is observable: `__global__` is a legal id, so it only trips the second check.
pub(crate) fn check_region_id(id: &str, allow_global: bool) -> Result<(), CommandError> {
    if !ProtectedRegion::is_valid_id(id) {
        return Err(CommandError::CommandFailed(legacy(&format!(
            "The region name of '{id}' contains characters that are not allowed."
        ))));
    }
    if !allow_global && id.eq_ignore_ascii_case(crate::regions::GLOBAL_ID) {
        return Err(CommandError::CommandFailed(legacy(
            "Sorry, you can't use __global__ here.",
        )));
    }
    Ok(())
}

/// The named region, port of `RegionCommandsBase#checkExistingRegion`.
///
/// `allow_global` is the same flag Java passes. It has two effects, and they are separate:
/// it permits `__global__` as an id, and — when a `__global__` region does not exist yet —
/// it *creates* one rather than reporting the region as missing. Java does the same, so a
/// player who has never configured a global region gets one the first time they look
/// outside every region.
pub(crate) fn existing_region(
    manager: &RegionManager,
    id: &str,
    allow_global: bool,
) -> Result<Arc<ProtectedRegion>, CommandError> {
    check_region_id(id, allow_global)?;

    if let Some(region) = manager.get(id) {
        return Ok(region);
    }
    if id.eq_ignore_ascii_case(crate::regions::GLOBAL_ID) {
        let created = ProtectedRegion::global(crate::regions::GLOBAL_ID)
            .map_err(|problem| CommandError::CommandFailed(legacy(&problem)))?;
        manager.add(created.clone());
        return Ok(created);
    }
    Err(CommandError::CommandFailed(legacy(&format!(
        "No region could be found with the name of '{id}'."
    ))))
}

/// Where the sender is standing, in the form the region query takes.
pub(crate) fn location_of(sender: &CommandSender) -> Result<Location, CommandError> {
    let (x, y, z) = sender
        .position()
        .ok_or_else(|| CommandError::CommandFailed(legacy("You are not in a world.")))?;
    let world = sender
        .world()
        .map(|world| crate::player::world_resource_name(&world))
        .unwrap_or_default();
    Ok(Location::new(&world, x, y, z))
}

/// The region the sender is standing in, port of
/// `RegionCommandsBase#checkRegionStandingIn`.
///
/// Java sorts the containing regions and then, if there is more than one, *refuses* and
/// lists them rather than picking one. Silently taking the highest-priority region would
/// make `/rg info` with no argument report something other than what the player is
/// standing in whenever regions overlap, which is the common case.
///
/// `allow_global` is Java's flag of the same name: when the sender is in no region at all,
/// the world-wide `__global__` region is used instead of failing.
///
/// `hint` is Java's `rgCmd`, the command the listed regions are clickable as. It only
/// changes what the player can click, and this host has no click events on a text line,
/// so it is not rendered; the parameter is kept so the call sites read the way Java's do.
pub(crate) fn region_here(
    sender: &CommandSender,
    manager: &RegionManager,
    allow_global: bool,
    hint: Option<&str>,
) -> Result<Arc<ProtectedRegion>, CommandError> {
    let _ = hint;
    let here = location_of(sender)?;
    // `Sort`, not `ComputeParents`: Java asks for the regions that contain the point,
    // ordered by priority, and does not walk up to ancestors.
    let mut found = manager.query_contains(&here, QueryOption::Sort);

    match found.len() {
        0 if allow_global => {
            // Not an error, so the message is not sent — Java only logs this at debug
            // level and hands back the global region.
            existing_region(manager, crate::regions::GLOBAL_ID, true)
        }
        0 => Err(CommandError::CommandFailed(legacy(
            "You're not standing in a region. Specify an ID if you want to select a specific region.",
        ))),
        1 => Ok(found.remove(0)),
        _ => {
            // The list first, then the refusal, as two separate messages. Java prints the
            // list and then throws; both reach the player, in that order.
            let ids: Vec<&str> = found.iter().map(|region| region.id()).collect();
            sender.send_message(legacy(&format!("Current regions: {}", ids.join(", "))));
            Err(CommandError::CommandFailed(legacy(
                "You're standing in several regions (please pick one).",
            )))
        }
    }
}

/// Save the manager, reporting a failure the way every branch here does.
pub(crate) fn save_regions(manager: &RegionManager) -> Result<(), CommandError> {
    manager.save().map_err(|problem| {
        CommandError::CommandFailed(legacy(&format!("Could not save: {problem}")))
    })
}

/// Read a required string argument, treating an empty value as absent.
///
/// The host answers `get_value` with `Arg::Simple("")` for a key it does not have, so "was
/// this typed" and "is this empty" are the same question. Every guard in this file is
/// written on the assumption that, which is why `//rg define` with no id prints a usage
/// line instead of failing on an empty region name.
pub(crate) fn word(args: &ConsumedArgs, key: &str) -> Option<String> {
    match args.get_value(key) {
        Arg::Simple(text) | Arg::Msg(text) if !text.trim().is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// Read an integer argument, reporting a bad value the way Java does.
///
/// A `Long`/`Integer` argument node arrives as `Arg::Num`, not `Arg::Simple`, so
/// reading only the string forms made every numeric argument look absent. That is why
/// `/rg setpriority <id> <n>` answered "'priority' is required" for everyone, including
/// the console, before reaching its permission check: the argument was never read at all.
pub(crate) fn integer(args: &ConsumedArgs, key: &str) -> Result<i64, CommandError> {
    let missing = || CommandError::CommandFailed(legacy(&format!("'{key}' is required.")));
    let not_a_number =
        || CommandError::CommandFailed(legacy(&format!("'{key}' must be a number.")));
    match args.get_value(key) {
        Arg::Num(Ok(value)) => match value {
            Number::Int32(n) => Ok(i64::from(n)),
            Number::Int64(n) => Ok(n),
            Number::Float32(n) => Ok(f64::from(n) as i64),
            Number::Float64(n) => Ok(n as i64),
        },
        // The node declared bounds and the value fell outside them.
        Arg::Num(Err(_)) => Err(not_a_number()),
        Arg::Simple(text) | Arg::Msg(text) => {
            text.trim().parse::<i64>().map_err(|_| not_a_number())
        }
        _ => Err(missing()),
    }
}

/// The title line Java's `MessageBox` draws above the contents, port of
/// `MessageBox#centerAndBorder`.
///
/// The box contributes nothing else: it is not a table and it does not align the
/// rows inside it. It pads the *title* to a 47-column page with struck-through
/// dashes — `side - 1` of them, where `side` is half of what the title leaves —
/// with a single space between the dashes and the title at each end.
///
/// `Region Info` is 10 columns of a 47-column page, so 37 is left over and halved
/// to 18, which leaves 17 dashes a side. The `side > 1` and `side > 0` guards are
/// Java's, so a title that leaves less than two columns gets a space but no
/// dashes, and one that overruns the page gets neither.
///
/// `chars().count` stands in for Java's `String.length`, which counts UTF-16
/// units. The only title built here is ASCII, so the two agree.
fn message_box_title(title: &str) -> String {
    // `Math.floor((GUARANTEED_NO_WRAP_CHAT_PAGE_WIDTH - getLength(text)) / 2.0)`.
    // `div_euclid` floors, as `Math.floor` does; a plain `/` would truncate
    // towards zero and put an over-long title's negative remainder the wrong way
    // round.
    let side = (MESSAGE_BOX_PAGE_WIDTH as i64 - title.chars().count() as i64).div_euclid(2);
    let border = if side > 1 {
        "-".repeat((side - 1) as usize)
    } else {
        String::new()
    };
    let pad = if side > 0 { " " } else { "" };
    format!("{border}{pad}{title}{pad}{border}")
}

/// `MessageBox.GUARANTEED_NO_WRAP_CHAT_PAGE_WIDTH`.
const MESSAGE_BOX_PAGE_WIDTH: usize = 47;

/// `/rg info`'s message, a port of `RegionPrintoutBuilder#call`.
///
/// The rows are Java's, in Java's order, and the box that opens the message is
/// Java's too — but Java does *not* pad the rows into columns, and neither does
/// this: `MessageBox` centres its title and then appends the contents verbatim.
fn region_printout(region: &Arc<ProtectedRegion>, registry: Option<&dyn FlagRegistry>) -> String {
    // `RegionPrintoutBuilder#call` builds a `MessageBox` around the printout, and
    // `MessageBox`'s constructor appends the centred title and a newline before
    // the contents (`MessageBox.java:55`, `RegionPrintoutBuilder.java:366-368`).
    let mut out = message_box_title(REGION_INFO_TITLE);
    out.push('\n');

    // `appendBasics` (`:89-102`). The type and the priority share the region's
    // parenthesis rather than getting a row each; Java spells the type with
    // `RegionType#getName`, which is what `RegionType::name` returns.
    out.push_str(&format!(
        "Region: {} (type={}, priority={})\n",
        region.id(),
        region.region_type().name(),
        region.priority()
    ));

    // `appendFlags` (`:107-113`), which is `appendFlagsList(true)` behind a
    // `Flags: ` label and a newline.
    out.push_str("Flags: ");
    out.push_str(&flags_list(region, registry));
    out.push('\n');

    // `appendParents` (`:191-259`). It appends nothing at all for a region with
    // no parent, and every line it does append already ends in a newline.
    out.push_str(&parent_tree(region));

    // `appendDomain` (`:264-276`), whose two rows are each a label, the domain,
    // and a newline.
    out.push_str(&format!("Owners: {}\n", domain_list(&region.owners())));
    out.push_str(&format!("Members: {}\n", domain_list(&region.members())));

    // `appendBounds` (`:309-339`). `BlockVector3#toString` is `(x, y, z)`, and
    // Rust's `Display` for it is the same without the brackets.
    let (min, max) = (region.minimum_point(), region.maximum_point());
    out.push_str(&format!("Bounds: ({min}) -> ({max})\n"));

    // Java's last line, a subtle "(Any names suffixed by * ...)" note, is appended
    // only when a profile cache is in play (`RegionPrintoutBuilder.java:359-361`),
    // and this tree has no way to resolve one, so it is never printed here.
    out
}

/// The title `RegionPrintoutBuilder` gives its box.
const REGION_INFO_TITLE: &str = "Region Info";

/// `addDomainString`'s list, without the click buttons: the `(none)` Java
/// substitutes for an empty domain (`RegionPrintoutBuilder.java:279-281`), or
/// else the plain user-friendly rendering.
fn domain_list(domain: &DefaultDomain) -> String {
    if domain.is_empty() {
        "(none)".to_string()
    } else {
        domain.to_user_friendly_string()
    }
}

/// `RegionPrintoutBuilder#appendFlagsList` with `useColors` false, so the values
/// and the `(none)` are plain text.
///
/// Two things about the row *set* are not obvious from Java's loop over
/// `region.getFlags()`, because it actually loops over the flag **registry**:
///
/// * a `<flag>-group` companion is never a registered flag, so it gets no row of
///   its own — it is folded into its parent's as `-g <GROUP>` (`:135-147`);
/// * an orphan one *is* registered, because the loader invents an `UnknownFlag`
///   under the full key for it (`SimpleFlagRegistry.java:152-166`), and that row
///   stands alone like any other.
///
/// The order is Java's only by accident — it walks a `ConcurrentMap`'s values —
/// so this keeps the region's own `BTreeMap` order, which is the alphabetical
/// one and is at least stable between runs.
fn flags_list(region: &Arc<ProtectedRegion>, registry: Option<&dyn FlagRegistry>) -> String {
    let flags = region.flags();
    let rows: Vec<String> = flags
        .iter()
        .filter(|(name, _)| !is_folded_group(name, registry))
        .map(|(name, value)| {
            // Rendered through the flag's own display, not `Debug`. A `teleport`
            // used to print `Location(Location { extent: "world", x: 1.0, … })`,
            // which is Rust's struct layout rather than anything a player can act
            // on. Java prints `String.valueOf(val)` for every flag alike.
            let shown = registry
                .and_then(|registry| registry.get(name))
                .map_or_else(|| format!("{value}"), |flag| flag.display_value(value));
            match flags.get(&format!("{name}-group")) {
                // Java reads the group from the region's own entry for the
                // companion flag, so a group without a value contributes nothing
                // and the row is just `name: value`.
                Some(FlagValue::RegionGroup(group)) => {
                    format!("{name} -g {}: {shown}", group.name())
                }
                _ => format!("{name}: {shown}"),
            }
        })
        .collect();
    if rows.is_empty() {
        "(none)".to_string()
    } else {
        rows.join(", ")
    }
}

/// The flag a `<flag>-group` entry belongs to, mirroring the loader's
/// `name.replaceAll("-group", "")` (`SimpleFlagRegistry.java:153`).
fn group_parent(name: &str) -> String {
    name.replace("-group", "")
}

/// Whether `name` is a `<flag>-group` entry that is folded into its parent
/// instead of printed as a row of its own.
///
/// Java's condition is `parent != null && !(parent instanceof UnknownFlag)`, plus
/// the port's own guard that the parent actually owns a companion — which is
/// what keeps an `UnknownFlag` (whose `region_group_flag` is `None`) and a flag
/// registered without a group on the "row of its own" side.
fn is_folded_group(name: &str, registry: Option<&dyn FlagRegistry>) -> bool {
    name.ends_with("-group")
        && registry
            .and_then(|registry| registry.get(&group_parent(name)))
            .is_some_and(|parent| parent.region_group_flag().is_some())
}

/// `/rg info [id]`
///
/// Java has `min = 0`, so with no id it reports the region the sender is standing in.
pub struct Info;

impl CommandHandler for Info {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let manager = manager_of(&sender)?;
        let region = match word(&args, "id") {
            Some(id) => existing_region(&manager, &id, true)?,
            None => region_here(&sender, &manager, true, None)?,
        };

        // `mayLookup`. Java checks it after the lookup, so a region the sender cannot see
        // is reported as missing rather than forbidden.
        let server = crate::platform().server();
        if !crate::perms::has_pattern_permission(&sender, &server, "info", &region) {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let registry = wg_core::world_guard::installed_flag_registry();
        sender.send_message(legacy(&region_printout(
            &region,
            registry
                .as_deref()
                .map(|registry| registry as &dyn FlagRegistry),
        )));
        // `RegionCommands.java:433`: Java's `onSuccess` prints the spawn-overlap
        // warning after the box, once the asynchronous fetch has finished, so it
        // lands below the printout rather than inside it.
        crate::regions::check_spawn_overlap(&sender, &region);
        Ok(0)
    }
}

/// `/rg flags [id]`
///
/// The flag-only view of [`Info`], which is what Java's separate `flags` command is for.
pub struct Flags;

impl CommandHandler for Flags {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let manager = manager_of(&sender)?;
        let region = match word(&args, "id") {
            Some(id) => existing_region(&manager, &id, true)?,
            None => region_here(&sender, &manager, true, None)?,
        };

        let registry = wg_core::world_guard::installed_flag_registry()
            .ok_or_else(|| CommandError::CommandFailed(legacy("WorldGuard is not loaded.")))?;
        // `mayLookup` again: `/rg flags` and `/rg info -s` share the same node in Java.
        let server = crate::platform().server();
        if !crate::perms::has_pattern_permission(&sender, &server, "info", &region) {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let flags = region.flags();
        if flags.is_empty() {
            sender.send_message(legacy(&format!(
                "Region '{}' has no flags set.",
                region.id()
            )));
            return Ok(0);
        }

        let mut out = format!("Flags for region '{}':", region.id());
        let mut names: Vec<&String> = flags.keys().collect();
        names.sort();
        for name in names {
            let value = &flags[name];
            out.push_str(&format!(
                "\n  {name} = {}",
                registry
                    .get(name)
                    .map(|flag| flag.display_value(value))
                    .unwrap_or_else(|| format!("{value:?}"))
            ));
        }
        sender.send_message(legacy(&out));
        Ok(0)
    }
}

/// `/rg flag <id> <flag> [value]`
///
/// Java's usage is `<id> [-p] [-g] [-r] <flag> [-v <values...>]`: the flags choose which
/// regions and players the change applies to, and `-v` supplies the value. This tree
/// cannot express the leading switches, so the handler always applies to the one named
/// region and to its players.
pub struct Flag;

impl CommandHandler for Flag {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(id) = word(&args, "id") else {
            return fail("Usage: /rg flag <id> <flag> [value]");
        };
        let Some(flag_name) = word(&args, "flag") else {
            return fail("Usage: /rg flag <id> <flag> [value]");
        };
        let manager = manager_of(&sender)?;
        let region = existing_region(&manager, &id, true)?;

        if !crate::perms::may_set_flag(&sender, &crate::platform().server(), &region) {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let registry = wg_core::world_guard::installed_flag_registry()
            .ok_or_else(|| CommandError::CommandFailed(legacy("WorldGuard is not loaded.")))?;
        // Java resolves the flag with `Flags.fuzzyMatchFlag`, which strips dashes and
        // ignores case, so `/rg flag spawn blockbreak deny` works there. `fuzzy_match_flag`
        // was a faithful port with no production caller; an exact lookup is the difference
        // between a working command and "Unknown flag".
        let Some(flag) = registry.get(&flag_name).or_else(|| {
            wg_core::protection::flags::builtin::fuzzy_match_flag(registry.as_ref(), &flag_name)
        }) else {
            return unknown_flag(&sender, &*registry, &region, &flag_name);
        };

        // Java's *second* flag check, `maySetFlag(existing, foundFlag, value)` at
        // `RegionCommands.java:572` — a separate permission from the `flag.regions` one
        // above, and the one that makes that check worth anything. The node it asks about
        // carries the flag name and the sanitised value
        // (`RegionPermissionModel.java:147-162`), and on Bukkit it is undeclared, so it
        // falls to `Permission.DEFAULT_PERMISSION`: only an operator holds it. Asking just
        // the first node lets anybody granted `worldguard:region.flag.regions.<id>` set
        // **any** flag to **any** value on that region.
        //
        // Java puts it here for two reasons that are both load-bearing. It is *after* the
        // resolution above, because the node is built from `foundFlag.getName()` rather
        // than from what the player typed; and it is *before* everything below, which is
        // why one call covers all three of Java's branches — a value, a removal
        // (`value == null`, so the node's value is `unset`) and the `-g` group form — and
        // why the flag list for an unknown flag is still reachable without it.
        //
        // The value is the one as typed, because Java checks at `:572` before `setFlag` has
        // parsed it into a `FlagValue` at `:600`.
        let value = word(&args, "value");
        if !crate::perms::may_set_flag_with_value(
            &sender,
            &crate::platform().server(),
            &region,
            flag.name(),
            value.as_deref(),
        ) {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        // No `value` argument clears the flag, which is how WorldEdit's `-v` with nothing
        // after it behaves and how `flag` is removed at all.
        let value = match value {
            None => None,
            Some(text) => {
                // LocationFlag#parseInput reads context.getPlayerSender() in *both*
                // branches - line 50 for "here", line 57 for plain x,y,z - so a context
                // with no sender made "/rg flag <id> teleport ..." and "... spawn ..."
                // fail with "Not a player" for every sender, players included. Java
                // builds the context with setSender(sender); FlagContextBuilder::sender
                // existed here with no caller at all.
                let mut builder = FlagContext::create().input(text);
                if let Some(handle) = sender.as_player() {
                    let player: Arc<dyn wg_core::local_player::LocalPlayer> =
                        Arc::new(crate::player::PumpkinPlayer::new(
                            handle,
                            Arc::clone(&crate::platform().server()),
                        ));
                    builder = builder.sender(Arc::new(crate::player::PumpkinActor::from_player(
                        player, true,
                    )));
                }
                let context = builder.build();
                Some(
                    flag.parse_input(&context)
                        .map_err(|problem| CommandError::CommandFailed(legacy(&problem.0)))?,
                )
            }
        };

        // Java's two templates, from `RegionCommands.java:606` and `:621`. The name is
        // the flag's canonical one rather than what the player typed, so `/rg flag r
        // BLOCK-BREAK deny` answers "block-break". The removal branch also clears the
        // companion group flag, which Java does at `:614-618` and we did not: a stale
        // `block-break-group` would otherwise survive in `regions.yml`.
        match value.as_ref() {
            Some(current) => {
                region.set_flag(&flag, Some(current.clone()));
                save_regions(&manager)?;
                sender.send_message(legacy(&format!(
                    "Region flag {} set on '{}' to '{}'.",
                    flag.name(),
                    region.id(),
                    flag.display_value(current)
                )));
            }
            None => {
                region.set_flag(&flag, None);
                if let Some(group) = flag.region_group_flag() {
                    region.set_flag(&group, None);
                }
                save_regions(&manager)?;
                sender.send_message(legacy(&format!(
                    "Region flag {} removed from '{}'. (Any -g(roups) were also removed.)",
                    flag.name(),
                    region.id()
                )));
            }
        }
        Ok(0)
    }
}

/// Report a flag name that resolved to nothing, port of `FlagListBuilder`.
///
/// Java builds this at `RegionCommands.java:1283-1306` and prints it through the
/// `onSuccess` of the async wrapper, then **returns** from `flag` (`:554`) rather than
/// throwing. Two things were wrong here: it was raised as a command failure, which the host
/// adds its own red `CommandFailed` frame to, and it pointed the player at `/wg flags` —
/// a command that does not exist, since the `/wg` tree is `reload | version | help`.
///
/// The text is one message with an embedded newline because Java sends one component with
/// `TextComponent.newline()` in it, and `ErrorFormat.wrap` is red, which is `send_error`.
fn unknown_flag(
    sender: &CommandSender,
    registry: &dyn FlagRegistry,
    region: &Arc<ProtectedRegion>,
    flag_name: &str,
) -> Result<i32, CommandError> {
    let server = crate::platform().server();
    let mut out = format!("Unknown flag specified: {flag_name}");
    out.push('\n');
    out.push_str("Available flags: ");

    // `maySetFlag(existing, flag)` per flag (`:1274`), so the list is what this sender may
    // actually use on this region, and it is sorted as Java sorts it (`:1281`).
    let all = registry.get_all();
    let mut names: Vec<&str> = all
        .iter()
        .filter(|flag| {
            crate::perms::has_pattern_permission(
                sender,
                &server,
                &crate::perms::flag_node(flag.name()),
                region,
            )
        })
        .map(|flag| flag.name())
        .collect();
    names.sort_unstable();
    for name in names {
        // Java appends the separator after *every* flag, the last one included, because its
        // bound is `i < flagList.size() + 1` (`:1292`). Reproduced rather than tidied up so
        // that the two renderings are identical.
        out.push_str(name);
        out.push_str(", ");
    }

    // Java's player-only tail (`:1300-1305`).
    if sender.as_player().is_some() {
        out.push_str(&format!("Or use the command /rg flags {}", region.id()));
    }

    sender.send_error(legacy(&out));
    Ok(0)
}

/// `/rg setpriority <id> <priority>`
///
/// Aliases `setpriority`, `priority` and `pri`.
pub struct SetPriority;

impl CommandHandler for SetPriority {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(id) = word(&args, "id") else {
            return fail("Usage: /rg setpriority <id> <priority>");
        };
        let priority = integer(&args, "priority")?;
        let priority = i32::try_from(priority).unwrap_or(i32::MAX);

        let manager = manager_of(&sender)?;
        let region = existing_region(&manager, &id, false)?;
        if !crate::perms::has_pattern_permission(
            &sender,
            &crate::platform().server(),
            "setpriority",
            &region,
        ) {
            return fail(crate::region_ops::NO_PERMISSION);
        }
        region.set_priority(priority);
        save_regions(&manager)?;

        sender.send_message(legacy(&format!(
            // `RegionCommands.java:731`. Java's trailing clause is the reason the sentence
            // is worth keeping verbatim: "set to a lower number" reads as a demotion
            // otherwise.
            "Priority of '{}' set to {priority} (higher numbers override).",
            region.id()
        )));
        Ok(0)
    }
}

/// `/rg setparent <id> [parent]`
///
/// Aliases `setparent`, `parent` and `par`. With no parent argument the region is detached
/// from its parent, which is Java's `removeParent` branch.
pub struct SetParent;

impl CommandHandler for SetParent {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(id) = word(&args, "id") else {
            return fail("Usage: /rg setparent <id> [parent]");
        };
        let manager = manager_of(&sender)?;
        let region = existing_region(&manager, &id, false)?;
        // Java's first append (`RegionCommands.java:787`), which is the whole message in
        // both branches below; the orphan case adds to this line rather than replacing it.
        let mut out = format!("Inheritance set for region '{}'.", region.id());

        match word(&args, "parent") {
            None => {
                // `maySetParent` with no parent, which is Java's detach branch: the
                // permission has to hold for the region alone.
                let server = crate::platform().server();
                if !crate::perms::may_set_parent(&sender, &server, &region, None) {
                    return fail(crate::region_ops::NO_PERMISSION);
                }
                region.clear_parent();
                save_regions(&manager)?;
                // Java appends this to the same line — there is no `newline()` in the
                // `else` branch (`RegionCommands.java:794`) — and the leading space is
                // inside `LabelFormat.wrap(" Region is now orphaned.")`.
                out.push_str(" Region is now orphaned.");
            }
            Some(parent) => {
                let parent_region = existing_region(&manager, &parent, false)?;
                // The permission is needed for the child *and* the parent, which is what
                // stops a player who may reparent their own region from taking over a
                // region they have no rights in.
                let server = crate::platform().server();
                if !crate::perms::may_set_parent(&sender, &server, &region, Some(&parent_region)) {
                    return fail(crate::region_ops::NO_PERMISSION);
                }
                if parent_region.id() == region.id() {
                    return fail("A region cannot be its own parent.");
                }
                // A cycle would make the parent chain unresolvable, and every query that
                // walks it would recurse forever.
                if is_descendant(&manager, &parent, region.id()) {
                    return fail("That would make the region a parent of itself, indirectly.");
                }
                region.set_parent(Some(&parent_region)).map_err(|_| {
                    CommandError::CommandFailed(legacy(
                        "That would make the region a parent of itself.",
                    ))
                })?;
                save_regions(&manager)?;
                // Java's four appends (`:789-792`): a newline, the opening parenthesis, a
                // newline, the tree — which ends every one of its own lines with a newline —
                // and then the closing one.
                out.push_str("\n(Current inheritance:\n");
                out.push_str(&parent_tree(&region));
                out.push(')');
            }
        }
        sender.send_message(legacy(&out));
        Ok(0)
    }
}

/// The parent chain of `region`, root first, port of
/// `RegionPrintoutBuilder#appendParentTree`.
///
/// Java collects the region and then its ancestors, walks that list backwards, and so
/// prints the root first and the region last, indenting one space and prefixing `⤷`
/// (`U+2937`) per generation and annotating every *ancestor* with its priority
/// (`RegionPrintoutBuilder.java:200-259`). The colours and the click events it also emits
/// carry nothing on a plain chat line.
///
/// The duplicate check in the walk is not in Java, which trusts `setParent` to refuse a
/// cycle. `is_descendant` above already guards against one being created here, so it is
/// only reachable through a hand-edited `regions.yml` — and an unbounded walk would hold
/// the server's single plugin admission lock for good.
fn parent_tree(region: &Arc<ProtectedRegion>) -> String {
    // Java returns before appending anything at all when the region has no parent
    // (`RegionPrintoutBuilder.java:201-203`).
    if region.parent().is_none() {
        return String::new();
    }

    let mut chain = vec![region.clone()];
    while let Some(parent) = chain.last().and_then(|node| node.parent()) {
        if chain.iter().any(|seen| seen.id() == parent.id()) {
            break;
        }
        chain.push(parent);
    }

    let mut out = String::new();
    // Java's `inheritance` list is the region followed by its ancestors, and it is walked
    // with `ListIterator(size())` + `hasPrevious()` — so root first, the region last.
    // `enumerate()` *after* `rev()` rather than before: `Enumerate` yields a reversed
    // iterator's items with their forward index, which would number the root `n - 1`.
    for (indent, node) in chain.iter().rev().enumerate() {
        for _ in 0..indent {
            out.push(' ');
        }
        if indent != 0 {
            out.push('\u{2937}');
        }
        out.push_str(node.id());
        // `!cur.equals(region)`, so the region itself carries no parent annotation.
        if node.id() != region.id() {
            out.push_str(&format!(" (parent, priority={})", node.priority()));
        }
        out.push('\n');
    }
    out
}

/// Whether `candidate` sits anywhere under `ancestor` in the parent chain.
fn is_descendant(manager: &RegionManager, candidate: &str, ancestor: &str) -> bool {
    let mut seen = Vec::new();
    let mut current = candidate.to_string();
    while let Some(region) = manager.get(&current) {
        // A cycle already in the data must not spin here either.
        if seen.contains(&current) {
            return false;
        }
        seen.push(current.clone());
        if current == ancestor {
            return true;
        }
        match region.parent_id() {
            Some(parent) => current = parent,
            None => return false,
        }
    }
    false
}

/// `/rg redefine <id>`
///
/// Aliases `redefine`, `update` and `move`. Java's usage is `[-w <world>] <id>`
/// (`RegionCommands.java:186-190`): there are **no** position arguments, and the new
/// shape comes from the sender's WorldEdit selection through `checkRegionFromSelection`
/// -> `checkSelection` (`RegionCommands.java:208-212`, `RegionCommandsBase.java:317-333`
/// and `:260-272`), the same helper `/rg claim` and `/rg define` use. The
/// `<id> <pt1> <pt2>` form and the `-r` switch belong to WorldGuard 6.x and are gone in
/// 7.0.20. `-w` and `-g` are not expressible in this tree.
#[derive(Clone, Copy)]
pub struct Redefine;

impl CommandHandler for Redefine {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(id) = word(&args, "id") else {
            return fail("Usage: /rg redefine <id>");
        };

        let manager = manager_of(&sender)?;
        let region = existing_region(&manager, &id, false)?;
        // Java checks the permission after the lookup and before the selection is read
        // (`RegionCommands.java:201-204`), so a region the sender cannot even see is
        // reported as missing rather than forbidden, and a player without the node is not
        // told to make a selection first.
        if !crate::perms::has_pattern_permission(
            &sender,
            &crate::platform().server(),
            "redefine",
            &region,
        ) {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        // `checkRegionFromSelection(sender, id)` (`:208`). Java builds a fresh region
        // here and copies the existing one's flags, owners, members and parent onto it
        // (`region.copyFrom(existing)`), then hands it to `RegionAdder`; resizing the
        // region already in the manager keeps all of that by construction.
        let (first, second) = crate::claims::selection_bounds(&sender)?;
        region
            .redefine(first, second)
            .map_err(|problem| CommandError::CommandFailed(legacy(&problem)))?;
        save_regions(&manager)?;

        // `RegionCommands.java:224`. The corners are not repeated here: Java reports that
        // the area changed, and the caller can read the bounds back with `/rg info`.
        sender.send_message(legacy(&format!(
            "Region '{}' has been updated with a new area.",
            region.id()
        )));
        Ok(0)
    }
}

/// `/rg delete <id>`
///
/// Aliases `delete`, `remove`, `del` and `rem`. Java's `-f` (delete even if it does not
/// exist) is not expressible in this tree.
pub struct Delete;

impl CommandHandler for Delete {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(id) = word(&args, "id") else {
            return fail("Usage: /rg delete <id>");
        };
        let manager = manager_of(&sender)?;
        let region = existing_region(&manager, &id, true)?;

        // Java checks this after the lookup, so a region the sender cannot even see is
        // reported as missing rather than forbidden. The order is kept.
        let server = crate::platform().server();
        if !crate::perms::has_pattern_permission(&sender, &server, "remove", &region) {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        // Java's default strategy refuses when anything has this region as a parent, and
        // says so with `-f` and `-u` spelled out. `-f` and `-u` are not expressible in
        // this tree, so the refusal stands alone; the message still names them because it
        // is the only guidance the player gets about what is missing.
        let children = manager.children_of(&id);
        if !children.is_empty() {
            return fail(&format!(
                "The region '{id}' has child regions. Use -f to force removal of children or -u to unset the parent value of these children."
            ));
        }

        // `UNSET_PARENT_IN_CHILDREN`, which on a region with no children clears the region's
        // own parent before it goes. Harmless either way — nothing resolves a parent that
        // is not in the manager — but it keeps `regions.yml` from recording a parent that
        // no longer exists.
        region.clear_parent();
        manager.remove(&id);
        save_regions(&manager)?;

        sender.send_message(legacy(&format!("Successfully removed {id}.")));
        Ok(0)
    }
}

/// `/rg save`
///
/// Aliases `save` and `write`.
pub struct Save;

impl CommandHandler for Save {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        // Java gates this on `mayForceSaveRegions()` (`RegionCommands.java:930`), node
        // `worldguard:region.save`. The check has to be in the handler rather than on the
        // node because the host attaches a permission to the ROOT of a registered command
        // and nothing else (`plugin/api/context.rs:212-215`) - the root is
        // `worldguard:use`, which every sender holds, because Java declares no permission
        // on `/rg` either. So without this line `/rg save` is a button any player can press.
        if !crate::perms::has_plugin_permission(&sender, &crate::platform().server(), "region.save")
        {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let container = WorldGuardPlatform::region_container(crate::platform().as_ref());
        container.save_all();
        // `RegionCommands.java:963`. This tree has no `-w`, so this is Java's all-worlds
        // branch and its all-worlds sentence.
        sender.send_message(legacy("Successfully saved the region data for all worlds."));
        Ok(0)
    }
}

/// `/rg load`
///
/// Aliases `load` and `reload`. Java's `-w` (skip saving first) is not expressible here,
/// so the container is saved before it is reloaded: discarding an unsaved edit would lose
/// whatever the player had just done.
pub struct Load;

impl CommandHandler for Load {
    fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        // Java gates this on `mayForceLoadRegions()` (`RegionCommands.java:870`), node
        // `worldguard:region.load`. In-handler for the same reason as `/rg save` above:
        // the host can only hang a permission off the registered root, and that root is
        // the node every sender holds. A reload discards every unsaved region edit, so an
        // ungated one is the most destructive button in the command.
        if !crate::perms::has_plugin_permission(&sender, &crate::platform().server(), "region.load")
        {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let registry = wg_core::world_guard::installed_flag_registry()
            .ok_or_else(|| CommandError::CommandFailed(legacy("WorldGuard is not loaded.")))?;
        crate::platform().region_container().reload(&*registry);
        // `RegionCommands.java:902`. Java's grammar is wrong here — "Successfully **load**
        // the region data" — and it is reproduced verbatim rather than corrected, because a
        // player comparing the two builds should not see the message change under them.
        sender.send_message(legacy("Successfully load the region data for all worlds."));
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use wg_core::protection::flags::{RegionGroup, SimpleFlagRegistry, State};
    use wg_core::util::vector::BlockVector3;

    /// `/rg flag` has to ask for the value-specific node as well as `flag.regions`.
    ///
    /// `maySetFlag` is overloaded in Java and `RegionCommands#flag` calls both forms:
    /// `maySetFlag(existing)` at `:538` asks `flag.regions.<id>`, and
    /// `maySetFlag(existing, foundFlag, value)` at `:572` asks
    /// `flag.flags.<flag>.<sanitised value>.<id>`. Only the first of those is checkable
    /// from the node list in `nodes.rs`, and it is enough to set *any* flag to *any* value,
    /// so the second call is asserted to be here rather than left to review. It cannot be
    /// exercised any other way: a `CommandSender` is a host handle with no constructor off
    /// the server, so a handler cannot be run from a test.
    #[test]
    fn the_flag_command_asks_for_the_value_specific_node() {
        let handler = flag_handler();

        assert!(
            handler.contains("may_set_flag_with_value("),
            "/rg flag never asks for `flag.flags.<flag>.<value>.<id>`, so anybody holding \
             only `worldguard:region.flag.regions.<id>` can set any flag to any value:\n{}",
            handler
        );
        // Java asks the value check after the flag has been resolved, because the node is
        // built from the flag's canonical name rather than from what the player typed.
        let resolved = handler
            .find("let Some(flag) = registry.get(")
            .expect("/rg flag does not resolve the flag name");
        let asked = handler
            .find("may_set_flag_with_value(")
            .expect("the value-specific check is missing");
        assert!(
            resolved < asked,
            "the value-specific check has to come after the flag is resolved, or it is \
             asked about a name the player typed"
        );
    }

    /// The body of `impl CommandHandler for Flag`.
    ///
    /// The first line that closes the block at the left margin ends the handler, so this
    /// stops before anything that follows it.
    fn flag_handler() -> String {
        handler_body("impl CommandHandler for Flag {")
    }

    /// The body of the `CommandHandler` impl that opens with `marker`.
    fn handler_body(marker: &str) -> String {
        let source = include_str!("region_ops.rs");
        let head = source
            .split('\n')
            .take_while(|line| line.trim() != "#[cfg(test)]")
            .collect::<Vec<&str>>()
            .join("\n");
        let start = head.find(marker).unwrap_or_else(|| panic!("{marker}"));
        let rest = &head[start..];
        let end = rest.find("\n}\n").expect("the end of the handler");
        rest[..end].to_string()
    }

    /// `/rg redefine` takes an id and nothing else: the new shape comes from the sender's
    /// WorldEdit selection.
    ///
    /// Java's usage is `[-w <world>] <id>` (`RegionCommands.java:186-190`) and the
    /// region is built by `checkRegionFromSelection` (`RegionCommands.java:208-212`),
    /// which reads the session selection through `checkSelection`
    /// (`RegionCommandsBase.java:317-333`, `:260-272`). There are no position arguments.
    /// The `<id> <pt1> <pt2>` form with a `-r` switch is WorldGuard 6.x.
    #[test]
    fn redefine_takes_an_id_and_a_selection_rather_than_two_corners() {
        let handler = handler_body("impl CommandHandler for Redefine {");

        assert!(
            !handler.contains("block_position(") && !handler.contains("\"pt1\""),
            "/rg redefine still reads two block positions, which Java 7.0.20 does not \
             accept:\n{}",
            handler
        );
        assert!(
            handler.contains("selection_bounds("),
            "/rg redefine has to take its new shape from the sender's WorldEdit selection \
             (`checkRegionFromSelection`), the way /rg claim and /rg define do:\n{}",
            handler
        );
    }

    /// A one-block cuboid with the given id and priority, parented to `parent`.
    fn region(
        id: &str,
        priority: i32,
        parent: Option<&Arc<ProtectedRegion>>,
    ) -> Arc<ProtectedRegion> {
        let region =
            ProtectedRegion::cuboid(id, BlockVector3::new(0, 0, 0), BlockVector3::new(1, 1, 1))
                .expect("a cuboid");
        region.set_priority(priority);
        if let Some(parent) = parent {
            region
                .set_parent(Some(parent))
                .expect("a parent that is not a descendant");
        }
        region
    }

    /// `/rg setparent <child> <parent>` has to show the whole chain it just built, in
    /// Java's shape: root first, one space and `⤷` per level, every ancestor annotated with
    /// its priority and the region itself not (`RegionPrintoutBuilder#appendParentTree`).
    #[test]
    fn the_parent_tree_reads_root_first_and_annotates_every_ancestor() {
        let root = region("root", 5, None);
        let mid = region("mid", 3, Some(&root));
        let child = region("child", 1, Some(&mid));

        assert_eq!(
            parent_tree(&child),
            "root (parent, priority=5)\n \u{2937}mid (parent, priority=3)\n  \u{2937}child\n",
            "the tree must run root-first, indented one level per generation, and every \
             ancestor carries its priority while the region itself does not"
        );
    }

    /// A direct parent is one level of indent, not two.
    #[test]
    fn a_direct_parent_is_one_level_deep() {
        let parent = region("parent", 7, None);
        let child = region("child", 0, Some(&parent));
        assert_eq!(
            parent_tree(&child),
            "parent (parent, priority=7)\n \u{2937}child\n"
        );
    }

    /// Java returns before appending anything when the region has no parent
    /// (`RegionPrintoutBuilder.java:201-203`).
    #[test]
    fn an_unparented_region_has_no_tree() {
        assert_eq!(parent_tree(&region("orphan", 0, None)), "");
    }

    /// A `SimpleFlagRegistry` with WorldGuard's built-ins in it, which is what
    /// `/rg info` looks flag values up in.
    fn registry() -> SimpleFlagRegistry {
        let registry = SimpleFlagRegistry::new();
        wg_core::protection::flags::builtin::register_all(&registry);
        registry
    }

    /// Java wraps the printout in a `MessageBox`, and the box's whole contribution
    /// is this one line: half of what the title leaves of the 47-column page goes
    /// on each side as struck-through dashes, each run one dash shorter than its
    /// half, with a space between the dashes and the title
    /// (`MessageBox.java:36,59-77`).
    ///
    /// 37 is left over and halved to 18, so the runs are 17 dashes and the line
    /// lands one character short of the page width.
    #[test]
    fn the_region_info_box_centres_its_title_in_a_page() {
        assert_eq!(
            message_box_title("Region Info"),
            "----------------- Region Info -----------------"
        );
    }

    /// The bare case, which is most of the layout: the box title, then the five
    /// rows `RegionPrintoutBuilder#appendRegionInformation` appends in Java's
    /// order, each on its own line (`RegionPrintoutBuilder.java:352-362`). The
    /// sixth section, the parent tree, appends nothing for an unparented region.
    #[test]
    fn the_region_printout_is_a_box_around_javas_rows() {
        assert_eq!(
            region_printout(&region("spawn", 0, None), Some(&registry())),
            concat!(
                "----------------- Region Info -----------------\n",
                "Region: spawn (type=cuboid, priority=0)\n",
                "Flags: (none)\n",
                "Owners: (none)\n",
                "Members: (none)\n",
                "Bounds: (0, 0, 0) -> (1, 1, 1)\n",
            )
        );
    }

    /// A populated region: the parent tree sits between `Flags:` and `Owners:`,
    /// `Owners:` lists the names, and each flag is `name: value` joined by ", ".
    #[test]
    fn the_region_printout_carries_the_tree_the_domains_and_the_flags() {
        let root = region("root", 5, None);
        let child = region("child", 1, Some(&root));
        child.set_flags_by_name(BTreeMap::from([
            ("block-break".to_string(), FlagValue::State(State::Deny)),
            ("pvp".to_string(), FlagValue::State(State::Allow)),
        ]));
        child.update_owners(|owners| {
            owners.add_player_name("notch");
        });

        assert_eq!(
            region_printout(&child, Some(&registry())),
            concat!(
                "----------------- Region Info -----------------\n",
                "Region: child (type=cuboid, priority=1)\n",
                "Flags: block-break: DENY, pvp: ALLOW\n",
                "root (parent, priority=5)\n",
                " \u{2937}child\n",
                "Owners: name:notch\n",
                "Members: (none)\n",
                "Bounds: (0, 0, 0) -> (1, 1, 1)\n",
            )
        );
    }

    /// A `<flag>-group` value never gets a row of its own — Java walks the
    /// *registry*, which holds no group flags, and annotates the parent instead
    /// (`RegionPrintoutBuilder.java:123-147`). An orphaned one does, because the
    /// loader registers an `UnknownFlag` under the full key for it
    /// (`SimpleFlagRegistry.java:152-166`).
    #[test]
    fn a_group_flag_is_folded_into_its_parent_and_an_orphan_keeps_its_own_row() {
        let registry = registry();
        let spawn = region("spawn", 0, None);
        spawn.set_flags_by_name(BTreeMap::from([
            (
                "spawn".to_string(),
                FlagValue::Location(Location::new("world", 0.0, 64.0, 0.0)),
            ),
            (
                "spawn-group".to_string(),
                FlagValue::RegionGroup(RegionGroup::Members),
            ),
            (
                "someplugin-flag-group".to_string(),
                FlagValue::RegionGroup(RegionGroup::Owners),
            ),
        ]));

        assert_eq!(
            region_printout(&spawn, Some(&registry)),
            concat!(
                "----------------- Region Info -----------------\n",
                "Region: spawn (type=cuboid, priority=0)\n",
                "Flags: someplugin-flag-group: OWNERS, spawn -g MEMBERS: world, 0, 64, 0\n",
                "Owners: (none)\n",
                "Members: (none)\n",
                "Bounds: (0, 0, 0) -> (1, 1, 1)\n",
            )
        );
    }

    /// Java has no separate layout for the world's whole-world region: it is a
    /// `ProtectedRegion` like any other, so it is boxed and printed the same way,
    /// with `global` as its type and both corners at the origin because
    /// `GlobalProtectedRegion`'s constructor sets `min` and `max` to
    /// `BlockVector3.ZERO` (`GlobalProtectedRegion.java:59-60`).
    #[test]
    fn a_global_region_uses_the_same_box() {
        let global = ProtectedRegion::global(crate::regions::GLOBAL_ID).expect("a global region");
        assert_eq!(
            region_printout(&global, Some(&registry())),
            concat!(
                "----------------- Region Info -----------------\n",
                "Region: __global__ (type=global, priority=0)\n",
                "Flags: (none)\n",
                "Owners: (none)\n",
                "Members: (none)\n",
                "Bounds: (0, 0, 0) -> (0, 0, 0)\n",
            )
        );
    }
}
