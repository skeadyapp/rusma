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

`cargo run --release --manifest-path benchmarks/compare/Cargo.toml`

| Scenario | Rusma | SeaORM 2.0.4 | raw sqlx 0.9.1 | Rusma / SeaORM |
|---|---:|---:|---:|---:|
| select by id | 3,031 q/s | 2,991 q/s | 3,183 q/s | 1.01x |
| filter + limit 10 | 3,400 q/s | 3,389 q/s | 3,382 q/s | 1.00x |
| count | 2,023 q/s | 2,087 q/s | 1,975 q/s | 0.97x |
| insert 1000 | 29,037 rows/s | 19,255 rows/s | 112,320 rows/s | 1.51x |

The insert row now times building the input values plus the insert for all three libraries. Earlier tables built the values outside the timer, which made Rusma's number look higher and SeaORM's unchanged.

The benchmark now gives SeaORM the same pool settings as Rusma and raw sqlx: `test_before_acquire(false)` with a ping only after 60 seconds idle. With matched settings the three libraries are within a few percent on reads (the table above).

The first version left SeaORM on its default per-acquire ping. That produced the table below.

| Scenario | Rusma | SeaORM 2.0.4 (default pool) | raw sqlx (no-test pool) | Rusma / SeaORM |
|---|---:|---:|---:|---:|
| select by id | 3,267 q/s | 1,665 q/s | 3,512 q/s | 1.96x |
| filter + limit 10 | 2,718 q/s | 1,671 q/s | 2,990 q/s | 1.63x |
| count | 1,979 q/s | 1,360 q/s | 1,829 q/s | 1.46x |
| insert 1000 | 105,920 rows/s | 10,613 rows/s | 122,272 rows/s | 9.98x |

Those ratios measure pool tuning, not ORM overhead. Do not cite 1.96x as an ORM comparison. Warm-up now runs 100 identical selects per library, and the insert timer covers building the input values for all three, so the comparison stays symmetric.

A held connection (`db.connection()`) on a current-thread runtime reached about 4.4k q/s for point selects. That is close to Bun.sql's 4.7k q/s.

PostgreSQL `create_many` uses one `INSERT ... SELECT * FROM UNNEST($1::type[], ...)` statement with typed array parameters. It reached about 95k-106k rows/s across runs, roughly ten times SeaORM's batch insert in this setup.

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
| create 1000 | 685k-790k rows/s | - | - | one multi-row insert |
| find_unique | 168k-198k q/s | 166k-171k q/s | 179k q/s | ORM 1.0-1.1x raw/sqlx |
| filtered find_many | 29k-31k q/s | - | - | `LIKE '%@example.com%'`, 1,000 rows |
| cuid2 + nanoid | ~2.2M ids/s | - | - | 20,000 IDs |

SQLite is in-process, so these numbers show the query-building and decoding ceiling, not production throughput.

The example also counts allocations through a global allocator: a filtered `find_many` takes about 60 allocations and `create_many` over 100 rows takes about 540, both including the async runtime's own bookkeeping.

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
- Rusma is much faster than SeaORM for PostgreSQL batch inserts in these runs, because the insert strategies differ (`UNNEST` vs multi-row `VALUES`). That is a strategy difference, not ORM overhead.
- PostgreSQL batch inserts are array-based (`UNNEST`), not a thousand-row `VALUES` list.
- The biggest single win was disabling sqlx's per-acquire health check. It roughly doubled read throughput before any query-level work, and the same setting explains the earlier 1.96x gap to SeaORM.
- Bun.sql is still top for single-client reads. Holding a connection and using a current-thread runtime gets Rusma within about 10% of it.
- Bun.sql is the fastest client here, but it is a driver, not an ORM. It does not generate models, filter inputs, or relation loading.
- Published numbers differ by 5-10x because of hardware, network, query shape, and concurrency. The only trustworthy comparison is same-machine, same-query.

## Caveats

- Docker Desktop on Windows adds network and virtualization overhead.
- Single sequential client. Multi-client throughput and tail latency can rank libraries differently.
- Node 26 is newer than Prisma 7.10.1's supported range and may affect its numbers.
- TypeORM's filter case uses `createQueryBuilder` each iteration, which is idiomatic but may be slower than `find({ where })`. Treat that row as an upper bound.
- Insert strategies differ: array `UNNEST`, multi-row `VALUES`, and ORM batch APIs.
- No server-side timing or `EXPLAIN`; this measures the client's wall clock.
