//! PostgreSQL insert breakdown: input construction, param conversion, and the
//! INSERT itself. Run with:
//!
//! ```text
//! RUSMA_BENCH_PG_URL=postgresql://postgres:postgres@localhost:5432/rusma \
//!   cargo run --release -p rusma-e2e --example pg_bench
//! ```

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rusma::CreateInput;
use rusma_e2e::generated_pg::*;

struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { std::alloc::System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const ROWS: usize = 1_000;
const RUNS: usize = 7;
const READS: usize = 3_000;

fn rate(iterations: usize, elapsed: Duration) -> String {
    format!(
        "{:>8.0} q/s ({:>6.1} us)",
        iterations as f64 / elapsed.as_secs_f64(),
        elapsed.as_secs_f64() * 1e6 / iterations as f64
    )
}

fn median(values: &mut [Duration]) -> Duration {
    values.sort();
    values[values.len() / 2]
}

fn build(prefix: &str) -> Vec<UserCreateInput> {
    (0..ROWS)
        .map(|index| UserCreateInput {
            email: format!("{prefix}_{index}@example.com"),
            name: Some("Bench".into()),
            ..Default::default()
        })
        .collect()
}

#[tokio::main]
async fn main() {
    let url = std::env::var("RUSMA_BENCH_PG_URL")
        .or_else(|_| std::env::var("RUSMA_TEST_PG_URL"))
        .expect("set RUSMA_BENCH_PG_URL");
    let db = Client::new(&url).await.expect("connect");
    db.execute_raw("DROP TABLE IF EXISTS \"User\" CASCADE")
        .await
        .unwrap();
    db.execute_raw(
        "CREATE TABLE \"User\" (\"id\" SERIAL PRIMARY KEY, \"email\" TEXT NOT NULL UNIQUE, \"name\" TEXT, \"createdAt\" TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP)",
    )
    .await
    .unwrap();

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .test_before_acquire(false)
        .connect(&url)
        .await
        .expect("sqlx connect");

    let mut build_times = Vec::new();
    let mut values_times = Vec::new();
    let mut insert_times = Vec::new();
    let mut extra_times = Vec::new();
    let mut raw_times = Vec::new();

    for run in 0..RUNS {
        let start = Instant::now();
        let rows = build("rusma");
        build_times.push(start.elapsed());

        let start = Instant::now();
        let mut total = 0;
        let mut params = Vec::with_capacity(4);
        for row in rows {
            params.clear();
            row.push_values(&mut params);
            total += params.len();
        }
        assert_eq!(total, ROWS * 2);
        values_times.push(start.elapsed());

        let start = Instant::now();
        db.user()
            .create_many(build("rusma"))
            .exec()
            .await
            .expect("rusma insert");
        insert_times.push(start.elapsed());

        let start = Instant::now();
        db.execute_raw("DELETE FROM \"User\"")
            .await
            .expect("cleanup");
        extra_times.push(start.elapsed());

        let start = Instant::now();
        let emails: Vec<String> = (0..ROWS)
            .map(|index| format!("raw_{run}_{index}@example.com"))
            .collect();
        let names: Vec<String> = (0..ROWS).map(|_| "Bench".to_string()).collect();
        sqlx::query("INSERT INTO \"User\" (\"email\", \"name\") SELECT * FROM UNNEST($1::text[], $2::text[])")
            .bind(&emails)
            .bind(&names)
            .execute(&pool)
            .await
            .expect("sqlx insert");
        raw_times.push(start.elapsed());
        db.execute_raw("DELETE FROM \"User\"")
            .await
            .expect("cleanup");
        let _ = run;
    }

    let build_elapsed = median(&mut build_times);
    let values_elapsed = median(&mut values_times);
    let insert_elapsed = median(&mut insert_times);
    let cleanup_elapsed = median(&mut extra_times);
    let raw_elapsed = median(&mut raw_times);
    let row_us = |d: Duration| d.as_secs_f64() * 1e6 / ROWS as f64;

    println!("rows: {ROWS}");
    println!(
        "build inputs:    {:>9.1} us total ({:.2} us/row)",
        build_elapsed.as_secs_f64() * 1e6,
        row_us(build_elapsed)
    );
    println!(
        "values() only:   {:>9.1} us total ({:.2} us/row)",
        values_elapsed.as_secs_f64() * 1e6,
        row_us(values_elapsed)
    );
    println!(
        "create_many:     {:>9.1} us total ({:.2} us/row)",
        insert_elapsed.as_secs_f64() * 1e6,
        row_us(insert_elapsed)
    );
    println!(
        "  minus values:  {:>9.1} us total ({:.2} us/row)",
        (insert_elapsed - values_elapsed).as_secs_f64() * 1e6,
        row_us(insert_elapsed - values_elapsed)
    );
    println!(
        "DELETE cleanup:  {:>9.1} us total",
        cleanup_elapsed.as_secs_f64() * 1e6
    );
    println!(
        "raw sqlx:        {:>9.1} us total ({:.2} us/row)",
        raw_elapsed.as_secs_f64() * 1e6,
        row_us(raw_elapsed)
    );

    let before = ALLOCS.load(Ordering::Relaxed);
    let rows = build("alloc");
    let mut total = 0;
    let mut params = Vec::with_capacity(4);
    for row in rows {
        params.clear();
        row.push_values(&mut params);
        total += params.len();
    }
    assert_eq!(total, ROWS * 2);
    let allocs = ALLOCS.load(Ordering::Relaxed) - before;
    println!("allocations for build + values(): {allocs}");

    bench_reads(&db, &pool).await;
    pool.close().await;
}

async fn bench_reads(db: &Client, pool: &sqlx::PgPool) {
    db.execute_raw("DROP TABLE IF EXISTS \"User\" CASCADE")
        .await
        .unwrap();
    db.execute_raw(
        "CREATE TABLE \"User\" (\"id\" SERIAL PRIMARY KEY, \"email\" TEXT NOT NULL UNIQUE, \"name\" TEXT, \"createdAt\" TIMESTAMPTZ NOT NULL DEFAULT now())",
    )
    .await
    .unwrap();
    db.execute_raw(
        "INSERT INTO \"User\" (\"id\", \"email\", \"name\", \"createdAt\") SELECT g, 'user' || g || '@example.com', 'User ' || g, now() FROM generate_series(1, 10000) AS g",
    )
    .await
    .unwrap();
    db.execute_raw("SELECT setval(pg_get_serial_sequence('\"User\"', 'id'), 10000)")
        .await
        .unwrap();

    let id = 5_000i32;
    let where_id = |id: i32| UserWhereUniqueInput {
        id: Some(id),
        email: None,
    };

    for _ in 0..200 {
        let _: (i32,) = sqlx::query_as("SELECT id FROM \"User\" WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
        let _ = db.user().find_unique(where_id(id)).exec().await.unwrap();
    }

    let start = Instant::now();
    for _ in 0..READS {
        let _: (i32,) = sqlx::query_as("SELECT id FROM \"User\" WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    }
    println!("sqlx select 1 col     {}", rate(READS, start.elapsed()));

    let start = Instant::now();
    for _ in 0..READS {
        sqlx::query("SELECT 1").execute(pool).await.unwrap();
    }
    println!("sqlx SELECT 1         {}", rate(READS, start.elapsed()));

    let start = Instant::now();
    for _ in 0..READS {
        let _ = db.user().find_unique(where_id(id)).exec().await.unwrap();
    }
    println!("rusma pooled          {}", rate(READS, start.elapsed()));

    let start = Instant::now();
    for _ in 0..READS {
        let _ = db.query_raw("SELECT 1").execute().await.unwrap();
    }
    println!("rusma SELECT 1 pooled {}", rate(READS, start.elapsed()));

    let held = db.connection().await.expect("held connection");
    for _ in 0..200 {
        let _ = held.user().find_unique(where_id(id)).exec().await.unwrap();
    }
    let start = Instant::now();
    for _ in 0..READS {
        let _ = held.user().find_unique(where_id(id)).exec().await.unwrap();
    }
    println!("rusma held            {}", rate(READS, start.elapsed()));

    let start = Instant::now();
    for _ in 0..READS {
        let _ = held.query_raw("SELECT 1").execute().await.unwrap();
    }
    println!("rusma SELECT 1 held   {}", rate(READS, start.elapsed()));

    let held_sqlx = pool.acquire().await.expect("sqlx held");
    let mut held_sqlx = held_sqlx;
    let start = Instant::now();
    for _ in 0..READS {
        let _: (i32,) = sqlx::query_as("SELECT id FROM \"User\" WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *held_sqlx)
            .await
            .unwrap();
    }
    println!("sqlx held             {}", rate(READS, start.elapsed()));
}
