//! The `/rg` subcommands that act on a named region rather than on a selection.
//!
//! Ports of `com.sk89q.worldguard.commands.region.RegionCommands` in WorldGuard 7.0.20,
//! excluding the selection-driven branches (`define`, `claim`, `expand`, `shrink`), which
//! live in [`crate::regions`], and the member and owner branches, which live in
//! [`crate::members`].
//!
//! ## Why the arguments are not read positionally
//!
//! Most subcommands map their required arguments to the host's fixed command tree;
//! unsupported Java switches are documented at their call sites. `/rg flag` and
//! `/rg flags` parse a greedy tail instead, preserving Java's switches, quoting
//! and interactive helper commands.

use std::sync::Arc;

use pumpkin_plugin_api::command::{Arg, CommandError, CommandSender, ConsumedArgs};
use pumpkin_plugin_api::command_wit::Number;
use pumpkin_plugin_api::commands::{CommandHandler, CommandSuggestionHandler};
use wg_core::domains::DefaultDomain;
use wg_core::platform::WorldGuardPlatform;
use wg_core::protection::flags::inbuilt_flag_names;
use wg_core::protection::flags::registry::FlagRegistry;
use wg_core::protection::flags::types::UnknownFlag;
use wg_core::protection::flags::value::{FlagContext, FlagValue};
use wg_core::protection::managers::{QueryOption, RegionManager};
use wg_core::protection::regions::ProtectedRegion;
use wg_core::text::{Color, TextComponent};
use wg_core::util::locations::Location;

use crate::player::legacy;
use crate::regions::fail;

/// Tab completion suggestions for region names.
pub struct RegionSuggestions;

impl CommandSuggestionHandler for RegionSuggestions {
    async fn suggest(
        &self,
        _sender: pumpkin_plugin_api::command::CommandSender,
        _server: pumpkin_plugin_api::Server,
        request: pumpkin_plugin_api::command::SuggestionRequest,
    ) -> pumpkin_plugin_api::command::CommandSuggestions {
        let platform = crate::platform();
        let mut suggestions = Vec::new();
        for world_name in platform.world_names() {
            if let Some(manager) = platform.region_container().get(&world_name) {
                for region in manager.all() {
                    suggestions.push(pumpkin_plugin_api::command::CommandSuggestion {
                        value: region.id().to_string(),
                        tooltip: None,
                    });
                }
            }
        }
        pumpkin_plugin_api::command::CommandSuggestions {
            start: request.start,
            length: request.remaining.len() as u32,
            values: suggestions,
        }
    }
}

/// Tab completion suggestions for flag names.
pub struct FlagSuggestions {
    pub listing: bool,
}

impl CommandSuggestionHandler for FlagSuggestions {
    async fn suggest(
        &self,
        _sender: pumpkin_plugin_api::command::CommandSender,
        _server: pumpkin_plugin_api::Server,
        request: pumpkin_plugin_api::command::SuggestionRequest,
    ) -> pumpkin_plugin_api::command::CommandSuggestions {
        use crate::flag_args::Completion;
        let (offset, target) = crate::flag_args::completion(&request.remaining, self.listing);
        let platform = crate::platform();
        let registry = wg_core::world_guard::installed_flag_registry();
        let names: Vec<String> = match target {
            Completion::Region => platform
                .world_names()
                .iter()
                .filter_map(|world| platform.region_container().get(world))
                .flat_map(|manager| {
                    manager
                        .all()
                        .iter()
                        .map(|r| r.id().to_string())
                        .collect::<Vec<_>>()
                })
                .collect(),
            // Flags this host cannot enforce are refused by `/rg flag`, so they are not offered.
            Completion::Flag => registry
                .as_ref()
                .map(|r| {
                    r.get_all()
                        .iter()
                        .map(|f| f.name().to_string())
                        .filter(|name| platform.optional_flags().unsupported_reason(name).is_none())
                        .collect()
                })
                .unwrap_or_default(),
            Completion::World => platform
                .world_names()
                .into_iter()
                .map(|name| {
                    if name.contains(' ') {
                        format!("\"{name}\"")
                    } else {
                        name
                    }
                })
                .collect(),
            Completion::Group => [
                "all",
                "members",
                "owners",
                "nonmembers",
                "nonowners",
                "none",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            Completion::Value(name) => registry
                .as_ref()
                .and_then(|registry| {
                    wg_core::protection::flags::builtin::fuzzy_match_flag(registry.as_ref(), &name)
                })
                .map(|flag| {
                    if flag.as_state_flag().is_some() {
                        vec!["allow".to_string(), "deny".to_string()]
                    } else if flag
                        .as_any()
                        .is::<wg_core::protection::flags::BooleanFlag>()
                    {
                        vec!["true".to_string(), "false".to_string()]
                    } else if flag
                        .as_any()
                        .is::<wg_core::protection::flags::LocationFlag>()
                    {
                        vec!["here".to_string()]
                    } else {
                        flag.suggested_values()
                            .iter()
                            .map(ToString::to_string)
                            .collect()
                    }
                })
                .unwrap_or_default(),
            Completion::None => Vec::new(),
        };
        let prefix = request.remaining[offset..].to_lowercase();
        let mut names: Vec<_> = names
            .into_iter()
            .filter(|name| name.to_lowercase().starts_with(&prefix))
            .collect();
        names.sort();
        names.dedup();
        pumpkin_plugin_api::command::CommandSuggestions {
            start: request.start + offset as u32,
            length: (request.remaining.len() - offset) as u32,
            values: names
                .into_iter()
                .map(|value| pumpkin_plugin_api::command::CommandSuggestion {
                    value,
                    tooltip: None,
                })
                .collect(),
        }
    }
}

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
    let manager = WorldGuardPlatform::region_container(crate::platform().as_ref())
        .get(&world)
        .ok_or(CommandError::CommandFailed(legacy(reason)))?;
    check_manager_ready(&manager)?;
    Ok(manager)
}

/// All command entry points check this before changing any region metadata.
pub(crate) fn check_manager_ready(manager: &RegionManager) -> Result<(), CommandError> {
    if let Some(error) = &crate::platform()
        .configuration()
        .get(manager.name())
        .load_error
    {
        return Err(CommandError::CommandFailed(legacy(&format!(
            "World configuration is unavailable: {error}. Repair it and restart."
        ))));
    }
    manager
        .ensure_writable()
        .map_err(|error| CommandError::CommandFailed(legacy(&error.to_string())))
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
    let mut found = standing_regions(manager.query_contains(&here, QueryOption::Sort));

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

/// The regions the sender is standing in, without the world-wide region.
///
/// `RegionManager::query_contains` appends `__global__` to every result, but Java's
/// `ApplicableRegionSet` keeps it aside: `size()` and the iterator count only the regions
/// that actually contain the point, and the global region is a separate fallback. Counting
/// it here made a player inside one region look like they were inside several, and made
/// `/rg select` with no id select the global region instead of reporting that they are in
/// none.
fn standing_regions(mut regions: Vec<Arc<ProtectedRegion>>) -> Vec<Arc<ProtectedRegion>> {
    regions.retain(|region| !region.id().eq_ignore_ascii_case(crate::regions::GLOBAL_ID));
    regions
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

/// Java's `RegionPrintoutBuilder#perms`, resolved to the booleans the printout asks.
///
/// Java builds it as `actor != null && actor.isPlayer() ? new RegionPermissionModel(actor)
/// : null` (`RegionPrintoutBuilder.java:76`), so it is absent for the console and for
/// command blocks and **every** interactive affordance in the printout is gated on it
/// existing. Each field below is one of Java's `perms != null && perms.mayX(region)`
/// conditions already answered, which is what lets the whole thing be rendered by a
/// function a test can call: a `CommandSender` is a host handle with no constructor off
/// the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PrintoutPerms {
    may_set_flag: bool,
    may_add_owners: bool,
    may_remove_owners: bool,
    may_add_members: bool,
    may_remove_members: bool,
    may_teleport_to: bool,
    may_teleport_to_center: bool,
}

/// Everything the printout needs besides the region itself.
///
struct PrintoutContext<'a> {
    world: &'a str,
    registry: Option<&'a dyn FlagRegistry>,
    teleport_location: bool,
    perms: Option<PrintoutPerms>,
}

impl PrintoutContext<'_> {
    fn command(&self, subcommand: &str, id: &str) -> String {
        let world = self.world;
        // Pumpkin's quotable command arguments need quotes around punctuation such as `/`.
        if id.starts_with('-') || id.contains([',', '\'', '/']) {
            format!("/rg {subcommand} -w \"{world}\" \"{id}\"")
        } else {
            format!("/rg {subcommand} -w \"{world}\" {id}")
        }
    }
}

