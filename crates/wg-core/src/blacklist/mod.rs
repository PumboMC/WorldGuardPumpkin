//! The blacklist, ported from `com.sk89q.worldguard.blacklist`.
//!
//! A blacklist maps blocks and items to actions (`deny`, `ban`, `kick`,
//! `notify`, …). It is loaded from `blacklist.txt` and consulted from the
//! event listeners for every block or item action.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use crate::local_player::LocalPlayer;
use crate::util::format::replace_color_macros;
use crate::util::vector::BlockVector3;

/// The event kinds a blacklist rule can react to.
///
/// Port of `com.sk89q.worldguard.blacklist.events.EventType`; the rule names
/// are what appears in `blacklist.txt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EventType {
    Break,
    Place,
    Interact,
    Dispense,
    DestroyWith,
    Acquire,
    Equip,
    Drop,
    Use,
}

impl EventType {
    /// Every event kind, in declaration order.
    pub fn values() -> [Self; 9] {
        [
            Self::Break,
            Self::Place,
            Self::Interact,
            Self::Dispense,
            Self::DestroyWith,
            Self::Acquire,
            Self::Equip,
            Self::Drop,
            Self::Use,
        ]
    }

    /// The option name used in `blacklist.txt`.
    ///
    /// Port of `EventType#getRuleName`.
    pub fn rule_name(&self) -> &'static str {
        match self {
            Self::Break => "on-break",
            Self::Place => "on-place",
            Self::Interact => "on-interact",
            Self::Dispense => "on-dispense",
            Self::DestroyWith => "on-destroy-with",
            Self::Acquire => "on-acquire",
            Self::Equip => "on-equip",
            Self::Drop => "on-drop",
            Self::Use => "on-use",
        }
    }

    /// Parse a rule name, case-insensitively.
    pub fn from_rule_name(name: &str) -> Option<Self> {
        Self::values()
            .into_iter()
            .find(|event| event.rule_name().eq_ignore_ascii_case(name))
    }
}

/// What an action decided.
///
/// Port of `ActionResult`. The order matters because callers match on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionResult {
    /// Defer to the next action.
    Inherit,
    /// Allow, but keep evaluating.
    Allow,
    /// Deny, but keep evaluating.
    Deny,
    /// Allow and stop.
    AllowOverride,
    /// Deny and stop.
    DenyOverride,
}

/// The available actions.
///
/// Port of `com.sk89q.worldguard.blacklist.actions.ActionType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionType {
    Allow,
    Deny,
    Ban,
    Kick,
    Log,
    Notify,
    Tell,
}

impl ActionType {
    /// The name used in `blacklist.txt`.
    pub fn config_name(&self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Ban => "ban",
            Self::Kick => "kick",
            Self::Log => "log",
            Self::Notify => "notify",
            Self::Tell => "tell",
        }
    }

    pub fn from_config_name(name: &str) -> Option<Self> {
        Self::all()
            .into_iter()
            .find(|action| action.config_name().eq_ignore_ascii_case(name))
    }

    pub fn all() -> [Self; 7] {
        [
            Self::Allow,
            Self::Deny,
            Self::Ban,
            Self::Kick,
            Self::Log,
            Self::Notify,
            Self::Tell,
        ]
    }

    /// Whether the action repeats every time, or only the first time within
    /// the three-second window.
    ///
    /// Port of `RepeatGuardedAction`: `allow`/`deny` always repeat; the
    /// messaging actions do not.
    pub fn is_repeat_guarded(&self) -> bool {
        matches!(self, Self::Log | Self::Notify | Self::Tell)
    }
}

/// Something a blacklist rule matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Block { type_id: String },
    Item { type_id: String },
}

impl Target {
    /// The matched registry id.
    pub fn type_id(&self) -> &str {
        match self {
            Target::Block { type_id } | Target::Item { type_id } => type_id,
        }
    }

    /// The display name used in messages.
    ///
    /// Java resolves this through the registry; the plugin layer supplies the
    /// id, so the id is what shows.
    pub fn friendly_name(&self) -> &str {
        self.type_id()
    }
}

/// A block or item selector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetMatcher {
    /// An exact block id.
    Block(String),
    /// An exact item id.
    Item(String),
    /// A block that has an item form, e.g. `stone` matching `stone` blocks and
    /// the `stone` item.
    ItemBlock(String),
}

fn strip_minecraft_prefix(s: &str) -> &str {
    s.strip_prefix("minecraft:").unwrap_or(s)
}

