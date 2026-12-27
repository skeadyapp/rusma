//! Scalar type round trips and client-side defaults on SQLite.

use rusma::{Date, Decimal, Error, Json, Time, Uuid};
use rusma_e2e::generated::*;
use serde_json::json;

async fn database() -> Client {
    let db = Client::new("sqlite::memory:").await.expect("connect");
    db.execute_raw(
        r#"
        CREATE TABLE "Scalar" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "big" INTEGER NOT NULL,
            "float" REAL NOT NULL,
            "decimal" TEXT NOT NULL,
            "flag" BOOLEAN NOT NULL,
            "text" TEXT NOT NULL,
            "bytes" BLOB NOT NULL,
            "json" TEXT NOT NULL,
            "uid" TEXT NOT NULL,
            "createdAt" DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            "maybe" TEXT,
            "maybeJson" TEXT,
            "maybeUid" TEXT
        );
        CREATE TABLE "GeneratedId" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "uuidv4" TEXT NOT NULL UNIQUE,
            "uuidv7" TEXT NOT NULL UNIQUE,
            "cuid1" TEXT NOT NULL UNIQUE,
            "cuid2" TEXT NOT NULL UNIQUE,
            "nano" TEXT NOT NULL UNIQUE,
            "nano12" TEXT NOT NULL UNIQUE
        );
        "#,
    )
    .await
    .expect("schema");
    db
}

fn sample(uid: Uuid) -> ScalarCreateInput {
    ScalarCreateInput {
        big: 9_007_199_254_740_993,
        float: 1.25,
        decimal: Decimal::new(123_456, 3),
        flag: true,
        text: "hello".into(),
        bytes: vec![0, 1, 254, 255],
        json: json!({"name": "rusma", "nested": [1, true, null]}),
        uid,
        ..Default::default()
    }
}

#[tokio::test]
async fn scalar_columns_round_trip_and_filter() {
    let db = database().await;
    let uid = Uuid::parse_str("00000000-0000-4000-8000-000000000042").unwrap();
    let created = db
        .scalar()
        .create(sample(uid))
        .exec()
        .await
        .expect("create scalar row");
    assert_eq!(created.id, 1);
    assert_eq!(created.big, 9_007_199_254_740_993);
    assert_eq!(created.float, 1.25);
    assert_eq!(created.decimal, Decimal::new(123_456, 3));
    assert!(created.flag);
    assert_eq!(created.text, "hello");
    assert_eq!(created.bytes, vec![0, 1, 254, 255]);
    assert_eq!(
        created.json,
        json!({"name": "rusma", "nested": [1, true, null]})
    );
    assert_eq!(created.uid, uid);
    assert!(created.created_at.timestamp() > 0);
    assert!(created.maybe.is_none());
    assert!(created.maybe_json.is_none());
    assert!(created.maybe_uid.is_none());

    let by_unique_types = db
        .scalar()
        .find_many()
        .filter(scalar::big().eq(9_007_199_254_740_993_i64))
        .filter(scalar::decimal().eq(Decimal::new(123_456, 3)))
        .filter(scalar::float().eq(1.25_f64))
        .filter(scalar::bytes().eq(vec![0_u8, 1, 254, 255]))
        .filter(scalar::uid().eq(uid))
        .filter(scalar::flag().eq(true))
        .exec()
        .await
        .expect("filter scalars");
    assert_eq!(by_unique_types.len(), 1);
    assert_eq!(by_unique_types[0].id, created.id);

    let by_text = db
        .scalar()
        .find_first()
        .filter(scalar::text().contains("ell"))
        .exec()
        .await
        .expect("find scalar");
    assert_eq!(by_text.expect("row").uid, uid);

    assert_eq!(db.scalar().count().exec().await.unwrap(), 1);
}

