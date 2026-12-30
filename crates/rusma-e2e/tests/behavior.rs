//! Behavioral edge cases across the runtime, not just unique constraints.

use rusma::Error;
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

fn user(email: &str, name: Option<&str>) -> UserCreateInput {
    UserCreateInput {
        email: email.into(),
        name: name.map(str::to_string),
        ..Default::default()
    }
}

#[tokio::test]
async fn missing_rows_are_none_and_delete_is_not_found() {
    let db = database().await;
    let missing = db
        .user()
        .find_unique(UserWhereUniqueInput::id(999))
        .exec()
        .await
        .expect("find");
    assert!(missing.is_none());

    let error = db
        .user()
        .delete(UserWhereUniqueInput::id(999))
        .exec()
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotFound), "{error:?}");
}

#[tokio::test]
async fn invalid_write_inputs_fail_before_sql() {
    let db = database().await;
    let user = db
        .user()
        .create(user("a@example.com", None))
        .exec()
        .await
        .unwrap();

    let error = db
        .user()
        .update(UserWhereUniqueInput::id(user.id))
        .exec()
        .await
        .unwrap_err();
    assert!(matches!(error, Error::InvalidQuery(_)), "{error:?}");

    let error = db
        .user()
        .find_unique(UserWhereUniqueInput::default())
        .exec()
        .await
        .unwrap_err();
    assert!(matches!(error, Error::InvalidQuery(_)), "{error:?}");
}

#[tokio::test]
async fn create_many_fills_defaults_for_omitted_optional_fields() {
    let db = database().await;
    let created = db
        .user()
        .create_many(vec![
            UserCreateInput {
                email: "first@example.com".into(),
                name: Some("First".into()),
                ..Default::default()
            },
            UserCreateInput {
                email: "second@example.com".into(),
                ..Default::default()
            },
        ])
        .exec()
        .await
        .expect("create_many");
    assert_eq!(created, 2);
    let second = db
        .user()
        .find_unique(UserWhereUniqueInput::email("second@example.com"))
        .exec()
        .await
        .unwrap()
        .expect("second");
    assert!(second.name.is_none());
}

