# WorldGuard for Pumpkin

A work-in-progress Pumpkin Wasm port of [WorldGuard](https://github.com/EngineHub/WorldGuard). It uses WorldEditPumpkin for selections.

Plugin version: **0.1.0**. The core compatibility target remains Java WorldGuard **7.0.20**; these are separate version numbers.

**Do not rely on it for production protection yet.** The core is unit-tested, but the plugin's event handling and cancellation need testing on a live server. A registered flag is not necessarily enforced by the host.

## Build

Build against the **public Pumpkin 0.2.1+26.3-26.51 release**, published October 24, 2026, not upstream HEAD. The sibling `Pumpkin-release` checkout must be commit `224f9f8144ca53a8d0800acb87607d714196e2a6`; its v0.1 WIT tree is `5aeec84177a489e920a22532e5aff2b5f9279c1b`.

```sh
git -C ../Pumpkin-release rev-parse HEAD
cargo test --workspace
cargo build --release --target wasm32-wasip2 -p wg-pumpkin
```

Install `target/wasm32-wasip2/release/wg_pumpkin.wasm` alongside WorldEditPumpkin. Both components must match the server's WIT, not merely its version string.

Dimensions have separate region/config keys: a level named `world` uses `world`, `world_nether` and `world_the_end`. Earlier builds conflated them under `world`; that existing file is left untouched as the overworld file. Review legacy Nether/End definitions before deployment; they cannot be migrated automatically without knowing which dimension they belonged to.

## Features

- Cuboid, polygonal and global regions; priorities, inheritance, owners and members.
- Region persistence, flag resolution, and selection exchange with WorldEdit over IPC.
- `/rg claim`, `create`, `define`, `select`, `redefine`, `expand`, `shrink`, `info`, `list`, membership and owner commands, priority, parent, flag, save and load commands.
- `/rg flags [-w world] [-p page] [region]` follows Java WorldGuard 7.0.20's interactive helper: built-in order, 18-row pages (15 with a spawn warning), inherited/default styling, hover text, state/boolean/numeric choices, text/set/registry/location editing and same-page refresh. Text values suggest `/rg flag -w "world" -h page region flag `; type the value and submit it.
- `/rg flag` and `/rg f` accept Java's `-w`, `-g`, `-e` and `-h` switches. Clicking an explicitly set state/boolean/numeric choice unsets it. Dangerous protection flags must be set manually, as in Java.
- Protection listeners for block actions, recognized interactions, chat, PvP, direct animal/mob damage and several nature events. Coverage depends on Pumpkin firing the events with sufficient information; see [CAPABILITIES.md](CAPABILITIES.md).
- Blacklist/whitelist allow and deny rules for ordinary block breaking, placement, recognized block interaction and held-item drops. Notification, punishment and logging actions are not implemented.
- Owner/member commands support `-w`, `-n` and removal-only `-a`. Resolve offline players with explicit UUIDs or use `-n` for name-based entries.

## Important gaps

- Water/lava flow and source-specific explosion protection are not enforced. Right-click TNT checks do not protect against its explosion. Some event payloads lack a world or cause; the plugin does not guess them.
- `deny-spawn` and `mob-spawning` cover classified egg/bucket paths, not generic spawning. Damage and interaction coverage is partial.
- Player status, kick, time and weather adapters use the host API, and sessions are wired to movement and scheduling. v0.1 cannot express a separate thunder override. Actual player behavior still needs in-game testing.
- Region commands do not read WorldEdit's `//world` override. Use `-w` on commands that support it; not every region command implements Java's switches.
- Matching WorldEdit/WorldGuard builds authorize actual block writes over IPC, including paste/brush/history. Install both together. Once activated, a missing/failed WorldGuard provider refuses edits instead of bypassing protection.
- YAML compatibility with real Java-produced region files and live persistence need further testing. SQL storage is not supported.
- Permission-group owner/member domains are not supported by the pinned host. Region files containing them are refused with an actionable error, rather than silently treating every player as a nonmember. Replace those domains with explicit player UUIDs before loading them.

Before deployment, test protection with an owner and non-member, different dimensions, PvP, explosions, fluids, WorldEdit operations, and a server restart. Verify every flag you rely on.

The flag helper visibly marks known limitations as `[not enforced]` or `[partial]`; hovering shows the details. Unsupported values are still saved for file compatibility, not treated as functioning protection.

`/wg reload` validates and reloads world settings before reloading clean region data. Invalid configuration retains the old settings; dirty or failed-save region state refuses reload. Some startup-only global settings still require restart, and region reload is per world rather than one all-world transaction. An unreadable startup configuration leaves protection unavailable for the affected world instead of silently using defaults. Existing region files must contain a `regions` mapping (`regions: {}` is a valid empty store); malformed known flags fail the load. After a failed region reload, commands cannot change the retained snapshot until the file is repaired and reloaded.

Entry/exit restrictions validate proposed moves, while boundary effects use the next observed host position. Effects may lag until the next movement event or the one-second session tick; this is not an atomic post-movement callback.

See [API-AUDIT.md](API-AUDIT.md) for the 0.2.1 integration findings and verification limits.

The core targets WorldGuard 7.0.20 behavior. The server API and plugin integration are independent ports and can differ from Java.
