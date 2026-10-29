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
| Damage | The generic damage event checks session invincibility. Other damage branches remain incomplete. |
| Text | Converts component trees without discarding styles, click actions or hover text. |
| Permissions | Exact explicit denies are checked before operator fallback. Notifications are filtered to notify permission holders/operator defaults. Wildcard/default semantics still need interoperability testing with permission plugins. |
| Bounds | Uses the exposed minimum Y and default game mode. Maximum Y and the server's spawn-protection radius remain unavailable. |
| Spawn | The event exposes type, position and world, contrary to old comments. Full Java spawn handling also needs spawn reason/taming exceptions; the existing spawn listener remains incomplete. |
| Nature/explosions | Several events still lack world identity or cause/material data. Primary-world fallback and grouped flag checks are not full multi-world parity. |
| Persistence | YAML data-directory storage is implemented. No database transport is added. |
| WorldEdit | Selection IPC works at the protocol level; authorization of WorldEdit writes is still missing. |

## Verification

Core regressions cover positive relative time, restoring time/weather after leaving a region, independent delayed heal/feed amounts and invincibility transitions. Native tests do not execute WIT player calls.

The components load in a scratch 0.2.1 server. A separate scratch probe checks rich text through host serialization. No real-client movement, combat or weather tests have been performed.

In-game checks: with an owner and non-member, test entry/exit, same-world and cross-world teleports, respawn, heal/feed delays, invincibility, greeting messages, time/weather restoration and `/rg flags` controls. Test two dimensions and repeat after reconnect/restart. Do not use this as production protection without these checks.
