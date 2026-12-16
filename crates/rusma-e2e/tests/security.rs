//! Security-focused tests: bound values, LIKE escaping, identifier quoting,
//! SQL import safety, and DDL identifier quoting.

use rusma::StringFilter;
use rusma_e2e::generated::*;

/// SQL injection payloads that must always travel as bound parameters.
/// The last payload mixes single, double, and backslash-escaped quotes without
/// any NUL byte.
const PAYLOADS: &[&str] = &["'; DROP TABLE \"User\"; --", "\" OR 1=1 --", "x'\"\\'; --"];

async fn database() -> Client {
    let db = Client::new("sqlite::memory:").await.expect("connect");
    db.execute_raw(
        r#"
        CREATE TABLE "User" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "email" TEXT NOT NULL UNIQUE,
            "name" TEXT,
            "createdAt" DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        CREATE TABLE "Post" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "title" TEXT NOT NULL,
            "body" TEXT,
            "published" BOOLEAN NOT NULL DEFAULT 0,
            "authorId" INTEGER NOT NULL REFERENCES "User"("id") ON DELETE CASCADE
        );
        "#,
    )
    .await
    .expect("schema");
    db
}

async fn assert_user_table_present(db: &Client, expected: usize) {
    let count = db
        .user()
        .count()
        .exec()
        .await
        .expect("User table must still exist") as usize;
    assert_eq!(count, expected);
}

async fn names_matching(db: &Client, filter: StringFilter) -> Vec<String> {
    db.user()
        .find_many()
        .where_(UserWhereInput {
            name: Some(filter),
            ..Default::default()
        })
        .exec()
        .await
        .expect("filter query must not fail")
        .into_iter()
        .map(|user| user.name.expect("name"))
        .collect()
}

#[tokio::test]
async fn string_filters_bind_injection_payloads() {
    let db = database().await;
    for payload in PAYLOADS {
        db.user()
            .create(UserCreateInput {
                email: (*payload).into(),
                name: Some((*payload).into()),
                ..Default::default()
            })
            .exec()
            .await
            .expect("create payload row");
    }
    db.user()
        .create(UserCreateInput {
            email: "safe@example.com".into(),
            name: Some("safe".into()),
            ..Default::default()
        })
        .exec()
        .await
        .expect("create safe row");
    let total = PAYLOADS.len() + 1;

    for payload in PAYLOADS {
        let filters = [
            ("equals", StringFilter::equals(*payload)),
            ("contains", StringFilter::contains(*payload)),
            ("starts_with", StringFilter::starts_with(*payload)),
            (
                "in_",
                StringFilter {
                    in_: Some(vec![(*payload).into()]),
                    ..Default::default()
                },
            ),
        ];
        for (label, filter) in filters {
            let rows = db
                .user()
                .find_many()
                .where_(UserWhereInput {
                    email: Some(filter),
                    ..Default::default()
                })
                .exec()
                .await
                .unwrap_or_else(|error| panic!("{label} failed: {error:?}"));
            assert_eq!(rows.len(), 1, "{label} matched wrong number of rows");
            assert_eq!(rows[0].email, *payload, "{label} returned wrong row");
            assert_eq!(rows[0].name.as_deref(), Some(*payload));
            assert_user_table_present(&db, total).await;
        }
    }
}

#[tokio::test]
async fn create_and_update_bind_injection_payloads() {
    for payload in PAYLOADS {
        let db = database().await;
        let created = db
            .user()
            .create(UserCreateInput {
                email: (*payload).into(),
                name: Some((*payload).into()),
                ..Default::default()
            })
            .exec()
            .await
            .expect("create with payload must succeed");
        assert_eq!(created.email, *payload);
        assert_eq!(created.name.as_deref(), Some(*payload));
        assert_user_table_present(&db, 1).await;

        let stored = db
            .user()
            .find_unique(UserWhereUniqueInput::email(*payload))
            .exec()
            .await
            .expect("find stored payload")
            .expect("stored row");
        assert_eq!(stored.email, *payload);
        assert_eq!(stored.name.as_deref(), Some(*payload));

        // Update field values on a fresh database so the payload can also be
        // written to the unique email column.
        let update_db = database().await;
        let target = update_db
            .user()
            .create(UserCreateInput {
                email: "target@example.com".into(),
                name: Some("target".into()),
                ..Default::default()
            })
            .exec()
            .await
            .unwrap();
        let updated = update_db
            .user()
            .update(UserWhereUniqueInput::id(target.id))
            .data(UserUpdateInput {
                email: Some((*payload).into()),
                name: Some(Some((*payload).into())),
                ..Default::default()
            })
            .exec()
            .await
            .expect("update with payload must succeed");
        assert_eq!(updated.email, *payload);
        assert_eq!(updated.name.as_deref(), Some(*payload));
        assert_user_table_present(&update_db, 1).await;

        let reread = update_db
            .user()
            .find_unique(UserWhereUniqueInput::email(*payload))
            .exec()
            .await
            .unwrap()
            .expect("updated row");
        assert_eq!(reread.email, *payload);
        assert_eq!(reread.name.as_deref(), Some(*payload));
    }
}

