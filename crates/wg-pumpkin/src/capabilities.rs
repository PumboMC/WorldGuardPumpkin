//! Known enforcement gaps in the pinned public host. Settable != enforced.

pub fn limitation(flag: &str) -> Option<&'static str> {
    Some(match flag {
        "interact"
        | "damage-animals"
        | "respawn-anchors"
        | "tnt"
        | "vehicle-place"
        | "vehicle-destroy"
        | "lighter"
        | "ride"
        | "potion-splash"
        | "item-frame-rotation"
        | "block-trampling"
        | "firework-damage"
        | "use-anvil"
        | "use-dripleaf"
        | "wind-charge-burst"
        | "item-pickup"
        | "item-drop"
        | "exp-drops"
        | "mob-damage"
        | "enderdragon-block-damage"
        | "breeze-charge-explosion"
        | "wither-damage"
        | "enderman-grief"
        | "snowman-trails"
        | "ravager-grief"
        | "entity-painting-destroy"
        | "entity-item-frame-destroy"
        | "pistons"
        | "frosted-ice-form"
        | "receive-chat"
        | "natural-health-regen"
        | "natural-hunger-drain"
        | "enderpearl"
        | "chorus-fruit-teleport"
        | "nonplayer-protection-domains" => {
            "This flag has no complete live enforcement in this Pumpkin port. Do not rely on it for protection."
        }
        "water-flow" | "lava-flow" | "ghast-fireball" | "lava-fire" | "lightning" | "ice-form"
        | "snow-fall" | "copper-fade" | "snow-melt" | "ice-melt" | "frosted-ice-melt"
        | "soil-dry" | "coral-fade" | "grass-growth" | "mycelium-spread" | "vine-growth"
        | "rock-growth" | "mushroom-growth" | "sculk-growth" => {
            "The public host lacks a classifiable event/world or does not fire this cause. This flag is not currently enforced."
        }
        "fire-spread" => {
            "Only fire spread is checked; the separate block-burning path lacks a target location and is not protected."
        }
        "creeper-explosion" | "other-explosion" => {
            "Only the center in a single-world server is checked. Blast boundaries, entity damage and multi-world blasts are not protected."
        }
        "lava-harden" => {
            "Only the pinned host's basalt formation path, on a single-world server, is checked."
        }
        "mob-spawning" | "deny-spawn" => {
            "Only the host's classified creature-spawn events are checked (egg/bucket paths); generic spawning is not covered."
        }
        "use" | "chest-access" => {
            "Only known block interactions are classified; held-item context and complete interaction coverage are unavailable."
        }
        "spawn" => "Used by /rg spawn; automatic player respawn override is not implemented.",
        "weather-lock" => "Thunder is mapped to downfall by the v0.1 host API.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn critical_unsupported_and_partial_flags_have_honest_diagnostics() {
        for name in [
            "chest-access",
            "pistons",
            "water-flow",
            "fire-spread",
            "other-explosion",
            "mob-spawning",
            "spawn",
        ] {
            assert!(limitation(name).is_some(), "{name}");
        }
        assert!(limitation("greeting").is_none());
        assert!(limitation("build").is_none());
    }
}
