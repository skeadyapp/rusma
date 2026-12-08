//! Apples-to-apples comparison: Rusma, SeaORM 2.0, and raw sqlx on PostgreSQL.
//!
//! Run against a disposable database:
//! `RUSMA_BENCH_PG_URL=postgresql://postgres:postgres@localhost:5433/rusma cargo run --release`

use std::time::{Duration, Instant};

use rusma_e2e::generated_pg::*;
use sea_orm::{
    ColumnTrait, Database, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect, Set,
};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

mod user {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "User")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: i32,
        pub email: String,
        pub name: Option<String>,
        #[sea_orm(column_name = "createdAt")]
        pub created_at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

const ROWS: i32 = 10_000;
const SELECT_ITERATIONS: usize = 10_000;
const FILTER_ITERATIONS: usize = 1_000;
const COUNT_ITERATIONS: usize = 1_000;
const INSERT_ROWS: usize = 1_000;
const RUNS: usize = 5;

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|left, right| left.total_cmp(right));
    values[values.len() / 2]
}

fn qps(iterations: usize, elapsed: Duration) -> f64 {
    iterations as f64 / elapsed.as_secs_f64()
}

async fn seed(pool: &PgPool) {
    for statement in [
        "DROP TABLE IF EXISTS \"User\" CASCADE",
        "CREATE TABLE \"User\" (\"id\" SERIAL PRIMARY KEY, \"email\" TEXT NOT NULL UNIQUE, \"name\" TEXT, \"createdAt\" TIMESTAMPTZ NOT NULL DEFAULT now())",
        "INSERT INTO \"User\" (\"id\", \"email\", \"name\", \"createdAt\") SELECT g, 'user' || g || '@example.com', 'User ' || g, now() FROM generate_series(1, 10000) AS g",
        "SELECT setval(pg_get_serial_sequence('\"User\"', 'id'), 10000)",
        "CREATE INDEX \"User_email_idx\" ON \"User\" (\"email\")",
    ] {
        sqlx::query(statement).execute(pool).await.expect(statement);
    }
    let _ = ROWS;
}

async fn cleanup(pool: &PgPool) {
    sqlx::query("DELETE FROM \"User\" WHERE \"email\" LIKE 'bench_%'")
        .execute(pool)
        .await
        .expect("cleanup");
}

