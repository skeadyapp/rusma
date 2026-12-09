//! A small, dependency-free benchmark for the hot path.
//!
//! Run with `cargo run --release -p rusma-e2e --example bench`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use rusma_e2e::generated::*;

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

#[tokio::main]
async fn main() {
    let url = "sqlite:file:rusma_bench?mode=memory&cache=shared";
    let db = Client::new(url).await.expect("connect");
    let sqlx_pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .test_before_acquire(false)
        .connect(url)
        .await
        .expect("sqlx connect");
    db.execute_raw(
        r#"CREATE TABLE "User" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "email" TEXT NOT NULL UNIQUE,
            "name" TEXT,
            "createdAt" DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        )"#,
    )
    .await
    .expect("schema");

    let rows: Vec<UserCreateInput> = (0..1_000)
        .map(|index| UserCreateInput {
            email: format!("user{index}@example.com"),
            name: Some(format!("User {index}")),
            ..Default::default()
        })
        .collect();
    let start = Instant::now();
    db.user().create_many(rows).exec().await.expect("insert");
    let insert_elapsed = start.elapsed();
    println!(
        "insert 1000 rows: {:?} ({:.0} rows/s)",
        insert_elapsed,
        1000.0 / insert_elapsed.as_secs_f64()
    );

    let start = Instant::now();
    for index in 0..10_000 {
        db.user()
            .find_unique(UserWhereUniqueInput::id((index % 1_000) + 1))
            .exec()
            .await
            .expect("find");
    }
    let find_elapsed = start.elapsed();
    println!(
        "find_unique x10000: {:?} ({:.0} queries/s)",
        find_elapsed,
        10_000.0 / find_elapsed.as_secs_f64()
    );

    let start = Instant::now();
    for index in 0..10_000 {
        let _row: Option<(i32, String, Option<String>, rusma::DateTime<rusma::Utc>)> = db
            .query_raw(
                "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" WHERE \"id\" = ?",
            )
            .bind((index % 1_000) + 1)
            .fetch_one()
            .await
            .expect("raw find");
    }
    let raw_find_elapsed = start.elapsed();
    println!(
        "raw find_unique x10000: {:?} ({:.0} queries/s)",
        raw_find_elapsed,
        10_000.0 / raw_find_elapsed.as_secs_f64()
    );

    let start = Instant::now();
    for index in 0..10_000 {
        let row: Option<(i32, String, Option<String>, rusma::DateTime<rusma::Utc>)> =
            sqlx::query_as(
                "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" WHERE \"id\" = ?",
            )
            .bind((index % 1_000) + 1)
            .fetch_optional(&sqlx_pool)
            .await
            .expect("sqlx find");
        let _ = row;
    }
    let sqlx_find_elapsed = start.elapsed();
    println!(
        "sqlx query_as x10000: {:?} ({:.0} queries/s)",
        sqlx_find_elapsed,
        10_000.0 / sqlx_find_elapsed.as_secs_f64()
    );
    println!(
        "ORM overhead vs raw: {:.1}x",
        find_elapsed.as_secs_f64() / raw_find_elapsed.as_secs_f64()
    );
    println!(
        "ORM overhead vs sqlx: {:.1}x",
        find_elapsed.as_secs_f64() / sqlx_find_elapsed.as_secs_f64()
    );

    let start = Instant::now();
    for _ in 0..1_000 {
        db.user()
            .find_many()
            .where_(UserWhereInput {
                email: Some(rusma::StringFilter::contains("@example.com")),
                ..Default::default()
            })
            .take(10)
            .exec()
            .await
            .expect("find many");
    }
    let filter_elapsed = start.elapsed();
    println!(
        "filtered find_many x1000: {:?} ({:.0} queries/s)",
        filter_elapsed,
        1_000.0 / filter_elapsed.as_secs_f64()
    );

    let before = ALLOCS.load(Ordering::Relaxed);
    let _ = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            email: Some(rusma::StringFilter::contains("@example.com")),
            ..Default::default()
        })
        .take(10)
        .exec()
        .await
        .expect("allocation probe");
    let find_allocs = ALLOCS.load(Ordering::Relaxed) - before;
    println!("allocations per filtered find_many: {find_allocs}");

    let bulk: Vec<UserCreateInput> = (0..100)
        .map(|index| UserCreateInput {
            email: format!("alloc{index}@example.com"),
            name: Some("Alloc".into()),
            ..Default::default()
        })
        .collect();
    let before = ALLOCS.load(Ordering::Relaxed);
    db.user()
        .create_many(bulk)
        .exec()
        .await
        .expect("allocation probe insert");
    let insert_allocs = ALLOCS.load(Ordering::Relaxed) - before;
    println!("allocations per create_many(100): {insert_allocs}");

    let bulk: Vec<UserCreateInput> = (0..1_000)
        .map(|index| UserCreateInput {
            email: format!("bulk{index}@example.com"),
            name: Some("Bulk".into()),
            ..Default::default()
        })
        .collect();
    let before = ALLOCS.load(Ordering::Relaxed);
    db.user()
        .create_many(bulk)
        .exec()
        .await
        .expect("allocation probe bulk insert");
    let bulk_allocs = ALLOCS.load(Ordering::Relaxed) - before;
    println!("allocations per create_many(1000): {bulk_allocs}");

    let before = ALLOCS.load(Ordering::Relaxed);
    let _ = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            email: Some(rusma::StringFilter::contains("@example.com")),
            ..Default::default()
        })
        .take(0)
        .exec()
        .await
        .expect("zero row probe");
    println!(
        "allocations per find_many(take 0): {}",
        ALLOCS.load(Ordering::Relaxed) - before
    );

    let before = ALLOCS.load(Ordering::Relaxed);
    let _ = db
        .user()
        .find_unique(UserWhereUniqueInput {
            id: Some(1),
            email: None,
        })
        .exec()
        .await
        .expect("single row probe");
    println!(
        "allocations per find_unique: {}",
        ALLOCS.load(Ordering::Relaxed) - before
    );

    let start = Instant::now();
    for _ in 0..10_000 {
        let _ = rusma::id::cuid2();
        let _ = rusma::id::nanoid();
    }
    let id_elapsed = start.elapsed();
    println!(
        "cuid2+nanoid x10000: {:?} ({:.0} ids/s)",
        id_elapsed,
        20_000.0 / id_elapsed.as_secs_f64()
    );
}