#[tokio::test]
async fn unique_lookups_bind_injection_payloads() {
    for payload in PAYLOADS {
        let db = database().await;
        let missing = db
            .user()
            .find_unique(UserWhereUniqueInput::email(*payload))
            .exec()
            .await
            .expect("missing unique lookup must not fail");
        assert!(missing.is_none());
        assert_user_table_present(&db, 0).await;

        let created = db
            .user()
            .create(UserCreateInput {
                email: (*payload).into(),
                ..Default::default()
            })
            .exec()
            .await
            .unwrap();
        let found = db
            .user()
            .find_unique(UserWhereUniqueInput::email(*payload))
            .exec()
            .await
            .unwrap()
            .expect("unique payload row");
        assert_eq!(found.id, created.id);
        assert_eq!(found.email, *payload);

        let deleted = db
            .user()
            .delete(UserWhereUniqueInput::email(*payload))
            .exec()
            .await
            .expect("delete by payload must succeed");
        assert_eq!(deleted.email, *payload);
        assert_user_table_present(&db, 0).await;
    }
}

#[tokio::test]
async fn raw_queries_bind_injection_payloads() {
    for payload in PAYLOADS {
        let db = database().await;
        db.user()
            .create(UserCreateInput {
                email: "safe@example.com".into(),
                name: Some("safe".into()),
                ..Default::default()
            })
            .exec()
            .await
            .unwrap();

        db.query_raw("INSERT INTO \"User\" (\"email\", \"name\") VALUES (?, ?)")
            .bind(*payload)
            .bind(*payload)
            .execute()
            .await
            .expect("raw insert with bound payload");
        assert_user_table_present(&db, 2).await;

        let row: Option<(String, Option<String>)> = db
            .query_raw("SELECT \"email\", \"name\" FROM \"User\" WHERE \"email\" = ?")
            .bind(*payload)
            .fetch_one()
            .await
            .expect("raw select with bound payload");
        assert_eq!(
            row,
            Some(((*payload).into(), Some((*payload).into()))),
            "raw query must return the exact payload"
        );
        assert_user_table_present(&db, 2).await;
    }
}

#[tokio::test]
async fn like_metacharacters_match_literally() {
    let db = database().await;
    let rows = [
        ("p1@example.com", "percent%value"),
        ("p2@example.com", "percentXvalue"),
        ("u1@example.com", "under_score"),
        ("u2@example.com", "underXscore"),
        ("b1@example.com", "back\\slash"),
        ("b2@example.com", "backXslash"),
    ];
    for (email, name) in rows {
        db.user()
            .create(UserCreateInput {
                email: email.into(),
                name: Some(name.into()),
                ..Default::default()
            })
            .exec()
            .await
            .unwrap();
    }

    assert_eq!(
        names_matching(&db, StringFilter::contains("%")).await,
        vec!["percent%value"]
    );
    assert_eq!(
        names_matching(&db, StringFilter::contains("_")).await,
        vec!["under_score"]
    );
    assert_eq!(
        names_matching(&db, StringFilter::contains("\\")).await,
        vec!["back\\slash"]
    );
    assert_eq!(
        names_matching(&db, StringFilter::starts_with("percent%")).await,
        vec!["percent%value"]
    );
    assert_eq!(
        names_matching(&db, StringFilter::starts_with("under_")).await,
        vec!["under_score"]
    );
    assert_eq!(
        names_matching(&db, StringFilter::starts_with("back\\")).await,
        vec!["back\\slash"]
    );
    assert_user_table_present(&db, rows.len()).await;
}

