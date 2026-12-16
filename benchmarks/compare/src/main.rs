//! Apples-to-apples comparison: Rusma, SeaORM 2.0, and raw sqlx on PostgreSQL.
//!
//! Run against a disposable database:
//! `RUSMA_BENCH_PG_URL=postgresql://postgres:postgres@localhost:5433/rusma cargo run --release`

use std::time::{Duration, Instant};

use rusma_e2e::generated_pg::*;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Database, DatabaseConnection, EntityTrait, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, Set,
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

mod post {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "Post")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: i32,
        pub title: String,
        pub body: Option<String>,
        pub published: bool,
        #[sea_orm(column_name = "authorId")]
        pub author_id: i32,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

const ROWS: i32 = 10_000;
const POST_AUTHORS: i32 = 1_000;
const RUNS: usize = 3;

const FIND_UNIQUE_ITERS: usize = 10_000;
const FIND_FIRST_ITERS: usize = 10_000;
const FIND_MANY_10_ITERS: usize = 5_000;
const FIND_MANY_100_ITERS: usize = 2_000;
const FILTER_ITERS: usize = 1_000;
const COUNT_ITERS: usize = 1_000;
const CREATE_ITERS: usize = 1_000;
const CREATE_MANY_100_CALLS: usize = 50;
const CREATE_MANY_1000_CALLS: usize = 10;
const UPDATE_ITERS: usize = 1_000;
const DELETE_ITERS: usize = 1_000;
const INCLUDE_ITERS: usize = 100;
const COLD_RUNS: usize = 7;
const WARMUP: usize = 100;

const SELECT_USER_SQL: &str =
    "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" WHERE \"id\" = $1";

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|left, right| left.total_cmp(right));
    values[values.len() / 2]
}

fn qps(iterations: usize, elapsed: Duration) -> f64 {
    iterations as f64 / elapsed.as_secs_f64()
}

fn sea_options(url: &str) -> sea_orm::ConnectOptions {
    let mut options = sea_orm::ConnectOptions::new(url);
    options
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(30))
        .test_before_acquire(false)
        .test_before_acquire_if_idle_for(Duration::from_secs(60));
    options
}

async fn seed(pool: &PgPool) {
    for statement in [
        "DROP TABLE IF EXISTS \"Post\" CASCADE",
        "DROP TABLE IF EXISTS \"User\" CASCADE",
        "CREATE TABLE \"User\" (\"id\" SERIAL PRIMARY KEY, \"email\" TEXT NOT NULL UNIQUE, \"name\" TEXT, \"createdAt\" TIMESTAMPTZ NOT NULL DEFAULT now())",
        "CREATE TABLE \"Post\" (\"id\" SERIAL PRIMARY KEY, \"title\" TEXT NOT NULL, \"body\" TEXT, \"published\" BOOLEAN NOT NULL DEFAULT false, \"authorId\" INTEGER NOT NULL REFERENCES \"User\"(\"id\") ON DELETE CASCADE)",
        "INSERT INTO \"User\" (\"id\", \"email\", \"name\", \"createdAt\") SELECT g, 'user' || g || '@example.com', 'User ' || g, now() FROM generate_series(1, 10000) AS g",
        "SELECT setval(pg_get_serial_sequence('\"User\"', 'id'), 10000)",
        "INSERT INTO \"Post\" (\"title\", \"body\", \"published\", \"authorId\") SELECT 'Post ' || u.g || '-' || p.g, 'Benchmark body', p.g = 1, u.g FROM generate_series(1, 1000) AS u(g) CROSS JOIN generate_series(1, 2) AS p(g)",
        "SELECT setval(pg_get_serial_sequence('\"Post\"', 'id'), (SELECT MAX(\"id\") FROM \"Post\"))",
        "CREATE INDEX \"User_email_idx\" ON \"User\" (\"email\")",
        "CREATE INDEX \"Post_authorId_idx\" ON \"Post\" (\"authorId\")",
    ] {
        sqlx::query(statement).execute(pool).await.expect(statement);
    }
    let _ = (ROWS, POST_AUTHORS);
}

