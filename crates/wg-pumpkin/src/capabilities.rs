//! Known enforcement gaps in the pinned host. Settable != enforced.
//!
//! Each unsupported flag names what the host is missing, so the reason can be checked
//! against a newer host before the flag is enabled.

pub const RIDE_OPTION: &str = "regions.enable-ride";
pub const SNOWMAN_TRAILS_OPTION: &str = "regions.enable-snowman-trails";

#[derive(Clone, Copy, Debug, Default)]
pub struct OptionalFlags {
    pub ride: bool,
    pub snowman_trails: bool,
}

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

impl OptionalFlags {
    pub fn coverage(self, flag: &str) -> Option<Coverage> {
        use Coverage::Unsupported;
        let flag = flag.strip_suffix("-group").unwrap_or(flag);
        match flag {
            "ride" if !self.ride => Some(Unsupported(
                "Set regions.enable-ride to true in WorldGuard config.yml and restart to enable it.",
            )),
            "snowman-trails" if !self.snowman_trails => Some(Unsupported(
                "Set regions.enable-snowman-trails to true in WorldGuard config.yml and restart to enable it.",
            )),
            _ => coverage(flag),
        }
    }

    pub fn limitation(self, flag: &str) -> Option<&'static str> {
        self.coverage(flag).map(|coverage| coverage.message())
    }

    /// Unsupported flags and their companion group flags cannot be changed.
    pub fn unsupported_reason(self, flag: &str) -> Option<&'static str> {
        match self.coverage(flag) {
            Some(Coverage::Unsupported(reason)) => Some(reason),
            _ => None,
        }
    }
}