#[tokio::test]
async fn nullable_scalars_distinguish_skip_and_null() {
    let db = database().await;
    let uid = Uuid::parse_str("00000000-0000-4000-8000-000000000043").unwrap();
    let nullable_uid = Uuid::parse_str("00000000-0000-4000-8000-000000000044").unwrap();
    let row = db.scalar().create(sample(uid)).exec().await.unwrap();

    let updated = db
        .scalar()
        .update(ScalarWhereUniqueInput::id(row.id))
        .data(ScalarUpdateInput {
            maybe: Some(Some("set".into())),
            maybe_json: Some(Some(json!({"ok": true}))),
            maybe_uid: Some(Some(nullable_uid)),
            ..Default::default()
        })
        .exec()
        .await
        .expect("set nullable scalars");
    assert_eq!(updated.maybe.as_deref(), Some("set"));
    assert_eq!(updated.maybe_json, Some(json!({"ok": true})));
    assert_eq!(updated.maybe_uid, Some(nullable_uid));

    let cleared = db
        .scalar()
        .update(ScalarWhereUniqueInput::id(row.id))
        .data(ScalarUpdateInput {
            maybe: Some(None),
            maybe_json: Some(None),
            maybe_uid: Some(None),
            ..Default::default()
        })
        .exec()
        .await
        .expect("clear nullable scalars");
    assert!(cleared.maybe.is_none());
    assert!(cleared.maybe_json.is_none());
    assert!(cleared.maybe_uid.is_none());

    let null_rows = db
        .scalar()
        .find_many()
        .filter(scalar::maybe().is_null())
        .filter(scalar::maybe_json().is_null())
        .filter(scalar::maybe_uid().is_null())
        .exec()
        .await
        .unwrap();
    assert_eq!(null_rows.len(), 1);
}

#[tokio::test]
async fn client_id_defaults_are_generated_per_row() {
    let db = database().await;
    let first = db
        .generated_id()
        .create(GeneratedIdCreateInput::default())
        .exec()
        .await
        .expect("first defaults");
    let second = db
        .generated_id()
        .create(GeneratedIdCreateInput::default())
        .exec()
        .await
        .expect("second defaults");

    let uuid4: Uuid = first.uuidv4.parse().expect("uuid v4");
    let uuid7: Uuid = first.uuidv7.parse().expect("uuid v7");
    assert_eq!(uuid4.get_version_num(), 4);
    assert_eq!(uuid7.get_version_num(), 7);
    assert_eq!(first.cuid1.len(), 25);
    assert!(first.cuid1.starts_with('c'));
    assert_eq!(first.cuid2.len(), 24);
    assert!(first.cuid2.starts_with(|ch: char| ch.is_ascii_alphabetic()));
    assert_eq!(first.nano.len(), 21);
    assert_eq!(first.nano12.len(), 12);

    for (left, right) in [
        (&first.uuidv4, &second.uuidv4),
        (&first.uuidv7, &second.uuidv7),
        (&first.cuid1, &second.cuid1),
        (&first.cuid2, &second.cuid2),
        (&first.nano, &second.nano),
        (&first.nano12, &second.nano12),
    ] {
        assert_ne!(left, right);
    }
}

#[tokio::test]
async fn not_null_and_invalid_scalar_reads_are_typed_errors() {
    let db = database().await;
    let error = db
        .execute_raw("INSERT INTO \"Scalar\" (\"big\") VALUES (1)")
        .await
        .unwrap_err();
    assert!(
        matches!(error, Error::NotNullConstraint { .. }),
        "{error:?}"
    );

    db.execute_raw(
        "INSERT INTO \"Scalar\" (\"big\", \"float\", \"decimal\", \"flag\", \"text\", \"bytes\", \"json\", \"uid\") \
         VALUES (1, 1.0, 'not-a-decimal', 1, 'x', X'00', '{}', '00000000-0000-4000-8000-000000000045')",
    )
    .await
    .unwrap();
    let error = db.scalar().find_many().exec().await.unwrap_err();
    assert!(matches!(error, Error::InvalidQuery(_)), "{error:?}");
}

// Keep the re-exported date/time types covered even though SQLite schemas reject them.
#[test]
fn date_and_time_types_are_re_exported() {
    assert_eq!(
        Date::from_ymd_opt(2026, 1, 2).unwrap().to_string(),
        "2026-01-02"
    );
    assert_eq!(Time::from_hms_opt(3, 4, 5).unwrap().to_string(), "03:04:05");
    let _: Json = Json::Null;
}