#[tokio::test]
async fn create_many_splits_large_batches() {
    let db = database().await;
    let rows = (0..1200)
        .map(|index| UserCreateInput {
            email: format!("bulk{index}@example.com"),
            ..Default::default()
        })
        .collect();
    let created = db.user().create_many(rows).exec().await.expect("bulk");
    assert_eq!(created, 1200);
    assert_eq!(db.user().count().exec().await.unwrap(), 1200);

    let found = db
        .user()
        .find_many()
        .filter(user::id().in_(1..=1200))
        .exec()
        .await
        .expect("large in list");
    assert_eq!(found.len(), 1200);

    let found = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            id: Some(rusma::ScalarFilter {
                in_: Some((1..=1200).collect()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .exec()
        .await
        .expect("large typed in list");
    assert_eq!(found.len(), 1200);
}

#[tokio::test]
async fn empty_batches_and_zero_limits() {
    let db = database().await;
    assert_eq!(db.user().create_many(Vec::new()).exec().await.unwrap(), 0);
    assert_eq!(db.user().count().exec().await.unwrap(), 0);

    for index in 0..3 {
        db.user()
            .create(user(&format!("user{index}@example.com"), None))
            .exec()
            .await
            .unwrap();
    }
    let none = db.user().find_many().take(0).exec().await.unwrap();
    assert!(none.is_empty());
}

#[tokio::test]
async fn pagination_and_multiple_order_keys() {
    let db = database().await;
    for (email, name) in [
        ("c@example.com", "Same"),
        ("a@example.com", "Same"),
        ("b@example.com", "Alpha"),
    ] {
        db.user()
            .create(user(email, Some(name)))
            .exec()
            .await
            .unwrap();
    }

    let ordered = db
        .user()
        .find_many()
        .order_by(UserOrderByInput::name(rusma::SortOrder::Asc))
        .order_by(UserOrderByInput::email(rusma::SortOrder::Asc))
        .exec()
        .await
        .unwrap();
    let names = ordered
        .iter()
        .map(|user| user.name.as_deref().unwrap_or(""))
        .collect::<Vec<_>>();
    assert_eq!(names, vec!["Alpha", "Same", "Same"]);
    assert_eq!(ordered[1].email, "a@example.com");
    assert_eq!(ordered[2].email, "c@example.com");

    let page = db
        .user()
        .find_many()
        .order_by(UserOrderByInput::id(rusma::SortOrder::Asc))
        .skip(1)
        .take(1)
        .exec()
        .await
        .unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].email, "a@example.com");

    let offset_without_limit = db
        .user()
        .find_many()
        .order_by(UserOrderByInput::id(rusma::SortOrder::Asc))
        .skip(1)
        .exec()
        .await
        .unwrap();
    assert_eq!(offset_without_limit.len(), 2);
    assert_eq!(offset_without_limit[0].email, "a@example.com");
}

#[tokio::test]
async fn nullable_updates_distinguish_skip_from_set_null() {
    let db = database().await;
    let user = db
        .user()
        .create(user("nullable@example.com", Some("Name")))
        .exec()
        .await
        .unwrap();

    let unchanged = db
        .user()
        .update(UserWhereUniqueInput::id(user.id))
        .data(UserUpdateInput {
            email: Some("nullable+changed@example.com".into()),
            name: None,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(unchanged.name.as_deref(), Some("Name"));
    assert_eq!(unchanged.email, "nullable+changed@example.com");

    let cleared = db
        .user()
        .update(UserWhereUniqueInput::id(user.id))
        .data(UserUpdateInput {
            name: Some(None),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert!(cleared.name.is_none());

    let restored = db
        .user()
        .update(UserWhereUniqueInput::id(user.id))
        .data(UserUpdateInput {
            name: Some(Some("Restored".into())),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(restored.name.as_deref(), Some("Restored"));
}

#[tokio::test]
async fn database_defaults_are_applied() {
    let db = database().await;
    let user = db
        .user()
        .create(user("defaults@example.com", None))
        .exec()
        .await
        .unwrap();
    assert!(user.id > 0);
    assert!(user.created_at.timestamp() > 0);

    let post = db
        .post()
        .create(PostCreateInput {
            title: "Defaults".into(),
            author_id: user.id,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert!(!post.published);
    assert!(post.body.is_none());
}

#[test]
fn create_input_default_uses_documented_required_placeholders() {
    let user = UserCreateInput::default();
    assert_eq!(user.email, "");
    assert!(user.id.is_none());
    let post = PostCreateInput::default();
    assert_eq!(post.title, "");
    assert_eq!(post.author_id, 0);
    let block = SingleBlockIdCreateInput::default();
    assert_eq!(block.id, 0);
}

#[test]
fn generated_and_runtime_versions_match() {
    assert_eq!(
        rusma_e2e::generated::RUSMA_GENERATED_VERSION,
        rusma::RUSMA_VERSION
    );
}

#[tokio::test]
async fn foreign_key_and_unique_errors_are_typed() {
    let db = database().await;
    let error = db
        .post()
        .create(PostCreateInput {
            title: "Orphan".into(),
            author_id: 9999,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap_err();
    assert!(
        matches!(error, Error::ForeignKeyConstraint { .. }),
        "{error:?}"
    );

    db.user()
        .create(user("unique@example.com", None))
        .exec()
        .await
        .unwrap();
    let error = db
        .user()
        .create(user("unique@example.com", None))
        .exec()
        .await
        .unwrap_err();
    assert!(matches!(error, Error::UniqueConstraint { .. }), "{error:?}");
    assert!(
        std::error::Error::source(&error).is_some(),
        "constraint errors must keep the sqlx source"
    );
}

#[tokio::test]
async fn include_without_children_returns_empty_collections() {
    let db = database().await;
    db.user()
        .create(user("empty@example.com", None))
        .exec()
        .await
        .unwrap();
    let users = db
        .user()
        .find_many()
        .include(UserInclude::posts())
        .exec()
        .await
        .unwrap();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].posts.as_ref().map(Vec::len), Some(0));
}

#[tokio::test]
async fn single_key_include_chunks_large_parent_sets_on_sqlite() {
    const PARENTS: usize = 33_000;
    let db = database().await;
    let users: Vec<UserCreateInput> = (0..PARENTS)
        .map(|index| user(&format!("bulk{index}@example.com"), None))
        .collect();
    db.user().create_many(users).exec().await.unwrap();
    db.post()
        .create(PostCreateInput {
            title: "last".into(),
            author_id: PARENTS as i32,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();

    let users = db
        .user()
        .find_many()
        .include(UserInclude::posts())
        .exec()
        .await
        .expect("include must not exceed SQLite's bind-parameter limit");
    assert_eq!(users.len(), PARENTS);
    let linked = users
        .iter()
        .find(|user| user.id == PARENTS as i32)
        .expect("last user");
    let posts = linked.posts.as_ref().expect("posts included");
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].title, "last");
    assert_eq!(
        users
            .iter()
            .filter(|user| user.posts.as_ref().is_some_and(|posts| !posts.is_empty()))
            .count(),
        1
    );
}

#[tokio::test]
async fn raw_queries_return_none_and_affected_rows() {
    let db = database().await;
    db.user()
        .create(user("raw@example.com", None))
        .exec()
        .await
        .unwrap();

    let missing: Option<(i64, String)> = db
        .query_raw("SELECT \"id\", \"email\" FROM \"User\" WHERE \"id\" = ?")
        .bind(999_i64)
        .fetch_one()
        .await
        .unwrap();
    assert!(missing.is_none());

    let affected = db
        .query_raw("UPDATE \"User\" SET \"name\" = ? WHERE \"email\" = ?")
        .bind("Raw")
        .bind("raw@example.com")
        .execute()
        .await
        .unwrap();
    assert_eq!(affected, 1);
}

#[tokio::test]
async fn unsupported_url_errors_do_not_echo_credentials() {
    for url in [
        "mysql://alice:s3cr3t@localhost/db",
        "mysql://alice:s3cr3t@localhost/foo.db",
    ] {
        let error = rusma::Client::connect(url).await.unwrap_err();
        let text = error.to_string();
        assert!(!text.contains("s3cr3t"), "{text}");
        assert!(!text.contains("alice"), "{text}");
        assert!(text.contains("mysql"), "{text}");
    }
}

#[tokio::test]
async fn oversized_sqlite_in_lists_fail_with_invalid_query() {
    let db = database().await;
    let error = db
        .user()
        .find_many()
        .filter(user::id().in_(0..40_001))
        .exec()
        .await
        .unwrap_err();
    assert!(matches!(error, Error::InvalidQuery(_)), "{error:?}");
    let error = db
        .user()
        .find_many()
        .filter(user::id().not_in(0..40_001))
        .exec()
        .await
        .unwrap_err();
    assert!(matches!(error, Error::InvalidQuery(_)), "{error:?}");

    let rows = db
        .user()
        .find_many()
        .filter(user::id().in_(0..29_000))
        .exec()
        .await
        .expect("list below the SQLite limit");
    assert!(rows.is_empty());
}

#[tokio::test]
async fn sqlite_synchronous_option_reaches_the_connection() {
    let path = std::env::temp_dir().join(format!(
        "rusma-sync-{}-{}.db",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = std::fs::remove_file(&path);
    let file = path.to_string_lossy().replace('\\', "/");
    let options =
        rusma::ClientOptions::default().with_sqlite_synchronous(rusma::SqliteSynchronous::Normal);
    let db = Client::new_with_options(&format!("sqlite:{file}"), options)
        .await
        .expect("connect");
    let mode: (i64,) = db
        .query_raw("PRAGMA synchronous")
        .fetch_one()
        .await
        .unwrap()
        .expect("pragma");
    // 0 = OFF, 1 = NORMAL, 2 = FULL.
    assert_eq!(mode.0, 1);
    db.execute_raw("CREATE TABLE \"t\" (\"id\" INTEGER PRIMARY KEY)")
        .await
        .unwrap();

    drop(db);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
}

#[tokio::test]
async fn sqlite_connection_options_apply_to_every_pooled_connection() {
    let path = std::env::temp_dir().join(format!(
        "rusma-connection-options-{}-{}.db",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = std::fs::remove_file(&path);
    let file = path.to_string_lossy().replace('\\', "/");
    let options = rusma::ClientOptions::default()
        .with_max_connections(3)
        .with_sqlite_synchronous(rusma::SqliteSynchronous::Normal)
        .with_sqlite_busy_timeout(std::time::Duration::from_millis(1234));
    let db = Client::new_with_options(&format!("sqlite:{file}"), options)
        .await
        .expect("connect");

    let held = [
        db.connection().await.expect("held connection 1"),
        db.connection().await.expect("held connection 2"),
        db.connection().await.expect("held connection 3"),
    ];
    for connection in &held {
        let (foreign_keys,): (i64,) = connection
            .query_raw("PRAGMA foreign_keys")
            .fetch_one()
            .await
            .unwrap()
            .expect("foreign_keys");
        assert_eq!(foreign_keys, 1);
        let (synchronous,): (i64,) = connection
            .query_raw("PRAGMA synchronous")
            .fetch_one()
            .await
            .unwrap()
            .expect("synchronous");
        // 0 = OFF, 1 = NORMAL, 2 = FULL.
        assert_eq!(synchronous, 1);
        let (busy_timeout,): (i64,) = connection
            .query_raw("PRAGMA busy_timeout")
            .fetch_one()
            .await
            .unwrap()
            .expect("busy_timeout");
        assert_eq!(busy_timeout, 1234);
        let (journal_mode,): (String,) = connection
            .query_raw("PRAGMA journal_mode")
            .fetch_one()
            .await
            .unwrap()
            .expect("journal_mode");
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    }

    drop(held);
    db.close().await;
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
}

#[tokio::test]
async fn read_only_sqlite_opens_without_touching_the_journal_mode() {
    let path = std::env::temp_dir().join(format!(
        "rusma-read-only-{}-{}.db",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = std::fs::remove_file(&path);
    let file = path.to_string_lossy().replace('\\', "/");

    let writable = Client::new(&format!("sqlite:{file}"))
        .await
        .expect("writable connect");
    writable
        .execute_raw("CREATE TABLE \"t\" (\"name\" TEXT NOT NULL)")
        .await
        .unwrap();
    writable
        .execute_raw("INSERT INTO \"t\" (\"name\") VALUES ('kept')")
        .await
        .unwrap();

    let read_only = Client::new(&format!("sqlite:{file}?mode=ro"))
        .await
        .expect("read-only connect");
    let row: (String,) = read_only
        .query_raw("SELECT \"name\" FROM \"t\"")
        .fetch_one()
        .await
        .unwrap()
        .expect("row");
    assert_eq!(row.0, "kept");
    assert!(
        read_only
            .execute_raw("INSERT INTO \"t\" (\"name\") VALUES ('nope')")
            .await
            .is_err(),
        "a read-only connection must reject writes"
    );

    drop(read_only);
    drop(writable);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
}

#[tokio::test]
async fn transaction_reads_its_own_writes_and_rolls_back() {
    let db = database().await;
    let result: rusma::Result<()> = db
        .transaction(|tx| async move {
            tx.user()
                .create(user("tx@example.com", None))
                .exec()
                .await?;
            let inside = tx
                .user()
                .find_unique(UserWhereUniqueInput::email("tx@example.com"))
                .exec()
                .await?
                .expect("inside transaction");
            assert_eq!(inside.email, "tx@example.com");
            Err(Error::InvalidQuery("rollback".into()))
        })
        .await;
    assert!(result.is_err());
    assert_eq!(db.user().count().exec().await.unwrap(), 0);
}

#[tokio::test]
async fn concurrent_pool_queries_complete() {
    let db = database().await;
    for index in 0..5 {
        db.user()
            .create(user(&format!("pool{index}@example.com"), None))
            .exec()
            .await
            .unwrap();
    }

    let (users, posts, count) = tokio::join!(
        db.user().find_many().exec(),
        db.post().find_many().exec(),
        db.user().count().exec()
    );
    assert_eq!(users.unwrap().len(), 5);
    assert!(posts.unwrap().is_empty());
    assert_eq!(count.unwrap(), 5);
}
