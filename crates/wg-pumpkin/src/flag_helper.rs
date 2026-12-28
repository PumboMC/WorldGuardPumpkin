// Copyright (C) WorldGuard team and contributors
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Interactive flag pages, following WorldGuard 7.0.20's `FlagHelperBox`.
//!
//! Rendering is independent of host handles so click commands, permissions and
//! inherited/default values can be checked without a running server.

use wg_core::protection::flags::{self, Flag, FlagValue, State, registry::FlagRegistry, types::*};
use wg_core::protection::regions::ProtectedRegion;
use wg_core::text::{Color, TextComponent};

pub struct FlagHelper<'a> {
    pub world: &'a str,
    pub region: &'a ProtectedRegion,
    pub registry: &'a dyn FlagRegistry,
    pub mono_space: bool,
    pub spawn_overlap: bool,
    pub optional_flags: crate::capabilities::OptionalFlags,
    pub may_set: &'a dyn Fn(&dyn Flag) -> bool,
    pub may_set_value: &'a dyn Fn(&dyn Flag, Option<&str>) -> bool,
}

impl FlagHelper<'_> {
    pub fn page(&self, page: i64) -> Result<TextComponent, String> {
        let builtins = flags::inbuilt_flag_names();
        let mut flags = self.registry.get_all();
        flags.sort_by_key(|flag| {
            (
                builtins
                    .iter()
                    .position(|name| name == flag.name())
                    .unwrap_or(usize::MAX),
                flag.name().to_string(),
            )
        });
        let third_party = flags.len() != builtins.len();
        let size = flags.len() + usize::from(third_party);
        let per_page = if self.spawn_overlap { 15 } else { 18 };
        let pages = size.div_ceil(per_page);
        if page < 1 || page as usize > pages {
            return Err("Invalid page number".to_string());
        }
        let mut out =
            center_and_border(TextComponent::of(format!("Flags for {}", self.region.id())));
        for index in (page as usize - 1) * per_page..(page as usize * per_page).min(size) {
            let line = if third_party && index == builtins.len() {
                center_and_border(TextComponent::colored("Third-Party Flags", Color::Aqua))
            } else {
                let flag_index = index - usize::from(third_party && index > builtins.len());
                self.line(flags[flag_index].as_ref(), index >= builtins.len(), page)
            };
            out = out.append(TextComponent::of("\n")).append(line);
        }
        if pages > 1 {
            let command = |target| {
                format!(
                    "/rg flags -w \"{}\" -p {target} {}",
                    self.world,
                    self.region.id()
                )
            };
            let mut footer = TextComponent::empty();
            if page > 1 {
                footer = footer.append(
                    TextComponent::colored("<<< ", Color::Gold)
                        .click_run_command(command(page - 1))
                        .hover_text("Click to navigate"),
                );
            }
            footer = footer
                .append(TextComponent::colored("Page ", Color::Yellow))
                .append(TextComponent::colored(page.to_string(), Color::Gold))
                .append(TextComponent::colored(" of ", Color::Yellow))
                .append(TextComponent::colored(pages.to_string(), Color::Gold));
            if (page as usize) < pages {
                footer = footer.append(
                    TextComponent::colored(" >>>", Color::Gold)
                        .click_run_command(command(page + 1))
                        .hover_text("Click to navigate"),
                );
            }
            out = out
                .append(TextComponent::of("\n"))
                .append(center_and_border(footer));
        }
        Ok(out)
    }

    fn command(&self, flag: &dyn Flag, page: i64, value: &str) -> String {
        format!(
            "/rg flag -w \"{}\" -h {page} {} {} {value}",
            self.world,
            self.region.id(),
            flag.name()
        )
    }

    fn current(&self, flag: &dyn Flag) -> (Option<FlagValue>, bool) {
        if let Some(value) = self.region.flags().get(flag.name()) {
            return (Some(value.clone()), false);
        }
        let mut parent = self.region.parent();
        while let Some(region) = parent {
            if let Some(value) = region.flags().get(flag.name()) {
                return (Some(value.clone()), true);
            }
            parent = region.parent();
        }
        (None, false)
    }

    fn line(&self, flag: &dyn Flag, third_party: bool, page: i64) -> TextComponent {
        let unknown = flag.as_any().is::<UnknownFlag>();
        let color = if unknown {
            Color::Gray
        } else if third_party {
            Color::LightPurple
        } else {
            Color::Gold
        };
        let coverage = self.optional_flags.coverage(flag.name());
        let unsupported = self.optional_flags.unsupported_reason(flag.name());
        let label = match &coverage {
            Some(coverage) => format!("{} [{}]", flag.name(), coverage.label()),
            None => flag.name().to_string(),
        };
        let mut name = TextComponent::colored(&label, color);
        if let Some(coverage) = coverage {
            name = name.hover_text(format!("§eCoverage limitation:\n§r{}", coverage.message()));
        }
        let mut line = TextComponent::empty().append(name);
        let mut length = if self.mono_space {
            label.len()
        } else {
            label.chars().map(font_width).sum()
        };
        for (show, hint) in [
            (
                flag.uses_membership_as_default(),
                "This is a special flag which defaults to allow for members, and deny for non-members",
            ),
            (
                flag.name() == "passthrough",
                "This is a special flag which overrides build checks. (Not movement related!)",
            ),
        ] {
            if show {
                line = line.append(TextComponent::colored("*", Color::Aqua).hover_text(hint));
                // FlagFontInfo.getPxLength(char) does not include the inter-character pixel.
                length += if self.mono_space { 1 } else { 3 };
            }
        }
        let leftover =
            (if self.mono_space { 60usize } else { 180usize }).saturating_sub(length + 4);
        line = line
            .append(TextComponent::of(" "))
            .append(TextComponent::colored(
                ".".repeat(if self.mono_space {
                    leftover
                } else {
                    leftover / 2
                }),
                Color::DarkGray,
            ));
        let (current, inherited) = self.current(flag);
        let default = flag.default_value();
        let choices = if flag.as_state_flag().is_some() {
            Some(vec![
                FlagValue::State(State::Allow),
                FlagValue::State(State::Deny),
            ])
        } else if flag.as_any().is::<BooleanFlag>() {
            Some(vec![FlagValue::Bool(true), FlagValue::Bool(false)])
        } else if flag.as_any().is::<IntegerFlag>() || flag.as_any().is::<DoubleFlag>() {
            let integer = flag.as_any().is::<IntegerFlag>();
            let mut values: Vec<FlagValue> =
                current.iter().chain(default.iter()).cloned().collect();
            values.extend(flag.suggested_values().iter().map(|n| {
                if integer {
                    FlagValue::Int(*n as i32)
                } else {
                    FlagValue::Double(*n)
                }
            }));
            values.sort_by(|a, b| number(a).total_cmp(&number(b)));
            values.dedup_by(|a, b| number(a).total_cmp(&number(b)).is_eq());
            Some(values)
        } else {
            None
        };
        if let Some(choices) = choices {
            let numeric = flag.as_state_flag().is_none() && !flag.as_any().is::<BooleanFlag>();
            let custom = numeric.then_some(if choices.is_empty() {
                "unset number"
            } else {
                "[custom]"
            });
            for choice in choices {
                let selected = !inherited && current.as_ref() == Some(&choice);
                let raw = choice.to_string();
                let allowed = unsupported.is_none()
                    && (self.may_set_value)(flag, if selected { None } else { Some(&raw) });
                let dangerous = matches!(
                    flag.name(),
                    "build" | "passthrough" | "block-place" | "block-break"
                );
                let mut hover = Vec::new();
                if let Some(reason) = unsupported {
                    hover.push(format!("§cCannot change. {reason}"));
                }
                if allowed {
                    hover.push(if selected { "§6Click to unset".to_string() }
                        else if dangerous && !(self.region.id() == "__global__" && flag.name() == "passthrough") {
                            "§cSetting this flag may have unintended consequences.\nPlease read the documentation and set this flag manually if you really intend to.\n(Hint: You do not need to set this to protect the region!)".to_string()
                        } else { "§6Click to set".to_string() });
                }
                if let Some(hint) = value_hint(default.as_ref(), Some(&choice), inherited) {
                    hover.push(hint);
                }
                let color = if selected {
                    Color::White
                } else if inherited && current.as_ref() == Some(&choice) {
                    Color::Gray
                } else {
                    Color::DarkGray
                };
                let mut value = TextComponent::colored(capitalize(&raw), color)
                    .underlined(default.as_ref() == Some(&choice));
                if !hover.is_empty() {
                    value = value.hover_text(hover.join("\n§r"));
                }
                // Java intentionally withholds clicks even for global passthrough.
                if allowed && (selected || !dangerous) {
                    value = value.click_run_command(self.command(
                        flag,
                        page,
                        if selected { "" } else { &raw },
                    ));
                }
                line = line.append(value).append(TextComponent::of(" "));
            }
            if let Some(custom) = custom.filter(|_| unsupported.is_none() && (self.may_set)(flag)) {
                line = line.append(
                    TextComponent::colored(custom, Color::DarkGray)
                        .hover_text("§6Click to set custom value")
                        .click_suggest_command(self.command(flag, page, "")),
                );
            }
            return line;
        }

        let explicit_value = self.region.flags().get(flag.name()).cloned();
        let (display, extra_hover) = display_text(
            flag,
            current.as_ref(),
            default.as_ref(),
            explicit_value.as_ref(),
        );
        let explicit = current.is_some() && !inherited;
        let color = if explicit {
            Color::White
        } else if inherited {
            Color::Gray
        } else {
            Color::DarkGray
        };
        let allowed = !unknown && unsupported.is_none() && (self.may_set)(flag);
        let mut hover = Vec::new();
        if let Some(reason) = unsupported {
            hover.push(format!("§cCannot change. {reason}"));
        }
        if allowed {
            hover.push(if explicit {
                "§6Click to change".to_string()
            } else {
                "§6Click to set".to_string()
            });
        }
        if let Some(hint) = value_hint(default.as_ref(), current.as_ref(), inherited) {
            hover.push(hint);
        }
        let mut value = TextComponent::colored(display, color).underlined(current == default);
        if !hover.is_empty() {
            if let Some(extra) = extra_hover {
                hover.push(extra);
            }
            value = value.hover_text(hover.join("\n§r"));
        }
        if allowed {
            value = value.click_suggest_command(self.command(flag, page, ""));
        }
        line.append(value).append(TextComponent::of(" "))
    }
}

