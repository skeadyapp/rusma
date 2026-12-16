//! Unique constraint coverage: single, composite, nullable, upsert, atomicity,
//! transactions, error mapping, and injection through unique inputs.

use rusma_e2e::generated::*;

async fn database() -> Client {
    let db = Client::new("sqlite::memory:").await.expect("connect");
    db.execute_raw(
        r#"
        CREATE TABLE "UniqueThing" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "code" TEXT NOT NULL UNIQUE,
            "email" TEXT UNIQUE,
            "a" INTEGER NOT NULL,
            "b" INTEGER NOT NULL,
            "c" TEXT NOT NULL,
            UNIQUE ("a", "b"),
            UNIQUE ("a", "b", "c")
        );
        CREATE TABLE "SingleUnique" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "code" TEXT NOT NULL UNIQUE
        );
        CREATE TABLE "NamedUnique" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "code" TEXT NOT NULL UNIQUE
        );
        CREATE TABLE "SingleBlockId" (
            "id" INTEGER PRIMARY KEY
        );
        "#,
    )
    .await
    .expect("schema");
    db
}

fn input(code: &str, email: Option<&str>, a: i32, b: i32, c: &str) -> UniqueThingCreateInput {
    UniqueThingCreateInput {
        code: code.into(),
        email: email.map(str::to_string),
        a,
        b,
        c: c.into(),
        ..Default::default()
    }
}

fn assert_unique(error: rusma::Error) {
    assert!(
        matches!(error, rusma::Error::UniqueConstraint { .. }),
        "expected UniqueConstraint, got {error:?}"
    );
}

