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
            "The host's potion splash event does not say who threw the potion, which is the cause Java tests.",
        ),
        "block-trampling" | "use-dripleaf" => Unsupported(
            "The host reports no event for stepping on farmland, turtle eggs or dripleaf.",
        ),
        "ravager-grief" => Unsupported("The host reports no event when a ravager breaks blocks."),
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
        "nonplayer-protection-domains" => {
            Unsupported("Non-player causes are not given protection domains by this port.")
        }
        "water-flow" | "lava-flow" => Unsupported(
            "The host's liquid flow event reports the same block as source and destination, always names water, and is fired after the destination block was already broken.",
        ),
        "lava-fire" => Unsupported(
            "The host's ignite event carries no world or cause, and lava does not fire it.",
        ),
        "lightning" => {
            Unsupported("The host's lightning strike event does not say which world it is in.")
        }
        "copper-fade" | "snow-melt" | "ice-melt" | "frosted-ice-melt" | "soil-dry"
        | "coral-fade" => Unsupported("The host declares a block fade event but never fires it."),
        "grass-growth" | "mycelium-spread" | "vine-growth" | "rock-growth" | "mushroom-growth"
        | "sculk-growth" => Unsupported(
            "The host fires its block spread event only for fire, and its sculk bloom event not at all.",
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
        "creeper-explosion" => Partial(
            "Explosions are attributed to the creeper's position: the host does not report whom a creeper was chasing.",
        ),
        "tnt" => Partial(
            "The host removes TNT before reporting its explosion, so only TNT primed from a TNT block or a TNT minecart is recognised; summoned TNT counts as another explosion. Explosions are attributed to the TNT's position because the host does not report who lit it.",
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
        "spawn" => Partial(
            "Used by /rg teleport -s. The host's respawn event cannot change where a player respawns.",
        ),
        "weather-lock" => Partial(
            "The host's player weather has only clear and downfall, so thunder is shown as downfall.",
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
            "fire-spread",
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
