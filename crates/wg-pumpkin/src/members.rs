//! The `/rg` member and owner subcommands.
//!
//! Ports of `com.sk89q.worldguard.commands.region.MemberCommands` in WorldGuard 7.0.20:
//! `addmember`, `addowner`, `removemember` and `removeowner`.
//!
//! Java's switches are `-w` and `-n`, plus `-a` for removal. The greedy
//! argument is parsed before any lookup or mutation.

use std::sync::Arc;

use pumpkin_plugin_api::Server;
use pumpkin_plugin_api::command::{CommandError, CommandSender, ConsumedArgs};
use pumpkin_plugin_api::commands::CommandHandler;
use uuid::Uuid;
use wg_core::domains::DefaultDomain;
use wg_core::protection::managers::RegionManager;
use wg_core::protection::regions::ProtectedRegion;

use crate::player::{PumpkinPlayer, legacy};
use crate::region_ops::{existing_region, flag_world, save_regions, word};
use crate::regions::fail;

#[derive(Debug, PartialEq, Eq)]
struct MemberArgs {
    world: Option<String>,
    id: String,
    names: Vec<String>,
    name_only: bool,
    all: bool,
}

/// Split quoted arguments without treating an unclosed quote as a player name.
fn tokenize(input: &str) -> Result<Vec<(String, bool)>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut quoted = false;
    let mut started = false;
    for ch in input.chars() {
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
            } else {
                word.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            quoted |= !started;
            started = true;
        } else if ch.is_whitespace() {
            if started {
                words.push((std::mem::take(&mut word), quoted));
                quoted = false;
                started = false;
            }
        } else {
            word.push(ch);
            started = true;
        }
    }
    if quote.is_some() {
        return Err("Unclosed quote in command arguments.".into());
    }
    if started {
        words.push((word, quoted));
    }
    Ok(words)
}

impl MemberArgs {
    fn parse(input: &str, owners: bool, add: bool) -> Result<Self, String> {
        let words = tokenize(input)?;
        let mut world = None;
        let mut name_only = false;
        let mut all = false;
        let mut positional = Vec::new();
        let mut index = 0;
        while index < words.len() {
            let (word, quoted) = &words[index];
            index += 1;
            if !quoted && word.starts_with('-') && word.len() > 1 {
                for flag in word[1..].chars() {
                    match flag {
                        'n' => name_only = true,
                        'a' if !add => all = true,
                        'w' => {
                            if world.is_some() {
                                return Err("Value flag 'w' already given".into());
                            }
                            let value = words
                                .get(index)
                                .map(|(value, _)| value)
                                .filter(|s| !s.is_empty() && !s.starts_with('-'))
                                .ok_or("No value specified for the '-w' flag.")?;
                            world = Some(value.clone());
                            index += 1;
                        }
                        _ => return Err(format!("Unknown flag: {flag}")),
                    }
                }
            } else if word.is_empty() {
                return Err("Empty command argument.".into());
            } else {
                positional.push(word.clone());
            }
        }
        if positional.is_empty() {
            return Err(usage(owners, add).into());
        }
        let id = positional.remove(0);
        if positional.is_empty() && !all {
            return Err(missing_names_message(owners, add).into());
        }
        Ok(Self {
            world,
            id,
            names: positional,
            name_only,
            all,
        })
    }
}

/// Resolve the entire input before mutating a region. Groups cannot be checked
/// by the pinned host, so group locators are refused rather than stored.
fn resolve_domain(
    names: &[String],
    name_only: bool,
    add: bool,
    lookup: impl Fn(&str) -> Option<Uuid>,
) -> Result<DefaultDomain, String> {
    let mut domain = DefaultDomain::new();
    for name in names {
        if name
            .get(..2)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("g:"))
        {
            return Err("Permission groups are not supported by this server.".into());
        }
        let uuid_input = name.strip_prefix("uuid:").unwrap_or(name);
        if let Ok(uuid) = Uuid::parse_str(uuid_input) {
            domain.add_player_uuid(uuid);
        } else if name.starts_with("uuid:") {
            return Err(format!("Invalid UUID: {name}"));
        } else if name_only {
            domain.add_player_name(name);
        } else if let Some(uuid) = lookup(name) {
            domain.add_player_uuid(uuid);
            if !add {
                domain.add_player_name(name);
            }
        } else {
            return Err(format!(
                "Unable to resolve player '{name}'. Only online profiles are available; use -n for a name-only entry or specify a UUID."
            ));
        }
    }
    Ok(domain)
}

