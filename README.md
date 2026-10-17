# WorldGuard for PumpkinMC

A Rust port of [EngineHub's WorldGuard](https://github.com/EngineHub/WorldGuard)
to a [PumpkinMC](https://github.com/pumpkin-mc/pumpkin) WASM plugin.

Reference: WorldGuard `4181ebfe364e6e99c87c1166cad7c5715e54553a`, read from
source. Host: Pumpkin `b0c48b2d7688bbfa09956adf530b8bc56dcc0c56`.

## Layout

| Crate | What it is |
|---|---|
| `crates/wg-core` | All of WorldGuard's behaviour. No host dependency. **283 unit tests, all passing.** |
| `crates/wg-pumpkin` | The seam: platform impl, event listeners, `/rg` and `/wg` commands. |

The split is not cosmetic. WorldGuard's entire value is in its flag resolution,
region geometry and YAML persistence, all of which are host-independent, so they
live in a crate that compiles and tests natively. `wg-pumpkin` holds only
translation code.

## WorldEdit integration

`/rg claim`, `/rg create`, `/rg expand` and `/rg shrink` act on the player's
current WorldEdit selection. The selection lives in WorldEdit's session, and the
two plugins cannot share a Rust type — each is its own WebAssembly component —
so the exchange goes over the host's IPC interface (`ipc::send_ipc_message`).

| Side | File | Role |
|---|---|---|
| WorldEdit | `crates/worldedit-pumpkin/src/wgipc.rs` | Answers selection queries |
| WorldGuard | `crates/wg-pumpkin/src/worldedit.rs` | Asks for them |

The two files must be changed together. The wire format is documented in both
and is pinned by **golden byte vectors on both sides**: a test in each crate
asserts the exact bytes the *other* crate produces, so a change one side makes
that the other would reject fails in CI rather than in front of a player. That
matters because nothing in the compiler can relate the two implementations.

Two details the format gets right that are easy to get wrong:

- **Inclusive vs half-open.** WorldEdit reports the last block the player
  clicked; WorldGuard's cuboids exclude their maximum face. The maximum is
  incremented on the WorldGuard side, or every region comes out one block small
  on every face. Normalisation happens *before* that increment.
- **Version byte.** The two plugins are built separately and drift. A mismatch is
  reported as an error rather than guessed at.

WorldGuard declares `dependencies: ["WorldEditPumpkin"]`, which is load-order
only — the host uses it solely for a topological sort, and it grants no API
access. The real coupling is the protocol above.

## Building

Needs a Pumpkin checkout as a **sibling** of this repository, because
`crates/wg-pumpkin/Cargo.toml` refers to it by relative path
(`../../../Pumpkin/crates/...`). Adjust those two paths if yours differs.

```sh
cargo build -p wg-pumpkin --release --target wasm32-wasip2
# -> target/wasm32-wasip2/release/wg_pumpkin.wasm
```

That output is **already a WebAssembly component** — `wasm32-wasip2` targets the
component model directly, so no `cargo component build` or
`wasm-tools component new` step is needed. Verified with
`wasm-tools validate`: the result is a valid 1.1 MB component exporting
`pumpkin:plugin/metadata@0.1.0` plus the handler exports the host dispatches.

`cargo component build` does **not** work here: the version pinned by the SDK
(`0.21.1`, latest) bundles a `wit-parser` too old for Pumpkin's own WIT, which
uses identifiers like `unknown-uuid-1`. Those are valid WIT — `wit-bindgen 0.62`,
which `pumpkin-plugin-api` itself uses, parses the file without complaint. Only
the older bundled parser rejects it.

## Running

The plugin's only reachable directory is its WASI `data/` preopen. It is expected
to hold:

```
config.yml                     global settings
regions/<world>/regions.yml    one file per world
blacklist/<world>/blacklist.txt
```

Region files are read at load; a corrupt one is logged rather than silently
dropped.

## What is implemented

**Core (`wg-core`), verified against the Java source:**

- 2D geometry: `BlockVector2`, `BlockVector3`, `Vector2`, `Area`/`RegionOverlap`,
  `Normal`, `LocalPlayer`, `CommandFilter`.
- YAML: a hand-written emitter and parser reproducing SnakeYAML as configured by
  WorldEdit's `YAMLProcessor` (indent 4, `COMPACT` = `FlowStyle.AUTO`,
  `EXTENDED` = `BLOCK`, `SafeConstructor` implicit typing).
- Flags: all 103 built-ins with their real names, defaults, region groups and
  registration order, plus every flag type (`State`, `Boolean`, `String`, `Set`,
  `Map`, `Integer`, `Double`, `Location`, `Registry`, `EntitySet`, `RegionGroup`,
  `Uuid`), the registry with unknown-flag fallback, and
  `FlagValueCalculator`'s precedence algorithm ported verbatim.
- Regions: cuboid, polygonal and global, with parent chains, priority, owners,
  members and the `Global`/`RegionAssociable` association walk.
- Persistence: `regions.yml` marshal/unmarshal, inheritance, and a chunk-bucketed
  spatial index replacing WorldGuard's `prtree`.
- Sessions: all 14 handlers, including `FlagValueChangeHandler` semantics for
  `exit`, `greet-message`, `farewell-message` and `notify-*`.
- Blacklists, sign-chest protection, configuration, and the `worldguard.*`
  permission model including `RegionPermissionModel`'s pattern nodes.

**Plugin layer (`wg-pumpkin`):**

- `WorldGuardPlatform` for Pumpkin.
- `LocalPlayer`/`Actor` adapters over Pumpkin's player handles.
- Listeners for `block-break`, `block-place`, `block-can-build`,
  `player-interact`, `player-chat`, `player-command-send`, `entity-explode`,
  `block-explode` and `sign-change`.
- `/rg list`, `/rg info`, `/rg delete`, `/wg reload`, `/wg version`, `/wg help`.

## Gaps, and why

Each item below is a real difference from the Java plugin, not a simplification.

### Not implemented

| Area | Reason |
|---|---|
| `/rg claim`, `/rg create`, `/rg expand`, `/rg shrink` | **Implemented**, over IPC — see "WorldEdit integration" above. |
| `/rg` flag editing (`set`, `modify`, `remove`, `flags`) | Not written. The permission and flag machinery is in `wg-core`; only the command surface is missing. |
| `/rg teleport`, `/rg spawnloc`, `/rg greet`, `/rg welcome`, `/rg radius`, `/rg contract` | Not written. |
| WorldEdit integration commands (`/heal`, `/slay`, `/locate`, `/stack`, `;`, `/g`) | WorldGuard reaches WorldEdit through the `weapi`/`fawe` bridge, a Java-library dependency. The IPC channel now exists, but nothing implements those handlers and they are a large surface of their own. |
| SQL region storage (flyway/JDBC) | Requires a database driver, which the WASI sandbox has no path to. Only YAML storage is ported. |
| bStats metrics | Requires outbound HTTP. The plugin requests no network permissions. |
| Folia support | Pumpkin is not Folia. |

### Registered but inert

Three listeners are registered and correct, but cannot fire or cannot decide,
because the pinned Pumpkin API lacks what they need. They are documented at
their definitions rather than quietly passing:

- **`block-from-to`** (fluid/fire spread). The payload carries positions but no
  materials; Java selects the flag (`fire-spread`, `lava-flow`, `water-flow`, …)
  from the flowing material. `pumpkin-core` also never fires this event.
- **`entity-spawn`** (`deny-spawn`). Needs a `DomainValue` built from the entity
  type plus its owning player; there is no way to reach the spawned entity's
  handle.
- **`entity-damage-by-entity`** (`pvp`). Needs both combatants as players; the
  payload carries entity ids and there is no player lookup by entity id.

### `LocalPlayer` accessors Pumpkin does not expose

`health`, `set_health`, `max_health`, the food/saturation/exhaustion accessors,
`fire_ticks`, `reset_fall_distance`, the player-weather and player-time
accessors, and `kick` (only `ban` exists). These return vanilla defaults or do
nothing rather than fabricate values. The flags that drive them — `heal`,
`time-lock`, `weather-lock`, `invincible`, and the `/rg ban` path — are
consequently inert.

### Deliberate deviations

- **Line endings.** Emitted YAML uses `\n`. Java uses
  `DumperOptions.getPlatformLineBreak`, which is platform-dependent.
- **Flag keys** are the lowercased flag name rather than Java's `Flag` object
  identity. Equivalent, because registry names are unique; it also makes flags
  `Ord`-able.
- **Unresolved UUIDs** always render as `uuid:<id>`. The plugin API has no
  profile service.
- **World Y bounds** use the vanilla 1.18+ values (`-64`..`319`) for every
  dimension. Pumpkin's `world` resource has no height accessors and the
  `spawn-protection` gamerule is unreachable, so spawn protection reports none.
- **`check_bypass` takes `&dyn LocalPlayer`**, where Java's
  `hasPermission(Player, World)` takes an ordinary reference. Pumpkin's `player`
  is a WIT handle that owns its target and is not `Clone`, so a `&Player` cannot
  be placed in a `'static` `Arc` — the `Arc` had to go.
- **Click and hover events** are dropped when rendering `wg-core` components for
  Pumpkin. The bridge renders to a legacy section-sign string and lets Pumpkin
  re-parse it; legacy has no encoding for them. Text and colour survive.
- **`EventPriority` is uniform.** Pumpkin records it but does not use it for
  ordering, so listeners are registered in the Java declaration order instead.

## Verification

- `cargo test -p wg-core` — **283 passed, 0 failed**. Every test anchors to
  behaviour read out of the Java source rather than to an assumption; where a
  test originally encoded a guess, the guess was corrected and the Java
  behaviour it contradicted is cited in the test's comment.
- `cargo build -p wg-pumpkin --release --target wasm32-wasip2` — clean, no
  warnings.
- `wasm-tools validate` on the output — **valid**, exports
  `pumpkin:plugin/metadata@0.1.0`.

**Not verified:** the plugin has never been loaded by a running Pumpkin server.
Nothing here has been exercised against a live world, a real player, or a region
file produced by the Java plugin. Region files were checked by round-tripping
`wg-core`'s own output through its own parser — which does prove the emitter and
parser agree with WorldEdit's `YAMLProcessor` settings, but does not prove
byte-identical output against Java's. Treat the plugin layer as unrun code that
compiles.