/// Java's `RegionPrintoutBuilder#perms` for this sender.
///
/// `None` for a sender who is not a player, which is Java's own test at
/// `RegionPrintoutBuilder.java:76` — the console and command blocks get no permission
/// model at all, and so get none of the suffixes below.
///
/// The verbs are Java's own (`RegionPermissionModel`): `addowner`, `removeowner`,
/// `addmember`, `removemember`, `teleport` and `teleportcenter`. `may_set_flag` is
/// `maySetFlag(region)`, the coarse `flag.regions` node rather than the per-flag one —
/// `appendFlagsList` asks the coarse one for its `[Flags]` (`RegionPrintoutBuilder.java:181`).
async fn printout_perms(
    sender: &CommandSender,
    server: &Arc<pumpkin_plugin_api::Server>,
    region: &Arc<ProtectedRegion>,
) -> Option<PrintoutPerms> {
    // Java's `actor.isPlayer()`, and the reason the whole `Option` exists.
    sender.as_player()?;
    let may =
        |verb: &'static str| crate::perms::has_pattern_permission(sender, server, verb, region);
    Some(PrintoutPerms {
        may_set_flag: crate::perms::may_set_flag(sender, server, region).await,
        may_add_owners: may("addowner").await,
        may_remove_owners: may("removeowner").await,
        may_add_members: may("addmember").await,
        may_remove_members: may("removemember").await,
        may_teleport_to: may("teleport").await,
        may_teleport_to_center: may("teleportcenter").await,
    })
}

/// Whether `Flags.TELE_LOC` resolves to a location for this sender.
///
/// The first half of `[Teleport]`'s condition (`RegionPrintoutBuilder.java:321`). Java
/// passes the sender as the flag query's subject when it is `RegionAssociable`, so a
/// `teleport` group is resolved against the sender's own association with the region,
/// and passes `null` for a sender that is not — which, with `perms` absent too, is every
/// non-player.
fn has_teleport_location(
    sender: &CommandSender,
    server: &Arc<pumpkin_plugin_api::Server>,
    region: &Arc<ProtectedRegion>,
) -> bool {
    use wg_core::protection::FlagValueCalculator;
    use wg_core::protection::association::PlayerSubject;
    use wg_core::protection::flags::builtin::TELE_LOC;

    let Some(handle) = sender.as_player() else {
        return FlagValueCalculator::effective_flag_of(region, &TELE_LOC, None).is_some();
    };
    let player = crate::player::PumpkinPlayer::new(handle, Arc::clone(server));
    let subject = PlayerSubject(&player);
    FlagValueCalculator::effective_flag_of(
        region,
        &TELE_LOC,
        Some(&subject as &dyn wg_core::protection::association::RegionAssociable),
    )
    .is_some()
}

/// `/rg info`'s message, a port of `RegionPrintoutBuilder#call`.
///
/// The rows are Java's, in Java's order, and the box that opens the message is
/// Java's too — but Java does *not* pad the rows into columns, and neither does
/// this: `MessageBox` centres its title and then appends the contents verbatim.
fn region_printout(region: &Arc<ProtectedRegion>, context: &PrintoutContext<'_>) -> TextComponent {
    // `RegionPrintoutBuilder#call` builds a `MessageBox` around the printout, and
    // `MessageBox`'s constructor appends the centred title and a newline before
    // the contents (`MessageBox.java:55`, `RegionPrintoutBuilder.java:366-368`).
    let title = message_box_title(REGION_INFO_TITLE);
    let mut out = TextComponent::of(format!(
        "{title}\nRegion: {} (type={}, priority={})\nFlags: ",
        region.id(),
        region.region_type().name(),
        region.priority()
    ))
    .append(flags_list(region, context, true))
    .append(TextComponent::of(format!("\n{}", parent_tree(region))));

    // `appendDomain` (`:264-276`), whose two rows are each a label, the domain,
    // and a newline.
    let perms = context.perms.unwrap_or_default();
    let id = region.id();
    out = out.append(domain_row(
        "Owners",
        &region.owners(),
        perms.may_add_owners.then_some("addowner"),
        perms.may_remove_owners.then_some("removeowner"),
        context,
        id,
    ));
    out = out.append(domain_row(
        "Members",
        &region.members(),
        perms.may_add_members.then_some("addmember"),
        perms.may_remove_members.then_some("removemember"),
        context,
        id,
    ));

    // `appendBounds` (`:309-339`). `BlockVector3#toString` is `(x, y, z)`, and
    // Rust's `Display` for it is the same without the brackets.
    let (min, max) = (region.minimum_point(), region.maximum_point());
    out = out.append(TextComponent::of(format!("Bounds: ({min}) -> ({max})")));
    if let Some(teleport) = teleport_suffix(region, context) {
        out = out.append(teleport);
    }
    out = out.append(TextComponent::of("\n"));

    // Java's last line, a subtle "(Any names suffixed by * ...)" note, is appended only
    // when `cache != null && perms == null` (`RegionPrintoutBuilder.java:359-361`), i.e.
    // for a sender with no permission model — the console and command blocks — and this
    // tree always has the profile side of it: it renders names and has no `-u` to
    // suppress the cache with. So the condition reduces to Java's `perms == null`.
    if context.perms.is_none() {
        out = out.append(TextComponent::of(LAST_SEEN_NAMES_NOTE));
    }
    out
}

/// The note [`region_printout`] ends with for a sender that has no permission model.
const LAST_SEEN_NAMES_NOTE: &str =
    "Any names suffixed by * are 'last seen names' and may not be up to date.";

/// One `appendDomain` row, port of `addDomainString` (`:278-303`).
///
/// `[Add]` is offered whenever the sender may add, **including on an empty domain** —
/// adding to an empty domain is exactly the case it is for. `[Rem]` and `[Clr]` are
/// offered only when the domain has something in it: clearing an empty domain has
/// nothing to clear and removing a name that is not there is not what the button says.
fn domain_row(
    label: &str,
    domain: &DefaultDomain,
    add: Option<&str>,
    remove: Option<&str>,
    context: &PrintoutContext<'_>,
    id: &str,
) -> TextComponent {
    let mut row = TextComponent::of(format!("{label}: {}", domain_list(domain)));
    if let Some(add) = add {
        row = row.append(
            TextComponent::colored(" [Add]", Color::Green)
                .hover_text("Click to add a player or group")
                .click_suggest_command(format!("{} ", context.command(add, id))),
        );
    }
    if let Some(remove) = remove.filter(|_| !domain.is_empty()) {
        row = row
            .append(
                TextComponent::colored(" [Rem]", Color::Red)
                    .hover_text("Click to remove a player or group")
                    .click_suggest_command(format!("{} ", context.command(remove, id))),
            )
            .append(
                TextComponent::colored(" [Clr]", Color::Red)
                    .hover_text("Click to clear")
                    .click_suggest_command(context.command(&format!("{remove} -a"), id)),
            );
    }
    row.append(TextComponent::of("\n"))
}

