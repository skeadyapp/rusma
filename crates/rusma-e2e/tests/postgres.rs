//! PostgreSQL integration tests. Run with:
//!
//! ```text
//! RUSMA_TEST_PG_URL=postgresql://postgres:postgres@localhost:5432/rusma cargo test -p rusma-e2e --test postgres
//! ```

use std::sync::OnceLock;

use rusma::{ListRelationFilter, SortOrder, StringFilter};
use rusma_e2e::generated_pg as pg;
use rusma_e2e::generated_pg::*;

static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

async fn exclusive() -> tokio::sync::MutexGuard<'static, ()> {
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

async fn connect() -> Option<Client> {
    let url = std::env::var("RUSMA_TEST_PG_URL").ok()?;
    Some(Client::new(&url).await.expect("connect postgres"))
}

async fn reset(db: &Client) {
    for statement in [
        "DROP TABLE IF EXISTS \"Post\"",
        "DROP TABLE IF EXISTS \"memberships\"",
        "DROP TABLE IF EXISTS \"User\"",
        "CREATE TABLE \"User\" (\"id\" SERIAL PRIMARY KEY, \"email\" TEXT NOT NULL UNIQUE, \"name\" TEXT, \"createdAt\" TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP)",
        "CREATE TABLE \"Post\" (\"id\" SERIAL PRIMARY KEY, \"title\" TEXT NOT NULL, \"body\" TEXT, \"published\" BOOLEAN NOT NULL DEFAULT false, \"authorId\" INTEGER NOT NULL REFERENCES \"User\"(\"id\") ON DELETE CASCADE)",
        "CREATE INDEX \"Post_authorId_idx\" ON \"Post\"(\"authorId\")",
        "CREATE TABLE \"memberships\" (\"id\" SERIAL PRIMARY KEY, \"user_id\" INTEGER NOT NULL, \"group_id\" INTEGER NOT NULL, \"role\" TEXT NOT NULL, UNIQUE (\"user_id\", \"group_id\"))",
        "DROP TABLE IF EXISTS \"UniqueThing\"",
        "CREATE TABLE \"UniqueThing\" (\"id\" SERIAL PRIMARY KEY, \"code\" TEXT NOT NULL UNIQUE, \"email\" TEXT UNIQUE, \"a\" INTEGER NOT NULL, \"b\" INTEGER NOT NULL, \"c\" TEXT NOT NULL, UNIQUE (\"a\", \"b\"), UNIQUE (\"a\", \"b\", \"c\"))",
    ] {
        db.execute_raw(statement).await.expect(statement);
    }
}

#[tokio::test]
async fn postgres_client_options_override_sslmode() {
    let Ok(url) = std::env::var("RUSMA_TEST_PG_URL") else {
        return;
    };
    let options = rusma::ClientOptions::default().with_pg_ssl_mode(Some(rusma::PgSslMode::Disable));
    let client = Client::new_with_options(&url, options)
        .await
        .expect("connect with sslmode override");
    let value: (i32,) = client
        .query_raw("SELECT 1")
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(value.0, 1);
}

