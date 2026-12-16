//! Isolate the PostgreSQL client-side latency: prepared vs unnamed vs simple
//! query protocol, pooled vs single connection.

use std::time::{Duration, Instant};

use sqlx::postgres::{PgPoolOptions, PgRow};
use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool};

const N: usize = 5_000;
const RUNS: usize = 3;

fn qps(elapsed: Duration) -> f64 {
    N as f64 / elapsed.as_secs_f64()
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.total_cmp(b));
    values[values.len() / 2]
}

async fn seed(pool: &PgPool) {
    for statement in [
        "DROP TABLE IF EXISTS \"Latency\"",
        "CREATE TABLE \"Latency\" (\"id\" SERIAL PRIMARY KEY, \"value\" TEXT NOT NULL)",
        "INSERT INTO \"Latency\" (\"id\", \"value\") SELECT g, 'value ' || g FROM generate_series(1, 10000) g",
        "SELECT setval(pg_get_serial_sequence('\"Latency\"', 'id'), 10000)",
    ] {
        sqlx::query(statement).execute(pool).await.expect(statement);
    }
}

fn report(name: &str, mut runs: Vec<f64>) {
    let value = median(&mut runs);
    println!(
        "{name:<28} {value:>9.0} q/s  {:>6.1} us",
        1_000_000.0 / value
    );
}

async fn bench_prepared_pool(pool: &PgPool) -> Vec<f64> {
    let mut runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for index in 0..N {
            let id = (index % 10_000) as i32 + 1;
            let _: PgRow =
                sqlx::query("SELECT \"id\", \"value\" FROM \"Latency\" WHERE \"id\" = $1")
                    .bind(id)
                    .fetch_one(pool)
                    .await
                    .expect("prepared");
        }
        runs.push(qps(start.elapsed()));
    }
    runs
}

async fn bench_unnamed_pool(pool: &PgPool) -> Vec<f64> {
    let mut runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for index in 0..N {
            let id = (index % 10_000) as i32 + 1;
            let _: PgRow =
                sqlx::query("SELECT \"id\", \"value\" FROM \"Latency\" WHERE \"id\" = $1")
                    .persistent(false)
                    .bind(id)
                    .fetch_one(pool)
                    .await
                    .expect("unnamed");
        }
        runs.push(qps(start.elapsed()));
    }
    runs
}

async fn bench_simple_pool(pool: &PgPool) -> Vec<f64> {
    let mut runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for index in 0..N {
            let id = (index % 10_000) as i32 + 1;
            let sql = format!("SELECT \"id\", \"value\" FROM \"Latency\" WHERE \"id\" = {id}");
            let _: PgRow = sqlx::raw_sql(AssertSqlSafe(sql))
                .fetch_one(pool)
                .await
                .expect("simple");
        }
        runs.push(qps(start.elapsed()));
    }
    runs
}

async fn bench_acquire(pool: &PgPool) -> Vec<f64> {
    let mut runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for index in 0..N {
            let id = (index % 10_000) as i32 + 1;
            let mut connection = pool.acquire().await.expect("acquire");
            let _: PgRow =
                sqlx::query("SELECT \"id\", \"value\" FROM \"Latency\" WHERE \"id\" = $1")
                    .bind(id)
                    .fetch_one(&mut *connection)
                    .await
                    .expect("acquire query");
        }
        runs.push(qps(start.elapsed()));
    }
    runs
}

async fn bench_acquire_only(pool: &PgPool) -> Vec<f64> {
    let mut runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..N {
            let _connection = pool.acquire().await.expect("acquire only");
        }
        runs.push(qps(start.elapsed()));
    }
    runs
}

async fn bench_single_prepared(connection: &mut PgConnection) -> Vec<f64> {
    let mut runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for index in 0..N {
            let id = (index % 10_000) as i32 + 1;
            let _: PgRow =
                sqlx::query("SELECT \"id\", \"value\" FROM \"Latency\" WHERE \"id\" = $1")
                    .bind(id)
                    .fetch_one(&mut *connection)
                    .await
                    .expect("single prepared");
        }
        runs.push(qps(start.elapsed()));
    }
    runs
}

async fn bench_single_unnamed(connection: &mut PgConnection) -> Vec<f64> {
    let mut runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for index in 0..N {
            let id = (index % 10_000) as i32 + 1;
            let _: PgRow =
                sqlx::query("SELECT \"id\", \"value\" FROM \"Latency\" WHERE \"id\" = $1")
                    .persistent(false)
                    .bind(id)
                    .fetch_one(&mut *connection)
                    .await
                    .expect("single unnamed");
        }
        runs.push(qps(start.elapsed()));
    }
    runs
}

fn main() {
    let current_thread = std::env::args().any(|arg| arg == "--current-thread");
    let runtime = if current_thread {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("current-thread runtime")
    } else {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("multi-thread runtime")
    };
    println!(
        "runtime: {}",
        if current_thread {
            "current_thread"
        } else {
            "multi_thread"
        }
    );
    runtime.block_on(run());
}

async fn run() {
    let url = std::env::var("RUSMA_BENCH_PG_URL")
        .unwrap_or_else(|_| "postgresql://postgres:postgres@localhost:5433/rusma".to_string());
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("pool");
    seed(&pool).await;

    // Warm up the statement cache and the connection.
    for _ in 0..100 {
        let _: PgRow = sqlx::query("SELECT \"id\", \"value\" FROM \"Latency\" WHERE \"id\" = $1")
            .bind(1_i32)
            .fetch_one(&pool)
            .await
            .unwrap();
    }

    let fast_pool = PgPoolOptions::new()
        .max_connections(1)
        .test_before_acquire(false)
        .connect(&url)
        .await
        .expect("fast pool");
    report("prepared + pool", bench_prepared_pool(&pool).await);
    report(
        "prepared + no-test pool",
        bench_prepared_pool(&fast_pool).await,
    );
    report(
        "unnamed + no-test pool",
        bench_unnamed_pool(&fast_pool).await,
    );
    report("simple + no-test pool", bench_simple_pool(&fast_pool).await);
    report("acquire per query", bench_acquire(&pool).await);
    report("acquire only", bench_acquire_only(&fast_pool).await);

    let mut connection = PgConnection::connect(&url).await.expect("single");
    report(
        "prepared + single",
        bench_single_prepared(&mut connection).await,
    );
    report(
        "unnamed + single",
        bench_single_unnamed(&mut connection).await,
    );

    let mut pooled = fast_pool.acquire().await.expect("held pool connection");
    report(
        "prepared + held pool conn",
        bench_single_prepared(&mut pooled).await,
    );
}