fn number(value: &FlagValue) -> f64 {
    match value {
        FlagValue::Int(n) => f64::from(*n),
        FlagValue::Double(n) => *n,
        _ => unreachable!("numeric flag choice"),
    }
}

fn value_hint(
    default: Option<&FlagValue>,
    current: Option<&FlagValue>,
    inherited: bool,
) -> Option<String> {
    if inherited {
        Some(
            if default == current {
                "Inherited & §ndefault§r value"
            } else {
                "Inherited value"
            }
            .to_string(),
        )
    } else {
        (default == current).then(|| "§nDefault§r value".to_string())
    }
}

fn capitalize(value: &str) -> String {
    let lower = value.to_lowercase();
    let mut chars = lower.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

fn font_width(c: char) -> usize {
    match c {
        'i' | ':' => 2,
        'l' => 3,
        '*' | 't' => 4,
        'f' | 'k' => 5,
        _ => 6,
    }
}

fn plain_legacy(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '§'
            && chars.peek().is_some_and(|next| {
                next.is_ascii_digit()
                    || matches!(next.to_ascii_lowercase(), 'a'..='f' | 'k'..='o' | 'r')
            })
        {
            chars.next();
        } else if c == '§' && chars.peek() == Some(&'§') {
            chars.next();
            out.push('§');
        } else {
            out.push(c);
        }
    }
    out
}

