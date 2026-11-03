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
- Protection listeners for block actions, interactions, chat, explosions, PvP and several nature events. Actual coverage depends on Pumpkin firing the events with sufficient information.

## Important gaps

- `deny-spawn` is not enforced; several non-player damage branches are not ported.
- Some event payloads lack a world; their handlers use the primary world, which is incorrect for other worlds.
- Player status, kick, time and weather adapters use the host API, and sessions are wired to movement and scheduling. v0.1 cannot express a separate thunder override. Actual player behavior still needs in-game testing.
- Region commands do not yet read WorldEdit's `//world` override; use `-w` to select another world. Flag-helper numeric comparisons use value equality instead of Java boxed-object identity, and Unicode truncation avoids splitting a character.
- Matching WorldEdit/WorldGuard builds authorize actual block writes over IPC, including paste/brush/history. Install both together. Once activated, a missing/failed WorldGuard provider refuses edits instead of bypassing protection.
- YAML compatibility with real Java-produced region files and live persistence need further testing. SQL storage is not supported.
- Permission-group owner/member domains are not supported by the pinned host. Region files containing them are refused with an actionable error, rather than silently treating every player as a nonmember. Replace those domains with explicit player UUIDs before loading them.

Before deployment, test protection with an owner and non-member, different dimensions, PvP, explosions, fluids, WorldEdit operations, and a server restart. Verify every flag you rely on.

Unsupported/partial flags are diagnosed on setting/startup and in helper tooltips. `/wg reload` reloads clean region data only; configuration changes still require restart. An unreadable or malformed configuration leaves protection unavailable for the affected world instead of silently using defaults. Existing region files must contain a `regions` mapping (`regions: {}` is a valid empty store); malformed known flags fail the load. After a failed region reload, commands cannot change the retained snapshot until the file is repaired and reloaded.

See [API-AUDIT.md](API-AUDIT.md) for the 0.2.1 integration findings and verification limits.

The core targets WorldGuard 7.0.20 behavior. The server API and plugin integration are independent ports and can differ from Java.
