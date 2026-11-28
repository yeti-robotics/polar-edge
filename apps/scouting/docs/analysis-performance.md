# Team analysis crawl performance

Verified locally on November 28, 2026. No production load test or configuration change was performed.

## Changes

- `/robots.txt` disallows `/analysis` and `/picklist` for every crawler. This is a crawler directive, not access control.
- AI team summaries, generation, summary invalidation, UI components, and scouting-only AI dependencies are removed. Scout comments remain available. Basecamp still uses the shared AI package.
- React request caching uses primitive `(teamNumber, organizationId, eventId)` arguments. Four team-page sections share one metrics promise: three metrics queries per page instead of twelve. There is no persistent metrics cache to become stale after scouting edits.
- Shared SQL views calculate cycles for the selected forms, and consensus/RP totals for the selected matches. Alliance calculations still include the other teams in the match. Lateral joins with the views' unique keys prevent the planner from reverting to full-season aggregation.
- Added `team_match(team_number, event_id)` for team-only and team/event lookups. Retained the event-first index for event lists and picklists. Existing form-by-match, cycle-by-form/phase, climb-by-form, match-slot, TBA-breakdown, and event/team COPR indexes cover the remaining lookups. EXPLAIN ANALYZE confirmed indexed access on populated lookup paths; PostgreSQL may appropriately scan tiny tables.
- The team-query module explicitly uses `analysisDb`. It is a Drizzle client with the same schema and database URL as `db`, backed by a separate pool with `max: 1`. Calls still use `await analysisDb.select(...)`. Other analysis queries wait for its connection; ordinary application queries retain the general pool. The analysis connection disables PostgreSQL parallel query workers and JIT, with a 10-second SQL timeout and a 15-second connection/queue timeout. This is per Node process, not a global limit across replicas.

## Method and correctness

The opt-in `team-performance.db.test.ts` starts an isolated PostgreSQL 17 container with a one-CPU, 1-GiB limit and synthetic data: 60 teams, two events, 120 matches, 1,440 active forms from two organizations, and 11,520 cycles. Half the teams have COPR; the others use captured manual estimates. It includes TBA climb values, missing scores/observations through the regular tests, and a deleted form.

The benchmark installs the pre-change view definitions from migration snapshot 0025 and executes the original metrics query implementation pinned in the test fixture. It then installs snapshot 0026 and compares every row of six shared views and metrics for all 50 teams. Existing database tests cover organization isolation, fuel source availability, and COPR/manual behavior. The benchmark also checks event scoping and read-after-update behavior.

Both database comparison phases use the same bounded connection configuration, with JIT disabled, to compare SQL without giving the new code a concurrency advantage. Four workers read 50 distinct teams. The old phase invokes metrics four times per team, matching the original page. The new phase invokes it once. `pg_stat_statements` supplies measured execution times and counts, excluding planning, connection waiting, network, and rendering.

These are cold **application-cache** requests. Fixture insertion and correctness comparisons warm PostgreSQL buffers. They are not disk-cold measurements or estimates of production latency.

## Results

Final representative run, rounded (Node 24.11.1 client/server; PostgreSQL 17). The full test suite, typecheck, and production build were also verified on the repository-required Node 26.13.0:

| Database query | Before mean (range) | After mean (range) |
| --- | ---: | ---: |
| Match/climb/CLANK/RP/Goblin aggregation | 31.44 ms (26.98–111.83) | 5.92 ms (5.40–6.80) |
| Fuel metrics | 11.31 ms (9.55–34.75) | 0.48 ms (0.41–0.81) |
| Uptime/downtime | 0.13 ms (0.11–0.33) | 0.12 ms (0.11–0.19) |

Estimated summed SQL execution for a team page's metrics, derived from those measured means: **171.5 ms before** (`4 × 42.88 ms`), **6.52 ms after**. This is database work, not wall-clock page latency; the original page ran queries concurrently. It excludes other page queries and the removed AI call.

| 50-team metrics workload, four workers | Before | After |
| --- | ---: | ---: |
| Queries observed | 600 | 150 |
| Wall time | 10.15 s | 0.79 s |
| Per-team p50 / p95 including waiting | 781 / 926 ms | 62 / 68 ms |
| PostgreSQL container CPU time | 10.03 CPU-s | 0.77 CPU-s |

A fresh **production Next server** then served 50 distinct `/analysis/teams/<id>` HTTP requests at concurrency four:

- 50/50 returned HTTP 200, retained scout observations, and contained no AI summary or streamed error digest.
- Total crawl: **1.22 s**; page p50 **78 ms**, p95 **269 ms**. No metrics cache was prewarmed.
- Exactly **150 metrics queries** and **450 total SELECTs**: each of the nine page query shapes ran 50 times. This verifies request deduplication through real server rendering.
- PostgreSQL container CPU: **1.05 CPU-s**, measured from just before server startup through crawl completion. Container cgroup memory high-water mark: **174.5 MiB** (includes the tmpfs-backed fixture and prior benchmark phases; not a before/after memory delta).
- Next process-tree sampled peak RSS: **261.4 MiB**, sampled every 500 ms. CPU: **1.29 CPU-s**, including startup. Shorter peaks can be missed.

Full scouting suite: 150 tests passed, one opt-in performance test skipped in the ordinary run. The explicit benchmark run passed separately. TypeScript, changed-file Biome checks, and the production build passed. The build used a disposable database.

## Reproduce

From `apps/scouting`, with local Docker available:

```sh
./node_modules/.bin/vitest run --coverage.enabled=false
ANALYSIS_BENCHMARK=1 ANALYSIS_HTTP=1 ./node_modules/.bin/vitest run --project db src/features/analysis/team-performance.db.test.ts --coverage.enabled=false
```

`ANALYSIS_HTTP=1` runs Next dev. To exercise an existing production build instead, set `ANALYSIS_HTTP=production`. Build it first against an isolated database. The harness overrides the child server's database URL with its throwaway database and never uses `.env.local`'s database. It writes raw query statistics and plans to `/tmp/scouting-analysis-benchmark.json`, a summary to `/tmp/scouting-analysis-summary.json`, and server logs to `/tmp/scouting-analysis-next.log`.

## Limits

The test establishes a successful bounded crawl on representative synthetic data, not a universal ceiling for a shared production droplet. Production dataset size, authenticated organization-only sections, disk-cold PostgreSQL, and all 12 containers' combined load were not reproduced. Full before-change HTTP latency was not measured; the before/after comparison covers the original metrics workload and shared-view correctness.

One analysis backend cannot fan out across both CPUs, but JavaScript rendering and general-pool queries still consume CPU. Multiple app processes each have their own analysis pool. Edge request/concurrency limits are still appropriate for bots that ignore robots.txt or for larger sustained floods; container CPU/memory limits are the hard shared-host safeguard. Neither was changed here.
