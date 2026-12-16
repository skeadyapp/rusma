//! Drizzle-shaped column API tests.

use rusma::{and, not, or};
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
        CREATE TABLE "memberships" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "user_id" INTEGER NOT NULL,
            "group_id" INTEGER NOT NULL,
            "role" TEXT NOT NULL,
            UNIQUE ("user_id", "group_id")
        );
        CREATE TABLE "Node" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "name" TEXT NOT NULL,
            "parentId" INTEGER REFERENCES "Node"("id")
        );
        "#,
    )
    .await
    .expect("schema");
    db
}

async fn seed(db: &Client) {
    let alice = db
        .user()
        .create(UserCreateInput {
            email: "alice@example.com".into(),
            name: Some("Alice".into()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let bob = db
        .user()
        .create(UserCreateInput {
            email: "bob@example.com".into(),
            name: Some("Bob".into()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let carol = db
        .user()
        .create(UserCreateInput {
            email: "carol@example.com".into(),
            name: None,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    db.post()
        .create(PostCreateInput {
            title: "Published".into(),
            published: Some(true),
            author_id: alice.id,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    db.post()
        .create(PostCreateInput {
            title: "Draft".into(),
            published: Some(false),
            author_id: bob.id,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let _ = carol;
}

#[tokio::test]
async fn columns_filters_ordering_and_include() {
    let db = database().await;
    seed(&db).await;

    let users = db
        .user()
        .find_many()
        .filter(user::email().contains("@example.com"))
        .filter(user::posts().some(post::published().eq(true)))
        .order_by(user::created_at().desc())
        .take(10)
        .include(user::posts())
        .exec()
        .await
        .expect("filtered users");
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].email, "alice@example.com");
    assert_eq!(users[0].posts.as_ref().unwrap().len(), 1);
}

#[tokio::test]
async fn columns_logical_operators() {
    let db = database().await;
    seed(&db).await;

    let selected = db
        .user()
        .find_many()
        .filter(and([
            user::email().ends_with("@example.com"),
            or([user::name().eq("Alice"), user::name().eq("Bob")]),
        ]))
        .order_by(user::id().asc())
        .exec()
        .await
        .expect("and/or");
    assert_eq!(selected.len(), 2);

    let excluded = db
        .user()
        .find_many()
        .filter(not(user::name().eq("Alice")))
        .filter(user::name().is_not_null())
        .exec()
        .await
        .expect("not");
    assert_eq!(excluded.len(), 1);
    assert_eq!(excluded[0].name.as_deref(), Some("Bob"));

    let null = db
        .user()
        .find_many()
        .filter(user::name().is_null())
        .exec()
        .await
        .expect("null");
    assert_eq!(null.len(), 1);
    assert_eq!(null[0].email, "carol@example.com");
}

#[tokio::test]
async fn relation_every_and_none() {
    let db = database().await;
    seed(&db).await;

    let none = db
        .user()
        .find_many()
        .filter(user::posts().none(post::published().eq(true)))
        .order_by(user::id().asc())
        .exec()
        .await
        .expect("none");
    assert_eq!(none.len(), 2);
    assert!(none.iter().all(|user| user.email != "alice@example.com"));

    let every = db
        .user()
        .find_many()
        .filter(user::posts().every(post::published().eq(true)))
        .order_by(user::id().asc())
        .exec()
        .await
        .expect("every");
    assert_eq!(every.len(), 2);
    assert!(every.iter().all(|user| user.email != "bob@example.com"));
}

#[tokio::test]
async fn self_relation_filters_correlate_the_inner_row() {
    let db = database().await;
    let root = db
        .node()
        .create(NodeCreateInput {
            name: "root".into(),
            ..Default::default()
        })
        .exec()
        .await
        .expect("root");
    let child = db
        .node()
        .create(NodeCreateInput {
            name: "child".into(),
            parent_id: Some(root.id),
            ..Default::default()
        })
        .exec()
        .await
        .expect("child");
    db.node()
        .create(NodeCreateInput {
            name: "grandchild".into(),
            parent_id: Some(child.id),
            ..Default::default()
        })
        .exec()
        .await
        .expect("grandchild");

    let parents = db
        .node()
        .find_many()
        .filter(node::children().some(node::name().eq("child")))
        .exec()
        .await
        .expect("parents");
    assert_eq!(parents.len(), 1);
    assert_eq!(parents[0].id, root.id);

    let childless = db
        .node()
        .find_many()
        .filter(node::children().none(node::name().eq("child")))
        .order_by(node::id().asc())
        .exec()
        .await
        .expect("childless");
    assert_eq!(childless.len(), 2);
    assert_eq!(childless[0].id, child.id);

    // The inner `children` filter runs inside the outer aliased subquery, so
    // its correlation to the parent row must use the alias, not the table name.
    let nested = db
        .node()
        .find_many()
        .filter(node::children().some(node::children().some(node::name().eq("grandchild"))))
        .exec()
        .await
        .expect("nested relation filter");
    assert_eq!(nested.len(), 1);
    assert_eq!(nested[0].id, root.id);

    let nested_where = db
        .node()
        .find_many()
        .where_(NodeWhereInput {
            children: Some(rusma::ListRelationFilter {
                some: Some(Box::new(NodeWhereInput {
                    children: Some(rusma::ListRelationFilter {
                        some: Some(Box::new(NodeWhereInput {
                            name: Some(rusma::StringFilter::equals("grandchild")),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        })
        .exec()
        .await
        .expect("nested where relation filter");
    assert_eq!(nested_where.len(), 1);
    assert_eq!(nested_where[0].id, root.id);

    // Both directions on the same model run in one joined batch.
    let with_both = db
        .node()
        .find_many()
        .where_(NodeWhereInput {
            id: Some(root.id.into()),
            ..Default::default()
        })
        .include(NodeInclude {
            parent: true,
            children: true,
        })
        .exec()
        .await
        .expect("include both directions");
    assert_eq!(with_both.len(), 1);
    assert!(with_both[0].parent.is_none());
    let children = with_both[0].children.as_ref().expect("children included");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].id, child.id);

    let child_row = db
        .node()
        .find_many()
        .where_(NodeWhereInput {
            id: Some(child.id.into()),
            ..Default::default()
        })
        .include(NodeInclude {
            parent: true,
            children: true,
        })
        .exec()
        .await
        .expect("include parent and children");
    assert_eq!(child_row.len(), 1);
    assert_eq!(
        child_row[0].parent.as_ref().expect("parent included").id,
        root.id
    );
    assert_eq!(
        child_row[0]
            .children
            .as_ref()
            .expect("children included")
            .len(),
        1
    );
}

#[tokio::test]
async fn empty_or_matches_nothing() {
    let db = database().await;
    seed(&db).await;
    let none = db
        .user()
        .find_many()
        .filter(rusma::or([]))
        .exec()
        .await
        .expect("empty or");
    assert!(none.is_empty());
}

#[tokio::test]
async fn columns_count_update_and_delete() {
    let db = database().await;
    seed(&db).await;

    let count = db
        .user()
        .count()
        .filter(user::email().starts_with("b"))
        .exec()
        .await
        .expect("count");
    assert_eq!(count, 1);

    let updated = db
        .user()
        .update_many()
        .filter(user::name().is_null())
        .data(UserUpdateInput {
            name: Some(Some("Unknown".into())),
            ..Default::default()
        })
        .exec()
        .await
        .expect("update");
    assert_eq!(updated, 1);

    let deleted = db
        .user()
        .delete_many()
        .filter(user::email().eq("carol@example.com"))
        .exec()
        .await
        .expect("delete");
    assert_eq!(deleted, 1);
    assert_eq!(db.user().count().exec().await.unwrap(), 2);
}

#[tokio::test]
async fn columns_mapped_columns_and_in() {
    let db = database().await;
    db.membership()
        .create(MembershipCreateInput {
            user_id: 10,
            group_id: 20,
            role: "admin".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let found = db
        .membership()
        .find_many()
        .filter(membership::user_id().eq(10))
        .filter(membership::group_id().in_([20, 30]))
        .exec()
        .await
        .expect("mapped columns");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].role, "admin");
}
