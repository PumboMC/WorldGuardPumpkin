//! Preserves component structure and interactions across the host boundary.

use pumpkin_plugin_api::text::TextComponent as PumpkinText;

/// Render a `wg-core` component to a legacy section-sign string.
fn to_legacy(component: &wg_core::text::TextComponent, out: &mut String) {
    // The colour prefix goes before the text, matching `TextComponent#toLegacy`.
    if let Some(color) = component.colour() {
        out.push('\u{a7}');
        out.push(color.legacy_code());
    }
    out.push_str(component.text());
    for child in component.children() {
        to_legacy(child, out);
    }
}

/// Convert a `wg-core` component into Pumpkin's.
pub fn to_pumpkin(component: &wg_core::text::TextComponent) -> PumpkinText {
    use pumpkin_plugin_api::text::NamedColor;
    use wg_core::text::{ClickEvent, Color};
    let mut text = PumpkinText::from_legacy_string(component.text());
    if let Some(color) = component.colour() {
        text = text.color_named(match color {
            Color::Black => NamedColor::Black,
            Color::DarkBlue => NamedColor::DarkBlue,
            Color::DarkGreen => NamedColor::DarkGreen,
            Color::DarkAqua => NamedColor::DarkAqua,
            Color::DarkRed => NamedColor::DarkRed,
            Color::DarkPurple => NamedColor::DarkPurple,
            Color::Gold => NamedColor::Gold,
            Color::Gray => NamedColor::Gray,
            Color::DarkGray => NamedColor::DarkGray,
            Color::Blue => NamedColor::Blue,
            Color::Green => NamedColor::Green,
            Color::Aqua => NamedColor::Aqua,
            Color::Red => NamedColor::Red,
            Color::LightPurple => NamedColor::LightPurple,
            Color::Yellow => NamedColor::Yellow,
            Color::White => NamedColor::White,
        });
    }
    if let Some(value) = component.bold_value() {
        text = text.bold(value);
    }
    if let Some(value) = component.italic_value() {
        text = text.italic(value);
    }
    if let Some(value) = component.underlined_value() {
        text = text.underlined(value);
    }
    if let Some(value) = component.strikethrough_value() {
        text = text.strikethrough(value);
    }
    if let Some(value) = component.obfuscated_value() {
        text = text.obfuscated(value);
    }
    if let Some(click) = component.click_event() {
        text = match click {
            ClickEvent::RunCommand(command) => text.click_run_command(command),
            ClickEvent::SuggestCommand(command) => text.click_suggest_command(command),
            ClickEvent::OpenUrl(url) => text.click_open_url(url),
        };
    }
    if let Some(hover) = component.hover_event() {
        text = text.hover_show_text(PumpkinText::from_legacy_string(&hover.value));
    }
    for child in component.children() {
        text = text.add_child(to_pumpkin(child));
    }
    text
}

/// Render a `wg-core` component to a legacy string, for the raw-send paths.
pub fn to_legacy_string(component: &wg_core::text::TextComponent) -> String {
    let mut legacy = String::new();
    to_legacy(component, &mut legacy);
    legacy
}