impl TargetMatcher {
    /// Whether the target matches.
    pub fn test(&self, target: &Target) -> bool {
        match (self, target) {
            (TargetMatcher::Block(id), Target::Block { type_id })
            | (TargetMatcher::Item(id), Target::Item { type_id })
            | (TargetMatcher::ItemBlock(id), Target::Block { type_id })
            | (TargetMatcher::ItemBlock(id), Target::Item { type_id }) => {
                strip_minecraft_prefix(id) == strip_minecraft_prefix(type_id)
            }
            _ => false,
        }
    }

    /// The id this matcher was written for.
    pub fn matched_type_id(&self) -> &str {
        match self {
            TargetMatcher::Block(id) | TargetMatcher::Item(id) | TargetMatcher::ItemBlock(id) => id,
        }
    }
}

/// Parses a `blacklist.txt` selector.
///
/// Port of `TargetMatcherParser`: the input is lowercased and trimmed, a
/// `minecraft:` prefix is added, and blocks win over items so a name that is
/// both a block and an item matches both forms.
pub fn parse_matcher(input: &str) -> Result<TargetMatcher, String> {
    let id = input.trim().to_lowercase();
    if id.is_empty() {
        return Err("Unknown block or item name: ".to_string());
    }
    Ok(TargetMatcher::ItemBlock(id))
}

/// One blacklist rule.
///
/// Port of `BlacklistEntry`.
#[derive(Clone, Debug, Default)]
pub struct BlacklistEntry {
    ignore_groups: Vec<String>,
    ignore_permissions: Vec<String>,
    message: Option<String>,
    comment: Option<String>,
    /// Action kinds per event.
    actions: BTreeMap<EventType, Vec<ActionType>>,
}

impl BlacklistEntry {
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn comment(&self) -> Option<&str> {
        self.comment.as_deref()
    }

    pub fn ignore_groups(&self) -> &[String] {
        &self.ignore_groups
    }

    pub fn ignore_permissions(&self) -> &[String] {
        &self.ignore_permissions
    }

    /// The actions configured for an event.
    pub fn actions(&self, event: EventType) -> &[ActionType] {
        self.actions.get(&event).map(Vec::as_slice).unwrap_or(&[])
    }

    fn add_action(&mut self, event: EventType, action: ActionType) {
        self.actions.entry(event).or_default().push(action);
    }

    /// Whether the player is exempt, matching `shouldIgnore`.
    pub fn should_ignore(&self, player: Option<&dyn LocalPlayer>) -> bool {
        let Some(player) = player else {
            return false;
        };
        if self
            .ignore_groups
            .iter()
            .any(|group| player.has_group(group))
        {
            return true;
        }
        self.ignore_permissions
            .iter()
            .any(|permission| player.has_permission(permission))
    }
}

/// An action to take for a blacklist event.
///
/// Port of `com.sk89q.worldguard.blacklist.events.BlacklistEvent`.
#[derive(Clone, Debug)]
pub struct BlacklistEvent {
    event: EventType,
    target: Target,
    position: BlockVector3,
    logged_position: BlockVector3,
    player: Option<String>,
}

impl BlacklistEvent {
    pub fn new(
        event: EventType,
        target: Target,
        position: BlockVector3,
        player: Option<&dyn LocalPlayer>,
    ) -> Self {
        Self {
            event,
            target,
            position,
            logged_position: position,
            player: player.map(|p| p.name()),
        }
    }

    pub fn event_type(&self) -> EventType {
        self.event
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    pub fn position(&self) -> BlockVector3 {
        self.position
    }

    /// The position written to the log, which may differ when the action is
    /// recorded at a different spot (as dispense events do).
    pub fn logged_position(&self) -> BlockVector3 {
        self.logged_position
    }

    pub fn set_logged_position(&mut self, position: BlockVector3) {
        self.logged_position = position;
    }

    /// The player name, or `(unknown)`.
    pub fn player_name(&self) -> &str {
        self.player.as_deref().unwrap_or("(unknown)")
    }

    /// The cache key for repeat detection.
    ///
    /// Port of `getCauseName`: the player name when there is one, otherwise
    /// the position.
    pub fn cause_name(&self) -> String {
        match &self.player {
            Some(name) => name.clone(),
            None => self.position.to_string(),
        }
    }

    /// The action description, e.g. `break`.
    pub fn description(&self) -> &'static str {
        match self.event {
            EventType::Break => "break",
            EventType::Place => "place",
            EventType::Interact => "interact",
            EventType::Dispense => "dispense",
            EventType::DestroyWith => "destroy",
            EventType::Acquire => "acquire",
            EventType::Equip => "equip",
            EventType::Drop => "drop",
            EventType::Use => "use",
        }
    }