fn shorten(value: &str) -> String {
    if value.chars().count() > 23 {
        format!("{}...", value.chars().take(20).collect::<String>())
    } else {
        value.to_string()
    }
}

fn display_text(
    flag: &dyn Flag,
    current: Option<&FlagValue>,
    default: Option<&FlagValue>,
    explicit: Option<&FlagValue>,
) -> (String, Option<String>) {
    let any = flag.as_any();
    if any.is::<StringFlag>()
        || (matches!(default, Some(FlagValue::String(_))) && !any.is::<UnknownFlag>())
    {
        if let Some(FlagValue::String(text)) = current.or(default) {
            let label = if current.is_some() {
                "Current value:"
            } else {
                "Default value:"
            };
            return (
                shorten(&plain_legacy(text).replace('\n', "\\n")),
                Some(format!("{label}\n{text}")),
            );
        }
        return ("unset string".to_string(), None);
    }
    if let Some(set) = any.downcast_ref::<SetFlag>() {
        let sub = set.sub_flag();
        let sub_name = if let Some(registry) = sub.as_any().downcast_ref::<RegistryFlag>() {
            registry.registry_name()
        } else if sub.as_any().is::<CommandStringFlag>() {
            "CommandString"
        } else if sub.as_any().is::<StringFlag>() {
            "String"
        } else if sub.as_any().is::<IntegerFlag>() {
            "Integer"
        } else if sub.as_any().is::<DoubleFlag>() {
            "Double"
        } else if sub.as_any().is::<BooleanFlag>() {
            "Boolean"
        } else if sub.as_any().is::<UUIDFlag>() {
            "UUID"
        } else if sub.as_any().is::<LocationFlag>() {
            "Location"
        } else if sub.as_any().is::<EnumFlag>() {
            "Enum"
        } else if sub.as_any().is::<StateFlag>() {
            "State"
        } else {
            "Unknown"
        };
        if let Some(FlagValue::Set(items)) = current {
            return (
                format!("{}x {sub_name}", items.len()),
                Some(format!(
                    "Current values:\n{}",
                    items
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                )),
            );
        }
        return (sub_name.to_string(), Some(String::new()));
    }
    let registry = any
        .downcast_ref::<RegistryFlag>()
        .map(RegistryFlag::registry_name)
        .or_else(|| any.is::<GameModeFlag>().then_some("game mode"))
        .or_else(|| any.is::<WeatherTypeFlag>().then_some("weather type"));
    if let Some(name) = registry {
        return (
            current
                .map(|value| flag.display_value(value))
                .unwrap_or_else(|| name.to_string()),
            None,
        );
    }
    if any.is::<LocationFlag>() {
        return if let Some(value) = current.or(default) {
            let text = flag.display_value(value);
            (
                text.clone(),
                Some(format!(
                    "{} value:\n{text}",
                    if current.is_some() {
                        "Current"
                    } else {
                        "Default"
                    }
                )),
            )
        } else {
            ("unset location".to_string(), None)
        };
    }
    // Keep fallback previews on one line, including saved values of unknown flags.
    let display = explicit.map_or_else(|| "null".to_string(), ToString::to_string);
    (shorten(&plain_legacy(&display).replace('\n', "\\n")), None)
}

