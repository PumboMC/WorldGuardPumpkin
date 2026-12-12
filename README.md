# WorldGuard for Pumpkin

A Pumpkin port of [WorldGuard](https://github.com/EngineHub/WorldGuard), with region selections provided by WorldEdit for Pumpkin.

## Installation

Built for Pumpkin **0.3.0+26.4-26.70** (plugin API v0.2). Install `wg_pumpkin.wasm` alongside a compatible WorldEdit for Pumpkin build.

## Features

- Create cuboid, polygonal and global regions with owners, members, priorities and inheritance.
- Manage regions using `/rg`, including `/rg claim`, `/rg define`, `/rg info`, `/rg addmember` and `/rg flag`.
- Browse region flags with `/rg flags`; hover over a flag for details.
- Protect supported block actions, interactions, chat, combat and other events. Blacklists support block breaking, placement, recognized interactions and held-item drops.

## Protection coverage

**This port is not a complete protection boundary.** Not every Java WorldGuard flag or configuration option is enforced. Test the specific protections you need before using them on a live server.

### Supported paths

- Region management, including owners, members, priorities and inheritance.
- Normal block breaking and placement, and WorldEdit edits made through the compatible WorldEdit integration.
- Blacklist rules for block breaking, placement, recognized right-click block interactions and held-item drops.

### Partially supported

- Interactions and container access cover recognized right-click blocks, not entity interactions or every held-item action.
- Animal and mob damage cover certain direct attacks, not all projectiles or entity types.
- TNT protection covers right-click interaction, not redstone ignition or explosions.
- Fire spread, spawning, crop growth and several other flags cover only specific event paths.

### Not enforced

- Water and lava flow, explosion and blast-boundary protection.
- Pistons, many block growth and fading events, item pickup and several entity interactions.
- Permission-group domains and many Java-style global configuration options.

The flag menu marks known gaps as `[partial]` or `[not enforced]`. Unsupported flags cannot be changed; partial flags remain configurable with a warning. Existing saved values for unsupported flags are not enforced.

See [CAPABILITIES.md](CAPABILITIES.md) for the detailed flag-by-flag coverage, global configuration limitations and verification status.

## Build

```sh
cargo test --workspace
cargo build --locked --offline --release --target wasm32-wasip3 -p wg-pumpkin
```

The Rust 1.100.0 toolchain and WASIp3 target are pinned in `rust-toolchain.toml`.
The server must support WASIp3 as well as the pinned plugin WIT.

## Compatibility

The plugin reports version **0.1.0** and targets Java WorldGuard **7.0.20** behavior. Pumpkin API compatibility details are in [API-AUDIT.md](API-AUDIT.md).
