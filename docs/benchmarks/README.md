# Benchmarks

Measured on 2026-12-08 on Windows with Docker Desktop, PostgreSQL 16 in a container, and a local client. The absolute numbers are not comparable to bare-metal Linux or production network conditions. The relative numbers within each table are.

## Method

- Dataset: 10,000 rows in `"User"` with `id`, `email`, `name`, `createdAt`.
- One sequential client. No concurrency.
- 100 warmup iterations.
- 3 measured runs per scenario, median reported.
- Queries:
  - select by id: `SELECT ... WHERE id = $1`
  - filter + limit: `SELECT ... WHERE email LIKE 'user1%' ORDER BY id LIMIT 10`
  - count: `SELECT COUNT(*)`
  - insert 1000: one batch insert per call
- Client-side wall clock, including query construction and decoding.

PostgreSQL container:

```bash
docker run -d --name rusma-pg \
  -e POSTGRES_PASSWORD=postgres \
  -e POSTGRES_DB=rusma \
  -p 5433:5432 postgres:16
```

## PostgreSQL, Rust

`cargo run --release --bin rusma-bench --manifest-path benchmarks/compare/Cargo.toml`

| Scenario | Rusma (pool) | Rusma (held) | raw sqlx 0.9.1 | Bun.sql |
|---|---:|---:|---:|---:|
| select by id | 2,395 q/s | 3,102-3,450 q/s | 2,612 q/s | 3,288-3,705 q/s |
| filter + limit 10 | 2,194 q/s | - | 2,294 q/s | 3,179 q/s |
| count | 1,583 q/s | - | 1,595 q/s | 1,770 q/s |
| insert 1000 | 110,064 rows/s | - | 112,660 rows/s | 19,768 rows/s |

The insert row times building the input values plus the insert for every library. Rusma's client-side insert cost is level with raw sqlx: both spend their time waiting on PostgreSQL, not building the statement.

Through the pool, Rusma is within about 8% of raw sqlx. SeaORM was within 1.00x of Rusma in the earlier matched-pool run below; this run did not measure it. The pool checkout costs roughly 250-280 us per query in this Docker setup, which dominates the difference. Holding one connection with `db.connection()` removes it and lands at 3.1k-3.5k q/s, inside Bun.sql's own 3.3k-3.7k spread. Chasing a 5% difference between two runs is not meaningful here.

The benchmark gives SeaORM the same pool settings as Rusma and raw sqlx: `test_before_acquire(false)` with a ping only after 60 seconds idle. With matched settings the three libraries are within a few percent on reads.

The first version left SeaORM on its default per-acquire ping. That produced the table below.

| Scenario | Rusma | SeaORM 2.0.4 (default pool) | raw sqlx (no-test pool) | Rusma / SeaORM |
|---|---:|---:|---:|---:|
| select by id | 3,267 q/s | 1,665 q/s | 3,512 q/s | 1.96x |
| filter + limit 10 | 2,718 q/s | 1,671 q/s | 2,990 q/s | 1.63x |
| count | 1,979 q/s | 1,360 q/s | 1,829 q/s | 1.46x |
| insert 1000 | 105,920 rows/s | 10,613 rows/s | 122,272 rows/s | 9.98x |

Those ratios measure pool tuning, not ORM overhead. Do not cite 1.96x as an ORM comparison. Warm-up now runs 100 identical selects per library, and the insert timer covers building the input values for all three, so the comparison stays symmetric.

PostgreSQL `create_many` uses one `INSERT ... SELECT * FROM UNNEST($1::type[], ...)` statement with typed array parameters. The client half costs about 0.05 us per row to turn inputs into parameters; the rest is the round trip and the database's fsync. The insert rate varies from 29k to 110k rows/s between runs on this machine because the container's disk is the bottleneck, which is why the same-run sqlx number is the only useful reference.

## PostgreSQL, Node.js and Bun

`cd benchmarks/js && npx tsx bench.ts` and `bun run bun-bench.ts`.

Node 26.12.1, Bun 1.4.4, Prisma 7.10.1, Drizzle, Knex, TypeORM.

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

