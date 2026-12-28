# Protection coverage

Target: Pumpkin `0.3.0+26.4-26.70`, commit
`6f6321a824462476d958f854b29c11bf005e6993`, plugin WIT `pumpkin:plugin@0.2.0`.

This port is not a complete production protection boundary. A saved flag is not
proof of enforcement. The flag helper (`/rg flags`) marks known gaps visibly; its
diagnostic source is `crates/wg-pumpkin/src/capabilities.rs`.

Flags marked as not enforced cannot be changed using `/rg flag` or the flag
helper, and `/rg flag` does not offer them in tab completion. Existing saved
values remain visible but are not enforced. Partial flags remain configurable and
show a warning explaining their limits.

## Enforced flags

Flags use WorldGuard's names, value types, defaults, region groups, priorities,
inheritance and `__global__` behaviour.

| Area | Flags |
| --- | --- |
| Building and block use | `passthrough`, `nonplayer-protection-domains`, `build`, `block-break`, `block-place`, `pistons`, `use-anvil` |
| Combat | `pvp`, `firework-damage`, `invincible`, `fall-damage` |
| Explosions | `other-explosion`, `ghast-fireball`, `breeze-charge-explosion`, `wind-charge-burst` |
| Entities | `vehicle-destroy`, `sleep` |
| Movement and messages | `entry`, `exit`, `exit-override`, `exit-via-teleport`, `entry-deny-message`, `exit-deny-message`, `greeting`, `farewell`, `greeting-title`, `farewell-title`, `notify-enter`, `notify-leave`, `deny-message` |
| Player state | `game-mode`, `heal-delay`, `heal-amount`, `heal-min-health`, `heal-max-health`, `feed-delay`, `feed-amount`, `feed-min-hunger`, `feed-max-hunger`, `natural-hunger-drain` |
| Chat and commands | `send-chat`, `blocked-cmds`, `allowed-cmds` |
| Nature | `snow-fall`, `fire-spread`, `leaf-decay`, `moisture-change` |
| Teleports | `teleport`, `teleport-message` (used by `/rg teleport`) |

Explosions follow Java's listener order: blocks the cause may not build on are
spared, so an explosion outside a region does not damage the region, and the
explosion flags and global explosion switches apply afterwards. The wither's
body explosion is covered by `wither-damage`. Skull explosions use
`ghast-fireball`.
Piston pushes and pulls are refused when a moved block or its destination denies
`pistons` or lies in a region the piston is not in; destroyed blocks are also
checked one step along the move.

## Partially enforced flags

