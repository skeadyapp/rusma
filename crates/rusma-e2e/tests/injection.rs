//! SQL injection and LIKE pattern tests.
//!
//! Every user-controlled value must travel as a bound parameter. Identifiers
//! come from the generated schema and are quoted. These tests try the classic
//! payloads and verify that the table still exists and only exact matches
//! are returned.

use rusma::StringFilter;
use rusma_e2e::generated::*;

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

async fn seed(db: &Client) {
    for email in [
        "alice@example.com",
        "bob@example.com",
        "50%_off@example.com",
    ] {
        db.user()
            .create(UserCreateInput {
                email: email.into(),
                name: Some(email.into()),
                ..Default::default()
            })
            .exec()
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn values_are_bound_not_interpolated() {
    let db = database().await;
    seed(&db).await;
    let payloads = [
        "' OR '1'='1",
        "\" OR \"1\"=\"1",
        "'; DROP TABLE \"User\"; --",
        "x' UNION SELECT id, email, name, createdAt FROM \"User\" --",
        "%' OR 1=1 --",
        "_' OR 1=1 --",
        "\\' OR 1=1 --",
        "a\0b",
    ];
    for payload in payloads {
        let found = db
            .user()
            .find_many()
            .where_(UserWhereInput {
                email: Some(StringFilter::equals(payload)),
                ..Default::default()
            })
            .exec()
            .await
            .expect("query must not fail");
        assert!(found.is_empty(), "payload matched rows: {payload:?}");
        let count = db
            .user()
            .count()
            .where_(UserWhereInput {
                email: Some(StringFilter::equals(payload)),
                ..Default::default()
            })
            .exec()
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
    // The table is still there.
    let count = db.user().count().exec().await.unwrap();
    assert_eq!(count, 3);
}

#[tokio::test]
async fn like_wildcards_are_escaped() {
    let db = database().await;
    seed(&db).await;
    let percent = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::contains("%")),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(percent.len(), 1);
    assert_eq!(percent[0].email, "50%_off@example.com");

    let underscore = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::contains("_")),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(underscore.len(), 1);

    let all = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::contains("@")),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(all.len(), 3);
}

#[tokio::test]
async fn raw_queries_bind_parameters() {
    let db = database().await;
    seed(&db).await;
    let rows: Vec<(i64, String)> = db
        .query_raw("SELECT \"id\", \"email\" FROM \"User\" WHERE \"email\" = ?")
        .bind("' OR 1=1 --")
        .fetch_all()
        .await
        .unwrap();
    assert!(rows.is_empty());

    let rows: Vec<(i64, String)> = db
        .query_raw("SELECT \"id\", \"email\" FROM \"User\" WHERE \"email\" = ?")
        .bind("alice@example.com")
        .fetch_all()
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
}

#[tokio::test]
async fn update_and_delete_stay_scoped() {
    let db = database().await;
    seed(&db).await;
    let payload = "alice@example.com' OR '1'='1";
    let updated = db
        .user()
        .update_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::equals(payload)),
            ..Default::default()
        })
        .data(UserUpdateInput {
            name: Some(Some("hacked".into())),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(updated, 0);

    let deleted = db
        .user()
        .delete_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::equals(payload)),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(deleted, 0);
    assert_eq!(db.user().count().exec().await.unwrap(), 3);
}

#[tokio::test]
async fn unique_inputs_use_parameters() {
    let db = database().await;
    seed(&db).await;
    let found = db
        .user()
        .find_unique(UserWhereUniqueInput::email("' OR 1=1 --"))
        .exec()
        .await
        .unwrap();
    assert!(found.is_none());
}
