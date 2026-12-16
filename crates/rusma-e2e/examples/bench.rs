//! A small, dependency-free benchmark for the hot path.
//!
//! Run with `cargo run --release -p rusma-e2e --example bench`.
//!
//! The global allocator tracks allocation calls, gross allocated bytes, live
//! bytes, and the peak live bytes reached inside a measurement window. The
//! runtime keeps its default worker pool; workers are parked during the
//! single-call memory probes, so the peak belongs to the call under test.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rusma_e2e::generated::*;

struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = unsafe { std::alloc::System.alloc(layout) };
        if !ptr.is_null() {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(layout.size(), Ordering::Relaxed);
            let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { std::alloc::System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        let ptr = unsafe { std::alloc::System.realloc(ptr, layout, new_size) };
        if !ptr.is_null() {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            if new_size >= layout.size() {
                let added = new_size - layout.size();
                BYTES.fetch_add(added, Ordering::Relaxed);
                let live = LIVE.fetch_add(added, Ordering::Relaxed) + added;
                PEAK.fetch_max(live, Ordering::Relaxed);
            } else {
                LIVE.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        ptr
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const RUNS: usize = 5;

const FIND_UNIQUE_ITERS: usize = 10_000;
const FIND_FIRST_ITERS: usize = 10_000;
const FIND_MANY_10_ITERS: usize = 5_000;
const FIND_MANY_100_ITERS: usize = 2_000;
const FIND_MANY_1000_ITERS: usize = 1_000;
const FILTER_ITERS: usize = 2_000;
const COUNT_ITERS: usize = 10_000;
const CREATE_ITERS: usize = 2_000;
const CREATE_MANY_100_CALLS: usize = 50;
const CREATE_MANY_1000_CALLS: usize = 10;
const UPDATE_ITERS: usize = 2_000;
const DELETE_ITERS: usize = 1_000;
const INCLUDE_ITERS: usize = 2_000;
const COLD_RUNS: usize = 11;

#[derive(Clone, Copy, Default)]
struct Stats {
    elapsed: Duration,
    allocs: usize,
    bytes: usize,
    peak_extra: usize,
}

struct Meter {
    allocs: usize,
    bytes: usize,
    peak_base: usize,
}

impl Meter {
    fn start() -> Self {
        let live = LIVE.load(Ordering::Relaxed);
        // Restart the high-water mark from the current live set so the peak
        // belongs to this window.
        PEAK.store(live, Ordering::Relaxed);
        Self {
            allocs: ALLOCS.load(Ordering::Relaxed),
            bytes: BYTES.load(Ordering::Relaxed),
            peak_base: live,
        }
    }

    fn finish(self, start: Instant) -> Stats {
        Stats {
            elapsed: start.elapsed(),
            allocs: ALLOCS.load(Ordering::Relaxed) - self.allocs,
            bytes: BYTES.load(Ordering::Relaxed) - self.bytes,
            peak_extra: PEAK.load(Ordering::Relaxed).saturating_sub(self.peak_base),
        }
    }
}

fn median(mut runs: Vec<Stats>) -> Stats {
    runs.sort_by_key(|run| run.elapsed);
    runs[runs.len() / 2]
}

fn report(label: &str, iterations: usize, stats: Stats) {
    let per_op = |value: usize| value as f64 / iterations as f64;
    println!(
        "{label:<28} {iterations:>9} {:>12.0} {:>11.2} {:>13.1} {:>13.0}",
        iterations as f64 / stats.elapsed.as_secs_f64(),
        stats.elapsed.as_secs_f64() * 1e6 / iterations as f64,
        per_op(stats.allocs),
        per_op(stats.bytes)
    );
}

fn report_cold(label: &str, runs: &mut [Duration]) {
    runs.sort();
    println!(
        "{label:<28} {:>10.1} us  min {:>8.1} us  max {:>8.1} us",
        runs[runs.len() / 2].as_secs_f64() * 1e6,
        runs[0].as_secs_f64() * 1e6,
        runs[runs.len() - 1].as_secs_f64() * 1e6
    );
}

fn report_memory(label: &str, stats: Stats) {
    println!(
        "{label:<28} {:>12.1} KiB {:>12} {:>12}",
        stats.peak_extra as f64 / 1024.0,
        stats.allocs,
        stats.bytes
    );
}

fn schema_sql() -> [&'static str; 4] {
    [
        r#"CREATE TABLE "User" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "email" TEXT NOT NULL UNIQUE,
            "name" TEXT,
            "createdAt" DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE "Post" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "title" TEXT NOT NULL,
            "body" TEXT,
            "published" BOOLEAN NOT NULL DEFAULT 0,
            "authorId" INTEGER NOT NULL REFERENCES "User" ("id") ON DELETE CASCADE
        )"#,
        r#"CREATE INDEX "Post_authorId_idx" ON "Post" ("authorId")"#,
        r#"CREATE INDEX "User_email_idx" ON "User" ("email")"#,
    ]
}

#[tokio::main]
async fn main() {
    // Cold start: a fresh in-memory database per client.
    let mut connect_only = Vec::new();
    let mut connect_and_query = Vec::new();
    for _ in 0..COLD_RUNS {
        let start = Instant::now();
        let client = Client::new("sqlite::memory:").await.expect("cold connect");
        connect_only.push(start.elapsed());
        drop(client);

        let start = Instant::now();
        let client = Client::new("sqlite::memory:")
            .await
            .expect("cold connect + query");
        client
            .execute_raw("SELECT 1")
            .await
            .expect("cold first query");
        connect_and_query.push(start.elapsed());
        drop(client);
    }

    let url = "sqlite:file:rusma_bench?mode=memory&cache=shared";
    let db = Client::new(url).await.expect("connect");
    let sqlx_pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .test_before_acquire(false)
        .connect(url)
        .await
        .expect("sqlx connect");
    for statement in schema_sql() {
        db.execute_raw(statement).await.expect("schema");
    }

    let users: Vec<UserCreateInput> = (0..1_000)
        .map(|index| UserCreateInput {
            email: format!("user{index}@example.com"),
            name: Some(format!("User {index}")),
            ..Default::default()
        })
        .collect();
    db.user()
        .create_many(users)
        .exec()
        .await
        .expect("seed users");

    let posts: Vec<PostCreateInput> = (1..=1_000)
        .flat_map(|author| {
            (1..=2).map(move |slot| PostCreateInput {
                title: format!("Post {author}-{slot}"),
                body: Some("Benchmark body".into()),
                published: Some(slot == 1),
                author_id: author,
                ..Default::default()
            })
        })
        .collect();
    db.post()
        .create_many(posts)
        .exec()
        .await
        .expect("seed posts");

    // Warm the read paths so the first measured run does not pay for statement
    // preparation.
    for _ in 0..20 {
        let _ = db
            .user()
            .find_unique(UserWhereUniqueInput::id(1))
            .exec()
            .await
            .expect("warm find_unique");
        let _ = db
            .user()
            .find_first()
            .order_by(UserOrderByInput::id(rusma::SortOrder::Asc))
            .exec()
            .await
            .expect("warm find_first");
        let _ = db
            .user()
            .find_many()
            .take(10)
            .exec()
            .await
            .expect("warm 10");
        let _ = db
            .user()
            .find_many()
            .take(10)
            .include(UserInclude::posts())
            .exec()
            .await
            .expect("warm include");
    }

    println!();
    println!("cold start (fresh database per client, median of {COLD_RUNS})");
    report_cold("connect sqlite::memory:", &mut connect_only);
    report_cold("connect + first query", &mut connect_and_query);

    println!();
    println!(
        "{:<28} {:>9} {:>12} {:>11} {:>13} {:>13}",
        "scenario", "ops", "ops/s", "us/op", "allocs/op", "bytes/op"
    );

    {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for index in 0..FIND_UNIQUE_ITERS {
                db.user()
                    .find_unique(UserWhereUniqueInput::id((index % 1_000) as i32 + 1))
                    .exec()
                    .await
                    .expect("find_unique");
            }
            runs.push(meter.finish(start));
        }
        report("find_unique", FIND_UNIQUE_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for _ in 0..FIND_FIRST_ITERS {
                db.user()
                    .find_first()
                    .order_by(UserOrderByInput::id(rusma::SortOrder::Asc))
                    .exec()
                    .await
                    .expect("find_first");
            }
            runs.push(meter.finish(start));
        }
        report("find_first", FIND_FIRST_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for _ in 0..FIND_MANY_10_ITERS {
                let rows = db
                    .user()
                    .find_many()
                    .take(10)
                    .exec()
                    .await
                    .expect("many 10");
                assert_eq!(rows.len(), 10);
            }
            runs.push(meter.finish(start));
        }
        report("find_many 10", FIND_MANY_10_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for _ in 0..FIND_MANY_100_ITERS {
                let rows = db
                    .user()
                    .find_many()
                    .take(100)
                    .exec()
                    .await
                    .expect("many 100");
                assert_eq!(rows.len(), 100);
            }
            runs.push(meter.finish(start));
        }
        report("find_many 100", FIND_MANY_100_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for _ in 0..FIND_MANY_1000_ITERS {
                let rows = db
                    .user()
                    .find_many()
                    .take(1_000)
                    .exec()
                    .await
                    .expect("many 1000");
                assert_eq!(rows.len(), 1_000);
            }
            runs.push(meter.finish(start));
        }
        report("find_many 1000", FIND_MANY_1000_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for _ in 0..FILTER_ITERS {
                let rows = db
                    .user()
                    .find_many()
                    .where_(UserWhereInput {
                        email: Some(rusma::StringFilter::contains("@example.com")),
                        ..Default::default()
                    })
                    .take(10)
                    .exec()
                    .await
                    .expect("filtered");
                assert_eq!(rows.len(), 10);
            }
            runs.push(meter.finish(start));
        }
        report("filtered find_many", FILTER_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for _ in 0..COUNT_ITERS {
                let count = db.user().count().exec().await.expect("count");
                assert_eq!(count, 1_000);
            }
            runs.push(meter.finish(start));
        }
        report("count", COUNT_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for run in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for index in 0..CREATE_ITERS {
                let row = db
                    .user()
                    .create(UserCreateInput {
                        email: format!("bench_single_{run}_{index}@example.com"),
                        name: Some("Bench".into()),
                        ..Default::default()
                    })
                    .exec()
                    .await
                    .expect("create");
                assert!(row.id > 0);
            }
            runs.push(meter.finish(start));
            db.user()
                .delete_many()
                .where_(UserWhereInput {
                    email: Some(rusma::StringFilter::starts_with("bench_single_")),
                    ..Default::default()
                })
                .exec()
                .await
                .expect("cleanup single");
        }
        report("create single", CREATE_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for run in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for call in 0..CREATE_MANY_100_CALLS {
                let rows: Vec<UserCreateInput> = (0..100)
                    .map(|index| UserCreateInput {
                        email: format!("bench_many100_{run}_{call}_{index}@example.com"),
                        name: Some("Bench".into()),
                        ..Default::default()
                    })
                    .collect();
                let inserted = db
                    .user()
                    .create_many(rows)
                    .exec()
                    .await
                    .expect("create_many 100");
                assert_eq!(inserted, 100);
            }
            runs.push(meter.finish(start));
            db.user()
                .delete_many()
                .where_(UserWhereInput {
                    email: Some(rusma::StringFilter::starts_with("bench_many100_")),
                    ..Default::default()
                })
                .exec()
                .await
                .expect("cleanup many 100");
        }
        report(
            "create_many 100 (calls)",
            CREATE_MANY_100_CALLS,
            median(runs),
        );
    }

    {
        let mut runs = Vec::new();
        for run in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for call in 0..CREATE_MANY_1000_CALLS {
                let rows: Vec<UserCreateInput> = (0..1_000)
                    .map(|index| UserCreateInput {
                        email: format!("bench_many1000_{run}_{call}_{index}@example.com"),
                        name: Some("Bench".into()),
                        ..Default::default()
                    })
                    .collect();
                let inserted = db
                    .user()
                    .create_many(rows)
                    .exec()
                    .await
                    .expect("create_many 1000");
                assert_eq!(inserted, 1_000);
            }
            runs.push(meter.finish(start));
            db.user()
                .delete_many()
                .where_(UserWhereInput {
                    email: Some(rusma::StringFilter::starts_with("bench_many1000_")),
                    ..Default::default()
                })
                .exec()
                .await
                .expect("cleanup many 1000");
        }
        report(
            "create_many 1000 (calls)",
            CREATE_MANY_1000_CALLS,
            median(runs),
        );
    }

    {
        let mut runs = Vec::new();
        for run in 0..RUNS {
            let name = format!("updated {run}");
            let meter = Meter::start();
            let start = Instant::now();
            for index in 0..UPDATE_ITERS {
                db.user()
                    .update(UserWhereUniqueInput::id((index % 1_000) as i32 + 1))
                    .data(UserUpdateInput {
                        name: Some(Some(name.clone())),
                        ..Default::default()
                    })
                    .exec()
                    .await
                    .expect("update");
            }
            runs.push(meter.finish(start));
        }
        report("update by id", UPDATE_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for run in 0..RUNS {
            // Seed dedicated rows outside the timer so the deletes always hit.
            let base = 1_000_000 + (run as i32) * 10_000;
            let rows: Vec<UserCreateInput> = (0..DELETE_ITERS)
                .map(|index| UserCreateInput {
                    id: Some(base + index as i32),
                    email: format!("bench_delete_{run}_{index}@example.com"),
                    name: Some("Delete".into()),
                    ..Default::default()
                })
                .collect();
            db.user()
                .create_many(rows)
                .exec()
                .await
                .expect("seed delete rows");

            let meter = Meter::start();
            let start = Instant::now();
            for index in 0..DELETE_ITERS {
                db.user()
                    .delete(UserWhereUniqueInput::id(base + index as i32))
                    .exec()
                    .await
                    .expect("delete");
            }
            runs.push(meter.finish(start));
        }
        report("delete by id", DELETE_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for _ in 0..INCLUDE_ITERS {
                let rows = db
                    .user()
                    .find_many()
                    .take(10)
                    .include(UserInclude::posts())
                    .exec()
                    .await
                    .expect("include");
                assert_eq!(rows.len(), 10);
                assert_eq!(rows[0].posts.as_ref().map(Vec::len), Some(2));
            }
            runs.push(meter.finish(start));
        }
        report("find_many 10 + include", INCLUDE_ITERS, median(runs));
    }

    // Raw comparison rows: same statement, bypassing the generated builders.
    {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for index in 0..FIND_UNIQUE_ITERS {
                let _row: Option<(i32, String, Option<String>, rusma::DateTime<rusma::Utc>)> = db
                    .query_raw(
                        "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" WHERE \"id\" = ?",
                    )
                    .bind((index % 1_000) as i32 + 1)
                    .fetch_one()
                    .await
                    .expect("raw find");
            }
            runs.push(meter.finish(start));
        }
        report("raw rusma find_unique", FIND_UNIQUE_ITERS, median(runs));
    }

    {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let meter = Meter::start();
            let start = Instant::now();
            for index in 0..FIND_UNIQUE_ITERS {
                let _row: Option<(i32, String, Option<String>, rusma::DateTime<rusma::Utc>)> =
                    sqlx::query_as(
                        "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" WHERE \"id\" = ?",
                    )
                    .bind((index % 1_000) as i32 + 1)
                    .fetch_optional(&sqlx_pool)
                    .await
                    .expect("sqlx find");
            }
            runs.push(meter.finish(start));
        }
        report("sqlx find_unique", FIND_UNIQUE_ITERS, median(runs));
    }

    // Memory probes: one call per probe, after all caches are warm. `peak live`
    // is the extra heap the single call needed above the baseline.
    println!();
    println!(
        "{:<28} {:>12} {:>12} {:>12}",
        "memory probe", "peak live", "allocs", "bytes"
    );

    {
        let meter = Meter::start();
        let start = Instant::now();
        let row = db
            .user()
            .find_unique(UserWhereUniqueInput::id(1))
            .exec()
            .await
            .expect("probe find_unique");
        assert!(row.is_some());
        report_memory("find_unique", meter.finish(start));
    }

    {
        let meter = Meter::start();
        let start = Instant::now();
        let rows = db
            .user()
            .find_many()
            .take(10)
            .exec()
            .await
            .expect("probe 10");
        assert_eq!(rows.len(), 10);
        report_memory("find_many 10", meter.finish(start));
    }

    {
        let meter = Meter::start();
        let start = Instant::now();
        let rows = db
            .user()
            .find_many()
            .take(1_000)
            .exec()
            .await
            .expect("probe 1000");
        assert_eq!(rows.len(), 1_000);
        report_memory("find_many 1000", meter.finish(start));
    }

    {
        let meter = Meter::start();
        let start = Instant::now();
        let rows = db
            .user()
            .find_many()
            .take(10)
            .include(UserInclude::posts())
            .exec()
            .await
            .expect("probe include");
        assert_eq!(rows.len(), 10);
        report_memory("find_many 10 + include", meter.finish(start));
    }

    {
        let rows: Vec<UserCreateInput> = (0..100)
            .map(|index| UserCreateInput {
                email: format!("probe_many100_{index}@example.com"),
                name: Some("Probe".into()),
                ..Default::default()
            })
            .collect();
        let meter = Meter::start();
        let start = Instant::now();
        db.user()
            .create_many(rows)
            .exec()
            .await
            .expect("probe create_many 100");
        report_memory("create_many 100", meter.finish(start));
    }

    {
        let rows: Vec<UserCreateInput> = (0..1_000)
            .map(|index| UserCreateInput {
                email: format!("probe_many1000_{index}@example.com"),
                name: Some("Probe".into()),
                ..Default::default()
            })
            .collect();
        let meter = Meter::start();
        let start = Instant::now();
        db.user()
            .create_many(rows)
            .exec()
            .await
            .expect("probe create_many 1000");
        report_memory("create_many 1000", meter.finish(start));
    }

    {
        let meter = Meter::start();
        let start = Instant::now();
        for _ in 0..10_000 {
            let _ = rusma::id::cuid2();
            let _ = rusma::id::nanoid();
        }
        let stats = meter.finish(start);
        println!(
            "{:<28} {:>9} ids/s",
            "cuid2 + nanoid",
            (20_000.0 / stats.elapsed.as_secs_f64()) as u64
        );
    }
}
