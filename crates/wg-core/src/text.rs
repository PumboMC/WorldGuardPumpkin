//! The text component tree used for all user-facing output.
//!
//! WorldGuard builds its output from Adventure/Kyori `TextComponent`s.
//! `wg-core` cannot depend on the Pumpkin plugin API, so it carries its own
//! equivalent; `wg-pumpkin` converts it to the server's component type when
//! sending. The model covers exactly the operations WorldGuard performs:
//! text with a colour and decorations, child components, click actions and
//! hover text.

use std::fmt;

/// The sixteen Minecraft chat colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    Black,
    DarkBlue,
    DarkGreen,
    DarkAqua,
    DarkRed,
    DarkPurple,
    Gold,
    Gray,
    DarkGray,
    Blue,
    Green,
    Aqua,
    Red,
    LightPurple,
    Yellow,
    White,
}

impl Color {
    /// The legacy formatting code, as in `§a`.
    pub fn legacy_code(&self) -> char {
        match self {
            Color::Black => '0',
            Color::DarkBlue => '1',
            Color::DarkGreen => '2',
            Color::DarkAqua => '3',
            Color::DarkRed => '4',
            Color::DarkPurple => '5',
            Color::Gold => '6',
            Color::Gray => '7',
            Color::DarkGray => '8',
            Color::Blue => '9',
            Color::Green => 'a',
            Color::Aqua => 'b',
            Color::Red => 'c',
            Color::LightPurple => 'd',
            Color::Yellow => 'e',
            Color::White => 'f',
        }
    }

    /// The name WorldGuard uses in text, e.g. `GRAY`.
    pub fn name(&self) -> &'static str {
        match self {
            Color::Black => "BLACK",
            Color::DarkBlue => "DARK_BLUE",
            Color::DarkGreen => "DARK_GREEN",
            Color::DarkAqua => "DARK_AQUA",
            Color::DarkRed => "DARK_RED",
            Color::DarkPurple => "DARK_PURPLE",
            Color::Gold => "GOLD",
            Color::Gray => "GRAY",
            Color::DarkGray => "DARK_GRAY",
            Color::Blue => "BLUE",
            Color::Green => "GREEN",
            Color::Aqua => "AQUA",
            Color::Red => "RED",
            Color::LightPurple => "LIGHT_PURPLE",
            Color::Yellow => "YELLOW",
            Color::White => "WHITE",
        }
    }
}

/// A click action, mirroring Adventure's `ClickEvent.Action`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClickEvent {
    RunCommand(String),
    SuggestCommand(String),
    OpenUrl(String),
}

/// Hover content. WorldGuard only ever shows text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverEvent {
    pub value: String,
}

/// A component of a chat message.
///
/// The mutating builder methods return `self` by value, matching Adventure's
/// fluent style, which WorldGuard's printouts rely on heavily.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextComponent {
    text: String,
    color: Option<Color>,
    bold: Option<bool>,
    italic: Option<bool>,
    underlined: Option<bool>,
    strikethrough: Option<bool>,
    obfuscated: Option<bool>,
    click: Option<ClickEvent>,
    hover: Option<HoverEvent>,
    children: Vec<TextComponent>,
}

impl TextComponent {
    /// An empty component.
    pub fn empty() -> Self {
        Self::default()
    }