fn text_length(text: &TextComponent) -> usize {
    text.text().encode_utf16().count() + text.children().iter().map(text_length).sum::<usize>()
}

fn center_and_border(text: TextComponent) -> TextComponent {
    let side = 47usize.saturating_sub(text_length(&text)) / 2;
    let mut out = TextComponent::empty();
    if side > 1 {
        out = out.append(
            TextComponent::colored("-".repeat(side - 1), Color::Yellow).strikethrough(true),
        );
    }
    if side > 0 {
        out = out.append(TextComponent::of(" "));
    }
    out = out.append(text);
    if side > 0 {
        out = out.append(TextComponent::of(" "));
    }
    if side > 1 {
        out = out.append(
            TextComponent::colored("-".repeat(side - 1), Color::Yellow).strikethrough(true),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use wg_core::protection::flags::{SimpleFlagRegistry, builtin};
    use wg_core::text::ClickEvent;

    fn registry() -> SimpleFlagRegistry {
        let registry = SimpleFlagRegistry::new();
        builtin::register_all(&registry);
        registry
    }

    fn helper<'a>(region: &'a ProtectedRegion, registry: &'a dyn FlagRegistry) -> FlagHelper<'a> {
        FlagHelper {
            world: "minecraft:overworld",
            region,
            registry,
            mono_space: false,
            spawn_overlap: false,
            optional_flags: crate::capabilities::OptionalFlags::default(),
            may_set: &|_| true,
            may_set_value: &|_, _| true,
        }
    }

    fn plain(text: &TextComponent) -> String {
        text.text().to_string() + &text.children().iter().map(plain).collect::<String>()
    }

    fn find<'a>(text: &'a TextComponent, content: &str) -> Option<&'a TextComponent> {
        if text.text() == content {
            Some(text)
        } else {
            text.children()
                .iter()
                .find_map(|child| find(child, content))
        }
    }

    #[test]
    fn limited_flags_are_labeled_without_hiding_their_saved_values() {
        let region = ProtectedRegion::global("spawn").unwrap();
        let registry = registry();
        let renderer = helper(&region, &registry);
        region.set_flag(&builtin::WATER_FLOW, Some(FlagValue::State(State::Deny)));
        let water = renderer.line(builtin::WATER_FLOW.as_ref(), false, 3);
        assert!(plain(&water).contains("water-flow [not enforced]"));
        assert_eq!(find(&water, "Deny").unwrap().colour(), Some(Color::White));
        for choice in ["Allow", "Deny"] {
            let value = find(&water, choice).unwrap();
            assert!(value.click_event().is_none());
            assert!(
                value
                    .hover_event()
                    .unwrap()
                    .value
                    .contains("same block as source and destination")
            );
        }
        let ice = renderer.line(builtin::ICE_FORM.as_ref(), false, 3);
        assert!(plain(&ice).contains("ice-form [partial]"));
        assert!(find(&ice, "Allow").unwrap().click_event().is_some());
        let build = renderer.line(builtin::BUILD.as_ref(), false, 1);
        assert!(!plain(&build).contains("[partial]"));
        assert!(!plain(&build).contains("[not enforced]"));
    }

    #[test]
    fn text_flags_suggest_the_exact_java_command_and_keep_full_formatted_hover() {
        let region = ProtectedRegion::global("spawn").unwrap();
        let registry = registry();
        let renderer = helper(&region, &registry);
        let line = renderer.line(builtin::GREET_MESSAGE.as_ref(), false, 4);
        let value = find(&line, "unset string").unwrap();
        let expected = "/rg flag -w \"minecraft:overworld\" -h 4 spawn greeting ";
        assert_eq!(
            value.click_event(),
            Some(&ClickEvent::SuggestCommand(expected.to_string()))
        );
        assert_eq!(value.underlined_value(), Some(true));
        region.set_flag(
            &builtin::GREET_MESSAGE,
            Some(FlagValue::String(
                "§aHello\nabcdefghijklmnopqrstuvwx".to_string(),
            )),
        );
        let line = renderer.line(builtin::GREET_MESSAGE.as_ref(), false, 4);
        let value = find(&line, "Hello\\nabcdefghijklm...").unwrap();
        assert_eq!(value.colour(), Some(Color::White));
        assert!(
            value
                .hover_event()
                .unwrap()
                .value
                .contains("Current value:\n§aHello\nabcdefghijklmnopqrstuvwx")
        );
        let parsed =
            crate::flag_args::FlagArgs::parse(expected.strip_prefix("/rg flag ").unwrap(), false)
                .unwrap();
        assert_eq!(parsed.page, Some(4));
        assert_eq!(parsed.value, None);
    }

    #[test]
    fn fallback_values_are_previewed_without_legacy_colours_or_line_breaks() {
        let flag = UnknownFlag::new("external");
        let value = FlagValue::String("§6Gold\n§eYellow".to_string());
        assert_eq!(
            display_text(&flag, Some(&value), None, Some(&value)),
            ("Gold\\nYellow".to_string(), None)
        );
    }

    #[test]
    fn default_and_inherited_text_are_distinct_from_an_explicit_value() {
        let region = ProtectedRegion::global("spawn").unwrap();
        let parent = ProtectedRegion::global("parent").unwrap();
        region.set_parent(Some(&parent)).unwrap();
        let registry = registry();
        let renderer = helper(&region, &registry);
        let line = renderer.line(builtin::DENY_MESSAGE.as_ref(), false, 1);
        let expected = shorten(&plain_legacy(
            builtin::DENY_MESSAGE
                .default_value()
                .unwrap()
                .as_str()
                .unwrap(),
        ));
        let value = find(&line, &expected).unwrap();
        assert_eq!(value.colour(), Some(Color::DarkGray));
        assert!(
            value
                .hover_event()
                .unwrap()
                .value
                .contains("Default value:")
        );
        parent.set_flag(
            &builtin::GREET_MESSAGE,
            Some(FlagValue::String("Welcome".to_string())),
        );
        let line = renderer.line(builtin::GREET_MESSAGE.as_ref(), false, 1);
        let value = find(&line, "Welcome").unwrap();
        assert_eq!(value.colour(), Some(Color::Gray));
        assert!(
            value
                .hover_event()
                .unwrap()
                .value
                .contains("Inherited value")
        );
        assert!(value.hover_event().unwrap().value.contains("Click to set"));
    }

    #[test]
    fn state_clicks_unset_only_explicit_values_and_dangerous_flags_cannot_be_set() {
        let region = ProtectedRegion::global("spawn").unwrap();
        let parent = ProtectedRegion::global("parent").unwrap();
        region.set_parent(Some(&parent)).unwrap();
        let registry = registry();
        let renderer = helper(&region, &registry);
        parent.set_flag(&builtin::PVP, Some(FlagValue::State(State::Deny)));
        let line = renderer.line(builtin::PVP.as_ref(), false, 2);
        let deny = find(&line, "Deny").unwrap();
        assert_eq!(deny.colour(), Some(Color::Gray));
        assert_eq!(
            deny.click_event(),
            Some(&ClickEvent::RunCommand(
                "/rg flag -w \"minecraft:overworld\" -h 2 spawn pvp DENY".to_string()
            ))
        );
        region.set_flag(&builtin::PVP, Some(FlagValue::State(State::Deny)));
        let line = renderer.line(builtin::PVP.as_ref(), false, 2);
        let deny = find(&line, "Deny").unwrap();
        assert_eq!(deny.colour(), Some(Color::White));
        assert_eq!(
            deny.click_event(),
            Some(&ClickEvent::RunCommand(
                "/rg flag -w \"minecraft:overworld\" -h 2 spawn pvp ".to_string()
            ))
        );
        let line = renderer.line(builtin::BUILD.as_ref(), false, 1);
        assert!(find(&line, "Allow").unwrap().click_event().is_none());
        assert!(
            find(&line, "Allow")
                .unwrap()
                .hover_event()
                .unwrap()
                .value
                .contains("unintended consequences")
        );
    }

    #[test]
    fn numeric_boolean_set_registry_and_location_controls_are_typed() {
        let region = ProtectedRegion::global("spawn").unwrap();
        let registry = registry();
        let renderer = helper(&region, &registry);
        let line = renderer.line(builtin::HEAL_DELAY.as_ref(), false, 3);
        for label in ["0", "1", "5", "[custom]"] {
            assert!(find(&line, label).unwrap().click_event().is_some());
        }
        let number: Arc<dyn Flag> = Arc::new(DoubleFlag::with_suggestions("test-number", &[0.0]));
        region.set_flag(&number, Some(FlagValue::Double(-0.0)));
        let line = renderer.line(number.as_ref(), true, 1);
        assert!(find(&line, "-0.0").is_some());
        assert!(find(&line, "0.0").is_some());
        let flag: Arc<dyn Flag> = Arc::new(BooleanFlag::new("test-bool", None));
        let line = renderer.line(flag.as_ref(), true, 1);
        assert!(find(&line, "True").unwrap().click_event().is_some());
        assert!(find(&line, "False").unwrap().click_event().is_some());
        let line = renderer.line(builtin::BLOCKED_CMDS.as_ref(), false, 1);
        assert!(find(&line, "CommandString").is_some());
        let line = renderer.line(builtin::TELE_LOC.as_ref(), false, 1);
        assert!(find(&line, "unset location").is_some());
        let line = renderer.line(builtin::GAME_MODE.as_ref(), false, 1);
        assert!(find(&line, "game mode").is_some());
    }

    #[test]
    fn read_only_and_unknown_flags_never_offer_edits() {
        let region = ProtectedRegion::global("spawn").unwrap();
        let registry = registry();
        let mut renderer = helper(&region, &registry);
        renderer.may_set = &|_| false;
        renderer.may_set_value = &|_, _| false;
        let line = renderer.line(builtin::GREET_MESSAGE.as_ref(), false, 1);
        assert!(find(&line, "unset string").unwrap().click_event().is_none());
        let line = renderer.line(builtin::PVP.as_ref(), false, 1);
        assert!(find(&line, "Deny").unwrap().click_event().is_none());
        let unknown = UnknownFlag::new("uninstalled-plugin");
        let line = helper(&region, &registry).line(&unknown, true, 1);
        assert_eq!(
            find(&line, "uninstalled-plugin").unwrap().colour(),
            Some(Color::Gray)
        );
        assert!(find(&line, "null").unwrap().click_event().is_none());
    }

    #[test]
    fn pages_use_java_order_sizes_borders_and_cross_world_navigation() {
        let region = ProtectedRegion::global("spawn").unwrap();
        let registry = registry();
        let mut renderer = helper(&region, &registry);
        let page = renderer.page(1).unwrap();
        let text = plain(&page);
        assert!(text.starts_with("--------------- Flags for spawn ---------------\n"));
        assert_eq!(text.lines().count(), 20);
        let next = find(&page, " >>>").unwrap();
        assert_eq!(
            next.click_event(),
            Some(&ClickEvent::RunCommand(
                "/rg flags -w \"minecraft:overworld\" -p 2 spawn".to_string()
            ))
        );
        assert!(renderer.page(0).is_err());
        assert!(renderer.page(999).is_err());
        renderer.spawn_overlap = true;
        assert_eq!(plain(&renderer.page(1).unwrap()).lines().count(), 17);
    }

    #[test]
    fn third_party_flags_get_a_divider_and_their_own_color() {
        let region = ProtectedRegion::global("spawn").unwrap();
        let registry = registry();
        registry
            .register(Arc::new(StringFlag::new("custom-test", None)))
            .unwrap();
        let renderer = helper(&region, &registry);
        let size = registry.get_all().len() + 1;
        let mut text = TextComponent::empty();
        for page in 1..=size.div_ceil(18) {
            text = text.append(renderer.page(page as i64).unwrap());
        }
        assert!(find(&text, "Third-Party Flags").is_some());
        assert_eq!(
            find(&text, "custom-test").unwrap().colour(),
            Some(Color::LightPurple)
        );
    }
}
