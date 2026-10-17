//! Rendering [`wg_core`] text components for Pumpkin.
//!
//! `wg-core` builds messages as trees of styled components, exactly as
//! WorldGuard's `TextComponent` does. Pumpkin's component type is a richer
//! resource with no flat converter, and the two models do not line up field for
//! field (`wg-core` keeps a single `Option<Color>`, Pumpkin takes a named or
//! RGB colour plus separate decoration flags).
//!
//! Pumpkin does, however, parse legacy section-sign strings into a component
//! tree, so the bridge is the same one WorldGuard itself uses for plain-string
//! flags: render the `wg-core` component back down to a legacy string and let
//! Pumpkin re-parse it. That keeps this file small and means styling that
//! `wg-core` understands survives the round trip without a field-by-field
//! mapping that would silently drop anything the two models disagree on.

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
///
/// Click and hover events are dropped: Pumpkin's parser builds them from the
/// legacy string, and legacy has no encoding for them. Flags that set them
/// still display their text; only the interactive behaviour is lost.
pub fn to_pumpkin(component: &wg_core::text::TextComponent) -> PumpkinText {
    let mut legacy = String::new();
    to_legacy(component, &mut legacy);
    PumpkinText::from_legacy_string(&legacy)
}

/// Render a `wg-core` component to a legacy string, for the raw-send paths.
pub fn to_legacy_string(component: &wg_core::text::TextComponent) -> String {
    let mut legacy = String::new();
    to_legacy(component, &mut legacy);
    legacy
}