fn update_domain(domain: &mut DefaultDomain, wanted: &DefaultDomain, add: bool, all: bool) {
    if all {
        domain.clear();
    } else if add {
        domain.add_all(wanted);
    } else {
        domain.remove_all(wanted);
    }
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
async fn apply(
    sender: &CommandSender,
    server: &Arc<Server>,
    args: &ConsumedArgs,
    owners: bool,
    add: bool,
) -> Result<i32, CommandError> {
    let parsed = MemberArgs::parse(&word(args, "arguments").unwrap_or_default(), owners, add)
        .map_err(|error| CommandError::CommandFailed(legacy(&error)))?;
    let (_, manager) = flag_world(sender, parsed.world.as_deref())?;
    // Java passes `true` in all four commands (`MemberCommands.java:59`, `:93`, `:158`,
    // `:201`), so `__global__` is a legal id here and `/rg addmember __global__ alice`
    // edits the world-wide region. Passing `false` made `checkRegionId` refuse it with
    // "Sorry, you can't use __global__ here." before anything else happened.
    let region = existing_region(&manager, &parsed.id, true)?;

    // Java's four branches use four different pattern permissions, and the verb differs from
    // the command name for the remove pair: `removeowner`, not `remove`.
    let perm = match (add, owners) {
        (true, true) => "addowner",
        (true, false) => "addmember",
        (false, true) => "removeowner",
        (false, false) => "removemember",
    };
    if !crate::perms::has_pattern_permission(sender, server, perm, &region).await {
        return fail(crate::region_ops::NO_PERMISSION);
    }

    let wanted = if parsed.all {
        DefaultDomain::new()
    } else {
        resolve_domain(&parsed.names, parsed.name_only, add, |name| {
            server.get_player_by_name(name).and_then(|player| {
                Uuid::parse_str(&pumpkin_plugin_api::uuid::to_string(player.get_id())).ok()
            })
        })
        .map_err(|error| CommandError::CommandFailed(legacy(&error)))?
    };

    if owners && add {
        check_owner_limit(sender, server, &manager, &wanted).await?;
        if !has_owner_in_chain(&region)
            && !crate::perms::has_plugin_permission(
                sender,
                &format!("region.addowner.unclaimed.{}", region.id().to_lowercase()),
            )
            .await
        {
            return fail(crate::region_ops::NO_PERMISSION);
        }
    }

    let update = |domain: &mut DefaultDomain| update_domain(domain, &wanted, add, parsed.all);
    if owners {
        region.update_owners(update);
    } else {
        region.update_members(update);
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

fn has_owner_in_chain(region: &Arc<ProtectedRegion>) -> bool {
    let mut current = Some(region.clone());
    while let Some(region) = current {
        if !region.owners().is_empty() {
            return true;
        }
        current = region.parent();
    }
    false
}

/// Port of the region-count half of `MemberCommands#checkedAddOwners`.
///
/// Java's four conditions are conjunctive (`MemberCommands.java:119-127`): the sender is a
/// player, the owner set they are adding contains *them*, they lack
/// `worldguard.region.unlimited`, and the world's `max-region-count` is not negative while
/// the sender already holds at least that many regions. Failing all four is
/// `You already own the maximum allowed amount of regions.`
async fn check_owner_limit(
    sender: &CommandSender,
    server: &Arc<Server>,
    manager: &RegionManager,
    wanted: &DefaultDomain,
) -> Result<(), CommandError> {
    // `sender instanceof LocalPlayer`.
    let Some(handle) = sender.as_player() else {
        return Ok(());
    };
    let player = PumpkinPlayer::new(handle, Arc::clone(server));

    if !wanted.contains(&player) {
        return Ok(());
    }

    if crate::perms::has_plugin_permission(sender, "region.unlimited").await {
        return Ok(());
    }

    // Pumpkin has no permission groups, so this is always the plain default. It is read
    // through the same call Java makes so that groups, if they are ever added, do not have
    // to come back and change this.
    let limit = crate::platform()
        .configuration()
        .get(manager.name())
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
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let server = Arc::new(server);
        apply(&sender, &server, &args, false, true).await
    }
}

/// `/rg addowner <id> <name>...`
///
/// Aliases `addowner` and `ao`.
pub struct AddOwner;

impl CommandHandler for AddOwner {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let server = Arc::new(server);
        apply(&sender, &server, &args, true, true).await
    }
}

/// `/rg removemember <id> <name>...`
///
/// Aliases `removemember`, `remmember`, `removemem`, `remmem` and `rm`.
pub struct RemoveMember;

impl CommandHandler for RemoveMember {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let server = Arc::new(server);
        apply(&sender, &server, &args, false, false).await
    }
}