fn coverage(flag: &str) -> Option<Coverage> {
    use Coverage::{Partial, Unsupported};
    Some(match flag {
        "potion-splash" => Unsupported(
            "The splash event omits the thrower, and the host ignores changes to individual affected entities.",
        ),
        "block-trampling" | "use-dripleaf" => Unsupported(
            "The host reports no event for stepping on farmland, turtle eggs or dripleaf.",
        ),
        "ravager-grief" => Unsupported(
            "The ravager uses a block-break event with no actor, so the break cannot be identified as ravager griefing.",
        ),
        "entity-painting-destroy" | "entity-item-frame-destroy" => {
            Unsupported("The host declares hanging-entity break events but never fires them.")
        }
        "frosted-ice-form" => Unsupported("The host reports no event when Frost Walker forms ice."),
        "receive-chat" => Unsupported(
            "The host fills a chat event's recipient list with nobody and ignores changes to it.",
        ),
        "natural-health-regen" => Unsupported(
            "The host's health regain event does not say why health was regained, so natural regeneration cannot be told apart from potions and healing.",
        ),
        "enderpearl" | "chorus-fruit-teleport" => {
            Unsupported("The host's teleport event does not say what caused the teleport.")
        }
        "water-flow" | "lava-flow" => Unsupported(
            "The host's liquid flow event reports the same block as source and destination, always names water, and is fired after the destination block was already broken.",
        ),
        "lava-fire" => Unsupported(
            "The host's ignite event carries no world or cause, and lava does not fire it.",
        ),
        "lightning" => Partial(
            "Lightning bolt spawns are checked at the strike position. The host fires no ignition event when a bolt outside a region sets fire inside it.",
        ),
        "copper-fade" | "snow-melt" | "ice-melt" | "frosted-ice-melt" | "soil-dry"
        | "coral-fade" => Unsupported("The host declares a block fade event but never fires it."),
        "grass-growth" | "mycelium-spread" | "vine-growth" | "rock-growth" | "mushroom-growth"
        | "sculk-growth" => Unsupported(
            "The host fires its block spread event only for fire, and its sculk bloom event not at all.",
        ),
        "item-frame-rotation" => Unsupported(
            "The host does not expose what an item frame holds, so turning its item cannot be told apart from other use; frames follow build.",
        ),
        "enderdragon-block-damage" => Unsupported(
            "The dragon removes blocks directly without a cancellable event identifying the dragon as the cause.",
        ),
        "wither-damage" => Partial(
            "The host reports the wither's body explosion, but its separate block-clearing attack makes direct terrain changes.",
        ),
        "creeper-explosion" => Partial(
            "Blocks and living victims are checked, using the creeper's current player target when available. Non-living victims can bypass the host damage event.",
        ),
        "tnt" => Partial(
            "Checks TNT interaction and explosions from new primed TNT, TNT minecarts and sulfur cubes. TNT restored from storage has no spawn notification, and the blast carries no igniter.",
        ),
        "interact" => Partial(
            "Right-clicked blocks are classified with Java's material lists, and right-clicked entities with Java's entity classes. Blocks those lists do not mark as changed by a click are not checked.",
        ),
        "respawn-anchors" => Partial(
            "Checked when Java clients use respawn anchors. The host's Bedrock block-use path bypasses the interaction event.",
        ),
        "vehicle-place" => Partial(
            "Checked when a player uses a boat or minecart item on a block. Using a boat while aiming at nothing but water or air is not covered.",
        ),
        "lighter" => Partial(
            "Checked when a player uses flint and steel or a fire charge on a block. Dispensers and other ignition sources are not covered.",
        ),
        "item-pickup" => Partial(
            "Ordinary items are checked at the collector's position. Arrows and tridents are checked at the projectile's position before pickup. Experience orbs have no cancellable pickup event.",
        ),
        "exp-drops" => Partial(
            "Checks experience from broken blocks. The host discards changes to the death event's experience value, and fishing and experience bottles do not expose mutable experience drops.",
        ),
        "item-drop" => Partial(
            "Only held-item drop and drop-stack events are checked; other inventory and container drop paths are not protected.",
        ),
        "damage-animals" => Partial(
            "Direct and projectile attacks by players are checked against a fixed list of non-hostile entity types; entity types outside that list are not protected.",
        ),
        "mob-damage" => Partial(
            "Checks direct living mob attacks and wither status damage. The regional rule exempts tameable direct attackers, and projectile checks require a shooter the host can resolve.",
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
        "time-lock" => Partial(
            "The locked time is set when a player enters the region. A world-wide time change such as /time set reaches every player until they enter the region again.",
        ),
        "mob-spawning" | "deny-spawn" => Partial(
            "Spawn eggs, mob buckets, spawners and /summon are checked. The main natural spawner and some other paths insert creatures directly without a spawn event, and spawners and /summon skip mobs the host also creates by conversion or block builds.",
        ),
        "use" => Partial(
            "Right-clicked blocks are classified with Java's material lists. Blocks those lists do not mark as changed by a click are not checked.",
        ),
        "chest-access" => Partial(
            "Checks right-clicks and cancellable inventory opens at recognized container blocks. The host does not provide a block position for all inventory interactions.",
        ),
        "crop-growth" => Partial(
            "Natural crop-growth events are checked; bonemeal and other uninstrumented growth paths are not protected.",
        ),
        "spawn" => Partial(
            "Used by /rg teleport -s and for overworld deaths that already resolve to an overworld respawn. The pre-respawn callback can change coordinates, but has no world or rotation field.",
        ),
        "weather-lock" => Unsupported(
            "The host stores the per-player override but sends world weather to every player regardless of it.",
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn critical_unsupported_and_partial_flags_have_honest_diagnostics() {
        let options = OptionalFlags::default();
        for name in [
            "chest-access",
            "water-flow",
            "ice-form",
            "creeper-explosion",
            "mob-spawning",
            "spawn",
        ] {
            assert!(options.limitation(name).is_some(), "{name}");
        }
        assert!(options.limitation("greeting").is_none());
        assert!(options.limitation("build").is_none());
        assert!(options.limitation("other-explosion").is_none());
        assert!(options.limitation("ghast-fireball").is_none());
        assert!(options.limitation("pistons").is_none());
        assert!(options.unsupported_reason("water-flow").is_some());
        assert!(options.unsupported_reason("water-flow-group").is_some());
        assert!(options.unsupported_reason("fire-spread").is_none());
        assert!(matches!(
            options.coverage("wither-damage"),
            Some(Coverage::Partial(_))
        ));
        assert!(options.unsupported_reason("weather-lock").is_some());
    }

    #[test]
    fn optional_flags_and_their_groups_are_only_available_when_enabled() {
        let off = OptionalFlags::default();
        assert!(
            off.unsupported_reason("ride")
                .unwrap()
                .contains(RIDE_OPTION)
        );
        assert!(off.unsupported_reason("ride-group").is_some());
        assert!(
            off.unsupported_reason("snowman-trails")
                .unwrap()
                .contains(SNOWMAN_TRAILS_OPTION)
        );
        assert!(off.unsupported_reason("snowman-trails-group").is_some());

        let ride = OptionalFlags { ride: true, ..off };
        assert!(ride.unsupported_reason("ride").is_none());
        assert!(ride.unsupported_reason("snowman-trails").is_some());
        let snow = OptionalFlags {
            snowman_trails: true,
            ..off
        };
        assert!(snow.unsupported_reason("ride").is_some());
        assert!(snow.unsupported_reason("snowman-trails").is_none());
    }
}