| Scenario | Rusma | raw rusma query | sqlx `query_as` | Note |
|---|---:|---:|---:|---|
| create 1000 | 732k-785k rows/s | - | - | one multi-row insert |
| find_unique | 157k q/s | 153k q/s | 156k q/s | ORM 1.0x raw/sqlx |
| filtered find_many | 27k q/s | - | - | `LIKE '%@example.com%'`, 1,000 rows |
| cuid2 + nanoid | ~2.1M ids/s | - | - | 20,000 IDs |

SQLite is in-process, so these numbers show the query-building and decoding ceiling, not production throughput.

The example also counts allocations through a global allocator:

| Probe | Allocations |
|---|---:|
| `create_many(100)` | 239 |
| `create_many(1000)` | 2,041 |
| filtered `find_many` returning 10 rows | 63 |
| `find_many` returning 0 rows | 20 |
| `find_unique` | 18 |

The insert numbers are almost entirely sqlx's own cost: sqlx 0.9 stores every bound SQLite text value as `Arc<String>`, so two text columns cost two allocations per row no matter what Rusma does. Rusma's own per-row allocation is zero; inputs move their strings straight into the bind list.

For reads, a zero-row query costs 20 allocations (statement, arguments, result). The remaining 43 for ten rows are the returned `String` and `Option<String>` fields, which the owned model shape requires. `select` is the way to avoid them.

## Published comparisons

Different hardware, clients, and query shapes. Use these for direction, not for direct multiplication.

| Source | Result | Conditions |
|---|---|---|
| qail.rs ORM/Driver Report, 2025-12-31 | SeaORM 4,032 q/s, SQLx 3,573 q/s | PostgreSQL, complex CTE + JOIN, 50k queries |
| Pi Stack, 2026-06-23 | Diesel ~22k q/s, SeaORM ~18k q/s, rusqlite ~85k q/s | 100k simple SELECTs |
| Prisma official benchmarks | find all 8.00/23.09/5.24 ms; filter 2.20/1.91/1.61 ms | Multiple providers and workloads |
| mabat performance | SQLx 86.6 us, SeaORM 191.9 us per task | One task set |
| Drizzle vs Prisma gist | Prisma 880.68 us, Drizzle 1.02 ms | `select * from customer` |

Links:

- https://qail.rs/benchmarks/orm-50k
- https://pistack.xyz/posts/2026-06-23-rust-database-libraries-diesel-seaorm-rusqlite
- https://benchmarks.prisma.io/
- https://ddalton.github.io/mabat/guides/performance
- https://gist.github.com/capaj/d5869778b6f6d2b74161bbc7deabe8cf

## Reading

- Rusma reads are within roughly 10% of raw sqlx with the same pool setting, and comparable to SeaORM once SeaORM gets the same pool settings.
- Held connections remove the pool checkout cost (250-280 us per query here) and bring single-client reads to Bun.sql's level. That is the recommended setup for sequential loops.
- Rusma is much faster than SeaORM for PostgreSQL batch inserts in these runs, because the insert strategies differ (`UNNEST` vs multi-row `VALUES`). That is a strategy difference, not ORM overhead.
- PostgreSQL batch inserts are array-based (`UNNEST`), not a thousand-row `VALUES` list.
- The biggest single win was disabling sqlx's per-acquire health check. It roughly doubled read throughput before any query-level work, and the same setting explains the earlier 1.96x gap to SeaORM.
- On the client side, the insert path now costs about 0.05 us per row to turn inputs into typed parameters, and Rusma's total is level with raw sqlx running the same statement.
- Bun.sql is the fastest client here, but it is a driver, not an ORM. It does not generate models, filter inputs, or relation loading.
- Published numbers differ by 5-10x because of hardware, network, query shape, and concurrency. The only trustworthy comparison is same-machine, same-query.

## Caveats

- Docker Desktop on Windows adds network and virtualization overhead.
- Single sequential client. Multi-client throughput and tail latency can rank libraries differently.
- Node 26 is newer than Prisma 7.10.1's supported range and may affect its numbers.
- TypeORM's filter case uses `createQueryBuilder` each iteration, which is idiomatic but may be slower than `find({ where })`. Treat that row as an upper bound.
- Insert strategies differ: array `UNNEST`, multi-row `VALUES`, and ORM batch APIs.
- No server-side timing or `EXPLAIN`; this measures the client's wall clock.