| Flags | Covered paths and remaining gaps |
| --- | --- |
| `interact`, `use` | Recognized right-clicks use Java's block and entity classifications. The host's Bedrock block-use path bypasses the interaction event. |
| `chest-access` | Recognized right-clicks and block-backed inventory openings on both clients. Some inventory interactions carry no block position. |
| `respawn-anchors` | Activation by Java clients. Bedrock block use bypasses the interaction event. |
| `tnt` | Right-clicking TNT and explosions from newly spawned primed TNT (including summoned TNT), TNT minecarts and sulfur cubes. Primed TNT restored from storage has no spawn notification, and the detonation does not expose the igniter. |
| `creeper-explosion` | Checks damaged blocks and damage events for living victims, using the creeper's current player target when available. Non-living victims can bypass the host damage event. |
| `wither-damage` | The wither's body explosion is checked. Its separate block-clearing attack writes terrain directly. |
| `vehicle-place` | A player using a boat or minecart item on a block. A boat used while aiming only at water or air is not covered. |
| `lighter` | A player using flint and steel or a fire charge on a block. Dispensers and other ignition sources are not covered. |
| `item-pickup` | Ordinary items use the collector's position. Arrows and tridents use the projectile's position before pickup. Experience orbs have no cancellable pickup event. |
| `item-drop` | Held-item drop and drop-stack events. |
| `exp-drops` | Experience from broken blocks. The death event's experience result is discarded. Fishing and experience bottles do not expose a mutable experience drop. |
| `damage-animals` | Direct and projectile attacks by players against a fixed list of non-hostile entity types. |
| `mob-damage` | Direct attacks by living non-players, with tameable attackers exempt from the regional rule, and wither status damage. Projectile checks require a shooter the host can resolve. |
| `enderman-grief` | Enderman block pickup; the host reports no event for placement. |
| `ice-form` | Water freezing into ice. Water next to blue ice is treated as forming brittle ice, which has no flag, because the host does not report the new block. |
| `lava-harden` | Basalt formation only; lava turning into obsidian, cobblestone or stone fires no event. |
| `time-lock` | The locked time is set when a player enters the region. A world-wide time change such as `/time set` is sent to every player, ignoring their locked time, until they enter the region again. |
| `lightning` | Lightning bolt spawns are checked at the strike position. Fire spreading from a bolt outside the region can cross the boundary because lightning writes the fire blocks directly. |
| `mob-spawning`, `deny-spawn` | Spawn eggs, dispensed eggs, mob buckets, spawners and `/summon`. The main natural spawner and some other paths insert mobs directly and fire neither spawn event. Spawners and `/summon` are not checked for witches, frogs, zombified piglins, cows, villagers, zombie villagers, strays, drowned, zombies, frostbite, golems and withers: the host also spawns these from mob conversions and block builds after removing the original mob or the blocks, and the spawn event gives no reason to tell them apart. `mobs.allow-tamed-spawns` is not applied. |
| `crop-growth` | The host reports natural crop growth for some crops. Bonemeal and other growth paths can bypass this event. |
| `spawn` | Used by `/rg teleport -s` and to change coordinates after an overworld death when the host's respawn also resolves to the overworld. The pre-respawn callback cannot change worlds or rotation. |

## Flags not enforced

| Flags | Why |
| --- | --- |
| `water-flow`, `lava-flow` | The liquid flow event reports the same block as source and destination, always names water, and fires after the destination block was broken. |
| `lava-fire` | The ignite event carries no world or cause, and lava does not fire it. |
| `snow-melt`, `ice-melt`, `frosted-ice-melt`, `soil-dry`, `coral-fade`, `copper-fade` | The host declares a block fade event but never fires it. |
| `grass-growth`, `mycelium-spread`, `vine-growth`, `rock-growth`, `mushroom-growth`, `sculk-growth` | Block spread fires only for fire, and sculk bloom never fires. |
| `frosted-ice-form` | Frost Walker fires no event. |
| `enderdragon-block-damage` | The dragon removes blocks directly without a cancellable event identifying the dragon as the cause. |
| `ravager-grief` | Ravager breaks reach the block-break event without an actor. |
| `entity-painting-destroy`, `entity-item-frame-destroy` | Hanging-entity break events are declared but never fired. |
| `item-frame-rotation` | The host does not expose what an item frame holds; frames follow `build`. |
| `potion-splash` | The splash event omits the thrower and applies only cancellation of the whole event. |
| `block-trampling`, `use-dripleaf` | Stepping on farmland, turtle eggs or dripleaf fires no event. |
| `receive-chat` | The chat event's recipient list is empty and changes to it are ignored. |
| `natural-health-regen` | The health regain event does not say why health was regained. |
| `enderpearl`, `chorus-fruit-teleport` | The teleport event does not say what caused the teleport. |
| `weather-lock` | The host stores the player override but its weather tick broadcasts world rain and thunder levels to every player. |

## Not covered by any flag

- Item frames, paintings, armor stands and end crystals: players placing, using or
  hitting them are checked as `build`. Arrows, tridents and explosions can still break
  them, because the host ignores a cancelled projectile hit and fires no damage event
  for them.
- Filling a bucket: the host removes the liquid before its event, so refusing it
  would delete the liquid. Emptying a bucket is checked as `block-place`.
- Interactions are attributed to the exploding, pushing or spreading block or
  entity; the host does not report the player behind TNT, projectiles fired by
  dispensers.

## Global configuration