async fn bench_select(rusma: &Client, sea: &DatabaseConnection, pool: &PgPool) -> (f64, f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for run in 0..RUNS {
        let start = Instant::now();
        for index in 0..SELECT_ITERATIONS {
            let id = (index as i32 % ROWS) + 1;
            rusma
                .user()
                .find_unique(UserWhereUniqueInput::id(id))
                .exec()
                .await
                .expect("rusma select");
        }
        rusma_runs.push(qps(SELECT_ITERATIONS, start.elapsed()));

        let start = Instant::now();
        for index in 0..SELECT_ITERATIONS {
            let id = (index as i32 % ROWS) + 1;
            user::Entity::find_by_id(id)
                .one(sea)
                .await
                .expect("sea select");
        }
        sea_runs.push(qps(SELECT_ITERATIONS, start.elapsed()));

        let start = Instant::now();
        for index in 0..SELECT_ITERATIONS {
            let id = (index as i32 % ROWS) + 1;
            sqlx::query_as::<_, (i32, String, Option<String>, chrono::DateTime<chrono::Utc>)>(
                "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" WHERE \"id\" = $1",
            )
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("sqlx select");
        }
        sqlx_runs.push(qps(SELECT_ITERATIONS, start.elapsed()));
        let _ = run;
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

async fn bench_filter(rusma: &Client, sea: &DatabaseConnection, pool: &PgPool) -> (f64, f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..FILTER_ITERATIONS {
            rusma
                .user()
                .find_many()
                .where_(UserWhereInput {
                    email: Some(rusma::StringFilter::starts_with("user1")),
                    ..Default::default()
                })
                .order_by(UserOrderByInput::id(rusma::SortOrder::Asc))
                .take(10)
                .exec()
                .await
                .expect("rusma filter");
        }
        rusma_runs.push(qps(FILTER_ITERATIONS, start.elapsed()));

        let start = Instant::now();
        for _ in 0..FILTER_ITERATIONS {
            user::Entity::find()
                .filter(user::Column::Email.starts_with("user1"))
                .order_by_asc(user::Column::Id)
                .limit(10)
                .all(sea)
                .await
                .expect("sea filter");
        }
        sea_runs.push(qps(FILTER_ITERATIONS, start.elapsed()));

        let start = Instant::now();
        for _ in 0..FILTER_ITERATIONS {
            sqlx::query_as::<_, (i32, String, Option<String>, chrono::DateTime<chrono::Utc>)>(
                "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" WHERE \"email\" LIKE $1 ORDER BY \"id\" ASC LIMIT 10",
            )
            .bind("user1%")
            .fetch_all(pool)
            .await
            .expect("sqlx filter");
        }
        sqlx_runs.push(qps(FILTER_ITERATIONS, start.elapsed()));
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

async fn bench_count(rusma: &Client, sea: &DatabaseConnection, pool: &PgPool) -> (f64, f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..COUNT_ITERATIONS {
            rusma.user().count().exec().await.expect("rusma count");
        }
        rusma_runs.push(qps(COUNT_ITERATIONS, start.elapsed()));

        let start = Instant::now();
        for _ in 0..COUNT_ITERATIONS {
            user::Entity::find().count(sea).await.expect("sea count");
        }
        sea_runs.push(qps(COUNT_ITERATIONS, start.elapsed()));

        let start = Instant::now();
        for _ in 0..COUNT_ITERATIONS {
            let _: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM \"User\"")
                .fetch_one(pool)
                .await
                .expect("sqlx count");
        }
        sqlx_runs.push(qps(COUNT_ITERATIONS, start.elapsed()));
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

async fn bench_insert(rusma: &Client, sea: &DatabaseConnection, pool: &PgPool) -> (f64, f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for run in 0..RUNS {
        let start = Instant::now();
        let rows: Vec<UserCreateInput> = (0..INSERT_ROWS)
            .map(|index| UserCreateInput {
                email: format!("bench_rusma_{run}_{index}@example.com"),
                name: Some("Bench".into()),
                ..Default::default()
            })
            .collect();
        rusma
            .user()
            .create_many(rows)
            .exec()
            .await
            .expect("rusma insert");
        rusma_runs.push(qps(INSERT_ROWS, start.elapsed()));
        cleanup(pool).await;

        let start = Instant::now();
        let models: Vec<user::ActiveModel> = (0..INSERT_ROWS)
            .map(|index| user::ActiveModel {
                id: sea_orm::NotSet,
                email: Set(format!("bench_sea_{run}_{index}@example.com")),
                name: Set(Some("Bench".into())),
                created_at: Set(chrono::Utc::now()),
            })
            .collect();
        user::Entity::insert_many(models)
            .exec(sea)
            .await
            .expect("sea insert");
        sea_runs.push(qps(INSERT_ROWS, start.elapsed()));
        cleanup(pool).await;

        let start = Instant::now();
        let emails: Vec<String> = (0..INSERT_ROWS)
            .map(|index| format!("bench_sqlx_{run}_{index}@example.com"))
            .collect();
        let names: Vec<String> = (0..INSERT_ROWS).map(|_| "Bench".to_string()).collect();
        sqlx::query("INSERT INTO \"User\" (\"email\", \"name\") SELECT * FROM UNNEST($1::text[], $2::text[])")
            .bind(&emails)
            .bind(&names)
            .execute(pool)
            .await
            .expect("sqlx insert");
        sqlx_runs.push(qps(INSERT_ROWS, start.elapsed()));
        cleanup(pool).await;
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

fn report(label: &str, iterations: usize, rusma: f64, sea: f64, sqlx: f64) {
    let latency = |value: f64| 1_000_000.0 / value;
    println!(
        "{label:<20} rusma {rusma:>9.0} q/s ({:>6.1} us) | sea-orm {sea:>9.0} q/s ({:>6.1} us) | sqlx {sqlx:>9.0} q/s ({:>6.1} us) | rusma/sea {:.2}x",
        latency(rusma),
        latency(sea),
        latency(sqlx),
        rusma / sea
    );
    let _ = iterations;
}

#[tokio::main]
async fn main() {
    let url = std::env::var("RUSMA_BENCH_PG_URL")
        .unwrap_or_else(|_| "postgresql://postgres:postgres@localhost:5433/rusma".to_string());
    let rusma = Client::new(&url).await.expect("rusma connect");
    let mut sea_options = sea_orm::ConnectOptions::new(url.clone());
    sea_options
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(30))
        .test_before_acquire(false)
        .test_before_acquire_if_idle_for(Duration::from_secs(60));
    let sea = Database::connect(sea_options)
        .await
        .expect("sea-orm connect");
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(30))
        .test_before_acquire(false)
        .connect(&url)
        .await
        .expect("sqlx connect");
    seed(&pool).await;

    // Warm up every library with the same query and the same count.
    for _ in 0..100 {
        let _ = rusma
            .user()
            .find_unique(UserWhereUniqueInput::id(1))
            .exec()
            .await;
        let _ = user::Entity::find_by_id(1).one(&sea).await;
        let _: Option<(i32,)> = sqlx::query_as("SELECT \"id\" FROM \"User\" WHERE \"id\" = $1")
            .bind(1)
            .fetch_optional(&pool)
            .await
            .expect("warmup");
    }

    let (a, b, c) = bench_select(&rusma, &sea, &pool).await;
    report("select by id", SELECT_ITERATIONS, a, b, c);

    let held = rusma.connection().await.expect("held rusma connection");
    let mut held_runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for index in 0..SELECT_ITERATIONS {
            let id = (index as i32 % ROWS) + 1;
            held.user()
                .find_unique(UserWhereUniqueInput::id(id))
                .exec()
                .await
                .expect("held select");
        }
        held_runs.push(qps(SELECT_ITERATIONS, start.elapsed()));
    }
    println!(
        "select held conn       rusma {:>9.0} q/s ({:>6.1} us)",
        median(&mut held_runs),
        1_000_000.0 / median(&mut held_runs)
    );
    let (a, b, c) = bench_filter(&rusma, &sea, &pool).await;
    report("filter + limit 10", FILTER_ITERATIONS, a, b, c);
    let (a, b, c) = bench_count(&rusma, &sea, &pool).await;
    report("count all", COUNT_ITERATIONS, a, b, c);
    let (a, b, c) = bench_insert(&rusma, &sea, &pool).await;
    report("insert 1000", INSERT_ROWS, a, b, c);
}
