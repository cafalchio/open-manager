use git_scraper::{db::Database, github_models::Issue, models::issues};
use sea_orm::{ActiveModelTrait, ConnectionTrait, EntityTrait};

#[tokio::test]
async fn creates_github_tables() {
    let db = Database::new(":memory:").await.unwrap();
    let tables: Vec<String> = db
        .connection()
        .query_all_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name",
        ))
        .await
        .unwrap()
        .iter()
        .map(|row| row.try_get_by_index(0).unwrap())
        .collect();
    assert_eq!(
        tables,
        [
            "discussions",
            "github_issues",
            "milestones",
            "pull_request_feedback",
            "pull_requests",
            "repositories",
        ]
    );
}

#[tokio::test]
async fn round_trips_an_issue_with_nested_github_values() {
    use git_scraper::github_models::{AuthorAssociation, IssueLabelsInner};

    let db = Database::new(":memory:").await.unwrap();
    let issue = Issue {
        id: 42,
        title: "Schema sample".into(),
        author_association: Some(AuthorAssociation::Member),
        labels: vec![IssueLabelsInner::String("bug".into())],
        body: Some(None),
        ..Issue::default()
    };
    let mut payload = serde_json::to_value(issue).unwrap();
    let fields = serde_json::json!([
        {"issue_field_id": 1, "node_id": "FIELD_1", "data_type": "single_select", "value": 10210},
        {"issue_field_id": 2, "node_id": "FIELD_2", "data_type": "number", "value": 3.5},
        {"issue_field_id": 3, "node_id": "FIELD_3", "data_type": "text", "value": "owner"},
        {"issue_field_id": 4, "node_id": "FIELD_4", "data_type": "date", "value": "2026-12-05"},
        {"issue_field_id": 5, "node_id": "FIELD_5", "data_type": "multi_select", "value": ["Backend", "Frontend"]},
        {"issue_field_id": 6, "node_id": "FIELD_6", "data_type": "text", "value": null},
        {"issue_field_id": 7, "node_id": "FIELD_7", "data_type": "text", "value": {}}
    ]);
    payload["issue_field_values"] = fields.clone();
    let issue: Issue = serde_json::from_value(payload).unwrap();

    issues::ActiveModel::from(issue.clone())
        .insert(db.connection())
        .await
        .unwrap();

    let stored = issues::Entity::find_by_id(issue.id)
        .one(db.connection())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.data, issue);
    assert_eq!(
        serde_json::to_value(stored.data).unwrap()["issue_field_values"],
        fields
    );
}