#[tokio::test]
async fn postgres_crud_relations_transactions_and_injection() {
    let _guard = exclusive().await;
    let Some(db) = connect().await else {
        eprintln!("skipping: RUSMA_TEST_PG_URL is not set");
        return;
    };
    reset(&db).await;

    let alice = db
        .user()
        .create(UserCreateInput {
            email: "alice@example.com".into(),
            name: Some("Alice".into()),
            ..Default::default()
        })
        .exec()
        .await
        .expect("create user");
    let post = db
        .post()
        .create(PostCreateInput {
            title: "Hello".into(),
            body: Some("World".into()),
            author_id: alice.id,
            ..Default::default()
        })
        .exec()
        .await
        .expect("create post");
    assert!(!post.published);

    let users = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::contains("alice")),
            ..Default::default()
        })
        .include(UserInclude::posts())
        .order_by(UserOrderByInput::id(SortOrder::Asc))
        .exec()
        .await
        .expect("find users");
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].posts.as_ref().unwrap().len(), 1);

    let relation = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            posts: Some(ListRelationFilter {
                some: Some(Box::new(PostWhereInput {
                    published: Some(false.into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        })
        .exec()
        .await
        .expect("relation filter");
    assert_eq!(relation.len(), 1);

    let membership = db
        .membership()
        .create(MembershipCreateInput {
            user_id: 1,
            group_id: 2,
            role: "admin".into(),
            ..Default::default()
        })
        .exec()
        .await
        .expect("membership");
    assert_eq!(membership.group_id, 2);
    let found = db
        .membership()
        .find_unique(MembershipWhereUniqueInput::user_id_group_id(1, 2))
        .exec()
        .await
        .expect("find membership");
    assert!(found.is_some());

    let payload = "' OR 1=1 --";
    let injected = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::equals(payload)),
            ..Default::default()
        })
        .exec()
        .await
        .expect("injection query");
    assert!(injected.is_empty());
    assert_eq!(db.user().count().exec().await.unwrap(), 1);

    let result: rusma::Result<()> = db
        .transaction(|tx| async move {
            tx.user()
                .create(UserCreateInput {
                    email: "rollback@example.com".into(),
                    ..Default::default()
                })
                .exec()
                .await?;
            Err(rusma::Error::InvalidQuery("rollback".into()))
        })
        .await;
    assert!(result.is_err());
    assert_eq!(db.user().count().exec().await.unwrap(), 1);

    db.transaction(|tx| async move {
        tx.user()
            .create(UserCreateInput {
                email: "committed@example.com".into(),
                ..Default::default()
            })
            .exec()
            .await?;
        Ok(())
    })
    .await
    .expect("commit");
    assert_eq!(db.user().count().exec().await.unwrap(), 2);
}

#[tokio::test]
async fn postgres_select_omit_and_dedicated_connection() {
    let _guard = exclusive().await;
    let Some(db) = connect().await else {
        eprintln!("skipping: RUSMA_TEST_PG_URL is not set");
        return;
    };
    reset(&db).await;
    for index in 0..2 {
        db.user()
            .create(UserCreateInput {
                email: format!("select{index}@example.com"),
                name: Some(format!("User {index}")),
                ..Default::default()
            })
            .exec()
            .await
            .unwrap();
    }

    let held = db.connection().await.expect("held connection");
    let selected = rusma::query!(held.user.find_many {
        select: { id: true, email: true },
        orderBy: { id: asc },
    })
    .await
    .expect("select");
    assert_eq!(selected.len(), 2);
    assert_eq!(selected[1].email, "select1@example.com");

    let omitted = rusma::query!(held.user.find_unique {
        where: { id: 1 },
        omit: { createdAt: true },
    })
    .await
    .expect("omit")
    .expect("row");
    assert_eq!(omitted.name.as_deref(), Some("User 0"));
}