Applied: the explosion switches (`ignition.block-tnt`, `ignition.block-tnt-block-damage`,
`mobs.block-creeper-*`, `mobs.block-fireball-*`, `mobs.block-wither-skull-*`,
`mobs.block-wither-explosions` and `mobs.block-wither-block-damage` during the body explosion,
`mobs.block-windcharge-explosions`, `mobs.block-enderdragon-block-damage`,
`mobs.block-other-explosions`, `regions.explosion-flags-block-entity-damage`),
`mobs.block-creature-spawn`, `regions.use-creature-spawn-event`,
`weather.prevent-lightning-strike-blocks`, the fire spread,
ice, snow, leaf, crop and soil switches, `dynamics.snow-fall-blocks`, the player
damage switches, direct mob damage and enderman pickup.

Many other Java options are parsed for compatibility but have no live consumer,
including physics, sponge simulation, potion and item restrictions, sign-chest
protection, trampling, weather, automatic rescue teleports, hopper and portal
handling.

## Permissions

Pumpkin namespaces permissions with a colon, so Java's `worldguard.region.claim`
is `worldguard:region.claim`. Registered nodes:

| Node | Default | Grants |
| --- | --- | --- |
| `worldguard:use` | everyone | `/rg` and `/wg` themselves |
| `worldguard:reload` | op level 3 | `/wg reload` |
| `worldguard:bypass` | op level 3 | bypassing region protection |
| `worldguard:notify` | op level 3 | receiving WorldGuard notifications |
| `worldguard:region.list` | op level 3 | `/rg list` |
| `worldguard:region.save` | op level 3 | `/rg save` |
| `worldguard:region.load` | op level 3 | `/rg load` |
| `worldguard:region.claim` | op level 3 | `/rg claim` |
| `worldguard:region.define` | op level 3 | `/rg define` |
| `worldguard:region.unlimited` | op level 3 | exemption from claim ownership limits |
| `worldguard:region.toggle-bypass` | op level 3 | `/rg toggle-bypass` |

Per-region nodes follow Java's names (for example
`worldguard:region.flag.regions.<id>`, `worldguard:region.flag.flags.<flag>.<value>.<id>`,
and the `.own.` and `.member.` forms) and default to operators.

Commands and listeners await Pumpkin's permission checks, including blacklist
exemptions and notification recipients. Protection listeners check bypass only
when a rule would deny the action and the player's session allows bypass. An
answer can be reused within the current callback. Region command nodes receive
their operator defaults through the host registry.

## Commands, storage and lifecycle

- Member/owner commands implement `-w`, `-n` and removal-only `-a`. UUIDs and
  online profiles can be resolved; offline name entries require `-n`.
- Permission-group domains and group-specific claim limits are unsupported.
  Stored group domains are refused rather than silently ignored.
- World configuration reload retains old settings on invalid input and refuses
  dirty region state. Startup-only global settings still require restart; region
  reload is not atomic across worlds.
- Region storage is local YAML, not SQL. YAML anchors, aliases and tags are not
  supported.
- Movement validation is separated from observed boundary effects. Effects can
  lag up to the session tick, and brief unobserved crossings can be missed.

## Performance

Enable either optional flag in WorldGuard's global `config.yml` and restart:

```yaml
regions:
    enable-ride: false
    enable-snowman-trails: false
```

Both default to false. When an option is off, the corresponding listener is
absent, `/rg flag` refuses edits to the flag, and tab completion omits it. Saved
values take effect when the listener is enabled again. Enabling either listener
makes Pumpkin tick entities serially instead of using parallel entity islands.
The ride option also enables the mount check for `interact`. The snowman option
enables snow golem `block-place` checks and `mobs.disable-snowman-trails`.

## Verification limits

Native tests exercise region decisions, parsing, explosions, pistons,
interaction and spawn classification. Console tests on the target host checked
plugin loading, version and flag commands, both disabled flags, saved
namespaced spawn lists, summoned mobs, lightning bolts, TNT and wither body
explosions.
Player-driven behavior requires a real client to exercise live.
