# Test-mode GUCs — v7.38 P0 元机制 D index

> Source of truth for every `SPG_TEST_*` env var the engine honours.
> Adding a new GUC must update this table in the same commit; CI lint
> rejects any `SPG_TEST_*` symbol that does not appear below.
>
> Framework: `crates/spg-engine/src/testkit/env_config.rs`.

## Index

| GUC | Surface pinned | Engine acceptor (file:line) | Unit pin | Status |
|---|---|---|---|---|
| `SPG_TEST_EXPLAIN_NO_COSTS=1` | EXPLAIN ANALYZE `elapsed=…us` annotation stripped | `crates/spg-engine/src/lib.rs:4970` (`exec_explain` Total line) | `crates/spg-engine/tests/e2e/e2e_env_cfg_explain_no_costs.rs` | LANDED |
| `SPG_TEST_DISABLE_TOPK=1` | Aggregate `ORDER BY … LIMIT` fast path (`partial_sort_tagged`) falls back to full sort | `crates/spg-engine/src/lib.rs:8249` + `:8686` (both `partial_sort_tagged` call sites) | `crates/spg-engine/tests/e2e/e2e_env_cfg_disable_topk.rs` | LANDED |
| `SPG_TEST_RANDOM_SEED=N` | Single engine RNG seed source (`Engine::rng_seed`) | `crates/spg-engine/src/lib.rs:1223` (`Engine::rng_seed`) | `crates/spg-engine/tests/e2e/e2e_env_cfg_random_seed.rs` | LANDED |
| `SPG_TEST_COMPUTE_QUERY_ID=regress` | Query-identifier annotation stripped from EXPLAIN output | TBD: `crates/spg-engine/src/lib.rs` (annotate_explain_lines) | TBD: `crates/spg-engine/tests/e2e/e2e_env_cfg_compute_query_id.rs` | TBD (P1) |
| `SPG_TEST_STATS_FROZEN=1` | `ANALYZE` returns a no-op `CommandOk { modified_catalog: false }`; stat version stays unchanged so plan-cache entries remain valid | `crates/spg-engine/src/maintenance.rs::Engine::exec_analyze` (head) | `crates/spg-engine/tests/e2e/e2e_env_cfg_stats_frozen.rs` | LANDED |
| `SPG_TEST_PLAN_DETERMINISTIC=1` | Cost-based JOIN reorder skipped — INNER-join chain stays in declared order regardless of per-table statistics | `crates/spg-engine/src/reorder.rs::reorder_joins_with` (head gate) + 4 read-path callsites in `execute.rs` (line 113) and `readonly.rs` (lines 210 / 361 / 415) | `crates/spg-engine/tests/e2e/e2e_env_cfg_plan_deterministic.rs` | LANDED |
| `SPG_TEST_FIXED_CLOCK_MICROS=N` | Engine clock pinned to a fixed instant — `now()` / `CURRENT_DATE` / `CURRENT_TIMESTAMP` deterministic in env-configured hosts (the server permutations) | `crates/spg-engine/src/lib.rs` (`with_env_cfg` clock install) | `crates/spg-engine/tests/e2e/e2e_env_cfg_fixed_clock.rs` | LANDED |
| `SPG_TEST_DISABLE_JOINFOLD=1` | v7.32 joinfold rewrite suppressed; planner sees the raw join tree | `crates/spg-engine/src/select.rs:1873` (`try_fold_inner_joins` gate) | `crates/spg-engine/tests/e2e/e2e_env_cfg_disable_joinfold.rs` | LANDED |

## Conventions

- **Acceptor**: the single read site (`engine.env_cfg().<field>`) that
  flips the production behaviour. If a GUC needs multiple read sites,
  list all of them on the same row, comma-separated. The first listed
  site is the canonical reference for `grep` audits.
- **Status**:
  - `LANDED` — acceptor wired + unit pin green.
  - `TBD` — slot reserved; needs an acceptor + a unit pin to flip to
    `LANDED`. TBD rows do not pass the day-5 acceptance bar but exist
    so the lint can already enforce "no orphan `SPG_TEST_*` symbols".
