# Benchmarks

Measured on 2026-12-16 on Windows with Docker Desktop, PostgreSQL 16 in a container, and a local client. The absolute numbers are not comparable to bare-metal Linux or production network conditions. The relative numbers within each table are.

## Method

- Dataset: 10,000 rows in `"User"` with `id`, `email`, `name`, `createdAt`. The SQLite example seeds 1,000 users and 2 posts per user. PostgreSQL adds 2,000 posts for users 1-1000 so the include scenario has real children. No scenario uses more than 10,000 user rows.
- One sequential client. No concurrency.
- 100 warmup iterations before the warm scenarios.
- 3 measured runs per PostgreSQL scenario; 5 measured runs per SQLite scenario. Median reported.
- Client-side wall clock, including input construction, query construction, and row decoding. Bulk-insert timers build their input vectors inside the timer for every library.
- Cold start is measured separately on fresh clients, before the warm tables (see below).
- Pools across the three libraries use the same settings: max 10 connections, 30 s acquire timeout, no ping on every acquire, and a ping only after 60 s idle where the library supports that hook.

PostgreSQL container:

```bash
docker run -d --name rusma-pg \
  -e POSTGRES_PASSWORD=postgres \
  -e POSTGRES_DB=rusma \
  -p 5433:5432 postgres:16
```

## Scenario coverage

| Scenario | Where | Statement shape | What it stresses |
|---|---|---|---|
| connect | SQLite | `Client::new("sqlite::memory:")`, fresh database per sample | URL parsing, SQLite connect options, pool construction, connection open |
| connect + first query | SQLite | fresh client plus `SELECT 1` | The above plus the first statement on the connection |
| cold client + find by id | PostgreSQL | fresh pool/client plus one `find_unique` | TCP connect, PostgreSQL startup/auth, pool construction, first prepared statement |
| find_unique | Both | `SELECT ... WHERE id = ?` | Primary-key lookup, single-row decode, static prepared statement cache, model construction |
| find_first | Both | `SELECT ... ORDER BY id ASC LIMIT 1` | Ordered limit plan, optional single-row decode, find-first wrapper |
| find_many 10 / 100 | Both | `SELECT ... LIMIT 10` / `LIMIT 100` | Result-vector growth, row decoding, owned string allocation |
| find_many 1000 | SQLite | `SELECT ... LIMIT 1000` | Large result set decode and peak heap working set |
| filtered find_many | Both | `email LIKE ... ORDER BY id LIMIT 10` (SQLite: `contains`, PostgreSQL: `starts_with`) | Filter input building, LIKE pattern escaping, scan plus sort/limit |
| count | Both | `SELECT COUNT(*)` | Scalar query path, query builder, no row decoding |
| create single | Both | one `INSERT ... RETURNING` per call | Per-statement round trip and commit/fsync, RETURNING decode, input construction |
| create_many 100 / 1000 | Both | batched insert: one multi-row `VALUES` per chunk in SQLite, `INSERT ... SELECT FROM UNNEST` in PostgreSQL | Input vector construction, parameter collection, SQL string building, batch round trip |
| update by id | Both | `UPDATE ... SET name = ? WHERE id = ? RETURNING` | Write path, unique lookup, input construction |
| delete by id | Both | `DELETE ... WHERE id = ? RETURNING` | Write path, unique lookup, row removal. Rows are seeded outside the timer |
| find_many 10 + include | Both (SQLite, Rusma/SeaORM only for PostgreSQL) | 10 users plus their posts | Relation loading (second query with `IN` and grouping into `Option<Vec<Post>>`) |
| held connection | PostgreSQL | `find_unique` through `db.connection()` | Pool checkout cost removed for sequential loops |
| raw rusma / sqlx find_unique | SQLite | the same `SELECT` through `query_raw` or `sqlx::query_as` | Builder and generated-model overhead against raw decoding and dynamic SQL |

The PostgreSQL include case runs the same two-query shape for both ORMs: Rusma uses `include(UserInclude::posts())`, and SeaORM has no Prisma-style include so the benchmark loads users, collects ids, and fetches posts with `is_in`. Raw sqlx skips this scenario.

## Cold vs warm

Warm runs reuse one long-lived client/pool per library. Statements are prepared and cached by the 100-query warmup, so the warm tables measure steady-state execution: query building, binding, round trip, and decoding. The SQLite memory probes also run after warmup so they do not include statement preparation.