#[test]
fn schema_mapped_identifiers_with_quotes_parse_and_validate() {
    let input = r#"
datasource db {
  provider = "sqlite"
}

model Evil {
  id    Int    @id @default(autoincrement()) @map("id\"quoted")
  value String @map("col\"quoted")

  @@map("tbl\"quoted")
}
"#;
    let schema = rusma_schema::parse_and_validate(input)
        .expect("schema with quoted mapped identifiers must validate");
    let model = schema.model("Evil").expect("Evil model");
    assert_eq!(model.db_name(), "tbl\"quoted");
    assert_eq!(model.field("id").unwrap().db_name(), "id\"quoted");
    assert_eq!(model.field("value").unwrap().db_name(), "col\"quoted");
}

#[tokio::test]
async fn quoted_mapped_identifiers_round_trip_at_runtime() {
    let db = Client::new("sqlite::memory:").await.expect("connect");
    db.execute_raw(
        r#"CREATE TABLE "tbl""quoted" (
            "id""quoted" INTEGER PRIMARY KEY AUTOINCREMENT,
            "col""quoted" TEXT NOT NULL
        )"#,
    )
    .await
    .expect("create quoted table");

    let payload = "x'\"\\'; --";
    db.query_raw(r#"INSERT INTO "tbl""quoted" ("col""quoted") VALUES (?)"#)
        .bind(payload)
        .execute()
        .await
        .expect("insert into quoted table");
    let rows: Vec<(i64, String)> = db
        .query_raw(r#"SELECT "id""quoted", "col""quoted" FROM "tbl""quoted""#)
        .fetch_all()
        .await
        .expect("select from quoted table");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, payload);

    let (count,): (i64,) = db
        .query_raw(r#"SELECT COUNT(*) FROM "tbl""quoted""#)
        .fetch_one()
        .await
        .expect("count quoted table")
        .expect("one row");
    assert_eq!(count, 1);
}

#[test]
fn import_sql_parses_without_executing_statements() {
    // `parse_sql` takes only a string and returns parsed `Table` values. It
    // has no database connection and executes nothing; statements that would
    // drop or modify tables are ignored by the parser.
    let input = r#"
        DROP TABLE "User";
        CREATE TABLE "evil""; DROP TABLE ""User""; --" (
            "id" INTEGER PRIMARY KEY,
            "name" TEXT NOT NULL
        );
        DELETE FROM "User";
    "#;
    let tables = rusma_schema::import::parse_sql(input).expect("parse SQL");
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].name, "evil\"; DROP TABLE \"User\"; --");
    assert_eq!(
        tables[0].column("name").map(|column| column.name.as_str()),
        Some("name")
    );
}

#[test]
fn ddl_quotes_dangerous_table_and_column_identifiers() {
    use rusma_schema::ddl::{Column, ColumnType, Index, IndexColumn, Table};

    let evil = "evil\"; DROP TABLE \"User\"; --";
    let quoted = "\"evil\"\"; DROP TABLE \"\"User\"\"; --\"";
    let table = Table {
        name: evil.into(),
        columns: vec![
            Column {
                name: "id".into(),
                ty: ColumnType::Integer,
                nullable: false,
                default: None,
                auto_increment: true,
            },
            Column {
                name: evil.into(),
                ty: ColumnType::Text,
                nullable: false,
                default: None,
                auto_increment: false,
            },
        ],
        primary_key: vec!["id".into()],
        unique: vec![vec![evil.into()]],
        foreign_keys: Vec::new(),
        indexes: vec![Index {
            name: evil.into(),
            columns: vec![IndexColumn {
                name: evil.into(),
                descending: true,
            }],
            unique: false,
        }],
    };
    let sql = table.render_create("sqlite");
    assert!(sql.contains(&format!("CREATE TABLE {quoted} (")), "{sql}");
    assert!(sql.contains(&format!("  {quoted} TEXT NOT NULL")), "{sql}");
    assert!(sql.contains(&format!("UNIQUE ({quoted})")), "{sql}");
    assert!(
        sql.contains(&format!(
            "INDEX IF NOT EXISTS {quoted} ON {quoted} ({quoted} DESC)"
        )),
        "{sql}"
    );
    assert!(sql.matches(&quoted).count() >= 5, "{sql}");
}