#[tokio::test]
async fn postgres_unique_constraints() {
    let _guard = exclusive().await;
    let Some(db) = connect().await else {
        eprintln!("skipping: RUSMA_TEST_PG_URL is not set");
        return;
    };
    reset(&db).await;

    let make = |code: &str, email: Option<&str>, a: i32, b: i32, c: &str| UniqueThingCreateInput {
        code: code.into(),
        email: email.map(str::to_string),
        a,
        b,
        c: c.into(),
        ..Default::default()
    };

    db.unique_thing()
        .create(make("one", None, 1, 1, "x"))
        .exec()
        .await
        .unwrap();
    let error = db
        .unique_thing()
        .create(make("one", None, 2, 2, "y"))
        .exec()
        .await
        .unwrap_err();
    assert!(
        matches!(error, rusma::Error::UniqueConstraint { .. }),
        "{error:?}"
    );

    let error = db
        .unique_thing()
        .create(make("two", None, 1, 1, "z"))
        .exec()
        .await
        .unwrap_err();
    assert!(
        matches!(error, rusma::Error::UniqueConstraint { .. }),
        "{error:?}"
    );

    for (index, code) in ["null-1", "null-2", "null-3"].iter().enumerate() {
        db.unique_thing()
            .create(make(code, None, 10, index as i32, "x"))
            .exec()
            .await
            .unwrap();
    }
    let error = db
        .unique_thing()
        .create_many(vec![
            make("batch-1", None, 20, 20, "x"),
            make("one", None, 21, 21, "x"),
        ])
        .exec()
        .await
        .unwrap_err();
    assert!(
        matches!(error, rusma::Error::UniqueConstraint { .. }),
        "{error:?}"
    );
    assert_eq!(db.unique_thing().count().exec().await.unwrap(), 4);

    let upserted = db
        .unique_thing()
        .upsert(
            UniqueThingWhereUniqueInput::a_b(1, 1),
            make("ignored", None, 1, 1, "ignored"),
            UniqueThingUpdateInput {
                c: Some("upserted".into()),
                ..Default::default()
            },
        )
        .exec()
        .await
        .unwrap();
    assert_eq!(upserted.c, "upserted");

    let found = db
        .unique_thing()
        .find_unique(UniqueThingWhereUniqueInput::a_b_c(1, 1, "upserted"))
        .exec()
        .await
        .unwrap()
        .expect("triple");
    assert_eq!(found.code, "one");
}

#[tokio::test]
async fn postgres_long_in_lists_bind_as_arrays() {
    let _guard = exclusive().await;
    let Some(db) = connect().await else {
        eprintln!("skipping: RUSMA_TEST_PG_URL is not set");
        return;
    };
    reset(&db).await;
    for index in 0..40 {
        db.user()
            .create(UserCreateInput {
                email: format!("bulk{index}@example.com"),
                ..Default::default()
            })
            .exec()
            .await
            .expect("create user");
    }
    let ids: Vec<i32> = (1..=40).collect();

    let found = db
        .user()
        .find_many()
        .filter(user::id().in_(ids.clone()))
        .exec()
        .await
        .expect("any list");
    assert_eq!(found.len(), 40);

    let excluded = db
        .user()
        .find_many()
        .filter(user::id().not_in(ids.clone()))
        .exec()
        .await
        .expect("not any list");
    assert!(excluded.is_empty());

    let typed = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            id: Some(rusma::ScalarFilter {
                in_: Some(ids.clone()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .exec()
        .await
        .expect("typed any list");
    assert_eq!(typed.len(), 40);

    let typed_not_in = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            id: Some(rusma::ScalarFilter {
                not_in: Some(ids),
                ..Default::default()
            }),
            ..Default::default()
        })
        .exec()
        .await
        .expect("typed not any list");
    assert!(typed_not_in.is_empty());
}

#[tokio::test]
async fn postgres_arrays_uuid_and_enum() {
    let _guard = exclusive().await;
    let Some(url) = std::env::var("RUSMA_TEST_PG_URL").ok() else {
        eprintln!("skipping: RUSMA_TEST_PG_URL is not set");
        return;
    };
    let db = pg::Client::new(&url).await.expect("connect postgres");
    db.execute_raw("DROP TABLE IF EXISTS \"Document\"")
        .await
        .unwrap();
    db.execute_raw(
        r#"CREATE TABLE "Document" (
            "id" UUID PRIMARY KEY,
            "title" TEXT NOT NULL,
            "tags" TEXT[] NOT NULL,
            "scores" INTEGER[] NOT NULL,
            "flags" BOOLEAN[] NOT NULL,
            "role" TEXT NOT NULL DEFAULT 'USER',
            "createdAt" TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
        )"#,
    )
    .await
    .unwrap();

    let document = db
        .document()
        .create(pg::DocumentCreateInput {
            title: "Rusma".into(),
            tags: vec!["rust".into(), "orm".into()],
            scores: vec![10, 20],
            flags: vec![true, false],
            ..Default::default()
        })
        .exec()
        .await
        .expect("create document");
    assert_eq!(document.tags, vec!["rust".to_string(), "orm".to_string()]);
    assert_eq!(document.scores, vec![10, 20]);
    assert_eq!(document.flags, vec![true, false]);
    assert_eq!(document.role, "USER");

    let found = db
        .document()
        .find_unique(pg::DocumentWhereUniqueInput::id(document.id))
        .exec()
        .await
        .expect("find document")
        .expect("document");
    assert_eq!(found.title, "Rusma");

    let exact = db
        .document()
        .find_many()
        .where_(pg::DocumentWhereInput {
            tags: Some(vec!["rust".to_string(), "orm".to_string()].into()),
            ..Default::default()
        })
        .exec()
        .await
        .expect("array filter");
    assert_eq!(exact.len(), 1);

    let updated = db
        .document()
        .update(pg::DocumentWhereUniqueInput::id(document.id))
        .data(pg::DocumentUpdateInput {
            tags: Some(vec!["database".into()]),
            ..Default::default()
        })
        .exec()
        .await
        .expect("update document");
    assert_eq!(updated.tags, vec!["database".to_string()]);
}