/// The `Bounds` row's suffix, port of `appendBounds` (`:321-336`).
///
/// `[Teleport]` when `teleport` resolves to a location and the sender may use it;
/// `[Center Teleport]` otherwise, when the sender may teleport to the centre and the
/// region is a physical area. They are an `if`/`else if`, so a region with a `teleport`
/// location the sender may use never also offers the centre.
fn teleport_suffix(
    region: &Arc<ProtectedRegion>,
    context: &PrintoutContext<'_>,
) -> Option<TextComponent> {
    let perms = context.perms?;
    let (label, hover, subcommand) = if context.teleport_location && perms.may_teleport_to {
        (" [Teleport]", "Click to teleport", "tp")
    } else if perms.may_teleport_to_center && region.is_physical_area() {
        (
            " [Center Teleport]",
            "Click to teleport to the center of the region",
            "tp -c",
        )
    } else {
        return None;
    };
    Some(
        TextComponent::colored(label, Color::Gray)
            .hover_text(hover)
            .click_run_command(context.command(subcommand, region.id())),
    )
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

/// `RegionPrintoutBuilder#appendFlagsList`. Each value has its own component so
/// its legacy formatting cannot extend past the next separator.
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
fn flags_list(
    region: &Arc<ProtectedRegion>,
    context: &PrintoutContext<'_>,
    use_colors: bool,
) -> TextComponent {
    let flags = region.flags();
    let mut rows = flags
        .iter()
        .filter(|(name, _)| !is_folded_group(name, context.registry))
        .peekable();
    let mut list = TextComponent::empty();
    if rows.peek().is_none() {
        let color = if use_colors { Color::Red } else { Color::White };
        list = list.append(TextComponent::colored("(none)", color));
    }
    let builtins = use_colors.then(inbuilt_flag_names).unwrap_or_default();
    for (index, (name, value)) in rows.enumerate() {
        let flag = context.registry.and_then(|registry| registry.get(name));
        let shown = flag
            .as_ref()
            .map_or_else(|| value.to_string(), |flag| flag.display_value(value));
        let label = match flags.get(&format!("{name}-group")) {
            Some(FlagValue::RegionGroup(group)) => format!("{name} -g {}: ", group.name()),
            _ => format!("{name}: "),
        };
        let label_color = if !use_colors {
            Color::White
        } else if matches!(name.as_str(), "build" | "block-break" | "block-place")
            || (name == "passthrough" && region.id() != crate::regions::GLOBAL_ID)
        {
            Color::DarkRed
        } else if builtins.contains(name) {
            Color::Gold
        } else if flag.is_none_or(|flag| flag.as_any().is::<UnknownFlag>()) {
            Color::Gray
        } else {
            Color::LightPurple
        };
        let value_color = if use_colors {
            Color::Yellow
        } else {
            Color::White
        };
        if index > 0 {
            list = list.append(TextComponent::of(", "));
        }
        list = list
            .append(TextComponent::colored(label, label_color))
            .append(TextComponent::colored(shown, value_color));
    }
    // `appendFlagsList` (`:180-185`), after the `(none)` and after the list, so a
    // region with no flags still offers the button.
    if context.perms.is_some_and(|perms| perms.may_set_flag) {
        let color = if use_colors {
            Color::Green
        } else {
            Color::Gray
        };
        list = list.append(
            TextComponent::colored(" [Flags]", color)
                .hover_text("Click to set a flag")
                .click_run_command(context.command("flags", region.id())),
        );
    }
    list
}

/// `/rg flag`'s closing block, port of `RegionCommands.java:643-650`.
///
/// Java builds a `RegionPrintoutBuilder` over the region, appends `(Current flags: `,
/// the flag list and `)`, and calls `send`, which is `toComponent()` and **not** `call()`
/// (`RegionPrintoutBuilder.java:376-390`) — so unlike `/rg info` there is no box title
/// and no "last seen names" note, and the whole thing is one line on one message.
///
/// The list is `appendFlagsList(false)`, which is the same one `/rg info` prints, so
/// the `[Flags]` button is on it here too.
fn current_flags_line(
    region: &Arc<ProtectedRegion>,
    context: &PrintoutContext<'_>,
) -> TextComponent {
    TextComponent::of("(Current flags: ")
        .append(flags_list(region, context, false))
        .append(TextComponent::of(")"))
}

fn flag_set_message(flag: &str, region: &str, value: String) -> TextComponent {
    TextComponent::of(format!("Region flag {flag} set on '{region}' to '"))
        .append(TextComponent::of(value))
        .append(TextComponent::of("'."))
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
    async fn handle(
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
        if !crate::perms::has_pattern_permission(&sender, &server, "info", &region).await {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let registry = wg_core::world_guard::installed_flag_registry();
        let context = PrintoutContext {
            world: manager.name(),
            registry: registry
                .as_deref()
                .map(|registry| registry as &dyn FlagRegistry),
            teleport_location: has_teleport_location(&sender, &server, &region),
            perms: printout_perms(&sender, &server, &region).await,
        };
        sender.send_message(crate::text::to_pumpkin(&region_printout(&region, &context)));
        // `RegionCommands.java:433`: Java's `onSuccess` prints the spawn-overlap
        // warning after the box, once the asynchronous fetch has finished, so it
        // lands below the printout rather than inside it.
        crate::regions::check_spawn_overlap(&sender, &region);
        Ok(0)
    }
}

pub(crate) fn flag_world(
    sender: &CommandSender,
    requested: Option<&str>,
) -> Result<(String, Arc<RegionManager>), CommandError> {
    let platform = crate::platform();
    let world = match requested {
        Some(name) => crate::player::world_by_name(&platform.server(), name).ok_or_else(|| {
            CommandError::CommandFailed(legacy(&format!("Unknown world: {name}")))
        })?,
        None => sender.world().ok_or_else(|| {
            CommandError::CommandFailed(legacy("Please specify the world with -w world_name."))
        })?,
    };
    let name = crate::player::world_resource_name(&world);
    if !platform.configuration().get(&name).use_regions {
        return Err(CommandError::CommandFailed(legacy(
            "Region support is disabled in the target world. It can be enabled per-world in WorldGuard's configuration files. However, you may need to restart your server afterwards.",
        )));
    }
    let manager = platform.region_container().get(&name)
        .ok_or_else(|| CommandError::CommandFailed(legacy("Region data failed to load for this world. Please ask a server administrator to read the logs to identify the reason.")))?;
    check_manager_ready(&manager)?;
    Ok((name, manager))
}

async fn flag_region_here(
    sender: &CommandSender,
    world: &str,
    manager: &RegionManager,
) -> Result<Arc<ProtectedRegion>, CommandError> {
    if sender.as_player().is_none() {
        return Err(CommandError::CommandFailed(legacy(
            "Please specify the region with /region flags -w world_name region_name.",
        )));
    }
    let here = location_of(sender)?;
    let regions = standing_regions(manager.query_contains(&here, QueryOption::Sort));
    if regions.len() < 2 {
        return match regions.into_iter().next() {
            Some(region) => Ok(region),
            None => {
                sender.send_message(crate::text::to_pumpkin(&TextComponent::colored("You're not standing in any regions. Using the global region for this world instead.", Color::Gray)));
                existing_region(manager, crate::regions::GLOBAL_ID, true)
            }
        };
    }
    let server = crate::platform().server();
    let mut line = TextComponent::colored("Current regions: ", Color::Gold);
    let mut hidden = 0;
    let mut shown = 0;
    for region in regions {
        if !crate::perms::has_pattern_permission(sender, &server, "info", &region).await {
            hidden += 1;
            continue;
        }
        if shown > 0 {
            line = line.append(TextComponent::of(", "));
        }
        line = line.append(
            TextComponent::colored(region.id(), Color::Aqua)
                .hover_text("Click to pick this region")
                .click_run_command(format!("/rg flags -w \"{world}\" {}", region.id())),
        );
        shown += 1;
    }
    if hidden > 0 {
        line = line.append(TextComponent::colored(
            format!(
                "{}{hidden} hidden regions",
                if shown > 0 { ", and " } else { "" }
            ),
            Color::Gray,
        ));
    }
    sender.send_message(crate::text::to_pumpkin(&line));
    Err(CommandError::CommandFailed(legacy(
        "You're standing in several regions (please pick one).",
    )))
}

/// `/rg flags [-w world] [-p page] [id]`
pub struct Flags;

impl CommandHandler for Flags {
    async fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let result: Result<i32, CommandError> = async {
            let options = crate::flag_args::FlagArgs::parse(
                &word(&args, "arguments").unwrap_or_default(),
                true,
            )
            .map_err(|problem| CommandError::CommandFailed(legacy(&problem)))?;
            let (world, manager) = flag_world(&sender, options.world.as_deref())?;
            let region = match options.id {
                Some(id) => existing_region(&manager, &id, true)?,
                None => flag_region_here(&sender, &world, &manager).await?,
            };

            let registry = wg_core::world_guard::installed_flag_registry()
                .ok_or_else(|| CommandError::CommandFailed(legacy("WorldGuard is not loaded.")))?;
            // `mayLookup` again: `/rg flags` and `/rg info -s` share the same node in Java.
            let server = crate::platform().server();
            if !crate::perms::has_pattern_permission(&sender, &server, "info", &region).await {
                return fail(crate::region_ops::NO_PERMISSION);
            }

            send_flag_helper(
                &sender,
                &world,
                &region,
                registry.as_ref(),
                options.page.unwrap_or(1),
            )
            .await?;
            Ok(0)
        }
        .await;
        flag_feedback(&sender, result)
    }
}

fn flag_feedback(
    sender: &CommandSender,
    result: Result<i32, CommandError>,
) -> Result<i32, CommandError> {
    match result {
        // On the public release, CommandFailed becomes `command.exception`, whose
        // vanilla translation discards the supplied reason. Send Java's error
        // directly instead of hiding invalid pages, syntax or permission failures.
        Err(CommandError::CommandFailed(message)) => {
            sender.send_error(message);
            Ok(1)
        }
        other => other,
    }
}

/// A permission the flag helper asks about: a flag, and the value for a value check.
type HelperQuestion = (String, Option<Option<String>>);

async fn send_flag_helper(
    sender: &CommandSender,
    world: &str,
    region: &Arc<ProtectedRegion>,
    registry: &dyn FlagRegistry,
    requested: i64,
) -> Result<(), CommandError> {
    use std::cell::RefCell;
    use std::collections::HashMap;

    let server = crate::platform().server();
    let spawn_overlap = crate::regions::check_spawn_overlap_in(sender, world, region);
    // Permissions are async on the host and the renderer is not, so the page is rendered
    // once to learn which permissions it shows, and again with the answers.
    let asked: RefCell<Vec<HelperQuestion>> = RefCell::new(Vec::new());
    let render = |may_set: &dyn Fn(&dyn wg_core::protection::flags::Flag) -> bool,
                  may_set_value: &dyn Fn(
        &dyn wg_core::protection::flags::Flag,
        Option<&str>,
    ) -> bool| {
        crate::flag_helper::FlagHelper {
            world,
            region,
            registry,
            mono_space: sender.as_player().is_none(),
            spawn_overlap,
            optional_flags: crate::platform().optional_flags(),
            may_set,
            may_set_value,
        }
        .page(requested)
        .map_err(|problem| CommandError::CommandFailed(legacy(&problem)))
    };
    render(
        &|flag| {
            asked.borrow_mut().push((flag.name().to_string(), None));
            false
        },
        &|flag, value| {
            asked
                .borrow_mut()
                .push((flag.name().to_string(), Some(value.map(String::from))));
            false
        },
    )?;
    let mut answers: HashMap<HelperQuestion, bool> = HashMap::new();
    for question in asked.take() {
        if answers.contains_key(&question) {
            continue;
        }
        let granted = match &question {
            (flag, None) => {
                crate::perms::has_pattern_permission(
                    sender,
                    &server,
                    &crate::perms::flag_node(flag),
                    region,
                )
                .await
            }
            (flag, Some(value)) => {
                crate::perms::may_set_flag_with_value(
                    sender,
                    &server,
                    region,
                    flag,
                    value.as_deref(),
                )
                .await
            }
        };
        answers.insert(question, granted);
    }
    let page = render(
        &|flag| answers.get(&(flag.name().to_string(), None)) == Some(&true),
        &|flag, value| {
            answers.get(&(flag.name().to_string(), Some(value.map(String::from)))) == Some(&true)
        },
    )?;
    sender.send_message(crate::text::to_pumpkin(&page));
    Ok(())
}

/// `/rg flag`'s `buildFlagWarning` warning, port of `RegionCommands.java:113-125`.
///
/// Java holds it in a `static final TextComponent` and prints it for `build`,
/// `block-break` and `block-place` **only when a value was supplied** (`:555-560`) —
/// a removal reaches `else if (value != null)` and no warning is printed at all.
///
/// `ErrorFormat.wrap` is red (`ErrorFormat.java:32`) and the second half of the first
/// line is inside it, so the sentence after `WARNING:` is red too. The documentation
/// link is aqua and clickable; a sender who is not a player cannot click it, so Java
/// prints the bare URL on a line of its own instead ([`FlagWarning::url`]).
fn build_flag_warning() -> TextComponent {
    TextComponent::empty()
        .append(TextComponent::colored("WARNING:", Color::Red).bold(true))
        .append(TextComponent::colored(
            " Setting this flag is not required for protection.",
            Color::Red,
        ))
        .append(TextComponent::of("\n"))
        .append(TextComponent::of(
            "Setting this flag will completely override default protection, and apply \
             to members, non-members, pistons, sand physics, and everything else that \
             can modify blocks.",
        ))
        .append(TextComponent::of("\n"))
        .append(
            TextComponent::of(
                "Only set this flag if you are sure you know what you are doing. See ",
            )
            .append(
                TextComponent::colored("[this documentation page]", Color::Aqua)
                    .click_open_url(BUILD_FLAG_DOCS),
            )
            .append(TextComponent::of(" for more info.")),
        )
}

/// `/rg flag`'s `passthroughFlagWarning`, port of `RegionCommands.java:104-111`.
///
/// Printed for `passthrough` under the same `value != null` condition as
/// [`build_flag_warning`].
fn passthrough_flag_warning() -> TextComponent {
    TextComponent::empty()
        .append(TextComponent::colored("WARNING:", Color::Red).bold(true))
        .append(TextComponent::colored(
            " This flag is unrelated to moving through regions.",
            Color::Red,
        ))
        .append(TextComponent::of("\n"))
        .append(
            TextComponent::of("It overrides build checks. If you're unsure what this means, see ")
                .append(
                    TextComponent::colored("[this documentation page]", Color::Aqua)
                        .click_open_url(PASSTHROUGH_FLAG_DOCS),
                )
                .append(TextComponent::of(" for more info.")),
        )
}

/// The `clickEvent` target of the build warning's documentation link.
const BUILD_FLAG_DOCS: &str =
    "https://worldguard.enginehub.org/en/latest/regions/flags/#protection-related";

/// The `clickEvent` target of the passthrough warning's documentation link.
const PASSTHROUGH_FLAG_DOCS: &str =
    "https://worldguard.enginehub.org/en/latest/regions/flags/#overrides";

/// Whether `flag` gets one of the two warnings, and which.
///
/// Port of the `if`/`else if` at `RegionCommands.java:555-567`: `build`, `block-break`
/// and `block-place` get [`build_flag_warning`], `passthrough` gets
/// [`passthrough_flag_warning`], and nothing else does. Java compares flag *identity*
/// against the `Flags` constants; this compares the canonical name those constants
/// carry, which is what `foundFlag.getName()` gives for the same flag.
fn flag_warning_for(flag: &Arc<dyn wg_core::protection::flags::Flag>) -> Option<FlagWarning> {
    match flag.name() {
        "build" | "block-break" | "block-place" => Some(FlagWarning::Build),
        "passthrough" => Some(FlagWarning::Passthrough),
        _ => None,
    }
}

/// Which of the two warnings `/rg flag` prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlagWarning {
    Build,
    Passthrough,
}