    /// A component containing `text`.
    pub fn of(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// A component containing `text` in `color`.
    pub fn colored(text: impl Into<String>, color: Color) -> Self {
        Self::of(text).with_color(color)
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn colour(&self) -> Option<Color> {
        self.color
    }

    pub fn click_event(&self) -> Option<&ClickEvent> {
        self.click.as_ref()
    }

    pub fn hover_event(&self) -> Option<&HoverEvent> {
        self.hover.as_ref()
    }

    pub fn children(&self) -> &[TextComponent] {
        &self.children
    }

    pub fn bold_value(&self) -> Option<bool> {
        self.bold
    }
    pub fn italic_value(&self) -> Option<bool> {
        self.italic
    }
    pub fn underlined_value(&self) -> Option<bool> {
        self.underlined
    }
    pub fn strikethrough_value(&self) -> Option<bool> {
        self.strikethrough
    }
    pub fn obfuscated_value(&self) -> Option<bool> {
        self.obfuscated
    }

    pub fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn without_color(mut self) -> Self {
        self.color = None;
        self
    }

    pub fn bold(mut self, bold: bool) -> Self {
        self.bold = Some(bold);
        self
    }

    pub fn italic(mut self, italic: bool) -> Self {
        self.italic = Some(italic);
        self
    }

    pub fn underlined(mut self, underlined: bool) -> Self {
        self.underlined = Some(underlined);
        self
    }

    pub fn strikethrough(mut self, value: bool) -> Self {
        self.strikethrough = Some(value);
        self
    }

    pub fn obfuscated(mut self, value: bool) -> Self {
        self.obfuscated = Some(value);
        self
    }

    pub fn click_run_command(self, command: impl Into<String>) -> Self {
        self.with_click(ClickEvent::RunCommand(command.into()))
    }

    pub fn click_suggest_command(self, command: impl Into<String>) -> Self {
        self.with_click(ClickEvent::SuggestCommand(command.into()))
    }

    pub fn click_open_url(self, url: impl Into<String>) -> Self {
        self.with_click(ClickEvent::OpenUrl(url.into()))
    }

    pub fn with_click(mut self, click: ClickEvent) -> Self {
        self.click = Some(click);
        self
    }

    pub fn hover_text(self, value: impl Into<String>) -> Self {
        self.with_hover(HoverEvent {
            value: value.into(),
        })
    }

    pub fn with_hover(mut self, hover: HoverEvent) -> Self {
        self.hover = Some(hover);
        self
    }

    /// Append a child component.
    pub fn append(mut self, child: TextComponent) -> Self {
        self.children.push(child);
        self
    }

    /// Append plain text to this component's own text run.
    pub fn append_text(mut self, text: &str) -> Self {
        self.text.push_str(text);
        self
    }

    /// Whether this component has neither text nor children.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.children.is_empty()
    }

    /// The plain text of this component and all descendants, with no styling.
    pub fn plain(&self) -> String {
        let mut out = self.text.clone();
        for child in &self.children {
            out.push_str(&child.plain());
        }
        out
    }

    /// Depth-first iteration over this component and its descendants.
    pub fn walk(&self) -> Vec<&TextComponent> {
        let mut out = vec![self];
        for child in &self.children {
            out.extend(child.walk());
        }
        out
    }
}

impl fmt::Display for TextComponent {
    /// Renders to a legacy `§`-coded string, which is what WorldGuard's
    /// `printRaw` equivalent expects for the monospaced (non-player) senders
    /// used by `tryMonoSpacing`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(color) = self.color {
            write!(f, "§{}", color.legacy_code())?;
        }
        if self.bold == Some(true) {
            f.write_str("§l")?;
        }
        if self.italic == Some(true) {
            f.write_str("§o")?;
        }
        if self.underlined == Some(true) {
            f.write_str("§n")?;
        }
        if self.strikethrough == Some(true) {
            f.write_str("§m")?;
        }
        if self.obfuscated == Some(true) {
            f.write_str("§k")?;
        }
        f.write_str(&self.text)?;
        for child in &self.children {
            write!(f, "{child}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_concatenates_children() {
        let c = TextComponent::colored("Hello ", Color::Gold)
            .append(TextComponent::colored("world", Color::Red));
        assert_eq!(c.plain(), "Hello world");
    }

    #[test]
    fn legacy_rendering_emits_codes() {
        let c = TextComponent::colored("Red", Color::Red).bold(true);
        assert_eq!(c.to_string(), "§c§lRed");
    }

    #[test]
    fn legacy_codes_match_minecraft_colours() {
        assert_eq!(Color::Aqua.legacy_code(), 'b');
        assert_eq!(Color::DarkPurple.legacy_code(), '5');
        assert_eq!(Color::White.legacy_code(), 'f');
    }

    #[test]
    fn click_and_hover_are_retained() {
        let c = TextComponent::of("/rg flags")
            .click_run_command("/rg flags")
            .hover_text("Click me");
        assert_eq!(
            c.click_event(),
            Some(&ClickEvent::RunCommand("/rg flags".into()))
        );
        assert_eq!(c.hover_event().unwrap().value, "Click me");
    }

    #[test]
    fn walk_visits_depth_first() {
        let c = TextComponent::of("a")
            .append(TextComponent::of("b"))
            .append(TextComponent::of("c"));
        let texts: Vec<&str> = c.walk().iter().map(|c| c.text()).collect();
        assert_eq!(texts, vec!["a", "b", "c"]);
    }

    #[test]
    fn emptiness_checks_text_and_children() {
        assert!(TextComponent::empty().is_empty());
        assert!(!TextComponent::of("x").is_empty());
        assert!(
            !TextComponent::empty()
                .append(TextComponent::of("x"))
                .is_empty()
        );
    }
}