    /// The line written to the log and broadcast.
    pub fn logger_message(&self) -> String {
        format!(
            "{} tried to {} {}",
            self.player_name(),
            self.description(),
            self.target.friendly_name()
        )
    }
}

/// Tracks whether the same cause repeated within three seconds.
///
/// Port of `TrackedEvent`.
#[derive(Clone, Debug, Default)]
struct TrackedEvent {
    last_event: Option<(EventType, String)>,
    timer: Option<Instant>,
}

impl TrackedEvent {
    fn matches(&self, event: &BlacklistEvent) -> bool {
        let Some((kind, cause)) = &self.last_event else {
            return false;
        };
        let now = Instant::now();
        let within = self
            .timer
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(3));
        *kind == event.event_type() && cause == &event.cause_name() && within
    }

    fn set_last_event(&mut self, event: &BlacklistEvent) {
        self.last_event = Some((event.event_type(), event.cause_name()));
        self.timer = Some(Instant::now());
    }

    fn reset_timer(&mut self) {
        self.timer = Some(Instant::now());
    }
}

/// The blacklist for one world.
///
/// Port of `Blacklist`.
#[derive(Debug, Default)]
pub struct Blacklist {
    use_as_whitelist: bool,
    entries: RwLock<Vec<(TargetMatcher, BlacklistEntry)>>,
    by_target: RwLock<HashMap<String, Vec<usize>>>,
    repeating: RwLock<BTreeMap<String, TrackedEvent>>,
    last_event: RwLock<Option<BlacklistEvent>>,
}

impl Clone for Blacklist {
    fn clone(&self) -> Self {
        Self {
            use_as_whitelist: self.use_as_whitelist,
            entries: RwLock::new(self.entries.read().expect("blacklist").clone()),
            by_target: RwLock::new(self.by_target.read().expect("blacklist").clone()),
            repeating: RwLock::new(self.repeating.read().expect("blacklist").clone()),
            last_event: RwLock::new(self.last_event.read().expect("blacklist").clone()),
        }
    }
}

impl Blacklist {
    /// Create an empty blacklist.
    pub fn new(use_as_whitelist: bool) -> Self {
        Self {
            use_as_whitelist,
            ..Self::default()
        }
    }

