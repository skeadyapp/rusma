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
| select by id | 1,462 q/s | 1,444 q/s | 1,483 q/s | 1.01x |
| filter + limit 10 | 1,312 q/s | 1,329 q/s | 1,297 q/s | 0.99x |
| count | 1,051 q/s | 995 q/s | 1,030 q/s | 1.06x |
| insert 1000 | 19,653 rows/s | 19,372 rows/s | 97,162 rows/s | 1.01x |

Rusma and SeaORM are within noise of each other. Both are within roughly 5% of raw sqlx for reads. The raw insert uses `UNNEST` with array parameters; Rusma and SeaORM build a multi-row statement from typed inputs, which costs about 40 microseconds per 1,000 rows.

## PostgreSQL, Node.js and Bun

`cd benchmarks/js && npx tsx bench.ts` and `bun run bun-bench.ts`.

Node 26.12.1, Bun 1.4.4, Prisma 7.10.1, Drizzle, Knex, TypeORM.

| Scenario | Prisma | Drizzle | Knex | TypeORM | pg | Bun.sql |
|---|---:|---:|---:|---:|---:|---:|
| select by id | 2,098 q/s | 2,428 q/s | 2,513 q/s | 2,319 q/s | 2,682 q/s | 4,674 q/s |
| filter + limit 10 | 2,127 q/s | 2,022 q/s | 2,236 q/s | 2,196 q/s | 2,762 q/s | 4,398 q/s |
| count | 1,461 q/s | 1,417 q/s | 1,390 q/s | 1,527 q/s | 1,444 q/s | 2,107 q/s |
| insert 1000 | 12,208 rows/s | 15,054 rows/s | 18,654 rows/s | 13,589 rows/s | 19,543 rows/s | 20,902 rows/s |

Bun.sql is the fastest in this single-client test. It uses a native driver and avoids the Node event-loop and JavaScript driver overhead. Prisma, Drizzle, Knex, and TypeORM land in the same 2.0-2.7k q/s band for reads.

## SQLite in memory

`cargo run --release -p rusma-e2e --example bench`

| Scenario | Rusma | raw rusma query | Note |
|---|---:|---:|---|
| create 1000 | 619k-764k rows/s | - | one multi-row insert |
| find_unique | 135k-167k q/s | 115k-164k q/s | ORM ~1.0x raw |
| filtered find_many | 21k-32k q/s | - | `LIKE '%@example.com%'`, 1,000 rows |
| cuid2 + nanoid | ~2.0M ids/s | - | 20,000 IDs |

SQLite is in-process, so these numbers show the query-building and decoding ceiling, not production throughput.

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

- Rusma adds little read overhead: within a few percent of raw sqlx in the same runtime.
- Rusma is not meaningfully faster than SeaORM yet. It is at parity on reads and inserts in this setup.
- The main insert cost is building typed inputs, not executing SQL. A raw `UNNEST` batch is about five times faster.
- Bun.sql is the fastest client here, but it is a driver, not an ORM. It does not generate models, filter inputs, or relation loading.
- Published numbers differ by 5-10x because of hardware, network, query shape, and concurrency. The only trustworthy comparison is same-machine, same-query.

## Caveats

- Docker Desktop on Windows adds network and virtualization overhead.
- Single sequential client. Multi-client throughput and tail latency can rank libraries differently.
- Node 26 is newer than Prisma 7.10.1's supported range and may affect its numbers.
- Insert strategies differ: array `UNNEST`, multi-row `VALUES`, and ORM batch APIs.
- No server-side timing or `EXPLAIN`; this measures the client's wall clock.