/// `/rg removeowner <id> <name>...`
///
/// Aliases `removeowner`, `remowner` and `ro`.
pub struct RemoveOwner;

impl CommandHandler for RemoveOwner {
    async fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let server = Arc::new(server);
        apply(&sender, &server, &args, true, false).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quoted_region_id_starting_with_a_dash_is_not_a_switch() {
        let args = MemberArgs::parse("-w \"world\" \"-market\" Alex", false, true).unwrap();
        assert_eq!(args.world.as_deref(), Some("world"));
        assert_eq!(args.id, "-market");
        assert_eq!(args.names, ["Alex"]);
    }

    #[test]
    fn switches_work_before_between_and_after_positionals() {
        assert_eq!(
            MemberArgs::parse("-w 'other world' spawn Alice -n Bob", false, true).unwrap(),
            MemberArgs {
                world: Some("other world".into()),
                id: "spawn".into(),
                names: vec!["Alice".into(), "Bob".into()],
                name_only: true,
                all: false,
            }
        );
        let parsed = MemberArgs::parse("-anw nether spawn", true, false).unwrap();
        assert_eq!(parsed.world.as_deref(), Some("nether"));
        assert_eq!(parsed.id, "spawn");
        assert!(parsed.all && parsed.name_only);
        assert!(parsed.names.is_empty());
        assert!(MemberArgs::parse("spawn -a", false, true).is_err());
    }

    #[test]
    fn malformed_switches_and_quotes_fail_before_execution() {
        for input in [
            "-w",
            "-w -n spawn alice",
            "-w a -w b spawn alice",
            "spawn -g alice",
            "'broken",
        ] {
            assert!(MemberArgs::parse(input, false, true).is_err(), "{input}");
        }
        assert!(MemberArgs::parse("spawn", false, false).is_err());
        assert!(MemberArgs::parse("-a", false, false).is_err());
        assert!(
            MemberArgs::parse("spawn -a ignored", false, false)
                .unwrap()
                .all
        );
    }

    #[test]
    fn resolution_preserves_uuid_and_name_only_policy() {
        let id = Uuid::parse_str("12345678-1234-1234-1234-123456789abc").unwrap();
        let lookup = |name: &str| (name == "Alice").then_some(id);
        let names = vec!["Alice".to_string()];
        let added = resolve_domain(&names, false, true, lookup).unwrap();
        assert!(added.contains_uuid(id));
        assert!(!added.contains_name("Alice"));
        let removed = resolve_domain(&names, false, false, lookup).unwrap();
        assert!(removed.contains_uuid(id));
        assert!(removed.contains_name("Alice"));
        let named =
            resolve_domain(&names, true, true, |_| panic!("-n must not look up names")).unwrap();
        assert!(named.contains_name("Alice"));
        assert!(!named.contains_uuid(id));
        let explicit = resolve_domain(&[format!("uuid:{id}")], true, true, |_| None).unwrap();
        assert!(explicit.contains_uuid(id));
        assert!(resolve_domain(&["Alice".into(), "offline".into()], false, true, lookup).is_err());
        assert!(resolve_domain(&["g:admins".into()], true, true, |_| None).is_err());
        assert!(resolve_domain(&["uuid:invalid".into()], true, true, |_| None).is_err());
    }

    #[test]
    fn removing_resolved_and_all_entries_uses_the_expected_domain() {
        let id = Uuid::parse_str("12345678-1234-1234-1234-123456789abc").unwrap();
        let mut stored = DefaultDomain::new();
        stored.add_player_uuid(id);
        stored.add_player_name("Alice");
        stored.add_player_name("Bob");
        let remove = resolve_domain(&["Alice".into()], false, false, |_| Some(id)).unwrap();
        update_domain(&mut stored, &remove, false, false);
        assert!(!stored.contains_uuid(id));
        assert!(!stored.contains_name("Alice"));
        assert!(stored.contains_name("Bob"));
        update_domain(&mut stored, &DefaultDomain::new(), false, true);
        assert!(stored.is_empty());
    }

    #[test]
    fn unclaimed_owner_check_includes_ancestors() {
        let child = ProtectedRegion::global("child").unwrap();
        let parent = ProtectedRegion::global("parent").unwrap();
        child.set_parent(Some(&parent)).unwrap();
        assert!(!has_owner_in_chain(&child));
        parent.update_owners(|owners| owners.add_player_name("Alice"));
        assert!(has_owner_in_chain(&child));
        parent.update_owners(DefaultDomain::clear);
        child.update_owners(|owners| owners.add_player_name("Bob"));
        assert!(has_owner_in_chain(&child));
    }
}
