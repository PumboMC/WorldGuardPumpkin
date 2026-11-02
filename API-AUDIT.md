# Pumpkin 0.2.1 API audit

Target: stable `0.2.1+26.3-26.51` (`224f9f814`), WIT **v0.1**. This covers interfaces relevant to WorldGuard; it is not a claim of full Java-plugin parity.

| Area | Result |
| --- | --- |
| Player lookup | Online name/UUID lookup is implemented by the host. Numeric entity IDs can be matched through `player.as-entity().get-id()`; there is no direct entity-ID player lookup. |
| Status | Health, maximum health, food, saturation, exhaustion, fire ticks and fall distance use real host accessors. |
| Disconnect | Uses Java/Bedrock kick options rather than the former no-op. |
| Time | Uses personal time APIs. Negative offsets are normalized to the equivalent day offset because WIT takes an unsigned value. Prior time settings are restored when a lock disappears. |
| Weather | Uses personal weather APIs and preserves the absence of an override. v0.1 has only clear/downfall, so thunder falls back to downfall. Client weather synchronization still needs verification. |
| Sessions | Movement, teleport, world-change, respawn, leave and 20-tick scheduling now drive the session handlers. Handler order and heal/feed timing were corrected before activation. |
| Damage | Generic damage checks invincibility and fall/fly-into-wall flags. Other damage branches remain incomplete. |
| Text | Converts component trees without discarding styles, click actions or hover text. |
| Permissions | Canonical bypass node is registered. Exact and wildcard attachment denies precede command operator fallback; entry/exit consults bypass. Permission-plugin/world-context interoperability remains unverified. |
| Bounds | Uses the exposed minimum Y and default game mode. Maximum Y and the server's spawn-protection radius remain unavailable. |
| Spawn | The event exposes type, position and world, contrary to old comments. Full Java spawn handling also needs spawn reason/taming exceptions; the existing spawn listener remains incomplete. |
| Nature/explosions | Unclassifiable events are left unchecked and diagnosed rather than combining flags or guessing a world. Single-world explosion-center checks do not protect blast boundaries or entity damage; fire's separate burn path remains open. |
| Persistence | Initial reads publish only on success; failed worlds deny state actions. Reload preserves old data on errors, refuses unsaved edits and does not pre-save over external changes. No database transport is added. |
| WorldEdit | Matching builds authorize actual writes via authenticated IPC, including history/paste/brush; an activated but unavailable provider fails closed. |

## Verification

Core regressions cover positive relative time, restoring time/weather after leaving a region, independent delayed heal/feed amounts and invincibility transitions. Native tests do not execute WIT player calls.

The components load in a scratch 0.2.1 server. A separate scratch probe checks rich text through host serialization. No real-client movement, combat or weather tests have been performed.

In-game checks: with an owner and non-member, test entry/exit, same-world and cross-world teleports, respawn, heal/feed delays, invincibility, greeting messages, time/weather restoration and `/rg flags` controls. Test two dimensions and repeat after reconnect/restart. Do not use this as production protection without these checks.

### Flag-helper verification — October 31, 2026

The helper follows WorldGuard 7.0.20's `FlagHelperBox` and flag command, including typed controls, pagination, inherited/default values, permission-aware interactions, dangerous-flag safeguards and `-w`, `-p`, `-h`, `-g`, `-e` parsing. Tests cover generated commands, text shortening, numeric/boolean choices, read-only controls, third-party flags and group persistence. The group save/reload regression was confirmed to fail without its fix.

Both components were built against release commit `224f9f8144ca53a8d0800acb87607d714196e2a6` (v0.1 WIT tree `5aeec84177a489e920a22532e5aff2b5f9279c1b`). The Windows server binary used for testing matched the public release SHA-256 `13daca2a4ee351ca4ad91c9ed94ffc8e7d9e3eb41cdc96e107accf9d1f522812`.

An isolated protocol-777 client received the actual chat component trees and executed their generated commands: page navigation, text edit and same-page refresh, state set/unset, empty strings, groups, alias `f`, invalid-page/syntax feedback and independent Nether edits all passed. A clean restart retained the text, group and separate Nether values. This also exposed and fixed separate command/storage registries silently dropping flags in a fresh world, and the host returning the same level name for multiple dimensions. Existing shared region files are not migrated.

This was a protocol-level client, not a graphical Minecraft client. Visual wrapping/font/resource-pack differences and clicking with a mouse remain manual checks. The helper does not yet honor WorldEdit's `//world` override; explicit `-w` is supported. Spawn-warning page sizing is unit-tested because the host does not expose the protection radius.

### November 2 remediation

See [PRODUCTION-READINESS.md](PRODUCTION-READINESS.md) for current fix status, regression counts, live corruption/reload/redefine/membership tests and remaining host-API blockers. This is a hardening pass, not a production certification.
