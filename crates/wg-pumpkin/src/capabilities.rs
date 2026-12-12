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
        "potion-splash"
        | "block-trampling"
        | "firework-damage"
        | "use-dripleaf"
        | "ravager-grief"
        | "entity-painting-destroy"
        | "entity-item-frame-destroy"
        | "frosted-ice-form"
        | "receive-chat"
        | "natural-health-regen"
        | "enderpearl"
        | "chorus-fruit-teleport"
        | "nonplayer-protection-domains" => Unsupported(
            "This flag is not enforced in this Pumpkin port. Do not rely on it for protection.",
        ),
        "water-flow" | "lava-flow" | "lava-fire" | "lightning" | "copper-fade" | "snow-melt"
        | "ice-melt" | "frosted-ice-melt" | "soil-dry" | "coral-fade" | "grass-growth"
        | "mycelium-spread" | "vine-growth" | "rock-growth" | "mushroom-growth"
        | "sculk-growth" => Unsupported(
            "The public host lacks a classifiable event/world or does not fire this cause. This flag is not currently enforced.",
        ),
        "fire-spread" => Partial(
            "Fire spreading and blocks burning are checked. Java's removal of nearby fire after a refused burn is not reproduced.",
        ),
        "item-frame-rotation" => Unsupported(
            "The host does not expose what an item frame holds, so turning its item cannot be told apart from other use; frames follow build.",
        ),
        "enderdragon-block-damage" | "wither-damage" => Unsupported(
            "The host never reports an explosion or block change caused by this entity, so this flag is not enforced.",
        ),
        "creeper-explosion" | "tnt" => Partial(
            "Explosions are attributed to the exploding entity's position: the host does not report who lit TNT or whom a creeper was chasing.",
        ),
        "interact" | "respawn-anchors" | "use-anvil" => Partial(
            "Right-clicked blocks are classified with Java's material lists, and right-clicked entities with Java's entity classes. Blocks those lists do not mark as changed by a click are not checked.",
        ),
        "vehicle-place" => Partial(
            "Checked when a player uses a boat or minecart item on a block. Using a boat while aiming at nothing but water or air is not covered.",
        ),
        "lighter" => Partial(
            "Checked when a player uses flint and steel or a fire charge on a block. Dispensers and other ignition sources are not covered.",
        ),
        "item-pickup" => Partial(
            "Checked where the collecting player or mob stands, because the host does not say which item entity is collected. Experience orbs, arrows and tridents are picked up before the host asks.",
        ),
        "exp-drops" => Partial(
            "Experience from broken blocks is removed. Mob deaths, fishing and experience bottles are not covered: the host does not let a plugin change their experience.",
        ),
        "item-drop" => Partial(
            "Only held-item drop and drop-stack events are checked; other inventory and container drop paths are not protected.",
        ),
        "damage-animals" => Partial(
            "Direct and projectile attacks by players are checked against a fixed list of non-hostile entity types; entity types outside that list are not protected.",
        ),
        "mob-damage" => Partial(
            "Mob projectiles, wither status damage and direct attacks by a fixed list of non-tameable mobs are checked; direct attacks by other mob types are not.",
        ),
        "enderman-grief" => Partial(
            "Only the host's cancellable enderman block-pickup path is checked. Enderman block placement is not protected.",
        ),
        "ice-form" => Partial(
            "Water freezing into ice is checked. Water next to blue ice is treated as forming brittle ice, which has no flag, because the host does not report the new block.",
        ),
        "lava-harden" => Partial(
            "Only basalt formation reaches the host's event; lava turning into obsidian, cobblestone or stone is not covered.",
        ),
        "mob-spawning" | "deny-spawn" => Partial(
            "Spawn eggs, dispensed eggs and mob buckets are checked. Natural spawning, spawners and /summon do not reach the host's creature spawn event.",
        ),
        "use" | "chest-access" => Partial(
            "Right-clicked blocks are classified with Java's material lists. Blocks those lists do not mark as changed by a click are not checked.",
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
            "water-flow",
            "fire-spread",
            "creeper-explosion",
            "mob-spawning",
            "spawn",
        ] {
            assert!(limitation(name).is_some(), "{name}");
        }
        assert!(limitation("greeting").is_none());
        assert!(limitation("build").is_none());
        assert!(limitation("other-explosion").is_none());
        assert!(limitation("ghast-fireball").is_none());
        assert!(limitation("pistons").is_none());
        assert!(unsupported_reason("water-flow").is_some());
        assert!(unsupported_reason("water-flow-group").is_some());
        assert!(unsupported_reason("fire-spread").is_none());
    }
}
