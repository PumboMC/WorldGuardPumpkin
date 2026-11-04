# Pumpkin 0.2.1 API audit

Target: stable `0.2.1+26.3-26.51` (`224f9f814`), WIT **v0.1**. This covers interfaces relevant to WorldGuard; it is not a claim of full Java-plugin parity.

| Area | Result |
| --- | --- |
| Player lookup | Online name/UUID lookup is implemented by the host. Numeric entity IDs can be matched through `player.as-entity().get-id()`; there is no direct entity-ID player lookup. |
| Status | Health, maximum health, food, saturation, exhaustion, fire ticks and fall distance use real host accessors. |
| Disconnect | Uses Java/Bedrock kick options rather than the former no-op. |
| Time | Uses personal time APIs. Negative offsets are normalized to the equivalent day offset because WIT takes an unsigned value. Prior time settings are restored when a lock disappears. |
| Weather | Uses personal weather APIs and preserves the absence of an override. v0.1 has only clear/downfall, so thunder falls back to downfall. Client weather synchronization still needs verification. |
| Sessions | Movement, teleport and world-change proposals validate entry/exit without committing boundary effects. Leave and observed-position reconciliation drive effects; scheduled reconciliation may lag up to 20 ticks. There is no atomic post-acceptance or working respawn override hook. |
| Damage | Generic player damage applies invincibility, fall/fly-into-wall flags and matching global damage switches. Direct recognized animal/mob attacks and enderman block pickup have partial region enforcement. Projectiles, tame state and other branches remain incomplete. |
| Text | Converts component trees without discarding styles, click actions or hover text. |
| Permissions | Canonical bypass node is registered. Exact and wildcard attachment denies precede command operator fallback; entry/exit and command restrictions consult bypass. The pinned host cannot resolve group domains; such stored snapshots are refused without modifying their files. Permission-plugin/world-context interoperability remains unverified. |
| Bounds | Uses the exposed minimum Y and default game mode. Maximum Y and the server's spawn-protection radius remain unavailable. |
| Spawn | The event exposes type, position and world, contrary to old comments. Full Java spawn handling also needs spawn reason/taming exceptions; the existing spawn listener remains incomplete. |
| Nature/explosions | Fire spread and block burning use actual event targets/worlds. Fluid and explosion events cannot supply reliable independent flag classification; these protections remain unavailable. Partial natural crop, moisture, leaves and basalt paths are documented separately. |
| Persistence | Initial reads publish only on success; failed worlds deny state actions. Reload validates world configuration before publication, preserves old settings on errors, refuses unsaved region edits and does not pre-save over external changes. Region reload remains per world. No database transport is added. |
| Blacklists | Allow/deny rules are connected to block break/place, right-click blocks and held-item drops. Other event paths and notification/logging/punishment actions remain unsupported. |
| Member commands | Owner/member commands implement world selection, name-only resolution and remove-all switches. Offline profiles require explicit UUIDs or name-only entries. |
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

Corruption/reload/redefine/membership regressions were exercised in isolated servers; remaining host-API blockers are listed above and in the README. This is a hardening pass, not a production certification.

### November 3 follow-up

Region/configuration read failures are explicit unavailable states. A failed region reload preserves the active snapshot and refuses command mutations until recovery. Persistent flag values and existing-file structure are validated without silently dropping denials; unknown plugin flags retain lossless placeholders. Group owner/member domains are refused until a real membership provider can be supported safely.

Polygon claim overlap includes boundary blocks. Action flags follow Java's legacy BUILD override rule; chat is checked independently, and client command filtering restores the protocol's removed slash without changing the dispatched command. Placement authorization uses the actual target event instead of the targetless preflight. Native regressions cover these decisions; they do not establish complete live event coverage.

## Current capability reference

See [CAPABILITIES.md](CAPABILITIES.md) for current partial and unavailable features.
The dated verification sections above describe earlier builds, not proof of
complete protection in the current code.
