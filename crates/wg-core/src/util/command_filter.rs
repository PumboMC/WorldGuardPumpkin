//! Port of `com.sk89q.worldguard.util.command.CommandFilter`.
//!
//! Backs the `allowed-cmds` and `blocked-cmds` flags. Note the deliberate
//! inversion relative to most of WorldGuard: **`permitted` always overrides
//! `denied`**.

/// Checks whether a command is permitted, with sub-command support.
///
/// * `denied` and `permitted` both `None` — everything permitted.
/// * `permitted` `None` — everything except `denied`.
/// * `denied` `None` — only `permitted`.
/// * Both `Some` — only `permitted`; the denied list is not consulted.
///
/// Comparison is case-insensitive and a rule matches when the used command's
/// words start with the rule's words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandFilter {
    permitted: Option<Vec<String>>,
    denied: Option<Vec<String>>,
}

impl CommandFilter {
    pub fn new(permitted: Option<Vec<String>>, denied: Option<Vec<String>>) -> Self {
        Self { permitted, denied }
    }

    pub fn builder() -> CommandFilterBuilder {
        CommandFilterBuilder::default()
    }

    /// Whether `command` is permitted.
    pub fn test(&self, command: &str) -> bool {
        let command = normalize_command(command);
        let used: Vec<&str> = command.split_whitespace().collect();

        // `result` mirrors the Java local: empty means "allowed".
        let mut result = String::new();

        if let Some(denied) = &self.denied {
            'denied: for denied_command in denied {
                let denied_parts: Vec<&str> = denied_command.split_whitespace().collect();
                for i in 0..denied_parts.len().min(used.len()) {
                    if denied_parts[i].eq_ignore_ascii_case(used[i]) {
                        if i + 1 == denied_parts.len() {
                            // The whole rule matched: block the entire command.
                            result.clone_from(denied_command);
                            break 'denied;
                        } else if i + 1 == used.len() {
                            // The rule is more specific than what was used.
                            continue 'denied;
                        }
                    } else {
                        continue 'denied;
                    }
                }
            }
        }

        if let Some(permitted) = &self.permitted {
            'permitted: for permitted_command in permitted {
                let permitted_parts: Vec<&str> = permitted_command.split_whitespace().collect();
                for i in 0..permitted_parts.len().min(used.len()) {
                    if permitted_parts[i].eq_ignore_ascii_case(used[i]) {
                        if i + 1 == permitted_parts.len() {
                            // Definitively permitted.
                            result.clear();
                            break 'permitted;
                        } else if i + 1 == used.len() {
                            // The rule is more specific than what was used.
                            result.clone_from(&command);
                            continue 'permitted;
                        }
                    } else {
                        result.clone_from(&command);
                        continue 'permitted;
                    }
                }
            }
        }

        result.is_empty()
    }
}

/// Lowercase the command and strip a leading namespace, mirroring
/// `command.toLowerCase().replaceAll("^/([^ :]*:)?", "/")`.
fn normalize_command(command: &str) -> String {
    let lower = command.to_lowercase();
    let Some(rest) = lower.strip_prefix('/') else {
        return lower;
    };

    // `[^ :]*:` -- a namespace may not contain a space or a colon.
    let namespace_end = rest
        .char_indices()
        .find(|(_, c)| *c == ' ' || *c == ':')
        .map(|(i, c)| if c == ':' { Some(i) } else { None })
        .unwrap_or(None);

    match namespace_end {
        Some(idx) => format!("/{}", &rest[idx + 1..]),
        None => lower,
    }
}

/// Builder that treats "never called" as `None`, matching the Java builder.
#[derive(Clone, Debug, Default)]
pub struct CommandFilterBuilder {
    permitted: Option<Vec<String>>,
    denied: Option<Vec<String>>,
}

impl CommandFilterBuilder {
    pub fn permit(mut self, rules: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.permitted
            .get_or_insert_with(Vec::new)
            .extend(rules.into_iter().map(Into::into));
        self
    }

    pub fn deny(mut self, rules: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.denied
            .get_or_insert_with(Vec::new)
            .extend(rules.into_iter().map(Into::into));
        self
    }

    pub fn build(self) -> CommandFilter {
        CommandFilter::new(self.permitted, self.denied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(permitted: Option<&[&str]>, denied: Option<&[&str]>) -> CommandFilter {
        CommandFilter::new(
            permitted.map(|v| v.iter().map(|s| s.to_string()).collect()),
            denied.map(|v| v.iter().map(|s| s.to_string()).collect()),
        )
    }

    #[test]
    fn no_rules_permits_everything() {
        assert!(filter(None, None).test("/gamemode creative"));
    }

    #[test]
    fn deny_only_blocks_matching_command() {
        let f = filter(None, Some(&["/gamemode", "/time set"]));
        assert!(!f.test("/gamemode creative"));
        assert!(!f.test("/gamemode survival"));
        assert!(!f.test("/time set day"));
        assert!(f.test("/time add 1"));
        assert!(f.test("/list"));
    }

    #[test]
    fn permit_only_allows_listed_commands() {
        let f = filter(Some(&["/gamemode", "/list"]), None);
        assert!(f.test("/gamemode creative"));
        assert!(f.test("/list"));
        assert!(!f.test("/kill"));
    }

    #[test]
    fn permitted_overrides_denied() {
        // /spawn is denied but also explicitly permitted, so it is allowed.
        let f = filter(Some(&["/spawn"]), Some(&["/spawn"]));
        assert!(f.test("/spawn"));
    }

    #[test]
    fn more_specific_rule_does_not_block_siblings() {
        // The rule matches the whole `/gamemode creative` command but not the
        // `/gamemode survival` sibling.
        let f = filter(None, Some(&["/gamemode creative"]));
        assert!(!f.test("/gamemode creative"));
        assert!(f.test("/gamemode survival"));
    }

    #[test]
    fn namespaced_commands_are_normalised() {
        // Only the command is normalised, so the rule must already be bare.
        let f = filter(None, Some(&["/heal"]));
        assert!(!f.test("/minecraft:heal"));
        assert!(!f.test("/heal"));
        assert!(f.test("/healer"));
        // Without a leading slash the namespace regex does not apply, so the
        // command keeps its namespace and does not match the bare rule.
        assert!(f.test("minecraft:heal"));
    }

    #[test]
    fn a_rule_without_a_leading_slash_never_matches() {
        // Java never prepends a slash to a rule, so "/kill" cannot match
        // "kill steve". Preserved rather than "fixed".
        let f = filter(None, Some(&["/kill"]));
        assert!(f.test("kill steve"));
        assert!(!f.test("/kill steve"));
    }

    #[test]
    fn comparison_is_case_insensitive() {
        let f = filter(None, Some(&["/Gamemode"]));
        assert!(!f.test("/gamemode creative"));
        assert!(!f.test("/GAMEMODE CREATIVE"));
    }

    #[test]
    fn builder_treats_uncalled_sides_as_none() {
        let f = CommandFilter::builder().deny(["/kill"]).build();
        assert!(f.permitted.is_none());
        assert!(f.denied.is_some());
        assert!(!f.test("/kill"));
    }
}
