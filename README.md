# WorldGuard for Pumpkin

A Pumpkin port of [WorldGuard](https://github.com/EngineHub/WorldGuard), with region selections provided by WorldEdit for Pumpkin.

## Installation

Built for Pumpkin **0.2.1+26.3-26.51**. Install `wg_pumpkin.wasm` alongside a compatible WorldEdit for Pumpkin build.

## Features

- Create cuboid, polygonal and global regions with owners, members, priorities and inheritance.
- Manage regions using `/rg`, including `/rg claim`, `/rg define`, `/rg info`, `/rg addmember` and `/rg flag`.
- Browse region flags with `/rg flags`; hover over a flag for details.
- Protect supported block actions, interactions, chat, combat and other events. Blacklists support block breaking, placement, recognized interactions and held-item drops.

## Protection coverage

WorldGuard for Pumpkin does not enforce every Java WorldGuard flag. The flag menu marks known gaps as `[partial]` or `[not enforced]`. Unsupported flags cannot be changed; partial flags remain configurable with a warning.

Water and lava flow and source-specific explosion protection are not enforced. See [CAPABILITIES.md](CAPABILITIES.md) for coverage and other limitations. Test the protections you rely on before using them on a live server.

## Build

```sh
cargo test --workspace
cargo build --locked --offline --release --target wasm32-wasip2 -p wg-pumpkin
```

## Compatibility

The plugin reports version **0.1.0** and targets Java WorldGuard **7.0.20** behavior. Pumpkin API compatibility details are in [API-AUDIT.md](API-AUDIT.md).
