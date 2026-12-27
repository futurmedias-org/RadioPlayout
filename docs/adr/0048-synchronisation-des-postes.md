# ADR-0048 — Studio app synchronisation: per-domain versions in the database, pushed over the WebSocket

**English** · [Français](0048-synchronisation-des-postes.fr.md)

**Date**: 2026-11-03 · **Status**: Accepted · **Origin**: "when I add a category in the administration, the studio app does not
update". The WebSocket pushed only the air state, incidents, encoders, silence and health; the Library and the tabs of
Scheduling read their lists when opened, and never again.

## Context
- Changes come from everywhere: the web administration, the API (another studio app), the automatic generation of the night, and the
  **command line** run in the pod (`kubectl exec … radio-server category add`), that is, **another process** than the one that
  holds the WebSocket. An event raised by each service would cover neither the command line nor the services to be added later.
- All these writes go through `RadioDbContext` (EF Core), built in several ways (`RadioDbOptions.Build`, test options,
  `ForConnection` for a shared transaction).
- The studio app can lose its WebSocket (network, server restart): it must know what changed during the cut without reading everything again.

## Decision
- **A table `SyncVersions` (station, domain, version, date)**, eleven domains (`SyncDomains`: categories, library, clocks, weekly grid,
  sequences, rules, lists, campaigns, log, voices, settings). MariaDB migration; table created by `migrate` on an earlier SQLite database.
  No foreign key: a cascade deletion of a station does not have to wait for its versions.
- **One EF Core interceptor common to all contexts** (`OnConfiguring` → `SyncSaveChangesInterceptor`, `SyncTransactionInterceptor`):
  before saving, it collects the added, modified or deleted entities and their domain (a log row that carries a voice also counts
  for `voice`; the last-played time of a track alone does not count); afterwards, it resolves the station (final identifiers, parent tracked
  or read from the database for a slot, a rule override, a reservation) and **increments with an atomic query** (`ON DUPLICATE KEY
  UPDATE` / `ON CONFLICT DO UPDATE`), sorted by station and domain. The table is never written by EF's tracking: no loop.
- **Once per domain**: per save; in a transaction, at its commit (inside the transaction, just before the `COMMIT`) and
  nothing if it is rolled back; in a **batch** (`SyncBatch`, async flow) when it closes: regeneration of a period (all the lists),
  library scan, mAirList migration. The `ExecuteDelete` / `ExecuteUpdate` calls that touch a domain signal it
  (`SyncVersionStore.MarkChangedAsync`, deletion of a list). An increment that fails is logged and never prevents the save.
- **Broadcast** (`SyncBroadcaster`, in `WsHub`): an in-memory signal after commit when the write comes from the process (broadcast after
  ~500 ms of grouping), reading the table every 2 s for the other processes; a `sync` message with the changed domains and their
  versions. A studio app that connects receives the full versions under the same lock as the broadcasts (no loss, no duplicate). No
  read without a connected studio app. `GET S/sync` returns the full versions (fallback).
- **On the studio app side**: compare, do not count. Any version different from the known version reloads the screens of the domain (silently,
  selection kept); a closed screen reloads at its next opening; an editor that has unsaved changes is never
  overwritten (banner "Modifié ailleurs · Recharger", i.e. "Changed elsewhere · Reload"). WebSocket cut: `GET S/sync` every 30 s; on reconnection, the full
  versions catch up on the cut.
- **Contract 1.14**, additions only: the `sync` message, `GET S/sync`, and `POST S/categories` (a studio app or a tool creates a category with
  the rules of the web administration). A 1.13 studio app ignores the message.

## Consequences
- Every future write by EF is synchronised without adding anything; a write in raw SQL or by `ExecuteUpdate` must call
  `MarkChangedAsync`. A new domain = one constant, one line in the interceptor, one line of documentation.
- One more query per save that touches a domain (none for the broadcast statistics), one read of the table every
  2 s per held station as long as a studio app is listening.
- The grain is the domain: a studio app reloads the whole list of categories for one category added. The lists concerned take
  a few queries; a finer grain (changed identifiers) remains possible in the same message.
- Versions are counters per database: restoring a database makes them go back, and the studio app reloads (it compares differences).
