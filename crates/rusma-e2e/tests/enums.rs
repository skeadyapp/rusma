//! Enum columns. SQLite stores them as `TEXT`, so the labels come back as
//! strings and are parsed into the generated enum.

use rusma::ScalarFilter;
use rusma_e2e::generated::*;

async fn database() -> Client {
    let db = Client::new("sqlite::memory:").await.expect("connect");
    db.execute_raw(
        r#"
        CREATE TABLE "Ticket" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "level" TEXT NOT NULL DEFAULT 'LOW',
            "prev" TEXT
        );
        "#,
    )
    .await
    .expect("schema");
    db
}

#[tokio::test]
async fn enum_columns_round_trip_as_mapped_text() {
    let db = database().await;
    let low = db
        .ticket()
        .create(TicketCreateInput {
            level: Some(Level::LOW),
            ..Default::default()
        })
        .exec()
        .await
        .expect("create");
    assert_eq!(low.level, Level::LOW);
    assert_eq!(low.prev, None);

    // A row inserted with the column default reads back through the enum.
    db.execute_raw(r#"INSERT INTO "Ticket" DEFAULT VALUES"#)
        .await
        .expect("default row");
    let defaulted = db
        .ticket()
        .find_many()
        .order_by(TicketOrderByInput::id(rusma::SortOrder::Desc))
        .exec()
        .await
        .expect("read default");
    assert_eq!(defaulted[0].level, Level::LOW);
    db.ticket()
        .delete(TicketWhereUniqueInput::id(defaulted[0].id))
        .exec()
        .await
        .expect("cleanup");

    let high = db
        .ticket()
        .create(TicketCreateInput {
            level: Some(Level::HIGH),
            prev: Some(Level::LOW),
            ..Default::default()
        })
        .exec()
        .await
        .expect("create");
    assert_eq!(high.level, Level::HIGH);
    assert_eq!(high.prev, Some(Level::LOW));

    // `@map` decides what lands in the column, not the Prisma variant name.
    let stored: (String,) = db
        .query_raw("SELECT \"level\" FROM \"Ticket\" WHERE \"id\" = $1")
        .bind(high.id)
        .fetch_one()
        .await
        .expect("raw read")
        .expect("row");
    assert_eq!(stored.0, "high");

    let filtered = db
        .ticket()
        .find_many()
        .where_(TicketWhereInput {
            level: Some(ScalarFilter::equals(Level::HIGH)),
            ..Default::default()
        })
        .exec()
        .await
        .expect("filter");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, high.id);

    let listed = db
        .ticket()
        .find_many()
        .where_(TicketWhereInput {
            level: Some(ScalarFilter {
                in_: Some(vec![Level::HIGH]),
                ..Default::default()
            }),
            ..Default::default()
        })
        .exec()
        .await
        .expect("in filter");
    assert_eq!(listed.len(), 1);

    let by_column = db
        .ticket()
        .find_many()
        .filter(ticket::level().eq(Level::LOW))
        .exec()
        .await
        .expect("column filter");
    assert_eq!(by_column.len(), 1);
    assert_eq!(by_column[0].id, low.id);

    let ordered = db
        .ticket()
        .find_many()
        .order_by(TicketOrderByInput::prev(rusma::SortOrder::Asc))
        .exec()
        .await
        .expect("order");
    assert_eq!(ordered.len(), 2);

    let updated = db
        .ticket()
        .update(TicketWhereUniqueInput::id(high.id))
        .data(TicketUpdateInput {
            prev: Some(None),
            ..Default::default()
        })
        .exec()
        .await
        .expect("clear optional enum");
    assert_eq!(updated.prev, None);

    let counted = db
        .ticket()
        .count()
        .where_(TicketWhereInput {
            level: Some(ScalarFilter::equals(Level::HIGH)),
            ..Default::default()
        })
        .exec()
        .await
        .expect("count");
    assert_eq!(counted, 1);
}

#[tokio::test]
async fn invalid_enum_label_is_a_read_error() {
    let db = database().await;
    db.execute_raw(r#"INSERT INTO "Ticket" ("level") VALUES ('bogus')"#)
        .await
        .expect("raw insert");

    let error = db
        .ticket()
        .find_many()
        .exec()
        .await
        .expect_err("invalid label must fail the read");
    assert!(
        error.to_string().contains("invalid Level value: bogus"),
        "{error}"
    );
}

#[tokio::test]
async fn macro_selects_and_filters_enum_values() {
    let db = database().await;
    db.ticket()
        .create(TicketCreateInput {
            level: Some(Level::HIGH),
            ..Default::default()
        })
        .exec()
        .await
        .expect("create");

    let found = rusma::query!(db.ticket.find_many {
        where: { level: Level::HIGH },
        orderBy: { id: asc },
    })
    .await
    .expect("macro query");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].level, Level::HIGH);

    let by_label = rusma::query!(db.ticket.find_many {
        where: { level: "high" },
    })
    .await
    .expect("mapped label");
    assert_eq!(by_label.len(), 1);

    let selected = rusma::query!(db.ticket.find_many {
        select: { id: true, level: true },
    })
    .await
    .expect("projection");
    assert_eq!(selected[0].level, Level::HIGH);
}
