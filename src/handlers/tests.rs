use super::*;
use crate::health::ReportQuery;
use git_scraper::repository_storage::{RepositoryName, RepositoryStorage};

#[tokio::test]
async fn selects_the_requested_database_even_if_another_repository_cannot_be_read() {
    let root = std::env::temp_dir().join(format!(
        "git-analysis-dashboard-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let storage = RepositoryStorage::new(root.join("repos"));
    let selected = RepositoryName::parse("acme/widgets").unwrap();
    storage.open_for_scrape(&selected).await.unwrap();
    std::fs::create_dir(root.join("repos/other")).unwrap();
    std::fs::write(root.join("repos/other/widgets.db"), b"not a SQLite file").unwrap();
    let state = Arc::new(ReportDatabases::PerRepository {
        storage,
        preferred: vec![RepositoryName::parse("other/widgets").unwrap()],
    });

    let report = health(
        State(state.clone()),
        Query(ReportQuery {
            repo: Some("ACME/Widgets".into()),
            ..ReportQuery::default()
        }),
    )
    .await
    .unwrap();
    let data = serde_json::to_value(report.0).unwrap();
    assert_eq!(data["repository"]["name"], "acme/widgets");
    assert_eq!(data["repositories"][0]["name"], "acme/widgets");
    assert_eq!(data["repositories"][1]["name"], "other/widgets");

    let response = health(
        State(state),
        Query(ReportQuery {
            repo: Some("../widgets".into()),
            ..ReportQuery::default()
        }),
    )
    .await;
    assert_eq!(response.err().unwrap().0, StatusCode::NOT_FOUND);
    std::fs::remove_dir_all(root).unwrap();
}
