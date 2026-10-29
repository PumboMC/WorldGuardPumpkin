# WorldGuard for Pumpkin

A work-in-progress Pumpkin Wasm port of [WorldGuard](https://github.com/EngineHub/WorldGuard). It uses WorldEditPumpkin for selections.

**Do not rely on it for production protection yet.** The core is unit-tested, but the plugin's event handling and cancellation need testing on a live server. A registered flag is not necessarily enforced by the host.

## Build

Build against the same Pumpkin WIT as the server. The current local dependency points to the sibling `Pumpkin-release` checkout (0.2.1):

```sh
cargo test --workspace
cargo build --release --target wasm32-wasip2 -p wg-pumpkin
```

Install `target/wasm32-wasip2/release/wg_pumpkin.wasm` alongside WorldEditPumpkin. Both components must match the server's WIT, not merely its version string.

## Features

- Cuboid, polygonal and global regions; priorities, inheritance, owners and members.
- Region persistence, flag resolution, and selection exchange with WorldEdit over IPC.
- `/rg claim`, `create`, `define`, `select`, `redefine`, `expand`, `shrink`, `info`, `list`, membership and owner commands, priority, parent, flag, save and load commands.
- `/rg flags [region] [page]` lists registered flags. State flags have clickable Allow and Deny controls; other types require `/rg flag <region> <flag> <value>`.
- Protection listeners for block actions, interactions, chat, explosions, PvP and several nature events. Actual coverage depends on Pumpkin firing the events with sufficient information.

## Important gaps

- `deny-spawn` is not enforced; several non-player damage branches are not ported.
- Some event payloads lack a world; their handlers use the primary world, which is incorrect for other worlds.
- Player status, kick, time and weather adapters use the host API, and sessions are wired to movement and scheduling. v0.1 cannot express a separate thunder override. Actual player behavior still needs in-game testing.
- The flag command does not implement all Java switches or region-group controls. Flag listing and navigation differ from Java.
- WorldEdit selection IPC is implemented, but authorization of WorldEdit writes is missing.
- YAML compatibility with real Java-produced region files and live persistence need further testing. SQL storage is not supported.

Before deployment, test protection with an owner and non-member, different dimensions, PvP, explosions, fluids, WorldEdit operations, and a server restart. Verify every flag you rely on.

See [API-AUDIT.md](API-AUDIT.md) for the 0.2.1 integration findings and verification limits.

The core targets WorldGuard 7.0.20 behavior. The server API and plugin integration are independent ports and can differ from Java.
