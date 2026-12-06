use git_scraper::{
    db::Database,
    github_models::Repository,
    models::repositories,
    repository_storage::{RepositoryName, RepositoryStorage},
};
use sea_orm::ActiveModelTrait;

#[tokio::test]
async fn opens_new_repository_database_without_importing_app_db() {
    let root = std::env::temp_dir().join(format!(
        "git-analysis-storage-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir(&root).unwrap();
    let old_db = Database::new(root.join("app.db")).await.unwrap();
    repositories::ActiveModel::from(Repository {
        id: 1,
        full_name: "Acme/widgets".into(),
        ..Repository::default()
    })
    .insert(old_db.connection())
    .await
    .unwrap();
    let storage = RepositoryStorage::new(root.join("repos"));
    let name = RepositoryName::parse("ACME/Widgets").unwrap();
    let db = storage.open_for_scrape(&name).await.unwrap();

    assert!(db.issues().await.unwrap().is_empty());
    assert!(db.repositories().await.unwrap().is_empty());
    assert_eq!(
        storage
            .repositories()
            .unwrap()
            .iter()
            .map(RepositoryName::as_str)
            .collect::<Vec<_>>(),
        ["acme/widgets"]
    );

    drop((db, old_db));
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn repository_files_are_isolated_by_owner_and_name() {
    let root = std::env::temp_dir().join(format!(
        "git-analysis-storage-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir(&root).unwrap();
    let storage = RepositoryStorage::new(root.join("repos"));

    for (id, name) in [(1, "Acme/widgets"), (2, "Other/widgets")] {
        let db = storage
            .open_for_scrape(&RepositoryName::parse(name).unwrap())
            .await
            .unwrap();
        repositories::ActiveModel::from(Repository {
            id,
            full_name: name.into(),
            ..Repository::default()
        })
        .insert(db.connection())
        .await
        .unwrap();
    }

    let names = storage.repositories().unwrap();
    assert_eq!(
        names.iter().map(RepositoryName::as_str).collect::<Vec<_>>(),
        ["acme/widgets", "other/widgets"]
    );
    assert!(root.join("repos/acme/widgets.db").is_file());
    assert!(root.join("repos/other/widgets.db").is_file());
    assert!(RepositoryName::parse("../widgets").is_none());
    assert!(RepositoryName::parse("acme/widgets/extra").is_none());
    let acme = RepositoryName::parse("ACME/Widgets").unwrap();
    let acme_db = storage.open_for_report(&acme).await.unwrap();
    assert_eq!(acme_db.repositories().await.unwrap().len(), 1);
    let other_db = storage.open_for_report(&names[1]).await.unwrap();
    assert_eq!(other_db.repositories().await.unwrap().len(), 1);
    drop((acme_db, other_db));
    std::fs::remove_dir_all(root).unwrap();
}