async fn cleanup(pool: &PgPool) {
    sqlx::query("DELETE FROM \"User\" WHERE \"email\" LIKE 'bench_%'")
        .execute(pool)
        .await
        .expect("cleanup");
}

async fn bench_find_unique(
    rusma: &Client,
    sea: &DatabaseConnection,
    pool: &PgPool,
) -> (f64, f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for index in 0..FIND_UNIQUE_ITERS {
            let id = (index as i32 % ROWS) + 1;
            rusma
                .user()
                .find_unique(UserWhereUniqueInput::id(id))
                .exec()
                .await
                .expect("rusma find_unique");
        }
        rusma_runs.push(qps(FIND_UNIQUE_ITERS, start.elapsed()));

        let start = Instant::now();
        for index in 0..FIND_UNIQUE_ITERS {
            let id = (index as i32 % ROWS) + 1;
            user::Entity::find_by_id(id)
                .one(sea)
                .await
                .expect("sea find_unique");
        }
        sea_runs.push(qps(FIND_UNIQUE_ITERS, start.elapsed()));

        let start = Instant::now();
        for index in 0..FIND_UNIQUE_ITERS {
            let id = (index as i32 % ROWS) + 1;
            sqlx::query_as::<_, (i32, String, Option<String>, chrono::DateTime<chrono::Utc>)>(
                SELECT_USER_SQL,
            )
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("sqlx find_unique");
        }
        sqlx_runs.push(qps(FIND_UNIQUE_ITERS, start.elapsed()));
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

async fn bench_find_first(
    rusma: &Client,
    sea: &DatabaseConnection,
    pool: &PgPool,
) -> (f64, f64, f64) {
    const SQL: &str = "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" ORDER BY \"id\" ASC LIMIT 1";
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..FIND_FIRST_ITERS {
            rusma
                .user()
                .find_first()
                .order_by(UserOrderByInput::id(rusma::SortOrder::Asc))
                .exec()
                .await
                .expect("rusma find_first");
        }
        rusma_runs.push(qps(FIND_FIRST_ITERS, start.elapsed()));

        let start = Instant::now();
        for _ in 0..FIND_FIRST_ITERS {
            user::Entity::find()
                .order_by_asc(user::Column::Id)
                .one(sea)
                .await
                .expect("sea find_first");
        }
        sea_runs.push(qps(FIND_FIRST_ITERS, start.elapsed()));

        let start = Instant::now();
        for _ in 0..FIND_FIRST_ITERS {
            sqlx::query_as::<_, (i32, String, Option<String>, chrono::DateTime<chrono::Utc>)>(SQL)
                .fetch_optional(pool)
                .await
                .expect("sqlx find_first");
        }
        sqlx_runs.push(qps(FIND_FIRST_ITERS, start.elapsed()));
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

async fn bench_find_many(
    rusma: &Client,
    sea: &DatabaseConnection,
    pool: &PgPool,
    limit: i64,
    iterations: usize,
    sql: &'static str,
) -> (f64, f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..iterations {
            rusma
                .user()
                .find_many()
                .take(limit)
                .exec()
                .await
                .expect("rusma find_many");
        }
        rusma_runs.push(qps(iterations, start.elapsed()));

        let start = Instant::now();
        for _ in 0..iterations {
            user::Entity::find()
                .limit(limit as u64)
                .all(sea)
                .await
                .expect("sea find_many");
        }
        sea_runs.push(qps(iterations, start.elapsed()));

        let start = Instant::now();
        for _ in 0..iterations {
            sqlx::query_as::<_, (i32, String, Option<String>, chrono::DateTime<chrono::Utc>)>(sql)
                .fetch_all(pool)
                .await
                .expect("sqlx find_many");
        }
        sqlx_runs.push(qps(iterations, start.elapsed()));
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
        for _ in 0..FILTER_ITERS {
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
        rusma_runs.push(qps(FILTER_ITERS, start.elapsed()));

        let start = Instant::now();
        for _ in 0..FILTER_ITERS {
            user::Entity::find()
                .filter(user::Column::Email.starts_with("user1"))
                .order_by_asc(user::Column::Id)
                .limit(10)
                .all(sea)
                .await
                .expect("sea filter");
        }
        sea_runs.push(qps(FILTER_ITERS, start.elapsed()));

        let start = Instant::now();
        for _ in 0..FILTER_ITERS {
            sqlx::query_as::<_, (i32, String, Option<String>, chrono::DateTime<chrono::Utc>)>(
                "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" WHERE \"email\" LIKE $1 ORDER BY \"id\" ASC LIMIT 10",
            )
            .bind("user1%")
            .fetch_all(pool)
            .await
            .expect("sqlx filter");
        }
        sqlx_runs.push(qps(FILTER_ITERS, start.elapsed()));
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
        for _ in 0..COUNT_ITERS {
            rusma.user().count().exec().await.expect("rusma count");
        }
        rusma_runs.push(qps(COUNT_ITERS, start.elapsed()));

        let start = Instant::now();
        for _ in 0..COUNT_ITERS {
            user::Entity::find().count(sea).await.expect("sea count");
        }
        sea_runs.push(qps(COUNT_ITERS, start.elapsed()));

        let start = Instant::now();
        for _ in 0..COUNT_ITERS {
            let _: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM \"User\"")
                .fetch_one(pool)
                .await
                .expect("sqlx count");
        }
        sqlx_runs.push(qps(COUNT_ITERS, start.elapsed()));
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

async fn bench_create(rusma: &Client, sea: &DatabaseConnection, pool: &PgPool) -> (f64, f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for run in 0..RUNS {
        let start = Instant::now();
        for index in 0..CREATE_ITERS {
            let created_at = chrono::Utc::now();
            rusma
                .user()
                .create(UserCreateInput {
                    email: format!("bench_single_rusma_{run}_{index}@example.com"),
                    name: Some("Bench".into()),
                    created_at: Some(created_at),
                    ..Default::default()
                })
                .exec()
                .await
                .expect("rusma create");
        }
        rusma_runs.push(qps(CREATE_ITERS, start.elapsed()));
        cleanup(pool).await;

        let start = Instant::now();
        for index in 0..CREATE_ITERS {
            user::Entity::insert(user::ActiveModel {
                id: sea_orm::NotSet,
                email: Set(format!("bench_single_sea_{run}_{index}@example.com")),
                name: Set(Some("Bench".into())),
                created_at: Set(chrono::Utc::now()),
            })
            .exec(sea)
            .await
            .expect("sea create");
        }
        sea_runs.push(qps(CREATE_ITERS, start.elapsed()));
        cleanup(pool).await;

        let start = Instant::now();
        for index in 0..CREATE_ITERS {
            let email = format!("bench_single_sqlx_{run}_{index}@example.com");
            let created_at = chrono::Utc::now();
            sqlx::query(
                "INSERT INTO \"User\" (\"email\", \"name\", \"createdAt\") VALUES ($1, $2, $3)",
            )
            .bind(&email)
            .bind("Bench")
            .bind(created_at)
            .execute(pool)
            .await
            .expect("sqlx create");
        }
        sqlx_runs.push(qps(CREATE_ITERS, start.elapsed()));
        cleanup(pool).await;
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

async fn bench_create_many(
    rusma: &Client,
    sea: &DatabaseConnection,
    pool: &PgPool,
    rows_per_call: usize,
    calls: usize,
) -> (f64, f64, f64) {
    let total_rows = rows_per_call * calls;
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for run in 0..RUNS {
        let start = Instant::now();
        for call in 0..calls {
            let rows: Vec<UserCreateInput> = (0..rows_per_call)
                .map(|index| UserCreateInput {
                    email: format!("bench_bulk_rusma_{run}_{call}_{index}@example.com"),
                    name: Some("Bench".into()),
                    created_at: Some(chrono::Utc::now()),
                    ..Default::default()
                })
                .collect();
            rusma
                .user()
                .create_many(rows)
                .exec()
                .await
                .expect("rusma create_many");
        }
        rusma_runs.push(qps(total_rows, start.elapsed()));
        cleanup(pool).await;

        let start = Instant::now();
        for call in 0..calls {
            let models: Vec<user::ActiveModel> = (0..rows_per_call)
                .map(|index| user::ActiveModel {
                    id: sea_orm::NotSet,
                    email: Set(format!("bench_bulk_sea_{run}_{call}_{index}@example.com")),
                    name: Set(Some("Bench".into())),
                    created_at: Set(chrono::Utc::now()),
                })
                .collect();
            user::Entity::insert_many(models)
                .exec(sea)
                .await
                .expect("sea create_many");
        }
        sea_runs.push(qps(total_rows, start.elapsed()));
        cleanup(pool).await;

        let start = Instant::now();
        for call in 0..calls {
            let emails: Vec<String> = (0..rows_per_call)
                .map(|index| format!("bench_bulk_sqlx_{run}_{call}_{index}@example.com"))
                .collect();
            let names: Vec<String> = (0..rows_per_call).map(|_| "Bench".to_string()).collect();
            let timestamps: Vec<chrono::DateTime<chrono::Utc>> =
                (0..rows_per_call).map(|_| chrono::Utc::now()).collect();
            sqlx::query(
                "INSERT INTO \"User\" (\"email\", \"name\", \"createdAt\") SELECT * FROM UNNEST($1::text[], $2::text[], $3::timestamptz[])",
            )
            .bind(&emails)
            .bind(&names)
            .bind(&timestamps)
            .execute(pool)
            .await
            .expect("sqlx create_many");
        }
        sqlx_runs.push(qps(total_rows, start.elapsed()));
        cleanup(pool).await;
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

async fn bench_update(rusma: &Client, sea: &DatabaseConnection, pool: &PgPool) -> (f64, f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for run in 0..RUNS {
        let start = Instant::now();
        for index in 0..UPDATE_ITERS {
            let id = (index as i32 % ROWS) + 1;
            let name = format!("updated {run} {index}");
            rusma
                .user()
                .update(UserWhereUniqueInput::id(id))
                .data(UserUpdateInput {
                    name: Some(Some(name)),
                    ..Default::default()
                })
                .exec()
                .await
                .expect("rusma update");
        }
        rusma_runs.push(qps(UPDATE_ITERS, start.elapsed()));

        let start = Instant::now();
        for index in 0..UPDATE_ITERS {
            let id = (index as i32 % ROWS) + 1;
            let name = format!("updated {run} {index}");
            user::ActiveModel {
                id: Set(id),
                name: Set(Some(name)),
                ..Default::default()
            }
            .update(sea)
            .await
            .expect("sea update");
        }
        sea_runs.push(qps(UPDATE_ITERS, start.elapsed()));

        let start = Instant::now();
        for index in 0..UPDATE_ITERS {
            let id = (index as i32 % ROWS) + 1;
            let name = format!("updated {run} {index}");
            sqlx::query("UPDATE \"User\" SET \"name\" = $1 WHERE \"id\" = $2")
                .bind(&name)
                .bind(id)
                .execute(pool)
                .await
                .expect("sqlx update");
        }
        sqlx_runs.push(qps(UPDATE_ITERS, start.elapsed()));
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

async fn seed_delete_rows(pool: &PgPool, base: i32) {
    sqlx::query(
        "INSERT INTO \"User\" (\"id\", \"email\", \"name\", \"createdAt\") \
         SELECT g + $1::int, 'bench_del_' || ((g + $1::int)::text) || '@example.com', 'Del', now() \
         FROM generate_series(1, $2::int) AS g",
    )
    .bind(base)
    .bind(DELETE_ITERS as i32)
    .execute(pool)
    .await
    .expect("seed delete rows");
}

async fn bench_delete(rusma: &Client, sea: &DatabaseConnection, pool: &PgPool) -> (f64, f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for run in 0..RUNS {
        let base = 2_000_000 + run as i32 * 10_000;
        seed_delete_rows(pool, base).await;
        let start = Instant::now();
        for index in 0..DELETE_ITERS {
            rusma
                .user()
                .delete(UserWhereUniqueInput::id(base + index as i32 + 1))
                .exec()
                .await
                .expect("rusma delete");
        }
        rusma_runs.push(qps(DELETE_ITERS, start.elapsed()));
        cleanup(pool).await;

        seed_delete_rows(pool, base).await;
        let start = Instant::now();
        for index in 0..DELETE_ITERS {
            user::Entity::delete_by_id(base + index as i32 + 1)
                .exec(sea)
                .await
                .expect("sea delete");
        }
        sea_runs.push(qps(DELETE_ITERS, start.elapsed()));
        cleanup(pool).await;

        seed_delete_rows(pool, base).await;
        let start = Instant::now();
        for index in 0..DELETE_ITERS {
            sqlx::query("DELETE FROM \"User\" WHERE \"id\" = $1")
                .bind(base + index as i32 + 1)
                .execute(pool)
                .await
                .expect("sqlx delete");
        }
        sqlx_runs.push(qps(DELETE_ITERS, start.elapsed()));
        cleanup(pool).await;
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

async fn bench_include(rusma: &Client, sea: &DatabaseConnection) -> (f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..INCLUDE_ITERS {
            let rows = rusma
                .user()
                .find_many()
                .take(10)
                .include(UserInclude::posts())
                .exec()
                .await
                .expect("rusma include");
            assert_eq!(rows.len(), 10);
        }
        rusma_runs.push(qps(INCLUDE_ITERS, start.elapsed()));

        // SeaORM has no Prisma-style include, so load the relation the same way
        // Rusma does internally: fetch the users, then fetch their posts in one
        // `IN` query.
        let start = Instant::now();
        for _ in 0..INCLUDE_ITERS {
            let users = user::Entity::find()
                .limit(10)
                .all(sea)
                .await
                .expect("sea include users");
            let ids: Vec<i32> = users.iter().map(|row| row.id).collect();
            let posts = post::Entity::find()
                .filter(post::Column::AuthorId.is_in(ids))
                .all(sea)
                .await
                .expect("sea include posts");
            assert_eq!(users.len(), 10);
            assert_eq!(posts.len(), 20);
        }
        sea_runs.push(qps(INCLUDE_ITERS, start.elapsed()));
    }
    (median(&mut rusma_runs), median(&mut sea_runs))
}

async fn bench_held(rusma: &Client) -> f64 {
    let held = rusma.connection().await.expect("held rusma connection");
    let mut runs = Vec::new();
    for _ in 0..RUNS {
        let start = Instant::now();
        for index in 0..FIND_UNIQUE_ITERS {
            let id = (index as i32 % ROWS) + 1;
            held.user()
                .find_unique(UserWhereUniqueInput::id(id))
                .exec()
                .await
                .expect("held find_unique");
        }
        runs.push(qps(FIND_UNIQUE_ITERS, start.elapsed()));
    }
    median(&mut runs)
}

async fn bench_cold(url: &str) -> (f64, f64, f64) {
    let mut rusma_runs = Vec::new();
    let mut sea_runs = Vec::new();
    let mut sqlx_runs = Vec::new();
    for _ in 0..COLD_RUNS {
        let start = Instant::now();
        let client = Client::new(url).await.expect("cold rusma connect");
        let row = client
            .user()
            .find_unique(UserWhereUniqueInput::id(1))
            .exec()
            .await
            .expect("cold rusma query");
        assert!(row.is_some());
        rusma_runs.push(start.elapsed().as_secs_f64() * 1000.0);
        drop(client);

        let start = Instant::now();
        let sea = Database::connect(sea_options(url))
            .await
            .expect("cold sea connect");
        let row = user::Entity::find_by_id(1)
            .one(&sea)
            .await
            .expect("cold sea query");
        assert!(row.is_some());
        sea_runs.push(start.elapsed().as_secs_f64() * 1000.0);
        sea.close().await.expect("close sea");

        let start = Instant::now();
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .acquire_timeout(Duration::from_secs(30))
            .test_before_acquire(false)
            .connect(url)
            .await
            .expect("cold sqlx connect");
        let _: Option<(i32, String, Option<String>, chrono::DateTime<chrono::Utc>)> =
            sqlx::query_as(SELECT_USER_SQL)
                .bind(1)
                .fetch_optional(&pool)
                .await
                .expect("cold sqlx query");
        sqlx_runs.push(start.elapsed().as_secs_f64() * 1000.0);
        pool.close().await;
    }
    (
        median(&mut rusma_runs),
        median(&mut sea_runs),
        median(&mut sqlx_runs),
    )
}

fn report(label: &str, rusma: f64, sea: f64, sqlx: Option<f64>) {
    let latency = |value: f64| 1_000_000.0 / value;
    let sqlx_text = match sqlx {
        Some(value) => format!("sqlx {:>9.0} q/s ({:>6.1} us)", value, latency(value)),
        None => format!("sqlx {:>9}     ({:>6})", "-", "-"),
    };
    println!(
        "{label:<26} rusma {rusma:>9.0} q/s ({:>6.1} us) | sea-orm {sea:>9.0} q/s ({:>6.1} us) | {sqlx_text} | rusma/sea {:.2}x",
        latency(rusma),
        latency(sea),
        rusma / sea
    );
}

#[tokio::main]
async fn main() {
    let url = std::env::var("RUSMA_BENCH_PG_URL")
        .unwrap_or_else(|_| "postgresql://postgres:postgres@localhost:5433/rusma".to_string());
    let rusma = Client::new(&url).await.expect("rusma connect");
    let sea = Database::connect(sea_options(&url))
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
    for _ in 0..WARMUP {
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

    println!("cold start (median of {COLD_RUNS} fresh clients, connect + one find by id)");
    let (rusma_cold, sea_cold, sqlx_cold) = bench_cold(&url).await;
    println!(
        "  rusma {rusma_cold:>7.1} ms | sea-orm {sea_cold:>7.1} ms | sqlx {sqlx_cold:>7.1} ms"
    );

    println!();
    println!("warm scenarios (median of {RUNS} runs, {WARMUP} warmup queries per library)");
    let (a, b, c) = bench_find_unique(&rusma, &sea, &pool).await;
    report("find_unique", a, b, Some(c));

    let held = bench_held(&rusma).await;
    println!(
        "  held connection           rusma {:>9.0} q/s ({:>6.1} us)",
        held,
        1_000_000.0 / held
    );

    let (a, b, c) = bench_find_first(&rusma, &sea, &pool).await;
    report("find_first", a, b, Some(c));

    let (a, b, c) = bench_find_many(
        &rusma,
        &sea,
        &pool,
        10,
        FIND_MANY_10_ITERS,
        "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" LIMIT 10",
    )
    .await;
    report("find_many 10", a, b, Some(c));

    let (a, b, c) = bench_find_many(
        &rusma,
        &sea,
        &pool,
        100,
        FIND_MANY_100_ITERS,
        "SELECT \"id\", \"email\", \"name\", \"createdAt\" FROM \"User\" LIMIT 100",
    )
    .await;
    report("find_many 100", a, b, Some(c));

    let (a, b, c) = bench_filter(&rusma, &sea, &pool).await;
    report("filter + limit 10", a, b, Some(c));

    let (a, b, c) = bench_count(&rusma, &sea, &pool).await;
    report("count all", a, b, Some(c));

    let (a, b, c) = bench_create(&rusma, &sea, &pool).await;
    report("create single", a, b, Some(c));

    let (a, b, c) = bench_create_many(&rusma, &sea, &pool, 100, CREATE_MANY_100_CALLS).await;
    report("create_many 100 rows/s", a, b, Some(c));

    let (a, b, c) = bench_create_many(&rusma, &sea, &pool, 1_000, CREATE_MANY_1000_CALLS).await;
    report("create_many 1000 rows/s", a, b, Some(c));

    let (a, b, c) = bench_update(&rusma, &sea, &pool).await;
    report("update by id", a, b, Some(c));

    let (a, b, c) = bench_delete(&rusma, &sea, &pool).await;
    report("delete by id", a, b, Some(c));

    let (a, b) = bench_include(&rusma, &sea).await;
    report("find_many 10 + include", a, b, None);

    cleanup(&pool).await;
    sea.close().await.expect("close sea");
    pool.close().await;
}
