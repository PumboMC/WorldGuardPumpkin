# WorldGuard for Pumpkin

A Pumpkin port of [WorldGuard](https://github.com/EngineHub/WorldGuard), with region selections provided by WorldEdit for Pumpkin.

## Installation

Built for Pumpkin **0.3.0+26.4-26.70** (plugin API v0.2). Install `wg_pumpkin.wasm` alongside a compatible WorldEdit for Pumpkin build.

## Features

- Create cuboid, polygonal and global regions with owners, members, priorities and inheritance.
- Manage regions using `/rg`, including `/rg claim`, `/rg define`, `/rg info`, `/rg addmember` and `/rg flag`.
- Browse region flags with `/rg flags`; hover over a flag for details. `/rg flag` tab-completes every flag this port enforces.
- Protect building, block and entity interactions, explosions, pistons, vehicles, item pickup and drops, combat, chat, commands, spawning and natural block changes.
- Apply entry and exit rules, greetings and farewells (chat and title), game mode, healing, feeding and time locks while players move between regions.
- Blacklists support block breaking, placement, recognized right-click block interactions and held-item drops.

## Supported flags

**This port is not a complete protection boundary.** Test the protections you need before relying on them on a live server.

- **Enforced:** `passthrough`, `nonplayer-protection-domains`, `build`, `block-break`, `block-place`, `pistons`, `use-anvil`, `pvp`, `firework-damage`, `invincible`, `fall-damage`, `other-explosion`, `ghast-fireball`, `breeze-charge-explosion`, `wind-charge-burst`, `vehicle-destroy`, `sleep`, `snow-fall`, `fire-spread`, `leaf-decay`, `moisture-change`, `entry`, `exit`, `exit-override`, `exit-via-teleport`, `entry-deny-message`, `exit-deny-message`, `deny-message`, `greeting`, `farewell`, `greeting-title`, `farewell-title`, `notify-enter`, `notify-leave`, `game-mode`, `heal-*`, `feed-*`, `natural-hunger-drain`, `time-lock`, `send-chat`, `blocked-cmds`, `allowed-cmds`, `teleport`, `teleport-message`.
- **Off by default:** `ride` and `snowman-trails`. Enable `regions.enable-ride` or `regions.enable-snowman-trails` in WorldGuard's `config.yml` and restart. Either listener makes Pumpkin tick entities serially.
- **Partially enforced:** `interact`, `use`, `chest-access`, `respawn-anchors`, `tnt`, `creeper-explosion`, `wither-damage`, `vehicle-place`, `lighter`, `item-pickup`, `item-drop`, `exp-drops`, `damage-animals`, `mob-damage`, `enderman-grief`, `ice-form`, `lava-harden`, `lightning`, `mob-spawning`, `deny-spawn`, `crop-growth`, `spawn`.
- **Not enforced:** `water-flow`, `lava-flow`, `lava-fire`, `snow-melt`, `ice-melt`, `frosted-ice-form`, `frosted-ice-melt`, `soil-dry`, `coral-fade`, `copper-fade`, `grass-growth`, `mycelium-spread`, `vine-growth`, `rock-growth`, `mushroom-growth`, `sculk-growth`, `enderdragon-block-damage`, `ravager-grief`, `entity-painting-destroy`, `entity-item-frame-destroy`, `item-frame-rotation`, `potion-splash`, `block-trampling`, `use-dripleaf`, `receive-chat`, `natural-health-regen`, `enderpearl`, `chorus-fruit-teleport`, `weather-lock`.

Flags that are not enforced cannot be changed; partial flags remain configurable with a warning. See [CAPABILITIES.md](CAPABILITIES.md) for what each partial flag covers, why each unsupported flag is not enforced, the applied global configuration options and known limitations.

## Permissions

Permissions use Pumpkin's colon namespace, so Java's `worldguard.region.claim` is `worldguard:region.claim`.

| Node | Default | Grants |
| --- | --- | --- |
| `worldguard:use` | everyone | `/rg` and `/wg` |
| `worldguard:reload` | operators | `/wg reload` |
| `worldguard:bypass` | operators | bypassing region protection |
| `worldguard:notify` | operators | receiving WorldGuard notifications |
| `worldguard:region.list` | operators | `/rg list` |
| `worldguard:region.save` | operators | `/rg save` |
| `worldguard:region.load` | operators | `/rg load` |
| `worldguard:region.claim` | operators | `/rg claim` |
| `worldguard:region.define` | operators | `/rg define` |
| `worldguard:region.unlimited` | operators | exemption from claim ownership limits |
| `worldguard:region.toggle-bypass` | operators | `/rg toggle-bypass` |

Per-region permissions follow WorldGuard's names, such as `worldguard:region.flag.regions.<id>` and `worldguard:region.addmember.own.<id>`, and default to operators (op level 3). Commands, protection listeners, blacklist exemptions and notifications use Pumpkin's permission checks.

## Build

```sh
cargo test --workspace
cargo build --locked --offline --release --target wasm32-wasip3 -p wg-pumpkin
```

The Rust 1.100.0 toolchain and WASIp3 target are pinned in `rust-toolchain.toml`.

## Compatibility

The plugin reports version **0.1.0** and targets Java WorldGuard **7.0.20** behavior. Pumpkin API compatibility details are in [CAPABILITIES.md](CAPABILITIES.md).