Cold start creates a brand-new client, pool, or connection for every sample, runs one query, and discards it. The reported value is the median of several fresh clients. PostgreSQL uses 7 samples per library and includes connect, PostgreSQL startup/auth, pool setup, and the first `find_unique`. SQLite uses 11 samples for connect alone and for connect plus `SELECT 1`. Cold numbers are not comparable to warm numbers or to cold starts against a remote or serverless database.

## Memory methodology

The SQLite example installs a counting `GlobalAlloc`. Every `alloc`, `realloc` that returns a new pointer, and matching `dealloc` updates four atomics:

- `ALLOCS`: allocation and realloc calls.
- `BYTES`: gross bytes requested through `alloc` and realloc growth.
- `LIVE`: currently live requested bytes, incremented on allocation and decremented on free.
- `PEAK`: the high-water mark of `LIVE`.

Each timed scenario loop reports `allocs/op` and `bytes/op` as the deltas across the loop divided by the operation count. A separate memory-probe table starts a window by resetting `PEAK` to the current `LIVE`, runs one call, and reports the extra peak live bytes above the baseline. Input vectors for `create_many` are built before the probe window, while the timed rows include input construction for every library.

Limits of this method:

- It counts requested `Layout` sizes, not allocator metadata, fragmentation, or RSS. The numbers are a lower bound on real process growth.
- Counters are process-wide. They include Tokio, sqlx, rusma, and formatting allocations and do not attribute bytes to a subsystem.
- The peak counter is global. Tokio's worker threads are parked during the single-call probes, but any background allocation would still raise the peak.
- SQLite's in-memory database pages live in C heap outside Rust's global allocator, so dataset memory is not visible here.
- `bytes/op` is gross allocation volume, not retained memory. A call can allocate hundreds of kilobytes, free most of it, and show a much smaller peak live delta.
- Cold first queries allocate more than warm ones; the memory table only covers warm calls.

## PostgreSQL, Rust

`cargo run --release --bin rusma-bench --manifest-path benchmarks/compare/Cargo.toml`

Set `RUSMA_BENCH_PG_URL` to the benchmark database (defaults to the Docker container above: `postgresql://postgres:postgres@localhost:5433/rusma`). Each cell is operations per second with mean latency in parentheses; `create_many` cells are rows per second.

### Cold start

Median of 7 fresh clients; each sample includes connect and one `find_unique` by id.

| Client startup | Median |
|---|---:|
| Rusma | 4.9 ms |
| SeaORM 2.0.4 | 5.1 ms |
| raw sqlx 0.9.1 | 5.2 ms |

### Warm scenarios

Median of 3 runs per library.

| Scenario | Rusma (pool) | Rusma (held) | SeaORM 2.0.4 | raw sqlx 0.9.1 | Rusma / SeaORM |
|---|---:|---:|---:|---:|---:|
| find_unique | 2,790 q/s (358 us) | 3,952 q/s (253 us) | 2,672 q/s (374 us) | 2,696 q/s (371 us) | 1.04x |
| find_first | 2,498 q/s (400 us) | - | 2,428 q/s (412 us) | 3,072 q/s (326 us) | 1.03x |
| find_many 10 | 2,500 q/s (400 us) | - | 2,401 q/s (417 us) | 2,601 q/s (385 us) | 1.04x |
| find_many 100 | 1,783 q/s (561 us) | - | 1,877 q/s (533 us) | 1,861 q/s (537 us) | 0.95x |
| filter + limit 10 | 2,502 q/s (400 us) | - | 2,797 q/s (358 us) | 2,785 q/s (359 us) | 0.89x |
| count all | 1,638 q/s (611 us) | - | 1,857 q/s (539 us) | 1,558 q/s (642 us) | 0.88x |
| create single | 203 q/s (4,933 us) | - | 179 q/s (5,586 us) | 221 q/s (4,517 us) | 1.13x |
| create_many 100 | 38,391 rows/s | - | 39,429 rows/s | 43,609 rows/s | 0.97x |
| create_many 1000 | 18,205 rows/s | - | 11,875 rows/s | 17,732 rows/s | 1.53x |
| update by id | 948 q/s (1,055 us) | - | 892 q/s (1,121 us) | 956 q/s (1,046 us) | 1.06x |
| delete by id | 978 q/s (1,023 us) | - | 948 q/s (1,055 us) | 1,002 q/s (998 us) | 1.03x |
| find_many 10 + include | 1,624 q/s (616 us) | - | 1,553 q/s (644 us) | - | 1.05x |

