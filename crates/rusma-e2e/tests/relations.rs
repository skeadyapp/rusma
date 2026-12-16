//! Named relations between the same pair of models must pair the right columns.

use rusma_e2e::generated::*;

async fn database() -> Client {
    let db = Client::new("sqlite::memory:").await.expect("connect");
    db.execute_raw(
        r#"
        CREATE TABLE "Author" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "name" TEXT NOT NULL
        );
        CREATE TABLE "Book" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "title" TEXT NOT NULL,
            "authorId" INTEGER NOT NULL REFERENCES "Author"("id") ON DELETE CASCADE,
            "editorId" INTEGER NOT NULL REFERENCES "Author"("id") ON DELETE CASCADE
        );
        CREATE TABLE "Employee" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "name" TEXT NOT NULL,
            "managerId" INTEGER REFERENCES "Employee"("id"),
            "mentorId" INTEGER REFERENCES "Employee"("id")
        );
        "#,
    )
    .await
    .expect("schema");
    db
}

async fn seed(db: &Client) {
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
            mentor_id: None,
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
}

#[tokio::test]
async fn named_multi_relations_include_and_filter_the_right_foreign_key() {
    let db = database().await;
    seed(&db).await;

    let authors = db
        .author()
        .find_many()
        .order_by(author::id().asc())
        .include(AuthorInclude {
            authored: true,
            edited: true,
        })
        .exec()
        .await
        .expect("include both relations");
    assert_eq!(authors.len(), 2);
    assert_eq!(
        authors[0]
            .authored
            .as_ref()
            .unwrap()
            .iter()
            .map(|book| book.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Alice's book"]
    );
    assert!(authors[0].edited.as_ref().unwrap().is_empty());
    assert!(authors[1].authored.as_ref().unwrap().is_empty());
    assert_eq!(
        authors[1]
            .edited
            .as_ref()
            .unwrap()
            .iter()
            .map(|book| book.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Alice's book"]
    );

    let authored = rusma::query!(db.author.find_many {
        where: { authored: { some: { title: "Alice's book" } } },
    })
    .await
    .expect("some authored");
    assert_eq!(authored.len(), 1);
    assert_eq!(authored[0].name, "Alice");

    let edited = rusma::query!(db.author.find_many {
        where: { edited: { some: { title: "Alice's book" } } },
    })
    .await
    .expect("some edited");
    assert_eq!(edited.len(), 1);
    assert_eq!(edited[0].name, "Bob");

    // `every` on an empty relation is true, so Alice (no edited books) matches
    // the edited filter while Bob (wrong title) does not, and vice versa.
    let edited_every = rusma::query!(db.author.find_many {
        where: { edited: { every: { title: "Other" } } },
    })
    .await
    .expect("every edited");
    assert_eq!(edited_every.len(), 1);
    assert_eq!(edited_every[0].name, "Alice");
    let authored_every = rusma::query!(db.author.find_many {
        where: { authored: { every: { title: "Other" } } },
    })
    .await
    .expect("every authored");
    assert_eq!(authored_every.len(), 1);
    assert_eq!(authored_every[0].name, "Bob");

    let no_authored = rusma::query!(db.author.find_many {
        where: { authored: { none: { title: "Alice's book" } } },
    })
    .await
    .expect("none authored");
    assert_eq!(no_authored.len(), 1);
    assert_eq!(no_authored[0].name, "Bob");
    let no_edited = rusma::query!(db.author.find_many {
        where: { edited: { none: { title: "Alice's book" } } },
    })
    .await
    .expect("none edited");
    assert_eq!(no_edited.len(), 1);
    assert_eq!(no_edited[0].name, "Alice");
}

#[tokio::test]
async fn named_self_relations_stay_separate() {
    let db = database().await;
    seed(&db).await;

    let employees = db
        .employee()
        .find_many()
        .order_by(employee::id().asc())
        .include(EmployeeInclude {
            reports: true,
            mentees: true,
            ..Default::default()
        })
        .exec()
        .await
        .expect("self include");
    assert_eq!(employees.len(), 3);
    let names = |list: &Option<Vec<Employee>>| {
        list.as_ref()
            .unwrap()
            .iter()
            .map(|employee| employee.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&employees[0].reports), vec!["Bob"]);
    assert_eq!(names(&employees[0].mentees), vec!["Carol"]);
    assert_eq!(names(&employees[1].reports), vec!["Carol"]);
    assert!(employees[1].mentees.as_ref().unwrap().is_empty());
    assert!(employees[2].reports.as_ref().unwrap().is_empty());
    assert!(employees[2].mentees.as_ref().unwrap().is_empty());

    let reports_carol = rusma::query!(db.employee.find_many {
        where: { name: "Bob", reports: { some: { name: "Carol" } } },
    })
    .await
    .expect("some reports");
    assert_eq!(reports_carol.len(), 1);
    assert_eq!(reports_carol[0].name, "Bob");

    let mentees_carol = rusma::query!(db.employee.find_many {
        where: { name: "Alice", mentees: { some: { name: "Carol" } } },
    })
    .await
    .expect("some mentees");
    assert_eq!(mentees_carol.len(), 1);
    assert_eq!(mentees_carol[0].name, "Alice");

    let every_mentees = rusma::query!(db.employee.find_many {
        where: { name: "Alice", mentees: { every: { name: "Carol" } } },
    })
    .await
    .expect("every mentees");
    assert_eq!(every_mentees.len(), 1);
    assert_eq!(every_mentees[0].name, "Alice");

    let none_reports = rusma::query!(db.employee.find_many {
        where: { name: "Alice", reports: { none: { name: "Carol" } } },
    })
    .await
    .expect("none reports");
    assert_eq!(none_reports.len(), 1);
    assert_eq!(none_reports[0].name, "Alice");
}