    /// Whether the list is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.read().expect("blacklist").is_empty()
    }

    /// How many selectors are loaded.
    pub fn item_count(&self) -> usize {
        self.entries.read().expect("blacklist").len()
    }

    /// Whether this is a whitelist (inverted) list.
    pub fn is_whitelist(&self) -> bool {
        self.use_as_whitelist
    }

    /// The most recent event the blacklist rejected.
    pub fn last_event(&self) -> Option<BlacklistEvent> {
        self.last_event.read().expect("blacklist").clone()
    }

    /// Files a finished `[heading]` and its options into the rule table.
    ///
    /// Store one entry per selector. Matching is by target, even if the entry
    /// has no actions for the event being checked.
    fn store_heading(&self, heading: (Vec<TargetMatcher>, BlacklistEntry)) {
        let (matchers, entry) = heading;
        let mut entries = self.entries.write().expect("blacklist");
        let mut by_target = self.by_target.write().expect("blacklist");
        for matcher in matchers {
            let key = strip_minecraft_prefix(matcher.matched_type_id()).to_string();
            let index = entries.len();
            entries.push((matcher, entry.clone()));
            by_target.entry(key).or_default().push(index);
        }
    }

    /// Load rules from a `blacklist.txt`.
    ///
    /// Port of `Blacklist#load`, including the warning text for unparseable
    /// lines and unknown options.
    pub fn load(&mut self, path: &Path) -> std::io::Result<()> {
        self.clear();
        let text = std::fs::read_to_string(path)?;

        let mut current: Option<(Vec<TargetMatcher>, BlacklistEntry)> = None;

        for raw in text.lines() {
            let line = raw.trim();

            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }

            if line.starts_with('[') && line.ends_with(']') {
                let inner = &line[1..line.len() - 1];
                let mut matchers = Vec::new();
                for part in inner.split(',') {
                    let part = part.trim();
                    if part.is_empty() {
                        continue;
                    }
                    match parse_matcher(part) {
                        Ok(matcher) => matchers.push(matcher),
                        Err(message) => {
                            crate::world_guard::log_warning(&format!(
                                "Could not parse a block/item heading: {message}"
                            ));
                        }
                    }
                }
                // The heading being read is finished the moment the next one starts.
                // Java registers each matcher inline as it scans, so it never has to
                // remember the finished heading; storing it only at the end meant a
                // file with two or more `[heading]` blocks kept just the last one and
                // silently dropped every rule above it.
                if let Some(finished) = current.take() {
                    self.store_heading(finished);
                }
                current = Some((matchers, BlacklistEntry::default()));
                continue;
            }

            let Some((_, entry)) = current.as_mut() else {
                crate::world_guard::log_warning(&format!(
                    "Found option with no heading {path:?} for '{line}'"
                ));
                continue;
            };

            let Some(parts) = line.split_once('=') else {
                crate::world_guard::log_warning(&format!(
                    "Found option with no value {path:?} for '{line}'"
                ));
                continue;
            };

            let key = parts.0.trim();
            let value = parts.1;

            match key.to_ascii_lowercase().as_str() {
                "ignore-groups" => {
                    entry.ignore_groups = value
                        .split(',')
                        .map(|g| g.trim().to_lowercase())
                        .filter(|g| !g.is_empty())
                        .collect();
                }
                "ignore-perms" => {
                    entry.ignore_permissions = value
                        .split(',')
                        .map(|p| p.trim().to_string())
                        .filter(|p| !p.is_empty())
                        .collect();
                }
                "message" => {
                    entry.message = Some(replace_color_macros(value.trim()));
                }
                "comment" => {
                    entry.comment = Some(replace_color_macros(value.trim()));
                }
                _ => match EventType::from_rule_name(key) {
                    Some(event) => {
                        for name in value.split(',') {
                            match ActionType::from_config_name(name.trim()) {
                                Some(action) => {
                                    if !matches!(action, ActionType::Allow | ActionType::Deny) {
                                        crate::world_guard::log_warning(&format!(
                                            "Blacklist action '{}' is not implemented and will have no effect",
                                            action.config_name()
                                        ));
                                    }
                                    entry.add_action(event, action);
                                }
                                None => crate::world_guard::log_warning(&format!(
                                    "Unknown blacklist action: {}",
                                    name.trim()
                                )),
                            }
                        }
                    }
                    None => crate::world_guard::log_warning(&format!(
                        "Unknown option '{key}' in {path:?} for '{line}'"
                    )),
                },
            }
        }

        if let Some(last) = current.take() {
            self.store_heading(last);
        }

        Ok(())
    }

    /// Drop every rule.
    pub fn clear(&mut self) {
        self.entries.write().expect("blacklist").clear();
        self.by_target.write().expect("blacklist").clear();
        self.repeating.write().expect("blacklist").clear();
    }

    /// Whether the action is allowed.
    ///
    /// Port of `BlacklistEntry#check` combined with `Blacklist#check`: the
    /// Unmatched targets are allowed; each matching entry independently starts
    /// at allow for a blacklist or deny for a whitelist. All entries must allow.
    pub fn check(&self, event: &BlacklistEvent, force_repeat: bool, silent: bool) -> bool {
        self.check_for_player(event, None, force_repeat, silent)
    }

    /// Permission exemptions that can affect the matching rules for this action.
    pub fn exemption_permissions(&self, event: &BlacklistEvent) -> Vec<String> {
        let target_key = strip_minecraft_prefix(event.target().type_id());
        let by_target = self.by_target.read().expect("blacklist");
        let Some(indices) = by_target.get(target_key) else {
            return Vec::new();
        };
        let entries = self.entries.read().expect("blacklist");
        let mut nodes: Vec<_> = indices
            .iter()
            .filter_map(|&idx| entries.get(idx))
            .filter(|(matcher, entry)| {
                matcher.test(event.target())
                    && (self.use_as_whitelist || !entry.actions(event.event_type()).is_empty())
            })
            .flat_map(|(_, entry)| entry.ignore_permissions().iter().cloned())
            .collect();
        nodes.sort_unstable();
        nodes.dedup();
        nodes
    }

    /// Check with the actual actor so configured group and permission exemptions apply.
    pub fn check_for_player(
        &self,
        event: &BlacklistEvent,
        player: Option<&dyn LocalPlayer>,
        force_repeat: bool,
        silent: bool,
    ) -> bool {
        let target_key = strip_minecraft_prefix(event.target().type_id());
        let by_target = self.by_target.read().expect("blacklist");
        let Some(indices) = by_target.get(target_key) else {
            return true;
        };
        let entries = self.entries.read().expect("blacklist");
        let mut result = true;
        for (_, entry) in indices
            .iter()
            .filter_map(|&idx| entries.get(idx))
            .filter(|(matcher, _)| matcher.test(event.target()))
        {
            if entry.should_ignore(player) {
                continue;
            }
            let actions = entry.actions(event.event_type());
            // Java checks the shared repeat cache independently for each entry,
            // but only repeat-guarded messaging actions read it.
            let repeating = if actions.iter().any(ActionType::is_repeat_guarded) {
                let mut tracked = self.repeating.write().expect("blacklist");
                let tracked = tracked.entry(event.cause_name()).or_default();
                if tracked.matches(event) {
                    true
                } else {
                    tracked.set_last_event(event);
                    tracked.reset_timer();
                    false
                }
            } else {
                false
            };
            let mut entry_result = !self.use_as_whitelist;
            for action in actions {
                let outcome = Self::apply(*action, event, silent, repeating, force_repeat);
                match outcome {
                    ActionResult::Inherit => continue,
                    ActionResult::Allow => entry_result = true,
                    ActionResult::Deny => entry_result = false,
                    ActionResult::AllowOverride => {
                        entry_result = true;
                        break;
                    }
                    ActionResult::DenyOverride => {
                        entry_result = false;
                        break;
                    }
                }
            }
            result &= entry_result;
        }

        if !result {
            *self.last_event.write().expect("blacklist") = Some(event.clone());
        }
        result
    }

    /// Apply a single action.
    ///
    /// Port of the `apply` methods: `allow`/`deny` always run and return an
    /// override when silent, while the messaging actions are repeat-guarded
    /// and no-op when silent.
    fn apply(
        action: ActionType,
        _event: &BlacklistEvent,
        silent: bool,
        repeating: bool,
        force_repeat: bool,
    ) -> ActionResult {
        match action {
            ActionType::Allow => {
                if silent {
                    ActionResult::AllowOverride
                } else {
                    ActionResult::Allow
                }
            }
            ActionType::Deny => {
                if silent {
                    ActionResult::DenyOverride
                } else {
                    ActionResult::Deny
                }
            }
            other => {
                if silent || (other.is_repeat_guarded() && repeating && !force_repeat) {
                    ActionResult::Inherit
                } else {
                    // Unsupported side effects are reported when the file is loaded.
                    ActionResult::Inherit
                }
            }
        }
    }

    /// The message the rule defines for an event, if any.
    pub fn message_for(&self, event: &BlacklistEvent) -> Option<String> {
        let entries = self.entries.read().expect("blacklist");
        entries
            .iter()
            .filter(|(candidate, _)| candidate.test(event.target()))
            .find_map(|(_, entry)| entry.message().map(str::to_string))
    }

    /// The comment the rule defines for an event, if any.
    pub fn comment_for(&self, event: &BlacklistEvent) -> Option<String> {
        let entries = self.entries.read().expect("blacklist");
        entries
            .iter()
            .filter(|(candidate, _)| candidate.test(event.target()))
            .find_map(|(_, entry)| entry.comment().map(str::to_string))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_player::{GameMode, LocalPlayer};
    use crate::text::TextComponent;
    use crate::util::locations::Location;

    struct TestPlayer {
        name: String,
        permissions: Vec<String>,
        groups: Vec<String>,
    }

    impl std::fmt::Debug for TestPlayer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.name)
        }
    }

    impl LocalPlayer for TestPlayer {
        fn name(&self) -> String {
            self.name.clone()
        }
        fn unique_id(&self) -> uuid::Uuid {
            uuid::Uuid::from_u128(1)
        }
        fn world_name(&self) -> String {
            "world".into()
        }
        fn location(&self) -> Location {
            Location::new("world", 0.0, 0.0, 0.0)
        }
        fn has_permission(&self, p: &str) -> bool {
            self.permissions.iter().any(|x| x == p)
        }
        fn has_group(&self, g: &str) -> bool {
            self.groups.iter().any(|x| x == g)
        }
        fn kick(&self, _m: &str) {}
        fn ban(&self, _m: &str) {}
        fn health(&self) -> f64 {
            20.0
        }
        fn set_health(&self, _h: f64) {}
        fn max_health(&self) -> f64 {
            20.0
        }
        fn food_level(&self) -> i32 {
            20
        }
        fn set_food_level(&self, _l: i32) {}
        fn saturation(&self) -> f64 {
            5.0
        }
        fn set_saturation(&self, _s: f64) {}
        fn exhaustion(&self) -> f64 {
            0.0
        }
        fn set_exhaustion(&self, _e: f64) {}
        fn game_mode(&self) -> GameMode {
            GameMode::Survival
        }
        fn set_game_mode(&self, _m: GameMode) {}
        fn fire_ticks(&self) -> i32 {
            0
        }
        fn set_fire_ticks(&self, _t: i32) {}
        fn reset_fall_distance(&self) {}
        fn player_weather(&self) -> crate::local_player::WeatherType {
            crate::local_player::WeatherType::Clear
        }
        fn set_player_weather(&self, _w: crate::local_player::WeatherType) {}
        fn reset_player_weather(&self) {}
        fn is_player_time_relative(&self) -> bool {
            false
        }
        fn player_time_offset(&self) -> i64 {
            0
        }
        fn set_player_time(&self, _t: i64, _r: bool) {}
        fn reset_player_time(&self) {}
        fn teleport(&self, _l: &Location, _s: Option<&str>, _f: Option<&str>) {}
        fn print_raw(&self, _m: &str) {}
        fn print_component(&self, _c: &TextComponent) {}
        fn print_debug(&self, _m: &str) {}
        fn print_info(&self, _m: &str) {}
        fn print_warning(&self, _m: &str) {}
        fn print_error(&self, _m: &str) {}
        fn send_title(&self, _t: &str, _s: Option<&str>) {}
    }

    fn write(name: &str, contents: &str) -> std::path::PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!("wg-blacklist-{}-{}", std::process::id(), name));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("blacklist.txt");
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn break_event(target: &str) -> BlacklistEvent {
        BlacklistEvent::new(
            EventType::Break,
            Target::Block {
                type_id: target.to_string(),
            },
            BlockVector3::new(1, 2, 3),
            None,
        )
    }

    #[test]
    fn event_rule_names_match_java() {
        assert_eq!(EventType::Break.rule_name(), "on-break");
        assert_eq!(EventType::DestroyWith.rule_name(), "on-destroy-with");
        assert_eq!(
            EventType::from_rule_name("ON-PLACE"),
            Some(EventType::Place)
        );
        assert_eq!(EventType::from_rule_name("nope"), None);
    }

    #[test]
    fn action_names_match_java() {
        assert_eq!(ActionType::Allow.config_name(), "allow");
        assert_eq!(
            ActionType::from_config_name("NOTIFY"),
            Some(ActionType::Notify)
        );
        assert!(!ActionType::Ban.is_repeat_guarded());
        assert!(ActionType::Tell.is_repeat_guarded());
    }

    #[test]
    fn empty_blacklist_permits_everything() {
        let blacklist = Blacklist::new(false);
        assert!(blacklist.is_empty());
        assert!(blacklist.check(&break_event("stone"), false, false));
    }

    #[test]
    fn deny_rule_blocks_the_listed_block() {
        let path = write("deny", "[stone]\non-break=deny\n");
        let mut blacklist = Blacklist::new(false);
        blacklist.load(&path).unwrap();

        assert!(!blacklist.check(&break_event("stone"), false, false));
        assert!(blacklist.check(&break_event("dirt"), false, false));
    }

    #[test]
    fn whitelist_only_inverts_each_matching_entry() {
        let mut blacklist = Blacklist::new(true);
        assert!(blacklist.check(&break_event("stone"), false, false));
        let path = write(
            "whitelist",
            "[stone]\non-place=allow\n[dirt]\non-break=allow\n",
        );
        blacklist.load(&path).unwrap();
        assert!(blacklist.check(&break_event("sand"), false, false));
        // The target matches even though the entry has no on-break action.
        assert!(!blacklist.check(&break_event("stone"), false, false));
        assert!(blacklist.check(&break_event("dirt"), false, false));
        assert_eq!(blacklist.item_count(), 2);
    }

    #[test]
    fn matching_entries_are_independent_and_all_must_allow() {
        for (name, rules) in [
            (
                "deny-allow",
                "[stone]\non-break=deny\n[stone]\non-break=allow\n",
            ),
            (
                "allow-deny",
                "[stone]\non-break=allow\n[stone]\non-break=deny\n",
            ),
        ] {
            let mut blacklist = Blacklist::new(false);
            blacklist.load(&write(name, rules)).unwrap();
            assert!(!blacklist.check(&break_event("stone"), false, false));
            assert!(!blacklist.check(&break_event("stone"), false, true));
        }
        // Actions within one entry still execute in order.
        let mut blacklist = Blacklist::new(false);
        blacklist
            .load(&write("same-entry", "[stone]\non-break=deny,allow\n"))
            .unwrap();
        assert!(blacklist.check(&break_event("stone"), false, false));
        assert!(!blacklist.check(&break_event("stone"), false, true));
    }

    #[test]
    fn whitelist_exemptions_are_per_entry() {
        let player = TestPlayer {
            name: "Staff".into(),
            groups: vec!["staff".into()],
            permissions: vec!["test.exempt".into()],
        };
        let mut blacklist = Blacklist::new(true);
        blacklist
            .load(&write(
                "whitelist-exempt",
                "[stone]\non-break=deny\nignore-perms=test.exempt\n",
            ))
            .unwrap();
        assert!(blacklist.check_for_player(&break_event("stone"), Some(&player), false, false));
        assert!(!blacklist.check_for_player(&break_event("stone"), None, false, false));
        for (name, rules) in [
            (
                "exempt-first",
                "[stone]\non-break=deny\nignore-groups=staff\n[stone]\non-break=deny\n",
            ),
            (
                "exempt-last",
                "[stone]\non-break=deny\n[stone]\non-break=deny\nignore-groups=staff\n",
            ),
        ] {
            blacklist.load(&write(name, rules)).unwrap();
            assert!(!blacklist.check_for_player(
                &break_event("stone"),
                Some(&player),
                false,
                false
            ));
        }
    }

    #[test]
    fn options_are_parsed() {
        let path = write(
            "options",
            "[lava]\non-break=deny,tell\nignore-groups=staff,admin\nignore-perms=worldguard.bypass.lava\nmessage=&cNo lava!\ncomment=&ahot stuff\n",
        );
        let mut blacklist = Blacklist::new(false);
        blacklist.load(&path).unwrap();

        let event = break_event("lava");
        assert_eq!(blacklist.message_for(&event).as_deref(), Some("§cNo lava!"));
        assert_eq!(
            blacklist.comment_for(&event).as_deref(),
            Some("§ahot stuff")
        );
        let entry = blacklist.entries.read().unwrap()[0].1.clone();
        assert_eq!(entry.ignore_groups(), ["staff", "admin"]);
        assert_eq!(entry.ignore_permissions(), ["worldguard.bypass.lava"]);
        assert_eq!(
            entry.actions(EventType::Break),
            [ActionType::Deny, ActionType::Tell]
        );
    }

    #[test]
    fn every_heading_in_the_file_is_kept() {
        // Each heading is finished the moment the next one starts. Storing only the
        // last meant a real two-heading file silently lost every rule above it, which
        // is a protection rule vanishing rather than a formatting difference.
        let path = write(
            "two-headings",
            "[lava]\non-break=deny\n\n[stone]\non-break=deny\n",
        );
        let mut blacklist = Blacklist::new(false);
        blacklist.load(&path).unwrap();

        assert!(
            !blacklist.check(&break_event("lava"), false, false),
            "the first heading must survive being followed by a second"
        );
        assert!(!blacklist.check(&break_event("stone"), false, false));
    }

    #[test]
    fn a_three_heading_file_keeps_all_of_them() {
        let path = write(
            "three-headings",
            "[lava]\non-break=deny\n\n[stone]\non-break=deny\n\n[dirt]\non-break=deny\n",
        );
        let mut blacklist = Blacklist::new(false);
        blacklist.load(&path).unwrap();

        for target in ["lava", "stone", "dirt"] {
            assert!(
                !blacklist.check(&break_event(target), false, false),
                "{target} lost its rule"
            );
        }
    }

    #[test]
    fn comments_and_blank_lines_are_skipped() {
        let path = write(
            "comments",
            "; a semicolon comment\n# a hash comment\n\n[stone]\non-break=deny\n",
        );
        let mut blacklist = Blacklist::new(false);
        blacklist.load(&path).unwrap();
        assert!(!blacklist.check(&break_event("stone"), false, false));
    }

    #[test]
    fn several_selectors_share_one_rule() {
        let path = write("multi", "[stone,dirt]\non-break=deny\n");
        let mut blacklist = Blacklist::new(false);
        blacklist.load(&path).unwrap();
        assert!(!blacklist.check(&break_event("stone"), false, false));
        assert!(!blacklist.check(&break_event("dirt"), false, false));
        assert!(blacklist.check(&break_event("sand"), false, false));
    }

    #[test]
    fn ignored_groups_are_exempt() {
        let path = write("ignore", "[stone]\non-break=deny\nignore-groups=staff\n");
        let mut blacklist = Blacklist::new(false);
        blacklist.load(&path).unwrap();

        let staff = TestPlayer {
            name: "Admin".into(),
            permissions: vec![],
            groups: vec!["staff".into()],
        };
        let entry = blacklist.entries.read().unwrap()[0].1.clone();
        assert!(entry.should_ignore(Some(&staff)));
        assert!(!entry.should_ignore(None));
        assert!(blacklist.check_for_player(
            &break_event("minecraft:stone"),
            Some(&staff),
            false,
            false
        ));
        assert!(!blacklist.check_for_player(&break_event("minecraft:stone"), None, false, false));
        let permitted = TestPlayer {
            name: "Permitted".into(),
            groups: vec![],
            permissions: vec!["test.exempt".into()],
        };
        let path = write(
            "ignore-permission",
            "[minecraft:stone]\non-break=deny\nignore-perms=test.exempt\n",
        );
        blacklist.load(&path).unwrap();
        assert!(blacklist.check_for_player(&break_event("stone"), Some(&permitted), false, false));
        assert!(!blacklist.check_for_player(&break_event("stone"), None, false, false));
    }

    #[test]
    fn events_render_the_java_logger_message() {
        let player = TestPlayer {
            name: "Steve".into(),
            permissions: vec![],
            groups: vec![],
        };
        let event = BlacklistEvent::new(
            EventType::Break,
            Target::Block {
                type_id: "lava".into(),
            },
            BlockVector3::new(1, 2, 3),
            Some(&player),
        );
        assert_eq!(event.logger_message(), "Steve tried to break lava");
        assert_eq!(event.cause_name(), "Steve");
    }

    #[test]
    fn anonymous_events_key_on_the_position() {
        let event = break_event("lava");
        assert_eq!(event.cause_name(), "1, 2, 3");
        assert_eq!(event.player_name(), "(unknown)");
        assert_eq!(event.logger_message(), "(unknown) tried to break lava");
    }

    #[test]
    fn matcher_matches_both_block_and_item_forms() {
        let matcher = parse_matcher("stone").unwrap();
        assert!(matcher.test(&Target::Block {
            type_id: "stone".into()
        }));
        assert!(matcher.test(&Target::Item {
            type_id: "stone".into()
        }));
        assert!(!matcher.test(&Target::Block {
            type_id: "dirt".into()
        }));
    }

    #[test]
    fn silent_mode_returns_overrides() {
        let path = write("silent", "[stone]\non-break=deny\n");
        let mut blacklist = Blacklist::new(false);
        blacklist.load(&path).unwrap();
        assert!(!blacklist.check(&break_event("stone"), false, true));
    }

    #[test]
    fn last_event_is_recorded_on_denial() {
        let path = write("last", "[stone]\non-break=deny\n");
        let mut blacklist = Blacklist::new(false);
        blacklist.load(&path).unwrap();
        blacklist.check(&break_event("stone"), false, false);
        assert!(blacklist.last_event().is_some());
    }

    #[test]
    fn matcher_handles_namespace_prefix_and_index_skips_repeat_cache_for_deny() {
        let matcher = parse_matcher("minecraft:stone").unwrap();
        assert!(matcher.test(&Target::Block {
            type_id: "stone".into()
        }));
        assert!(matcher.test(&Target::Block {
            type_id: "minecraft:stone".into()
        }));
        assert!(!matcher.test(&Target::Block {
            type_id: "minecraft:dirt".into()
        }));

        let path = write("no-repeat-lock", "[stone]\non-break=deny\n");
        let mut blacklist = Blacklist::new(false);
        blacklist.load(&path).unwrap();
        assert!(!blacklist.check(&break_event("minecraft:stone"), false, false));
        assert!(blacklist.repeating.read().unwrap().is_empty());
        assert!(blacklist.check(&break_event("minecraft:dirt"), false, false));
    }
}