#[tokio::test]
async fn single_field_block_unique_and_id_work_in_where_unique_inputs() {
    let db = database().await;
    let single = db
        .single_unique()
        .create(SingleUniqueCreateInput {
            code: "single".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let found = db
        .single_unique()
        .find_unique(SingleUniqueWhereUniqueInput::code("single"))
        .exec()
        .await
        .unwrap()
        .expect("single @@unique row");
    assert_eq!(found.id, single.id);
    let upserted = db
        .single_unique()
        .upsert(
            SingleUniqueWhereUniqueInput::code("single"),
            SingleUniqueCreateInput {
                code: "single".into(),
                ..Default::default()
            },
            SingleUniqueUpdateInput {
                code: Some("single".into()),
                ..Default::default()
            },
        )
        .exec()
        .await
        .unwrap();
    assert_eq!(upserted.code, "single");

    db.named_unique()
        .create(NamedUniqueCreateInput {
            code: "named".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let found = db
        .named_unique()
        .find_unique(NamedUniqueWhereUniqueInput::by_code("named"))
        .exec()
        .await
        .unwrap()
        .expect("named @@unique row");
    assert_eq!(found.code, "named");
    let upserted = db
        .named_unique()
        .upsert(
            NamedUniqueWhereUniqueInput::by_code("named"),
            NamedUniqueCreateInput {
                code: "named".into(),
                ..Default::default()
            },
            NamedUniqueUpdateInput {
                code: Some("named".into()),
                ..Default::default()
            },
        )
        .exec()
        .await
        .unwrap();
    assert_eq!(upserted.code, "named");

    db.single_block_id()
        .create(SingleBlockIdCreateInput { id: 7 })
        .exec()
        .await
        .unwrap();
    let found = db
        .single_block_id()
        .find_unique(SingleBlockIdWhereUniqueInput::id(7))
        .exec()
        .await
        .unwrap()
        .expect("@@id([id]) row");
    assert_eq!(found.id, 7);
    let upserted = db
        .single_block_id()
        .upsert(
            SingleBlockIdWhereUniqueInput::id(7),
            SingleBlockIdCreateInput { id: 7 },
            SingleBlockIdUpdateInput { id: Some(7) },
        )
        .exec()
        .await
        .unwrap();
    assert_eq!(upserted.id, 7);
}

#[tokio::test]
async fn single_unique_rejects_duplicates_and_reports_the_variant() {
    let db = database().await;
    db.unique_thing()
        .create(input("code-a", Some("a@example.com"), 1, 1, "x"))
        .exec()
        .await
        .unwrap();

    let error = db
        .unique_thing()
        .create(input("code-a", Some("other@example.com"), 2, 2, "y"))
        .exec()
        .await
        .unwrap_err();
    assert_unique(error);

    let error = db
        .unique_thing()
        .create(input("code-b", Some("a@example.com"), 3, 3, "z"))
        .exec()
        .await
        .unwrap_err();
    assert_unique(error);

    assert_eq!(db.unique_thing().count().exec().await.unwrap(), 1);
}

#[tokio::test]
async fn nullable_unique_allows_many_nulls_but_not_duplicate_values() {
    let db = database().await;
    for (index, code) in ["n1", "n2", "n3"].iter().enumerate() {
        db.unique_thing()
            .create(input(code, None, index as i32, 0, "x"))
            .exec()
            .await
            .unwrap();
    }
    assert_eq!(db.unique_thing().count().exec().await.unwrap(), 3);

    db.unique_thing()
        .create(input("n4", Some("dup@example.com"), 10, 0, "x"))
        .exec()
        .await
        .unwrap();
    let error = db
        .unique_thing()
        .create(input("n5", Some("dup@example.com"), 11, 0, "x"))
        .exec()
        .await
        .unwrap_err();
    assert_unique(error);
}

#[tokio::test]
async fn composite_unique_and_lookup_inputs() {
    let db = database().await;
    db.unique_thing()
        .create(input("one", None, 1, 10, "first"))
        .exec()
        .await
        .unwrap();
    db.unique_thing()
        .create(input("two", None, 1, 20, "second"))
        .exec()
        .await
        .unwrap();
    db.unique_thing()
        .create(input("three", None, 2, 10, "third"))
        .exec()
        .await
        .unwrap();

    let error = db
        .unique_thing()
        .create(input("four", None, 1, 10, "fourth"))
        .exec()
        .await
        .unwrap_err();
    assert_unique(error);
    assert_eq!(db.unique_thing().count().exec().await.unwrap(), 3);

    let by_pair = db
        .unique_thing()
        .find_unique(UniqueThingWhereUniqueInput::a_b(1, 10))
        .exec()
        .await
        .unwrap()
        .expect("pair");
    assert_eq!(by_pair.code, "one");

    let by_triple = db
        .unique_thing()
        .find_unique(UniqueThingWhereUniqueInput::a_b_c(1, 20, "second"))
        .exec()
        .await
        .unwrap()
        .expect("triple");
    assert_eq!(by_triple.code, "two");

    let by_code = db
        .unique_thing()
        .find_unique(UniqueThingWhereUniqueInput::code("three"))
        .exec()
        .await
        .unwrap()
        .expect("code");
    assert_eq!(by_code.a, 2);
}

#[tokio::test]
async fn upsert_uses_single_and_composite_conflict_targets() {
    let db = database().await;
    let created = db
        .unique_thing()
        .upsert(
            UniqueThingWhereUniqueInput::code("upsert"),
            input("upsert", None, 1, 1, "created"),
            UniqueThingUpdateInput {
                c: Some("updated".into()),
                ..Default::default()
            },
        )
        .exec()
        .await
        .unwrap();
    assert_eq!(created.c, "created");

    let updated = db
        .unique_thing()
        .upsert(
            UniqueThingWhereUniqueInput::a_b(1, 1),
            input("ignored", None, 1, 1, "ignored"),
            UniqueThingUpdateInput {
                c: Some("pair-updated".into()),
                ..Default::default()
            },
        )
        .exec()
        .await
        .unwrap();
    assert_eq!(updated.c, "pair-updated");
    assert_eq!(db.unique_thing().count().exec().await.unwrap(), 1);
}

#[tokio::test]
async fn update_to_duplicate_fails_and_same_value_succeeds() {
    let db = database().await;
    db.unique_thing()
        .create(input("a", None, 1, 1, "x"))
        .exec()
        .await
        .unwrap();
    db.unique_thing()
        .create(input("b", None, 2, 2, "y"))
        .exec()
        .await
        .unwrap();

    let error = db
        .unique_thing()
        .update(UniqueThingWhereUniqueInput::code("a"))
        .data(UniqueThingUpdateInput {
            code: Some("b".into()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap_err();
    assert_unique(error);

    let same = db
        .unique_thing()
        .update(UniqueThingWhereUniqueInput::code("a"))
        .data(UniqueThingUpdateInput {
            code: Some("a".into()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(same.code, "a");

    let a = db
        .unique_thing()
        .find_unique(UniqueThingWhereUniqueInput::code("a"))
        .exec()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(a.code, "a");
}

#[tokio::test]
async fn update_many_unique_violation_rolls_back_the_statement() {
    let db = database().await;
    db.unique_thing()
        .create(input("a", None, 1, 1, "x"))
        .exec()
        .await
        .unwrap();
    db.unique_thing()
        .create(input("b", None, 2, 2, "y"))
        .exec()
        .await
        .unwrap();

    let error = db
        .unique_thing()
        .update_many()
        .data(UniqueThingUpdateInput {
            code: Some("same".into()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap_err();
    assert_unique(error);

    let codes = db
        .unique_thing()
        .find_many()
        .order_by(UniqueThingOrderByInput::id(rusma::SortOrder::Asc))
        .exec()
        .await
        .unwrap()
        .into_iter()
        .map(|thing| thing.code)
        .collect::<Vec<_>>();
    assert_eq!(codes, vec!["a", "b"]);
}

#[tokio::test]
async fn rejects_multiple_unique_criteria() {
    let db = database().await;
    let thing = db
        .unique_thing()
        .create(input("code", Some("e@example.com"), 1, 2, "c"))
        .exec()
        .await
        .unwrap();

    let error = db
        .unique_thing()
        .update(UniqueThingWhereUniqueInput {
            id: Some(thing.id),
            code: Some("code".into()),
            ..Default::default()
        })
        .data(UniqueThingUpdateInput {
            c: Some("next".into()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap_err();
    assert!(matches!(error, rusma::Error::InvalidQuery(_)), "{error:?}");

    let error = db
        .unique_thing()
        .upsert(
            UniqueThingWhereUniqueInput {
                code: Some("code".into()),
                email: Some("e@example.com".into()),
                ..Default::default()
            },
            input("code", Some("e@example.com"), 1, 2, "c"),
            UniqueThingUpdateInput {
                c: Some("next".into()),
                ..Default::default()
            },
        )
        .exec()
        .await
        .unwrap_err();
    assert!(matches!(error, rusma::Error::InvalidQuery(_)), "{error:?}");
}

#[tokio::test]
async fn create_many_is_atomic_on_unique_conflict() {
    let db = database().await;
    db.unique_thing()
        .create(input("existing", None, 1, 1, "x"))
        .exec()
        .await
        .unwrap();

    let error = db
        .unique_thing()
        .create_many(vec![
            input("new-1", None, 2, 2, "x"),
            input("existing", None, 3, 3, "x"),
            input("new-2", None, 4, 4, "x"),
        ])
        .exec()
        .await
        .unwrap_err();
    assert_unique(error);
    assert_eq!(db.unique_thing().count().exec().await.unwrap(), 1);
}

#[tokio::test]
async fn create_many_is_atomic_across_chunks() {
    let db = database().await;
    let mut rows: Vec<UniqueThingCreateInput> = (0..1_000)
        .map(|index| input(&format!("chunk{index}"), None, index, 0, "x"))
        .collect();
    // Land the duplicate in the second INSERT, past the 1,000-row chunk.
    rows.push(input("chunk0", None, 2_000, 0, "x"));

    let error = db
        .unique_thing()
        .create_many(rows)
        .exec()
        .await
        .unwrap_err();
    assert_unique(error);
    assert_eq!(db.unique_thing().count().exec().await.unwrap(), 0);
}

#[tokio::test]
async fn transaction_rolls_back_after_unique_conflict() {
    let db = database().await;
    db.unique_thing()
        .create(input("committed", None, 1, 1, "x"))
        .exec()
        .await
        .unwrap();

    let result: rusma::Result<()> = db
        .transaction(|tx| async move {
            tx.unique_thing()
                .create(input("committed", None, 2, 2, "y"))
                .exec()
                .await?;
            Ok(())
        })
        .await;
    assert!(result.is_err());
    assert_eq!(db.unique_thing().count().exec().await.unwrap(), 1);
}

#[tokio::test]
async fn unique_inputs_are_parameterized_and_delete_by_composite() {
    let db = database().await;
    let payload = "x' OR 1=1 --";
    db.unique_thing()
        .create(input(payload, None, 1, 1, "x"))
        .exec()
        .await
        .unwrap();

    let found = db
        .unique_thing()
        .find_unique(UniqueThingWhereUniqueInput::code(payload))
        .exec()
        .await
        .unwrap()
        .expect("exact match");
    assert_eq!(found.code, payload);

    let missing = db
        .unique_thing()
        .find_unique(UniqueThingWhereUniqueInput::code("' OR 1=1 --"))
        .exec()
        .await
        .unwrap();
    assert!(missing.is_none());

    let error = db
        .unique_thing()
        .create(input(payload, None, 2, 2, "y"))
        .exec()
        .await
        .unwrap_err();
    assert_unique(error);
    assert_eq!(db.unique_thing().count().exec().await.unwrap(), 1);

    db.unique_thing()
        .delete(UniqueThingWhereUniqueInput::a_b(1, 1))
        .exec()
        .await
        .expect("delete by composite");
    assert_eq!(db.unique_thing().count().exec().await.unwrap(), 0);
}
