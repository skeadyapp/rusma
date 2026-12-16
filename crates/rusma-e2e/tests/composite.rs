//! Composite foreign keys must join on every column, not just the first.

use rusma::ListRelationFilter;
use rusma_e2e::generated::*;

async fn database() -> Client {
    let db = Client::new("sqlite::memory:").await.expect("connect");
    db.execute_raw(
        r#"
        CREATE TABLE "TenantUser" (
            "tenantId" TEXT NOT NULL,
            "id" INTEGER NOT NULL,
            "name" TEXT NOT NULL,
            PRIMARY KEY ("tenantId", "id")
        );
        CREATE TABLE "Role" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "tenantId" TEXT NOT NULL,
            "userId" INTEGER NOT NULL,
            "name" TEXT NOT NULL,
            FOREIGN KEY ("tenantId", "userId") REFERENCES "TenantUser"("tenantId", "id")
        );
        CREATE TABLE "CompositeParent" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "a" INTEGER,
            "b" TEXT,
            UNIQUE ("a", "b")
        );
        CREATE TABLE "CompositeChild" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "pa" INTEGER,
            "pb" TEXT,
            FOREIGN KEY ("pa", "pb") REFERENCES "CompositeParent"("a", "b")
        );
        "#,
    )
    .await
    .expect("schema");
    db
}

async fn seed(db: &Client) {
    for (tenant, name) in [("A", "Alice"), ("B", "Bob")] {
        db.tenant_user()
            .create(TenantUserCreateInput {
                tenant_id: tenant.into(),
                id: 1,
                name: name.into(),
            })
            .exec()
            .await
            .expect("tenant user");
    }
    for (tenant, role) in [("A", "admin"), ("B", "member")] {
        db.role()
            .create(RoleCreateInput {
                tenant_id: tenant.into(),
                user_id: 1,
                name: role.into(),
                ..Default::default()
            })
            .exec()
            .await
            .expect("role");
    }
}

#[tokio::test]
async fn composite_key_relation_filter_matches_all_columns() {
    let db = database().await;
    seed(&db).await;

    let admins = db
        .tenant_user()
        .find_many()
        .filter(tenant_user::roles().some(role::name().eq("admin")))
        .exec()
        .await
        .expect("some");
    assert_eq!(admins.len(), 1);
    assert_eq!(admins[0].tenant_id, "A");

    let typed = db
        .tenant_user()
        .find_many()
        .where_(TenantUserWhereInput {
            roles: Some(ListRelationFilter {
                some: Some(Box::new(RoleWhereInput {
                    name: Some("admin".into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        })
        .exec()
        .await
        .expect("typed some");
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].tenant_id, "A");
}

#[tokio::test]
async fn composite_key_include_matches_all_columns() {
    let db = database().await;
    seed(&db).await;

    let users = db
        .tenant_user()
        .find_many()
        .order_by(tenant_user::tenant_id().asc())
        .include(tenant_user::roles())
        .exec()
        .await
        .expect("include");
    assert_eq!(users.len(), 2);
    let a = users[0].roles.as_ref().expect("roles included");
    assert_eq!(a.len(), 1, "tenant A must not receive tenant B roles");
    assert_eq!(a[0].name, "admin");
    let b = users[1].roles.as_ref().expect("roles included");
    assert_eq!(b.len(), 1, "tenant B must not receive tenant A roles");
    assert_eq!(b[0].name, "member");
}

#[tokio::test]
async fn nullable_composite_key_include_skips_incomplete_keys() {
    let db = database().await;
    let keyed = db
        .composite_parent()
        .create(CompositeParentCreateInput {
            a: Some(1),
            b: Some("x".into()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let blank = db
        .composite_parent()
        .create(CompositeParentCreateInput {
            a: None,
            b: Some("x".into()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    db.composite_child()
        .create(CompositeChildCreateInput {
            pa: Some(1),
            pb: Some("x".into()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();

    let parents = db
        .composite_parent()
        .find_many()
        .order_by(composite_parent::id().asc())
        .include(CompositeParentInclude::children())
        .exec()
        .await
        .expect("include");
    assert_eq!(parents.len(), 2);
    assert_eq!(parents[0].id, keyed.id);
    assert_eq!(parents[0].children.as_ref().unwrap().len(), 1);
    assert_eq!(parents[1].id, blank.id);
    assert!(
        parents[1].children.as_ref().unwrap().is_empty(),
        "a NULL key part must not fall back to matching the remaining columns"
    );
}

#[tokio::test]
async fn composite_key_include_survives_clause_chunking() {
    let db = database().await;
    let parents: Vec<CompositeParentCreateInput> = (0..600)
        .map(|index| CompositeParentCreateInput {
            a: Some(index),
            b: Some("k".into()),
            ..Default::default()
        })
        .collect();
    db.composite_parent()
        .create_many(parents)
        .exec()
        .await
        .unwrap();
    let children: Vec<CompositeChildCreateInput> = (0..600)
        .map(|index| CompositeChildCreateInput {
            pa: Some(index),
            pb: Some("k".into()),
            ..Default::default()
        })
        .collect();
    db.composite_child()
        .create_many(children)
        .exec()
        .await
        .unwrap();

    let parents = db
        .composite_parent()
        .find_many()
        .include(CompositeParentInclude::children())
        .exec()
        .await
        .expect("include");
    assert_eq!(parents.len(), 600);
    let total: usize = parents
        .iter()
        .map(|parent| parent.children.as_ref().expect("children").len())
        .sum();
    assert_eq!(total, 600);
}