- **Adding a GUC**: edit `crates/spg-engine/src/testkit/env_config.rs`
  + add a unit pin under `crates/spg-engine/tests/e2e/` + insert a row
  here. All three land in the same commit.
- **Removing a GUC**: must have a v7.x replacement and a migration
  note; do not silently delete a row.

## Lint check

CI runs:

```sh
git grep -E 'SPG_TEST_[A-Z_]+' crates/ \
    | grep -v 'crates/spg-engine/src/testkit/env_config.rs' \
    | grep -v 'crates/spg-engine/tests/e2e/e2e_env_cfg_' \
    | awk -F'SPG_TEST_' '{print $2}' \
    | sed -E 's/[^A-Z_].*//' \
    | sort -u
```

Every printed symbol must appear in the table above. Any orphan fails
the build.

## Maintenance principles

1. Flaky test → first reflex is **"which GUC pins the nondeterminism?"**,
   not `#[ignore]` or retry. If no GUC exists, add one.
2. `EnvConfig` defaults must remain production-identical so a release
   build with no env vars set is bit-for-bit the historical engine.
3. Acceptors are `if env_cfg.<field>` gates on a `bool` / `Option<u64>`
   field load. They must not consult `std::env` on a hot path.
4. Every acceptor carries an inline comment `v7.38 元机制 D acceptor
   — <GUC_NAME>` so `git grep` lands on the implementation from this
   index.

## Host-side fault knobs (spg-server; S3.4/D28 family)

| Knob | Surface | Site | Acceptance | Status |
|---|---|---|---|---|
| `SPG_FAIL_WAL_QUOTA_BYTES=N` | WAL append refuses past N bytes (ENOSPC-shaped) | main.rs ChaosKnobs | e2e_chaos | LANDED (v4.29) |
| `SPG_FAIL_FSYNC_AT=K` | K-th client-path WAL fsync fails once (EIO) | main.rs ChaosKnobs | e2e_fsync_fail_round190 | LANDED (r190) |
| `SPG_CHAOS_FSYNC_DELAY_US=N` | every client-path WAL fsync sleeps N µs first (a real disk on tmpfs) | main.rs ChaosKnobs | e2e_group_commit_920 | LANDED (9.2.0) |
| `SPG_CHAOS_CHECKPOINT_EXIT_AFTER=N` | a checkpoint ends the process after its step N (1 manifest, 2 snapshot, 3 new WAL file) | main.rs ChaosKnobs | e2e_wal_sessions_920 | LANDED (9.2.0) |
| `SPG_CHAOS_FOLLOWER_EXIT_AT=<place>:<n>` | a follower ends the process the n-th time it gets to a place (snapshot, reset, installed, frame, synced, logged, record, applied, newfile) | replication/follower_exit.rs | e2e_follower_stops_920, e2e_follower_position_920 | LANDED (9.2.0) |
| `SPG_CHAOS_FOLLOWER_FAIL_AT=<place>:<n>` | the same, with an error returned there once | replication/follower_exit.rs | e2e_follower_position_920, e2e_follower_sessions_920 | LANDED (9.2.0) |
| `SPG_CHAOS_FOLLOWER_HOLD_AT=<place>:<n>:<file>` | the same, waiting there while the file exists | replication/follower_exit.rs | e2e_follower_position_920, e2e_follower_sessions_920 | LANDED (9.2.0) |
| `SPG_CHAOS_SUBSCRIPTION_EXIT_AFTER_SYNC=1` | a subscriber ends the process right after logging a table refresh | replication/initial_sync.rs exit_after_sync | e2e_subscription_initial_sync_920 | LANDED (9.2.0) |
| `SPG_DISABLE_WAL_PREFLIGHT=1` | skip oversize preflight so append fails in-path | main.rs ChaosKnobs | chaos tests | LANDED (v4.34) |
| `SPG_FAIL_AUDIT_AT=K` | K-th audit append fails once (EIO) | main.rs audit_fault_fires | suitelib audit_append_fault (pins the discovered error-but-applied ordering defect) | LANDED (r1055) |
| `SPG_FAULT_RECOVERY_PAUSE_MS=N` | sleep N ms per replayed WAL frame (kill-window widener) | wal.rs replay_wal_bytes | suitelib kill_during_recovery | LANDED (r1055) |
