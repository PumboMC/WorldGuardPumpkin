//! Known enforcement gaps in the pinned public host. Settable != enforced.

pub enum Coverage {
    Unsupported(&'static str),
    Partial(&'static str),
}

impl Coverage {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Unsupported(message) | Self::Partial(message) => message,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Unsupported(_) => "not enforced",
            Self::Partial(_) => "partial",
        }
    }
}

pub fn coverage(flag: &str) -> Option<Coverage> {
    use Coverage::{Partial, Unsupported};
    Some(match flag {
        "vehicle-place"
        | "vehicle-destroy"
        | "lighter"
        | "ride"
        | "potion-splash"
        | "item-frame-rotation"
        | "block-trampling"
        | "firework-damage"
        | "use-dripleaf"
        | "wind-charge-burst"
        | "item-pickup"
        | "exp-drops"
        | "enderdragon-block-damage"
        | "breeze-charge-explosion"
        | "wither-damage"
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
        | "nonplayer-protection-domains" => Unsupported(
            "This flag is not enforced in this Pumpkin port. Do not rely on it for protection.",
        ),
        "water-flow" | "lava-flow" | "ghast-fireball" | "lava-fire" | "lightning" | "ice-form"
        | "snow-fall" | "copper-fade" | "snow-melt" | "ice-melt" | "frosted-ice-melt"
        | "soil-dry" | "coral-fade" | "grass-growth" | "mycelium-spread" | "vine-growth"
        | "rock-growth" | "mushroom-growth" | "sculk-growth" => Unsupported(
            "The public host lacks a classifiable event/world or does not fire this cause. This flag is not currently enforced.",
        ),
        "fire-spread" => Partial(
            "Host fire-spread and block-burn events are checked. Other ignition paths and Java's adjacent-fire removal are not covered.",
        ),
        "creeper-explosion" | "other-explosion" => Unsupported(
            "The host omits reliable explosion world, source and affected blocks. These explosion flags are not enforced.",
        ),
        "tnt" => Partial(
            "Only right-click interaction with a TNT block is checked. Explosion damage, redstone and other ignition paths are not protected.",
        ),
        "interact" | "respawn-anchors" | "use-anvil" => Partial(
            "Only known right-click block interactions are checked. Item use, sneak-placement and entity interactions are not fully distinguished.",
        ),
        "item-drop" => Partial(
            "Only held-item drop and drop-stack events are checked; other inventory and container drop paths are not protected.",
        ),
        "damage-animals" => Partial(
            "Only direct player attacks against recognized non-hostile entities are checked. Projectiles and unclassified entities are not protected.",
        ),
        "mob-damage" => Partial(
            "Only direct attacks by recognized non-tameable mobs and wither status damage are checked. Projectiles and tameable mobs are not covered.",
        ),
        "enderman-grief" => Partial(
            "Only the host's cancellable enderman block-pickup path is checked. Enderman block placement is not protected.",
        ),
        "lava-harden" => Partial(
            "Only the pinned host's basalt formation path, on a single-world server, is checked.",
        ),
        "mob-spawning" | "deny-spawn" => Partial(
            "Only the host's classified creature-spawn events are checked (egg/bucket paths); generic spawning is not covered.",
        ),
        "use" | "chest-access" => Partial(
            "Only known block interactions are classified; held-item context and complete interaction coverage are unavailable.",
        ),
        "crop-growth" => Partial(
            "Natural crop-growth events are checked; bonemeal and other uninstrumented growth paths are not protected.",
        ),
        "moisture-change" => Partial(
            "Moisture events are checked; dry farmland converting directly to dirt is not protected.",
        ),
        "leaf-decay" => Partial(
            "The host's natural leaf-decay event is checked, not every path that destroys leaves.",
        ),
        "spawn" => {
            Partial("Used by /rg spawn; automatic player respawn override is not implemented.")
        }
        "weather-lock" => Partial("Thunder is mapped to downfall by the v0.1 host API."),
        _ => return None,
    })
}

pub fn limitation(flag: &str) -> Option<&'static str> {
    coverage(flag).map(|coverage| coverage.message())
}

/// Unsupported flags and their companion group flags cannot be changed.
pub fn unsupported_reason(flag: &str) -> Option<&'static str> {
    let flag = flag.strip_suffix("-group").unwrap_or(flag);
    match coverage(flag) {
        Some(Coverage::Unsupported(reason)) => Some(reason),
        _ => None,
    }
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
        assert!(unsupported_reason("water-flow").is_some());
        assert!(unsupported_reason("water-flow-group").is_some());
        assert!(unsupported_reason("fire-spread").is_none());
    }
}