The insert and update/delete rows are dominated by PostgreSQL fsync on Docker Desktop's disk, not by client code. `create single` moved from 899 q/s in an aborted earlier run to 203 q/s in the complete run, almost exactly 4x, with no code change; `create_many` also moved from 28k to 38k rows/s for 100 rows and 17.8k to 18.2k rows/s for 1,000 rows. Read scenarios moved by 10-15% between runs. Differences under roughly 15% on reads are inside run-to-run noise, so the `0.88x`-`1.16x` band is not a stable ordering.

Rusma's delete path returns the deleted row (`DELETE ... RETURNING` and decode); SeaORM's `delete_by_id().exec()` returns only the affected-row count, so the delete comparison gives SeaORM slightly less work. Rusma's create builds input and returns the row; SeaORM and sqlx build the same input inside the timer and also run `RETURNING`-less inserts (sqlx does not return the row), another small asymmetry in the write rows.

## Reading the PostgreSQL results

- With matched pool settings, Rusma, SeaORM, and raw sqlx land within roughly 10-15% of each other on every read scenario in this run. The spread is smaller than the run-to-run variance measured on this machine.
- Holding one connection with `db.connection()` removes the pool checkout cost: 3,952 q/s held versus 2,790 q/s pooled for `find_unique`, about 105 us per query here. Earlier runs measured 250-280 us because the pooled number itself was slower; the saved cost is the gap between the two rows in the same run.
- `create_many` is batched differently by each library: Rusma and sqlx use `INSERT ... SELECT * FROM UNNEST($1::type[], ...)` with array parameters, while SeaORM emits a multi-row `VALUES` list. In this run Rusma and sqlx match within noise, and SeaORM is slower at 1,000 rows. Earlier runs on a less loaded container saw 29k-110k rows/s for the same statement, which is why the same-run sqlx number is the only useful reference.
- The include scenario costs about 216 us more than the 10-row read (616 us versus 400 us) and adds a second query plus grouping on both sides. Both libraries use two round trips, so the comparison measures decode and query building rather than join strategy.
- PostgreSQL `create_many` turns inputs into typed arrays on the client; the earlier insert breakdown (`pg_bench`) measured about 0.05 us per row for that conversion, with the rest spent waiting on the server and fsync.

## PostgreSQL history

The first version left SeaORM on its default per-acquire ping. That produced the table below (measured 2026-12-08).

| Scenario | Rusma | SeaORM 2.0.4 (default pool) | raw sqlx (no-test pool) | Rusma / SeaORM |
|---|---:|---:|---:|---:|
| select by id | 3,267 q/s | 1,665 q/s | 3,512 q/s | 1.96x |
| filter + limit 10 | 2,718 q/s | 1,671 q/s | 2,990 q/s | 1.63x |
| count | 1,979 q/s | 1,360 q/s | 1,829 q/s | 1.46x |
| insert 1000 | 105,920 rows/s | 10,613 rows/s | 122,272 rows/s | 9.98x |

Those ratios measure pool tuning, not ORM overhead. Do not cite 1.96x as an ORM comparison. Warm-up now runs 100 identical selects per library, and the insert timer covers building the input values for all three, so the comparison stays symmetric.

## PostgreSQL, Node.js and Bun

`cd benchmarks/js && npx tsx bench.ts` and `bun run bun-bench.ts`.

Node 26.12.1, Bun 1.4.4, Prisma 7.10.1, Drizzle, Knex, TypeORM. These numbers were measured on 2026-12-08 and were not re-run for this update.

| Scenario | Prisma | Drizzle | Knex | TypeORM | pg | Bun.sql |
|---|---:|---:|---:|---:|---:|---:|
| select by id | 2,098 q/s | 2,428 q/s | 2,513 q/s | 2,319 q/s | 2,682 q/s | 4,674 q/s |
| filter + limit 10 | 2,127 q/s | 2,022 q/s | 2,236 q/s | 2,196 q/s | 2,762 q/s | 4,398 q/s |
| count | 1,461 q/s | 1,417 q/s | 1,390 q/s | 1,527 q/s | 1,444 q/s | 2,107 q/s |
| insert 1000 | 12,208 rows/s | 15,054 rows/s | 18,654 rows/s | 13,589 rows/s | 19,543 rows/s | 20,902 rows/s |