impl FlagWarning {
    /// The component Java prints.
    fn message(self) -> TextComponent {
        match self {
            FlagWarning::Build => build_flag_warning(),
            FlagWarning::Passthrough => passthrough_flag_warning(),
        }
    }

    /// The URL Java prints raw to a sender who cannot click the link in it.
    ///
    /// `RegionCommands.java:557-559` and `:563-565`: only when `!sender.isPlayer()`, and
    /// only the URL, with no punctuation of its own.
    fn url(self) -> &'static str {
        match self {
            FlagWarning::Build => BUILD_FLAG_DOCS,
            FlagWarning::Passthrough => PASSTHROUGH_FLAG_DOCS,
        }
    }
}

/// The usage annotation Java's `@Command` carries for `/rg flag`
/// (`RegionCommands.java:511`).
///
/// Java contains no `Usage:` string anywhere: the command framework renders the
/// annotation itself when the argument count is wrong, which is why this is the bare
/// annotation with no prefix and no command name.
const FLAG_USAGE: &str = "<id> <flag> [-w world] [-g group] [value]";

/// `/rg flag <id> <flag> [value]`
///
/// Java's `-w`, `-g`, `-e` and helper-return `-h` switches are parsed from the raw tail.
pub struct Flag;

impl CommandHandler for Flag {
    async fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let result: Result<i32, CommandError> = async {
            crate::regions::warn_about_save_failures(&sender);
            let options = crate::flag_args::FlagArgs::parse(
                &word(&args, "arguments").unwrap_or_default(),
                false,
            )
            .map_err(|problem| CommandError::CommandFailed(legacy(&problem)))?;
            let Some(id) = options.id else {
                return fail(FLAG_USAGE);
            };
            let Some(flag_name) = options.flag else {
                return fail(FLAG_USAGE);
            };
            let (world, manager) = flag_world(&sender, options.world.as_deref())?;
            let region = existing_region(&manager, &id, true)?;

            if !crate::perms::may_set_flag(&sender, &crate::platform().server(), &region).await {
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
                return unknown_flag(&sender, &*registry, &region, &flag_name).await;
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
            let value = options.value;
            let helper_page = options.page;

            // Java's two warnings, at `RegionCommands.java:555-567`, which sit between the
            // resolution and that check — so a sender who is then refused the flag's own
            // permission has already been warned, and a *removal* (no `value`) is not warned
            // at all. Both conditions are reproduced rather than tidied up.
            if value.is_some()
                && let Some(warning) = flag_warning_for(&flag)
            {
                // `Display`, not `crate::text::to_legacy_string`: the latter emits the
                // colour and drops the decorations, and the bold on `WARNING:` is half of
                // what Java prints.
                sender.send_message(legacy(&warning.message().to_string()));
                // `if (!sender.isPlayer()) sender.printRaw(url)` — the link in the warning
                // is only clickable for a player, so a console or command block gets the URL
                // on a line of its own.
                if sender.as_player().is_none() {
                    sender.send_message(legacy(warning.url()));
                }
            }

            if !crate::perms::may_set_flag_with_value(
                &sender,
                &crate::platform().server(),
                &region,
                flag.name(),
                value.as_deref(),
            )
            .await
            {
                return fail(crate::region_ops::NO_PERMISSION);
            }

            let optional_flags = crate::platform().optional_flags();
            if let Some(reason) = optional_flags.unsupported_reason(flag.name()) {
                return fail(&format!(
                    "Flag '{}' cannot be changed. {reason}",
                    flag.name()
                ));
            }

            // Parse the group before the value, and mutate neither if either is invalid.
            if value.is_some()
                && let Some(limitation) = optional_flags.limitation(flag.name())
            {
                sender.send_message(legacy(&format!("§eWarning: {}: {limitation}", flag.name())));
            }
            let group_value = options
                .group
                .as_ref()
                .map(|group| {
                    let group_flag = flag.region_group_flag().ok_or_else(|| {
                        CommandError::CommandFailed(legacy(&format!(
                            "Region flag '{}' does not have a group flag!",
                            flag.name()
                        )))
                    })?;
                    group_flag
                        .parse_input(&FlagContext::create().input(group).build())
                        .map_err(|problem| CommandError::CommandFailed(legacy(&problem.0)))
                })
                .transpose()?;
            let value = match value {
                None => None,
                Some(text) => {
                    // LocationFlag#parseInput reads context.getPlayerSender() in *both*
                    // branches - line 50 for "here", line 57 for plain x,y,z - so a context
                    // with no sender made "/rg flag <id> teleport ..." and "... spawn ..."
                    // fail with "Not a player" for every sender, players included. Java
                    // builds the context with setSender(sender); FlagContextBuilder::sender
                    // existed here with no caller at all.
                    let platform = crate::platform();
                    let config_world = sender
                        .world()
                        .map(|world| crate::player::world_resource_name(&world))
                        .unwrap_or_else(|| world.clone());
                    let env = wg_core::protection::flags::value::FlagEnv {
                        bounded_location_flags: platform
                            .configuration()
                            .get(&config_world)
                            .bounded_location_flags,
                        allow_location_flag_outside_region: crate::perms::has_pattern_permission(
                            &sender,
                            &platform.server(),
                            "locationoverride",
                            &region,
                        )
                        .await,
                        world_max_y: Some(platform.world_max_y(&config_world)),
                    };
                    let mut builder = FlagContext::create()
                        .input(text)
                        .region(region.clone())
                        .env(env);
                    if let Some(handle) = sender.as_player() {
                        let player: Arc<dyn wg_core::local_player::LocalPlayer> =
                            Arc::new(crate::player::PumpkinPlayer::new(
                                handle,
                                Arc::clone(&crate::platform().server()),
                            ));
                        builder = builder.sender(Arc::new(
                            crate::player::PumpkinActor::from_player(player, true),
                        ));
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
                    if helper_page.is_none() {
                        sender.send_message(crate::text::to_pumpkin(&flag_set_message(
                            flag.name(),
                            region.id(),
                            flag.display_value(current),
                        )));
                    }
                }
                None if options.group.is_none() => {
                    region.set_flag(&flag, None);
                    if let Some(group) = flag.region_group_flag() {
                        region.set_flag(&group, None);
                    }
                    save_regions(&manager)?;
                    if helper_page.is_none() {
                        sender.send_message(legacy(&format!(
                            "Region flag {} removed from '{}'. (Any -g(roups) were also removed.)",
                            flag.name(),
                            region.id()
                        )));
                    }
                }
                None => {}
            }
            if let Some(value) = group_value {
                let group = flag
                    .region_group_flag()
                    .expect("group was checked before parsing");
                if group.default_value().as_ref() == Some(&value) {
                    region.set_flag(&group, None);
                    sender.send_message(legacy(&format!(
                        "Region group flag for '{}' reset to default.",
                        flag.name()
                    )));
                } else {
                    region.set_flag(&group, Some(value));
                    sender.send_message(legacy(&format!(
                        "Region group flag for '{}' set.",
                        flag.name()
                    )));
                }
                save_regions(&manager)?;
            }

            // Java's `else` branch at `:642-650`, which runs on **every** `/rg flag` that
            // got this far — a set, a removal and `-g` alike — and only `-h` skips it. It is
            // the sender's confirmation of what the region's flags now are, so it is printed
            // after the "set"/"removed" sentence rather than instead of it.
            //
            // `-h` returns to the helper page instead of printing the current flags.
            let registry = wg_core::world_guard::installed_flag_registry();
            if let (Some(page), Some(registry)) = (helper_page, registry.as_deref()) {
                send_flag_helper(&sender, &world, &region, registry, page).await?;
                return Ok(0);
            }
            let context = PrintoutContext {
                world: &world,
                registry: registry
                    .as_deref()
                    .map(|registry| registry as &dyn FlagRegistry),
                teleport_location: false,
                perms: printout_perms(&sender, &crate::platform().server(), &region).await,
            };
            sender.send_message(crate::text::to_pumpkin(&current_flags_line(
                &region, &context,
            )));
            // `checkSpawnOverlap(sender, world, existing)`, the same helper `/rg info` and
            // `/rg define` end with.
            crate::regions::check_spawn_overlap_in(&sender, &world, &region);
            Ok(0)
        }
        .await;
        flag_feedback(&sender, result)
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
async fn unknown_flag(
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
    let mut names: Vec<&str> = Vec::new();
    for flag in &all {
        if crate::perms::has_pattern_permission(
            sender,
            &server,
            &crate::perms::flag_node(flag.name()),
            region,
        )
        .await
        {
            names.push(flag.name());
        }
    }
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

/// A typed priority, refused rather than clamped when it does not fit.
///
/// The argument node is a `Long`, so the host accepts any `i64`; a region's priority is an
/// `i32`, and silently turning an out-of-range number into `i32::MAX` set a priority the
/// sender never typed. Java's `args.getInteger(1)` rejects the same input with a usage
/// error.
///
/// The refusal is a plain message rather than a [`CommandError`] so the decision can be
/// tested: building one needs a host `TextComponent`, which only exists on the server.
fn priority_of(value: i64) -> Result<i32, &'static str> {
    i32::try_from(value)
        .map_err(|_| "The priority must be a whole number between -2147483648 and 2147483647.")
}

impl CommandHandler for SetPriority {
    async fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(id) = word(&args, "id") else {
            return fail("<id> <priority>");
        };
        let priority = integer(&args, "priority")?;
        let priority = priority_of(priority)
            .map_err(|problem| CommandError::CommandFailed(legacy(problem)))?;

        let manager = manager_of(&sender)?;
        let region = existing_region(&manager, &id, false)?;
        if !crate::perms::has_pattern_permission(
            &sender,
            &crate::platform().server(),
            "setpriority",
            &region,
        )
        .await
        {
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

/// The usage annotation Java's `@Command` carries for `/rg setparent`
/// (`RegionCommands.java:743`). Bare, for the reason [`FLAG_USAGE`] gives.
const SETPARENT_USAGE: &str = "<id> [parent-id]";

/// `/rg setparent <id> [parent]`
///
/// Aliases `setparent`, `parent` and `par`. With no parent argument the region is detached
/// from its parent, which is Java's `removeParent` branch.
pub struct SetParent;

impl CommandHandler for SetParent {
    async fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(id) = word(&args, "id") else {
            return fail(SETPARENT_USAGE);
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
                if !crate::perms::may_set_parent(&sender, &server, &region, None).await {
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
                if !crate::perms::may_set_parent(&sender, &server, &region, Some(&parent_region))
                    .await
                {
                    return fail(crate::region_ops::NO_PERMISSION);
                }
                // Java has one refusal here and not three, and it is `setParent` that
                // raises it: `ProtectedRegion#setParent` throws
                // `CircularInheritanceException` for `parent == this` and for any ancestor
                // of `parent` that is `this` (`ProtectedRegion.java:203-217`), and
                // `RegionCommands.java:772-783` catches the one exception and prints the
                // one message. So the three sentences this used to pick between — one for
                // a region made its own parent, one for the indirect case caught by
                // `is_descendant`, and one for the same indirect case caught by
                // `set_parent` — are all the same sentence, and Java's is the only one.
                //
                // `is_descendant` answers Java's question first, and `set_parent` asks it
                // again, for two reasons. It is the walk that stops: `set_parent` climbs
                // `parent.parent()` with no record of where it has been, so a chain that
                // already cycles in a hand-edited `regions.yml` would never let it come
                // back — and this walk has a `seen` list. And Java's own check is the one
                // that assigns, so it has to be asked anyway; neither check alone is the
                // port of Java's line.
                if is_descendant(&manager, &parent, region.id())
                    || region.set_parent(Some(&parent_region)).is_err()
                {
                    // Java prints the message and **returns** rather than throwing, so the
                    // command succeeds. `ErrorFormat.wrap` is red and this host has no way
                    // to send a red component without the command-failure frame it wraps a
                    // `CommandFailed` in, so it goes out as `send_error` — the same choice
                    // [`unknown_flag`] makes for Java's red printouts.
                    sender.send_error(legacy(&circular_inheritance_message(
                        &region,
                        &parent_region,
                    )));
                    return Ok(0);
                }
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

/// The refusal for a parent that would close a cycle, port of
/// `RegionCommands.java:770-783`.
///
/// **One** message, naming both regions and then showing the chain the proposed parent
/// already sits in. The printout Java builds is over the *parent*
/// (`new RegionPrintoutBuilder(world.getName(), parent, ...)`), so the tree in it is the
/// parent's chain, not the child's — which is what makes it useful: it is the very chain
/// that would have closed the loop.
fn circular_inheritance_message(
    child: &Arc<ProtectedRegion>,
    parent: &Arc<ProtectedRegion>,
) -> String {
    // `ErrorFormat.wrap("Uh oh! Setting '", parent, "' to be the parent of '", child,
    // "' would cause circular inheritance.")`, whose pieces are concatenated with
    // nothing between them, then `newline()`.
    let mut out = format!(
        "Uh oh! Setting '{}' to be the parent of '{}' would cause circular inheritance.\n",
        parent.id(),
        child.id()
    );
    // `SubtleFormat.wrap("(Current inheritance on '", parent, "':")`, then `newline()`.
    out.push_str(&format!("(Current inheritance on '{}':\n", parent.id()));
    // `appendParentTree(true)`, which ends every one of its own lines with a newline, then
    // `SubtleFormat.wrap(")")`.
    out.push_str(&parent_tree(parent));
    out.push(')');
    out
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
///
/// `candidate == ancestor` is a hit, which is what makes this also answer Java's
/// `parent == this` case (`ProtectedRegion.java:207-209`) and not only the indirect one.
///
/// Java has no such walk: it asks `setParent`, which answers the same question without a
/// `seen` list and would therefore never come back from a chain that already cycles in a
/// hand-edited `regions.yml`. This walk is asked **before** `set_parent` for that reason,
/// and both produce the same one message when they disagree.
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
    async fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(id) = word(&args, "id") else {
            return fail("[-w <world>] <id>");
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
        )
        .await
        {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        // A fresh shape replaces the old geometry, including polygon points,
        // while the manager preserves metadata/parent links and reindexes it.
        let (first, second) = crate::claims::selection_bounds(&sender).await?;
        let replacement = ProtectedRegion::cuboid(region.id(), first, second)
            .map_err(|problem| CommandError::CommandFailed(legacy(&problem)))?;
        let region = manager
            .replace_geometry(replacement)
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
    async fn handle(
        &self,
        sender: CommandSender,
        _server: pumpkin_plugin_api::Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(id) = word(&args, "id") else {
            return fail("<id>");
        };
        let manager = manager_of(&sender)?;
        let region = existing_region(&manager, &id, true)?;

        // Java checks this after the lookup, so a region the sender cannot even see is
        // reported as missing rather than forbidden. The order is kept.
        let server = crate::platform().server();
        if !crate::perms::has_pattern_permission(&sender, &server, "remove", &region).await {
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
    async fn handle(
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
        if !crate::perms::has_plugin_permission(&sender, "region.save").await {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let container = WorldGuardPlatform::region_container(crate::platform().as_ref());
        let unavailable: Vec<_> = crate::platform()
            .world_names()
            .into_iter()
            .filter(|world| !container.contains_key(world))
            .collect();
        if !unavailable.is_empty() {
            sender.send_error(legacy(&format!(
                "Save refused: region data is unavailable for {}. Fix the files and reload first.",
                unavailable.join(", ")
            )));
            return Ok(1);
        }
        let failures = container.save_all_checked();
        if !failures.is_empty() {
            sender.send_error(legacy(&format!(
                "Could not save all worlds: {}",
                failures
                    .iter()
                    .map(|(world, error)| format!("{world}: {error}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            )));
            return Ok(1);
        }
        // `RegionCommands.java:963`. This tree has no `-w`, so this is Java's all-worlds
        // branch and its all-worlds sentence.
        sender.send_message(legacy("Successfully saved the region data for all worlds."));
        Ok(0)
    }
}

/// `/rg load`
///
/// Aliases `load` and `reload`. Dirty state must be saved explicitly first;
/// never save over external edits as a side effect of loading them.
pub struct Load;

impl CommandHandler for Load {
    async fn handle(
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
        if !crate::perms::has_plugin_permission(&sender, "region.load").await {
            return fail(crate::region_ops::NO_PERMISSION);
        }

        let registry = wg_core::world_guard::installed_flag_registry()
            .ok_or_else(|| CommandError::CommandFailed(legacy("WorldGuard is not loaded.")))?;
        if let Err(error) = crate::platform().reload_regions(registry) {
            sender.send_error(legacy(&error));
            return Ok(1);
        }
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
            .map(|line| line.trim_end_matches('\r'))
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

    /// The world-wide region is a fallback, not a region the player stands in.
    ///
    /// `RegionManager::query_contains` appends `__global__` to every result, so counting
    /// the raw list made one region look like several and let `/rg select` pick the global
    /// region when the player was in none.
    #[test]
    fn the_world_wide_region_is_not_a_region_you_stand_in() {
        let standing = region("spawn", 0, None);
        let global = ProtectedRegion::global(crate::regions::GLOBAL_ID).expect("a global region");
        let filtered = standing_regions(vec![standing.clone(), global]);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id(), standing.id());
        assert!(standing_regions(Vec::new()).is_empty());
    }

    /// A priority outside `i32` is refused rather than clamped.
    #[test]
    fn a_priority_that_does_not_fit_is_refused() {
        assert_eq!(priority_of(0).ok(), Some(0));
        assert_eq!(priority_of(i64::from(i32::MAX)).ok(), Some(i32::MAX));
        assert_eq!(priority_of(i64::from(i32::MIN)).ok(), Some(i32::MIN));
        assert!(priority_of(i64::from(i32::MAX) + 1).is_err());
        assert!(priority_of(i64::from(i32::MIN) - 1).is_err());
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

    /// The console's view of the printout: no permission model, and no `teleport`
    /// location.
    ///
    /// Java's `RegionPrintoutBuilder` builds `perms` only for a player
    /// (`RegionPrintoutBuilder.java:76`), so the console and a command block get none of
    /// the interactive suffixes and get the "last seen names" note at the end instead.
    /// This is what every test below that does not say otherwise renders.
    fn console(registry: &SimpleFlagRegistry) -> PrintoutContext<'_> {
        PrintoutContext {
            world: "world",
            registry: Some(registry),
            teleport_location: false,
            perms: None,
        }
    }

    /// A player's view of the printout, with every affordance the sender holds.
    fn player(registry: &SimpleFlagRegistry) -> PrintoutContext<'_> {
        PrintoutContext {
            world: "world",
            registry: Some(registry),
            teleport_location: true,
            perms: Some(PrintoutPerms {
                may_set_flag: true,
                may_add_owners: true,
                may_remove_owners: true,
                may_add_members: true,
                may_remove_members: true,
                may_teleport_to: true,
                may_teleport_to_center: true,
            }),
        }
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
            region_printout(&region("spawn", 0, None), &console(&registry())).plain(),
            concat!(
                "----------------- Region Info -----------------\n",
                "Region: spawn (type=cuboid, priority=0)\n",
                "Flags: (none)\n",
                "Owners: (none)\n",
                "Members: (none)\n",
                "Bounds: (0, 0, 0) -> (1, 1, 1)\n",
                "Any names suffixed by * are 'last seen names' and may not be up to date.",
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
            region_printout(&child, &console(&registry())).plain(),
            concat!(
                "----------------- Region Info -----------------\n",
                "Region: child (type=cuboid, priority=1)\n",
                "Flags: block-break: DENY, pvp: ALLOW\n",
                "root (parent, priority=5)\n",
                " \u{2937}child\n",
                "Owners: name:notch\n",
                "Members: (none)\n",
                "Bounds: (0, 0, 0) -> (1, 1, 1)\n",
                "Any names suffixed by * are 'last seen names' and may not be up to date.",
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
            region_printout(&spawn, &console(&registry)).plain(),
            concat!(
                "----------------- Region Info -----------------\n",
                "Region: spawn (type=cuboid, priority=0)\n",
                "Flags: someplugin-flag-group: OWNERS, spawn -g MEMBERS: world, 0, 64, 0\n",
                "Owners: (none)\n",
                "Members: (none)\n",
                "Bounds: (0, 0, 0) -> (1, 1, 1)\n",
                "Any names suffixed by * are 'last seen names' and may not be up to date.",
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
            region_printout(&global, &console(&registry())).plain(),
            concat!(
                "----------------- Region Info -----------------\n",
                "Region: __global__ (type=global, priority=0)\n",
                "Flags: (none)\n",
                "Owners: (none)\n",
                "Members: (none)\n",
                "Bounds: (0, 0, 0) -> (0, 0, 0)\n",
                "Any names suffixed by * are 'last seen names' and may not be up to date.",
            )
        );
    }

    /// A player who may do everything gets all four suffixes, on the rows Java puts
    /// them on.
    ///
    /// `RegionPrintoutBuilder` appends `[Flags]` to the flag list (`:180-185`), `[Add]`,
    /// `[Rem]` and `[Clr]` to the two domain rows (`:288-303`) and `[Teleport]` to the
    /// bounds row (`:321-336`). Each is one space and the bracketed word; the trailing
    /// newline on the last row is `appendBounds`'s own.
    #[test]
    fn a_player_who_may_do_everything_gets_all_four_suffixes() {
        let spawn = region("spawn", 0, None);
        spawn.update_owners(|owners| {
            owners.add_player_name("notch");
        });
        spawn.update_members(|members| {
            members.add_player_name("alex");
        });

        assert_eq!(
            region_printout(&spawn, &player(&registry())).plain(),
            concat!(
                "----------------- Region Info -----------------\n",
                "Region: spawn (type=cuboid, priority=0)\n",
                "Flags: (none) [Flags]\n",
                "Owners: name:notch [Add] [Rem] [Clr]\n",
                "Members: name:alex [Add] [Rem] [Clr]\n",
                "Bounds: (0, 0, 0) -> (1, 1, 1) [Teleport]\n",
            )
        );
    }

    /// `[Rem]` and `[Clr]` need something to remove and `[Add]` does not.
    ///
    /// Java's `removeCommand != null && domain.size() > 0` (`:297`) is the half of the
    /// condition that is easy to drop: an empty domain still offers `[Add]` — adding to
    /// an empty domain is the case it is for — but not `[Rem]` or `[Clr]`.
    #[test]
    fn an_empty_domain_still_offers_add() {
        let spawn = region("spawn", 0, None);
        spawn.update_owners(|owners| {
            owners.add_player_name("notch");
        });

        let registry = registry();
        let context = player(&registry);
        let owners = |domain: &DefaultDomain| {
            domain_row(
                "Owners",
                domain,
                Some("addowner"),
                Some("removeowner"),
                &context,
                spawn.id(),
            )
            .plain()
        };
        assert_eq!(
            owners(&DefaultDomain::new()),
            "Owners: (none) [Add]\n",
            "`[Rem]` and `[Clr]` are gated on `domain.size() > 0` (`RegionPrintoutBuilder.java:297`)"
        );
        assert_eq!(
            owners(&spawn.owners()),
            "Owners: name:notch [Add] [Rem] [Clr]\n"
        );
    }

    /// `[Center Teleport]` is the `else` of `[Teleport]`, and needs a physical area.
    ///
    /// Java's condition is `teleFlag != null && perms != null && mayTeleportTo(region)`
    /// and, failing that, `perms != null && mayTeleportToCenter(region) &&
    /// region.isPhysicalArea()` (`:321-336`) — so a region that has a `teleport`
    /// location the sender may use never also offers the centre, and a global region
    /// never offers either.
    #[test]
    fn the_centre_suffix_only_appears_when_teleport_does_not() {
        let spawn = region("spawn", 0, None);
        let registry = registry();
        let centre_only = PrintoutContext {
            world: "world",
            registry: Some(&registry),
            teleport_location: false,
            perms: Some(PrintoutPerms {
                may_teleport_to: true,
                may_teleport_to_center: true,
                ..PrintoutPerms::default()
            }),
        };
        assert_eq!(
            teleport_suffix(&spawn, &centre_only).unwrap().text(),
            " [Center Teleport]"
        );

        let teleport = PrintoutContext {
            teleport_location: true,
            ..centre_only
        };
        assert_eq!(
            teleport_suffix(&spawn, &teleport).unwrap().text(),
            " [Teleport]",
            "a region with a usable `teleport` location never also offers the centre"
        );
        assert!(teleport_suffix(&spawn, &console(&registry)).is_none());
        assert!(
            teleport_suffix(
                &ProtectedRegion::global(crate::regions::GLOBAL_ID).expect("a global region"),
                &centre_only
            )
            .is_none(),
            "a global region is not a physical area (`RegionPrintoutBuilder.java:334`)"
        );
    }

    #[test]
    fn region_info_buttons_carry_world_qualified_click_actions() {
        use wg_core::text::ClickEvent;

        let registry = registry();
        let context = PrintoutContext {
            world: "world_nether",
            teleport_location: false,
            ..player(&registry)
        };
        let region = region("-market", 0, None);
        region.update_owners(|owners| owners.add_player_name("alex"));
        let info = region_printout(&region, &context);
        let mut clicks = Vec::new();
        for part in info.walk() {
            if let Some(click) = part.click_event() {
                assert!(part.hover_event().is_some());
                clicks.push((part.text().trim(), click.clone()));
            }
        }
        assert_eq!(
            clicks,
            [
                (
                    "[Flags]",
                    ClickEvent::RunCommand("/rg flags -w \"world_nether\" \"-market\"".into())
                ),
                (
                    "[Add]",
                    ClickEvent::SuggestCommand(
                        "/rg addowner -w \"world_nether\" \"-market\" ".into()
                    )
                ),
                (
                    "[Rem]",
                    ClickEvent::SuggestCommand(
                        "/rg removeowner -w \"world_nether\" \"-market\" ".into()
                    )
                ),
                (
                    "[Clr]",
                    ClickEvent::SuggestCommand(
                        "/rg removeowner -a -w \"world_nether\" \"-market\"".into()
                    )
                ),
                (
                    "[Add]",
                    ClickEvent::SuggestCommand(
                        "/rg addmember -w \"world_nether\" \"-market\" ".into()
                    )
                ),
                (
                    "[Center Teleport]",
                    ClickEvent::RunCommand("/rg tp -c -w \"world_nether\" \"-market\"".into())
                ),
            ]
        );
        assert!(
            region_printout(&region, &console(&registry))
                .walk()
                .iter()
                .all(|part| part.click_event().is_none())
        );
    }

    #[test]
    fn legacy_flag_colours_are_confined_to_the_value_component() {
        let registry = registry();
        let region = region("spawn", 0, None);
        let greeting = "§6Copper Garden\n§eWelcome to the protected plaza";
        region.set_flags_by_name(BTreeMap::from([
            (
                "greeting-title".to_string(),
                FlagValue::String(greeting.to_string()),
            ),
            ("pvp".to_string(), FlagValue::State(State::Allow)),
        ]));

        let context = player(&registry);
        for (use_colors, label_color, value_color, button_color) in [
            (true, Color::Gold, Color::Yellow, Color::Green),
            (false, Color::White, Color::White, Color::Gray),
        ] {
            let list = flags_list(&region, &context, use_colors);
            let spans: Vec<_> = list
                .children()
                .iter()
                .map(|part| (part.text(), part.colour()))
                .collect();
            assert_eq!(
                spans,
                [
                    ("greeting-title: ", Some(label_color)),
                    (greeting, Some(value_color)),
                    (", ", None),
                    ("pvp: ", Some(label_color)),
                    ("ALLOW", Some(value_color)),
                    (" [Flags]", Some(button_color)),
                ]
            );
            assert!(list.children().last().unwrap().click_event().is_some());
        }

        let message = flag_set_message("greeting-title", region.id(), greeting.to_string());
        assert_eq!(message.children()[0].text(), greeting);
        assert_eq!(message.children()[1].text(), "'.");
        assert_eq!(message.children()[1].colour(), None);
    }

    /// `/rg flag`'s closing block, which is one line and has no box.
    ///
    /// `RegionCommands.java:643-650` builds a printout over the region and calls
    /// `send`, which is `toComponent()` — not `call()` — so there is no centred title
    /// and no "last seen names" note (`RegionPrintoutBuilder.java:376-390`). The
    /// bracketed `[Flags]` is on the list here for the same reason it is on `/rg info`'s:
    /// it is `appendFlagsList` that appends it, and `/rg flag` calls that too.
    #[test]
    fn setting_a_flag_ends_with_the_current_flags_on_one_unboxed_line() {
        let registry = registry();
        let spawn = region("spawn", 0, None);
        spawn.set_flags_by_name(BTreeMap::from([(
            "pvp".to_string(),
            FlagValue::State(State::Allow),
        )]));

        assert_eq!(
            current_flags_line(&spawn, &console(&registry)).plain(),
            "(Current flags: pvp: ALLOW)"
        );
        assert_eq!(
            current_flags_line(&spawn, &player(&registry)).plain(),
            "(Current flags: pvp: ALLOW [Flags])"
        );
        assert_eq!(
            current_flags_line(&region("empty", 0, None), &console(&registry)).plain(),
            "(Current flags: (none))"
        );
    }

    /// Java's two `/rg flag` warnings, word for word.
    ///
    /// `RegionCommands.java:113-125` and `:104-111`. `WARNING:` is bold red, the
    /// sentence after it is red because it goes through `ErrorFormat.wrap`, the
    /// documentation link is aqua, and each warning has a newline inside it — the build
    /// one has two.
    #[test]
    fn the_build_and_passthrough_warnings_are_javas_text() {
        assert_eq!(
            build_flag_warning().plain(),
            concat!(
                "WARNING: Setting this flag is not required for protection.\n",
                "Setting this flag will completely override default protection, and apply to ",
                "members, non-members, pistons, sand physics, and everything else that can ",
                "modify blocks.\n",
                "Only set this flag if you are sure you know what you are doing. See ",
                "[this documentation page] for more info."
            )
        );
        assert_eq!(
            passthrough_flag_warning().plain(),
            concat!(
                "WARNING: This flag is unrelated to moving through regions.\n",
                "It overrides build checks. If you're unsure what this means, see ",
                "[this documentation page] for more info."
            )
        );

        // The prefix is bold red, and the sentence after it is red — that is
        // `ErrorFormat.wrap` and nothing else would produce it.
        let warning = build_flag_warning();
        let prefix = &warning.children()[0];
        assert_eq!(prefix.colour(), Some(Color::Red));
        assert_eq!(prefix.plain(), "WARNING:");
        assert!(
            build_flag_warning()
                .to_string()
                .starts_with("\u{a7}c\u{a7}lWARNING:"),
            "the `WARNING:` prefix must be bold red"
        );
        // ... and the sentence after it is red on its own component, which is
        // `ErrorFormat.wrap` and nothing else would produce.
        assert_eq!(
            build_flag_warning().children()[1].colour(),
            Some(Color::Red)
        );
        assert_eq!(
            passthrough_flag_warning().children()[1].colour(),
            Some(Color::Red)
        );
    }

    /// Which flags get a warning, which is Java's `if`/`else if` and nothing wider.
    ///
    /// `build`, `block-break` and `block-place` get the build warning, `passthrough`
    /// gets the passthrough one, and nothing else does — `pvp` and `teleport` do not,
    /// even though they are flags like any other (`RegionCommands.java:555-567`).
    #[test]
    fn only_the_four_danger_zone_flags_warn() {
        let registry = registry();
        let warning_for = |name: &str| {
            registry
                .get(name)
                .map(|flag| flag_warning_for(&flag))
                .expect("a built-in flag")
        };

        for name in ["build", "block-break", "block-place"] {
            assert_eq!(warning_for(name), Some(FlagWarning::Build), "{name}");
        }
        assert_eq!(warning_for("passthrough"), Some(FlagWarning::Passthrough));
        for name in ["pvp", "teleport", "entry", "exit", "use"] {
            assert_eq!(warning_for(name), None, "{name} must not warn");
        }

        assert_eq!(FlagWarning::Build.url(), BUILD_FLAG_DOCS);
        assert_eq!(FlagWarning::Passthrough.url(), PASSTHROUGH_FLAG_DOCS);
    }

    /// `/rg setparent`'s refusal, which is one message naming both regions.
    ///
    /// `RegionCommands.java:770-783`. The tree in it is the **parent's** chain, because
    /// Java's printout is built over the parent — which is the point: it is the chain
    /// that would have closed the loop.
    #[test]
    fn the_setparent_cycle_message_names_both_regions_and_the_parents_chain() {
        let root = region("root", 5, None);
        let child = region("child", 1, Some(&root));

        // `child`'s parent is `root`, so `root -> child` would close `root -> child ->
        // root`. Java refuses with the parent named first.
        assert_eq!(
            circular_inheritance_message(&root, &child),
            concat!(
                "Uh oh! Setting 'child' to be the parent of 'root' would cause circular inheritance.\n",
                "(Current inheritance on 'child':\n",
                "root (parent, priority=5)\n",
                " \u{2937}child\n",
                ")",
            )
        );
    }

    /// A region made its own parent gets the same one message, and the tree is then
    /// whatever the region's own chain is.
    ///
    /// Java's printout is over `parent`, which here is the region itself, so
    /// `appendParentTree` renders that region's chain — empty when it has no parent,
    /// because Java returns before appending anything at all in that case
    /// (`RegionPrintoutBuilder.java:201-203`).
    #[test]
    fn a_region_made_its_own_parent_gets_the_same_one_message() {
        let orphan = region("spawn", 0, None);
        assert_eq!(
            circular_inheritance_message(&orphan, &orphan),
            concat!(
                "Uh oh! Setting 'spawn' to be the parent of 'spawn' would cause circular inheritance.\n",
                "(Current inheritance on 'spawn':\n",
                ")",
            )
        );
    }

    /// Java never writes a `Usage:` line.
    ///
    /// The command framework renders the `@Command` annotation's own `usage` when the
    /// argument count is wrong, so the strings Java carries
    /// (`RegionCommands.java:511`, `:743` and `MemberCommands.java:49`, `:81`) are bare
    /// annotations with no prefix and no command name. The four member commands already
    /// used this form; `/rg flag` and `/rg setparent` carried
    /// `"Usage: /rg flag <id> <flag> [value]"` and `"Usage: /rg setparent <id> [parent]"`.
    #[test]
    fn the_usage_strings_are_javas_bare_annotations() {
        assert_eq!(FLAG_USAGE, "<id> <flag> [-w world] [-g group] [value]");
        assert_eq!(SETPARENT_USAGE, "<id> [parent-id]");

        for usage in [FLAG_USAGE, SETPARENT_USAGE] {
            assert!(
                !usage.contains("Usage:") && !usage.contains("/rg"),
                "{usage:?} must be the annotation itself"
            );
        }

        // The handlers print the constant rather than a literal, so a second spelling
        // cannot creep back in beside it.
        for (handler, constant) in [
            (flag_handler(), "FLAG_USAGE"),
            (
                handler_body("impl CommandHandler for SetParent {"),
                "SETPARENT_USAGE",
            ),
        ] {
            assert!(
                handler.contains(&format!("fail({constant})")),
                "the handler must print {constant}:\n{handler}"
            );
        }
    }

    /// `/rg flag` ends with the flag list and the spawn-overlap warning, on every run.
    ///
    /// Java's `else` branch at `RegionCommands.java:642-650` is reached after the set,
    /// after the removal and after `-g` alike; only `-h` skips it, and `-h` is not
    /// expressible in this tree. A `CommandSender` is a host handle with no constructor
    /// off the server, so the handler cannot be run from a test and the shape of the
    /// call is asserted instead — which is what the other handler tests here do.
    #[test]
    fn the_flag_command_ends_with_the_flag_list_and_the_spawn_warning() {
        let handler = flag_handler();

        assert!(
            handler.contains("current_flags_line("),
            "/rg flag must print `(Current flags: ...)` after the set/removed sentence:\n{}",
            handler
        );
        assert!(
            handler.contains("check_spawn_overlap_in("),
            "/rg flag must finish with `checkSpawnOverlap`, the way /rg info does:\n{}",
            handler
        );
        // The list is a confirmation of what the region now holds, so it comes after
        // the write rather than instead of it.
        let written = handler
            .find("region.set_flag(")
            .expect("/rg flag never writes the flag");
        let listed = handler
            .find("current_flags_line(")
            .expect("/rg flag never lists the flags");
        assert!(written < listed, "the list is a confirmation:\n{handler}");
    }

    /// The warnings come before the value is parsed and before the flag's own
    /// permission is asked, because that is where Java puts them.
    ///
    /// `RegionCommands.java:553-572`: resolve the flag, warn if a value was given, *then*
    /// ask `maySetFlag(existing, foundFlag, value)`. So a sender who is refused the flag's
    /// own permission has already seen the warning, and a removal — `value == null` — is
    /// not warned at all.
    #[test]
    fn the_flag_command_warns_only_for_a_value_and_before_the_permission_check() {
        let handler = flag_handler();

        let resolved = handler
            .find("let Some(flag) = registry.get(")
            .expect("/rg flag does not resolve the flag name");
        let gated = handler
            .find("if value.is_some()")
            .expect("the warning is not gated on a value having been supplied");
        let warned = handler
            .find("flag_warning_for(")
            .expect("/rg flag never warns");
        let asked = handler
            .find("may_set_flag_with_value(")
            .expect("the value-specific check is missing");
        assert!(
            resolved < gated && gated < warned && warned < asked,
            "the warning belongs between the resolution and the check, gated on a \
             value having been supplied:\n{handler}"
        );
    }

    /// Java's `/rg flags` never short-circuits a region with no flags.
    ///
    /// `FlagHelperBox` has one line per *registered* flag, so an empty region is never
    /// an empty page; the page footer only appears when there is more than one page
    /// (`PaginationBox.java:79-93`). The `"Region '<id>' has no flags set."` this used
    /// to answer has no counterpart in Java anywhere. A `CommandSender` cannot be built
    /// off the server, so the handler's shape is what is asserted.
    #[test]
    fn the_flags_command_never_says_a_region_has_no_flags() {
        let handler = handler_body("impl CommandHandler for Flags {");

        assert!(
            !handler.contains("has no flags set"),
            "/rg flags must not invent a sentence Java does not have:\n{handler}"
        );
        assert!(
            !handler.contains("if flags.is_empty()"),
            "Java lists every registered flag, so there is no empty case to short-circuit:\n{handler}"
        );
        assert!(
            handler.contains("send_flag_helper("),
            "/rg flags must print Java's title:\n{handler}"
        );
    }
}