#[tokio::test]
async fn postgres_named_multi_relations_pair_the_right_columns() {
    let _guard = exclusive().await;
    let Some(db) = connect().await else {
        eprintln!("skipping: RUSMA_TEST_PG_URL is not set");
        return;
    };
    for statement in [
        "DROP TABLE IF EXISTS \"Book\"",
        "DROP TABLE IF EXISTS \"Author\"",
        "DROP TABLE IF EXISTS \"Employee\"",
        "CREATE TABLE \"Author\" (\"id\" SERIAL PRIMARY KEY, \"name\" TEXT NOT NULL)",
        "CREATE TABLE \"Book\" (\"id\" SERIAL PRIMARY KEY, \"title\" TEXT NOT NULL, \"authorId\" INTEGER NOT NULL REFERENCES \"Author\"(\"id\") ON DELETE CASCADE, \"editorId\" INTEGER NOT NULL REFERENCES \"Author\"(\"id\") ON DELETE CASCADE)",
        "CREATE TABLE \"Employee\" (\"id\" SERIAL PRIMARY KEY, \"name\" TEXT NOT NULL, \"managerId\" INTEGER REFERENCES \"Employee\"(\"id\"), \"mentorId\" INTEGER REFERENCES \"Employee\"(\"id\"))",
    ] {
        db.execute_raw(statement).await.expect(statement);
    }

    let alice = db
        .author()
        .create(AuthorCreateInput {
            name: "Alice".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let bob = db
        .author()
        .create(AuthorCreateInput {
            name: "Bob".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    db.book()
        .create(BookCreateInput {
            title: "Alice's book".into(),
            author_id: alice.id,
            editor_id: bob.id,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();

    let authors = db
        .author()
        .find_many()
        .include(AuthorInclude {
            authored: true,
            edited: true,
        })
        .exec()
        .await
        .unwrap();
    let alice_row = authors.iter().find(|author| author.id == alice.id).unwrap();
    let bob_row = authors.iter().find(|author| author.id == bob.id).unwrap();
    assert_eq!(alice_row.authored.as_ref().unwrap().len(), 1);
    assert!(alice_row.edited.as_ref().unwrap().is_empty());
    assert!(bob_row.authored.as_ref().unwrap().is_empty());
    assert_eq!(bob_row.edited.as_ref().unwrap().len(), 1);

    let some_edited = rusma::query!(db.author.find_many {
        where: { edited: { some: { title: "Alice's book" } } },
    })
    .await
    .unwrap();
    assert_eq!(some_edited.len(), 1);
    assert_eq!(some_edited[0].id, bob.id);
    let none_authored = rusma::query!(db.author.find_many {
        where: { authored: { none: { title: "Alice's book" } } },
    })
    .await
    .unwrap();
    assert_eq!(none_authored.len(), 1);
    assert_eq!(none_authored[0].id, bob.id);
    let every_edited = rusma::query!(db.author.find_many {
        where: { edited: { every: { title: "Other" } } },
    })
    .await
    .unwrap();
    assert_eq!(every_edited.len(), 1);
    assert_eq!(every_edited[0].id, alice.id);

    let root = db
        .employee()
        .create(EmployeeCreateInput {
            name: "Alice".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let middle = db
        .employee()
        .create(EmployeeCreateInput {
            name: "Bob".into(),
            manager_id: Some(root.id),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    db.employee()
        .create(EmployeeCreateInput {
            name: "Carol".into(),
            manager_id: Some(middle.id),
            mentor_id: Some(root.id),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let employees = db
        .employee()
        .find_many()
        .include(EmployeeInclude {
            reports: true,
            mentees: true,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let root_row = employees.iter().find(|row| row.id == root.id).unwrap();
    let middle_row = employees.iter().find(|row| row.id == middle.id).unwrap();
    assert_eq!(
        root_row
            .reports
            .as_ref()
            .unwrap()
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Bob"]
    );
    assert_eq!(
        root_row
            .mentees
            .as_ref()
            .unwrap()
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Carol"]
    );
    assert_eq!(
        middle_row
            .reports
            .as_ref()
            .unwrap()
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Carol"]
    );
    assert!(middle_row.mentees.as_ref().unwrap().is_empty());
    let some_mentees = rusma::query!(db.employee.find_many {
        where: { name: "Alice", mentees: { some: { name: "Carol" } } },
    })
    .await
    .unwrap();
    assert_eq!(some_mentees.len(), 1);
    assert_eq!(some_mentees[0].id, root.id);
    let none_reports = rusma::query!(db.employee.find_many {
        where: { name: "Alice", reports: { none: { name: "Carol" } } },
    })
    .await
    .unwrap();
    assert_eq!(none_reports.len(), 1);
    assert_eq!(none_reports[0].id, root.id);
    let every_reports = rusma::query!(db.employee.find_many {
        where: { name: "Bob", reports: { every: { name: "Carol" } } },
    })
    .await
    .unwrap();
    assert_eq!(every_reports.len(), 1);
    assert_eq!(every_reports[0].id, middle.id);
}

async fn prepare_events(db: &Client) {
    for statement in [
        "DROP TABLE IF EXISTS \"Event\"",
        "DROP TYPE IF EXISTS \"Status\" CASCADE",
        "DROP TYPE IF EXISTS \"moods\" CASCADE",
        "CREATE TYPE \"Status\" AS ENUM ('ACTIVE', 'archived')",
        "CREATE TYPE \"moods\" AS ENUM ('HAPPY', 'SAD')",
        "CREATE TABLE \"Event\" (\"id\" SERIAL PRIMARY KEY, \"title\" TEXT NOT NULL, \"status\" \"Status\" NOT NULL DEFAULT 'ACTIVE', \"previous\" \"Status\", \"mood\" \"moods\" NOT NULL DEFAULT 'HAPPY', \"day\" DATE NOT NULL, \"at\" TIME NOT NULL)",
    ] {
        db.execute_raw(statement).await.expect(statement);
    }
}

#[tokio::test]
async fn postgres_enums_dates_and_times() {
    let _guard = exclusive().await;
    let Some(db) = connect().await else {
        eprintln!("skipping: RUSMA_TEST_PG_URL is not set");
        return;
    };
    prepare_events(&db).await;

    let day = rusma::Date::from_ymd_opt(2026, 1, 2).unwrap();
    let at = rusma::Time::from_hms_opt(9, 30, 15).unwrap();
    let event = db
        .event()
        .create(EventCreateInput {
            title: "Launch".into(),
            day,
            at,
            ..Default::default()
        })
        .exec()
        .await
        .expect("create event");
    assert_eq!(event.status, Status::ACTIVE);
    assert_eq!(event.mood, Mood::HAPPY);
    assert_eq!(event.previous, None);
    assert_eq!(event.day, day);
    assert_eq!(event.at, at);

    // Enum columns read back through a `::text` cast, so the raw column keeps
    // the database label set by the type itself.
    let stored: (String, String, String) = db
        .query_raw("SELECT \"status\"::text, \"mood\"::text, \"day\"::text FROM \"Event\" WHERE \"id\" = $1")
        .bind(event.id)
        .fetch_one()
        .await
        .expect("raw read")
        .expect("row");
    assert_eq!(stored.0, "ACTIVE");
    assert_eq!(stored.1, "HAPPY");

    let archived = db
        .event()
        .create(EventCreateInput {
            title: "Retired".into(),
            status: Some(Status::ARCHIVED),
            previous: Some(Status::ACTIVE),
            mood: Some(Mood::SAD),
            day: rusma::Date::from_ymd_opt(2026, 2, 3).unwrap(),
            at: rusma::Time::from_hms_opt(23, 59, 59).unwrap(),
            ..Default::default()
        })
        .exec()
        .await
        .expect("create archived");
    assert_eq!(archived.status, Status::ARCHIVED);
    assert_eq!(archived.previous, Some(Status::ACTIVE));

    let filtered = db
        .event()
        .find_many()
        .where_(EventWhereInput {
            status: Some(rusma::ScalarFilter::equals(Status::ARCHIVED)),
            day: Some(rusma::ScalarFilter {
                gte: Some(rusma::Date::from_ymd_opt(2026, 1, 15).unwrap()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .order_by(EventOrderByInput::day(SortOrder::Desc))
        .exec()
        .await
        .expect("filter");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, archived.id);

    // More values than the array threshold: enums have no array parameter, so
    // the builder must fall back to a literal IN list with one cast per value.
    let many: Vec<EventCreateInput> = (0..40)
        .map(|index| EventCreateInput {
            title: format!("Event {index}"),
            status: Some(if index % 2 == 0 {
                Status::ACTIVE
            } else {
                Status::ARCHIVED
            }),
            day,
            at,
            ..Default::default()
        })
        .collect();
    let inserted = db.event().create_many(many).exec().await.expect("batch");
    assert_eq!(inserted, 40);
    let in_list = db
        .event()
        .find_many()
        .where_(EventWhereInput {
            status: Some(rusma::ScalarFilter {
                in_: Some(vec![Status::ACTIVE]),
                ..Default::default()
            }),
            title: Some(StringFilter::starts_with("Event ")),
            ..Default::default()
        })
        .exec()
        .await
        .expect("in filter");
    assert_eq!(in_list.len(), 20);

    let not_in_list = db
        .event()
        .find_many()
        .where_(EventWhereInput {
            status: Some(rusma::ScalarFilter {
                not_in: Some(vec![Status::ACTIVE]),
                ..Default::default()
            }),
            title: Some(StringFilter::starts_with("Event ")),
            ..Default::default()
        })
        .exec()
        .await
        .expect("not in filter");
    assert_eq!(not_in_list.len(), 20);

    let cleared = db
        .event()
        .update(EventWhereUniqueInput::id(archived.id))
        .data(EventUpdateInput {
            previous: Some(None),
            status: Some(Status::ACTIVE),
            ..Default::default()
        })
        .exec()
        .await
        .expect("update");
    assert_eq!(cleared.previous, None);
    assert_eq!(cleared.status, Status::ACTIVE);

    let counted = db
        .event()
        .count()
        .where_(EventWhereInput {
            mood: Some(rusma::ScalarFilter::equals(Mood::SAD)),
            ..Default::default()
        })
        .exec()
        .await
        .expect("count");
    assert_eq!(counted, 1);

    let by_column = db
        .event()
        .find_many()
        .filter(event::status().eq(Status::ARCHIVED))
        .exec()
        .await
        .expect("column filter");
    assert_eq!(by_column.len(), 20);
}