Bun.sql is the fastest in this single-client test. Its PostgreSQL client is written in Zig, uses named prepared statements, and pipelines queries automatically. Prisma, Drizzle, Knex, and TypeORM land in the same 2.0-2.7k q/s band for reads.

Pipelining batches work when multiple queries are in flight. It does not remove the round trip for one awaited query. The part that is portable to Rusma is the connection handling: keep one connection checked out for sequential work, and do not ping it on every checkout. `db.connection()` and the pool change implement that. The remaining gap is the native driver and protocol pipelining, which would require replacing sqlx with a custom PostgreSQL driver.

## SQLite in memory

`cargo run --release -p rusma-e2e --example bench`

### Cold start

Median of 11 fresh in-memory databases; min and max across the samples.

| Scenario | Median | Min | Max |
|---|---:|---:|---:|
| connect `sqlite::memory:` | 160.0 us | 112.4 us | 542.0 us |
| connect + first query | 198.5 us | 174.9 us | 325.9 us |

### Warm scenarios

Median of 5 runs; 100 warmup queries on the read paths. `create_many` rows are batches per second (one call inserts 100 or 1,000 rows), and the us/op is per call.

| Scenario | Ops | ops/s | us/op |
|---|---:|---:|---:|
| find_unique | 10,000 | 154,999 | 6.45 |
| find_first | 10,000 | 61,910 | 16.15 |
| find_many 10 | 5,000 | 22,466 | 44.51 |
| find_many 100 | 2,000 | 3,324 | 300.81 |
| find_many 1000 | 1,000 | 669 | 1,493.90 |
| filtered find_many | 2,000 | 27,793 | 35.98 |
| count | 10,000 | 195,970 | 5.10 |
| create single | 2,000 | 53,047 | 18.85 |
| create_many 100 (calls) | 50 | 5,688 (568,800 rows/s) | 175.82 |
| create_many 1000 (calls) | 10 | 698 (698,000 rows/s) | 1,432.57 |
| update by id | 2,000 | 72,856 | 13.73 |
| delete by id | 1,000 | 83,947 | 11.91 |
| find_many 10 + include | 2,000 | 13,608 | 73.48 |
| raw rusma find_unique | 10,000 | 168,327 | 5.94 |
| sqlx find_unique | 10,000 | 168,039 | 5.95 |

SQLite is in-process, so these numbers show the query-building and decoding ceiling, not production throughput. The generated `find_unique` path is about 8% behind `query_raw` and `sqlx::query_as` in this run (155k versus 168k q/s); the raw rows also pay for their dynamic-SQL path, and all three land at 15-18 allocations per call, so the gap is small in absolute terms.

### Allocations and bytes per operation

The same warm loops, with allocator deltas divided by operation count. `bytes/op` is gross bytes requested per operation, not retained memory.

| Scenario | allocs/op | bytes/op |
|---|---:|---:|
| find_unique | 16.0 | 6,299 |
| find_first | 26.1 | 7,487 |
| find_many 10 | 64.7 | 12,100 |
| find_many 100 | 410.6 | 56,914 |
| find_many 1000 | 3,989.3 | 495,535 |
| filtered find_many | 68.0 | 12,236 |
| count | 18.0 | 6,441 |
| create single | 24.0 | 6,844 |
| create_many 100 | 437.1 | 52,573 |
| create_many 1000 | 4,043.0 | 432,952 |
| update by id | 21.0 | 6,869 |
| delete by id | 18.0 | 6,596 |
| find_many 10 + include | 191.7 | 38,459 |
| raw rusma find_unique | 18.0 | 6,552 |
| sqlx find_unique | 15.0 | 6,268 |

### Memory probes

One call per probe after warmup, with `PEAK` reset at the start of the window. `peak live` is the highest live-byte level reached above the baseline, not the total process memory.

| Probe | Peak live | Allocs | Bytes |
|---|---:|---:|---:|
| find_unique | 4.7 KiB | 14 | 6,066 |
| find_many 10 | 5.4 KiB | 60 | 11,708 |
| find_many 1000 | 341.9 KiB | 3,978 | 497,114 |
| find_many 10 + include | 15.1 KiB | 173 | 36,762 |
| create_many 100 | 15.7 KiB | 235 | 39,160 |
| create_many 1000 | 142.0 KiB | 2,040 | 297,720 |

The bulk-insert probes build their input vectors outside the window, so `create_many 1000` shows 2,040 allocations and 142 KiB peak live for the call itself; the timed row shows 4,043 allocations per call because it also builds 1,000 email strings and the input vector inside the timer.

