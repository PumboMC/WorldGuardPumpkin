# Protection coverage

Target: Pumpkin `0.2.1+26.3-26.51`, commit
`224f9f8144ca53a8d0800acb87607d714196e2a6`, WIT v0.1 tree
`5aeec84177a489e920a22532e5aff2b5f9279c1b`.

This port is not a complete production protection boundary. A saved flag is not
proof of enforcement. The helper marks known gaps visibly; its diagnostic source
is `crates/wg-pumpkin/src/capabilities.rs`.

Fully unsupported flags cannot be changed using `/rg flag` or the interactive
flag helper. Existing saved values remain visible but are not enforced. Partial
flags remain configurable and show a warning explaining their limitations.

## Partial flag coverage

| Flags | Covered paths and remaining gaps |
| --- | --- |
| `interact`, `use`, `chest-access`, `use-anvil`, `respawn-anchors` | Recognized right-click blocks only. The event does not distinguish effective block use from every held-item or sneak-placement action. Entity interactions are not covered. |
| `tnt` | Right-click TNT interaction only. Redstone ignition, explosion damage and blast boundaries are not protected. |
| `item-drop` | Held-item drop/drop-stack only; other inventory/container paths may bypass the event. |
| `damage-animals` | Direct player attacks on recognized non-hostile entities. Projectiles and unclassified types are not covered. |
| `mob-damage` | Direct attacks by recognized non-tameable mobs and wither status damage. Projectile and tameable-mob cases are not covered. |
| `enderman-grief` | Block pickup at the target region; placement lacks a corresponding host event. |
| `fire-spread` | Host fire spread and block burning. Other ignition paths and Java's removal of adjacent fire after a denied burn are not reproduced. |
| `mob-spawning`, `deny-spawn` | Classified creature events, currently egg/bucket paths, not generic or natural spawning. |
| `lava-harden` | Basalt formation on a single-world server. Obsidian/cobblestone formation and multiple-world cases are not covered. |
| `crop-growth` | Event-backed natural crop growth, not bonemeal or every growth path. |
| `moisture-change` | Moisture updates, not dry farmland converting directly to dirt. |
| `leaf-decay` | Natural leaf-decay events, not every destruction path. |
| `spawn` | `/rg spawn`, not automatic respawn override. |
| `weather-lock` | Clear/downfall only; thunder is mapped to downfall. |

## Flags not enforced

- **Fluids and explosions:** `water-flow`, `lava-flow`, `creeper-explosion`,
  `other-explosion`, `ghast-fireball`, `breeze-charge-explosion`,
  `enderdragon-block-damage`, `wither-damage`.
- **Interaction and damage:** `lighter`, `ride`, `potion-splash`,
  `item-frame-rotation`, `block-trampling`, `firework-damage`, `use-dripleaf`,
  `wind-charge-burst`, `vehicle-place`, `vehicle-destroy`,
  `entity-painting-destroy`, `entity-item-frame-destroy`.
- **Items and mob behavior:** `item-pickup`, `exp-drops`, `snowman-trails`,
  `ravager-grief`, `nonplayer-protection-domains`.
- **Nature:** `pistons`, `lava-fire`, `lightning`, `ice-form`, `snow-fall`,
  `snow-melt`, `ice-melt`, `frosted-ice-form`, `frosted-ice-melt`, `copper-fade`,
  `soil-dry`, `coral-fade`, `grass-growth`, `mycelium-spread`, `vine-growth`,
  `rock-growth`, `mushroom-growth`, `sculk-growth`.
- **Player behavior:** `receive-chat`, `natural-health-regen`,
  `natural-hunger-drain`, `enderpearl`, `chorus-fruit-teleport`.

The fluid event lacks world/material information and does not identify a reliable
source; some block mutations occur before cancellation. Explosion events omit a
reliable source, world and affected-block list. The plugin no longer combines
unrelated explosion flags as a substitute for source classification. These need
better host hooks, not just an additional plugin listener.

## Global configuration

The generic player-damage handler applies the configured fall, lava, fire,
lightning, drowning, suffocation, contact, void and explosion damage switches to
their matching damage types. Direct recognized mob damage and enderman block
pickup also have global controls. These are separate from region bypass.

Many other Java-style configuration options are parsed for compatibility but
have no live consumer. Do not assume that a global switch works because a
similarly named region flag works. Remaining areas include global explosion and
fire/flow controls, physics, sponge simulation, potion/item restrictions,
sign-chest protection, trampling, weather, most mob restrictions, automatic rescue
teleports, hopper and portal handling, and global growth/fade controls.

## Blacklist and whitelist

Allow/deny rules run on normal block break/place, recognized right-click block
interaction and held-item drop paths. Rule-specific permission exemptions use the
actual actor. Group exemptions require a group provider, which this host adapter
does not have. Other acquire/equip/dispense/item-use paths and tell/notify/log/
kick/ban actions are not implemented; unsupported actions produce warnings.

## Commands, storage and lifecycle

- Member/owner commands implement `-w`, `-n` and removal-only `-a`. UUIDs and
  online profiles can be resolved; offline name entries require `-n`.
- Permission-group domains and group-specific claim limits are unsupported.
  Stored group domains are refused rather than silently ignored.
- World-scoped permission lookup, WorldEdit's `//world` override, complete Java
  command-switch/admin-command parity and offline profile services are missing.
- World maximum height and vanilla spawn-protection bounds cannot be read through
  this adapter. Defaults are not proof of the server's actual bounds.
- World configuration reload retains old settings on invalid input and refuses
  dirty region state. Startup-only global settings still require restart; region
  reload is not atomic across worlds.
- Region storage is local YAML, not SQL. YAML anchors, aliases and tags are not
  supported. Save concurrency and real Java-produced files need broader testing.
- Movement validation is separated from observed boundary effects. Effects can
  lag up to the session tick, brief unobserved crossings can be missed, and the
  host has no final-acceptance callback. Bedrock movement requires separate
  verification.

## Verification limits

Native tests exercise region decisions, parsing and lifecycle logic. A successful
Wasm build verifies compilation, not gameplay cancellation. Runtime checks must
exercise the particular event path, actors, dimensions and other plugins in use.
Graphical-client appearance and a complete gameplay protection matrix remain
unverified.