The insert numbers are almost entirely sqlx's own cost: sqlx 0.9 stores every bound SQLite text value as `Arc<String>`, so two text columns cost two allocations per row no matter what Rusma does. Rusma's own per-row allocation is zero; inputs move their strings straight into the bind list.

For reads, a zero-row query costs about 20 allocations (statement, arguments, result). Returning 1,000 full users allocates roughly 3,989 times, about 496 KB of gross allocations and 342 KiB of peak live heap, almost all of it the owned `String` and `Option<String>` fields and the result vector. `select`/`omit` is the way to avoid them. The include probe adds 15 KiB of peak live heap and grows from 65 to 192 allocations per call for 10 users with 2 posts each, covering the second query, the `IN` id list, the grouping map, and the owned posts.

`cuid2 + nanoid` ran at 1,976,577 IDs/s over 20,000 generated IDs.

## Published comparisons

Different hardware, clients, and query shapes. Use these for direction, not for direct multiplication.

| Source | Result | Conditions |
|---|---|---|
| qail.rs ORM/Driver Report, 2025-12-31 | SeaORM 4,032 q/s, SQLx 3,573 q/s | PostgreSQL, complex CTE + JOIN, 50k queries |
| Pi Stack, 2026-06-23 | Diesel ~22k q/s, SeaORM ~18k q/s, rusqlite ~85k q/s | 100k simple SELECTs |
| Prisma official benchmarks | find all 8.00/23.09/5.24 ms; filter 2.20/1.91/1.61 ms | Multiple providers and workloads |
| Prisma vs Drizzle | Prisma 880.68 us, Drizzle 1.02 ms | `select * from customer` |

Links:

- https://qail.rs/benchmarks/orm-50k
- https://pistack.xyz/posts/2026-06-23-rust-database-libraries-diesel-seaorm-rusqlite
- https://benchmarks.prisma.io/
- https://gist.github.com/capaj/d5869778b6f6d2b74161bbc7deabe8cf

## Reading

- With matched pool settings, Rusma reads are within roughly 10-15% of raw sqlx and SeaORM in both the 2026-12-08 and 2026-12-16 runs; the measured spread is inside the 10-15% run-to-run noise on this Docker setup.
- Holding one connection removes the pool checkout cost, about 105 us per query in this run (3,952 versus 2,790 q/s). That is the recommended setup for sequential loops.
- PostgreSQL batch inserts are array-based for Rusma and sqlx (`UNNEST`) and multi-row `VALUES` for SeaORM. The container disk, not the client, dominates write rates, so treat absolute insert numbers as machine-dependent.
- For 1,000 rows, `create_many(1000)` on SQLite allocates about 433 KB per call and peaks at 142 KiB live; for reads, `find_many 1000` allocates about 496 KB and peaks at 342 KiB. Memory scales with returned owned rows, not with the query text.
- Cold start is connect-dominated and about 5 ms on localhost PostgreSQL for all three clients; SQLite in-memory connect is about 0.16 ms. Neither includes remote network latency, TLS, or serverless wake-up.
- Published numbers differ by 5-10x because of hardware, network, query shape, and concurrency. The only trustworthy comparison is same-machine, same-query.

## Caveats

- Docker Desktop on Windows adds network and virtualization overhead and makes fsync-heavy writes unstable: `create single` alone varied 4x between runs with no code change.
- Single sequential client. Multi-client throughput and tail latency can rank libraries differently.
- Read scenarios varied by 10-15% between runs; differences below that are noise.
- SQLite numbers also move with machine load. Two complete runs of the same binary gave 155k versus 208k q/s for `find_unique` and 73k versus 138k q/s for `update by id`; the allocation counts and memory probes stayed within a few percent across both.
- Node 26 is newer than Prisma 7.10.1's supported range and may affect its numbers (JS table not re-measured for this update).
- TypeORM's filter case uses `createQueryBuilder` each iteration, which is idiomatic but may be slower than `find({ where })`. Treat that row as an upper bound.
- Insert strategies differ: array `UNNEST`, multi-row `VALUES`, and ORM batch APIs.
- Rusma deletes and updates return the full row; SeaORM deletes return only rows affected.
- SQLite memory numbers count requested heap bytes through Rust's global allocator only; SQLite's own page storage lives in C heap and is not included.
- No server-side timing or `EXPLAIN`; this measures the client's wall clock.
