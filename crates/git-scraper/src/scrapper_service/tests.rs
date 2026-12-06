use super::*;
use crate::github_models::Issue;
use sea_orm::{ConnectionTrait, EntityTrait};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn writes_each_page_before_following_next_link_or_starting_next_endpoint() {
    assert_eq!(REQUEST_INTERVAL, Duration::from_millis(200));
    let db = Database::new(":memory:").await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let first = origin.join("issues").unwrap();
    let next = origin.join("issues?after=abc%2Fdef").unwrap();
    let last = origin.join("second-endpoint").unwrap();
    let serve = async {
        let mut previous_request = None;
        let requests = ["/issues", "/issues?after=abc%2Fdef", "/second-endpoint"];
        for (index, path) in requests.into_iter().enumerate() {
            let (mut stream, _) = listener.accept().await.unwrap();
            let now = Instant::now();
            if let Some(previous) = previous_request {
                assert!(now.duration_since(previous) >= Duration::from_millis(195));
                assert!(
                    issues::Entity::find_by_id(index as i64)
                        .one(db.connection())
                        .await
                        .unwrap()
                        .is_some()
                );
            }
            previous_request = Some(now);
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            assert!(
                String::from_utf8(request)
                    .unwrap()
                    .starts_with(&format!("GET {path} HTTP/1.1\r\n"))
            );
            let mut records = vec![Issue {
                id: index as i64 + 1,
                ..Issue::default()
            }];
            if index == 1 {
                records.push(Issue {
                    id: 1,
                    title: "Updated".into(),
                    updated_at: "2026-12-05T00:00:00Z".parse().unwrap(),
                    ..Issue::default()
                });
            }
            if index == 2 {
                records.push(Issue {
                    id: 1,
                    title: "Stale".into(),
                    ..Issue::default()
                });
            }
            let body = json!(records).to_string();
            let link = if index == 0 {
                format!("Link: <{origin}issues?page=9>; rel=\"last\", <{next}>; rel=\"next\"\r\n")
            } else {
                String::new()
            };
            stream.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n{link}\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    };
    tokio::time::timeout(Duration::from_secs(12), async {
        let mut scraper = Scraper::new(None).unwrap();
        let scrape = async {
            for endpoint in [first, last] {
                scraper
                    .scrape_endpoint(&db, endpoint, Table::Issues)
                    .await
                    .unwrap();
            }
        };
        tokio::join!(scrape, serve);
    })
    .await
    .unwrap();
    let stored = issues::Entity::find_by_id(1)
        .one(db.connection())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.data.title, "Updated");
    assert!(
        issues::Entity::find_by_id(3)
            .one(db.connection())
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn skips_pull_requests_in_the_issues_feed() {
    let db = Database::new(":memory:").await.unwrap();
    let issue = Issue {
        id: 1,
        number: 10,
        repository_url: "https://api.github.com/repos/example/project".into(),
        ..Issue::default()
    };
    let pull_request = Issue {
        id: 2,
        number: 11,
        pull_request: Some(Box::default()),
        ..issue.clone()
    };
    let page = json!([issue, pull_request]).to_string();
    import_page(&db, Table::Issues, page.as_bytes())
        .await
        .unwrap();

    let stored = db.issues().await.unwrap();
    assert_eq!(
        stored.iter().map(|item| item.number).collect::<Vec<_>>(),
        vec![10]
    );
}

#[tokio::test]
async fn imports_three_feeds_and_keeps_pull_requests_out_of_backlog() {
    let db = Database::new(":memory:").await.unwrap();
    db.connection()
        .execute_unprepared(
            "CREATE TABLE repository_sync (repository TEXT PRIMARY KEY, completed_at TEXT NOT NULL);
             INSERT INTO repository_sync VALUES ('example/project', '2020-01-01T00:00:00Z');",
        )
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let milestone = crate::github_models::NullableMilestone {
        id: 17,
        title: "Next release".into(),
        ..Default::default()
    };
    let issue = Issue {
        id: 1,
        number: 10,
        state: "open".into(),
        repository_url: "https://api.github.com/repos/example/project".into(),
        milestone: Some(Box::new(milestone)),
        ..Default::default()
    };
    let pull_request_issue = Issue {
        id: 2,
        number: 11,
        pull_request: Some(Box::default()),
        ..issue.clone()
    };
    let repository = Repository {
        id: 55,
        full_name: "example/project".into(),
        has_issues: true,
        url: issue.repository_url.clone(),
        has_discussions: Some(true),
        ..Default::default()
    };
    let recent = chrono::Utc::now().to_rfc3339();
    let created = Utc::now() - TimeDelta::days(1);
    let first_comment = created + TimeDelta::hours(2);
    let first_review = created + TimeDelta::hours(3);
    let discussion = |id, number, title| {
        json!({
            "id": id, "number": number, "title": title,
            "body": "Post body", "url": format!("https://github.com/example/project/discussions/{number}"),
            "createdAt": recent, "updatedAt": recent,
            "author": {"login": "contributor"}, "category": {"name": "General"},
            "comments": {"nodes": [null, {"createdAt": recent, "author": {"login": "commenter"}}]},
            "answer": {"createdAt": recent, "author": {"login": "answerer"}},
        })
    };
    let graphql_page = |node, has_next_page, end_cursor| {
        json!({"data": {"repository": {"discussions": {
            "nodes": [node],
            "pageInfo": {"hasNextPage": has_next_page, "endCursor": end_cursor},
        }}}})
    };
    let unchanged_issue = Issue {
        id: 3,
        ..issue.clone()
    };
    let closed_issue = Issue {
        state: "closed".into(),
        ..issue.clone()
    };
    let mut old_discussion = discussion("D_old", 14, "Too old");
    old_discussion["updatedAt"] = json!("2000-01-01T00:00:00Z");
    let mut changed_discussion = discussion("D_first", 12, "Updated before REST failure");
    changed_discussion["updatedAt"] = json!((Utc::now() + TimeDelta::minutes(1)).to_rfc3339());
    let responses = [
        ("GET /repos/example/project HTTP/1.1", json!(repository)),
        (
            "POST /graphql HTTP/1.1",
            graphql_page(
                discussion("D_first", 12, "Original"),
                true,
                Some("next-cursor"),
            ),
        ),
        (
            "POST /graphql HTTP/1.1",
            graphql_page(discussion("D_second", 13, "Second"), false, None),
        ),
        (
            "GET /repos/example/project/issues?state=open&per_page=100 HTTP/1.1",
            json!([issue, pull_request_issue, unchanged_issue]),
        ),
        (
            "GET /repos/example/project/issues?state=closed&per_page=100 HTTP/1.1",
            json!([]),
        ),
        (
            "GET /repos/example/project/pulls?state=all&per_page=100&sort=updated&direction=desc HTTP/1.1",
            json!([{
                "id": 202, "number": 11, "title": "Fix issue", "state": "closed",
                "html_url": "https://github.com/example/project/pull/11",
                "created_at": created, "updated_at": recent,
                "merged_at": "2026-12-02T10:00:00Z", "user": {"login": "contributor"},
            }, {
                "id": 201, "number": 9, "title": "Historical pull request", "state": "closed",
                "html_url": "https://github.com/example/project/pull/9",
                "created_at": "2000-01-01T00:00:00Z", "updated_at": "2000-01-01T00:00:00Z",
            }]),
        ),
        (
            "GET /repos/example/project/pulls/11/reviews?per_page=100 HTTP/1.1",
            json!([
                {"user": {"login": "Contributor"}, "state": "COMMENTED", "submitted_at": created},
                {"user": {"login": "reviewer"}, "state": "PENDING"},
                {"user": {"login": "reviewer"}, "state": "APPROVED", "submitted_at": first_review},
            ]),
        ),
        (
            "GET /repos/example/project/issues/11/comments?per_page=100 HTTP/1.1",
            json!([
                {"user": {"login": "automation", "type": "Bot"}, "created_at": created},
                {"user": {"login": "reviewer"}, "created_at": recent},
            ]),
        ),
        (
            "GET /repos/example/project/pulls/11/comments?per_page=100 HTTP/1.1",
            json!([]),
        ),
        (
            "GET /repos/example/project/pulls/11/comments?per_page=100&page=2 HTTP/1.1",
            json!([{"user": {"login": "reviewer"}, "created_at": first_comment}]),
        ),
        ("GET /repos/example/project HTTP/1.1", json!(repository)),
        (
            "POST /graphql HTTP/1.1",
            graphql_page(old_discussion, true, Some("skip-older-pages")),
        ),
        (
            "/repos/example/project/issues?state=all&per_page=100&since=",
            json!([closed_issue]),
        ),
        (
            "GET /repos/example/project/pulls?state=all&per_page=100&sort=updated&direction=desc HTTP/1.1",
            json!([{
                "id": 203, "number": 15, "title": "Too old", "state": "closed",
                "html_url": "https://github.com/example/project/pull/15",
                "created_at": "2000-01-01T00:00:00Z", "updated_at": "2000-01-01T00:00:00Z",
            }]),
        ),
        ("GET /repos/example/project HTTP/1.1", json!(repository)),
        (
            "POST /graphql HTTP/1.1",
            graphql_page(changed_discussion, false, None),
        ),
        (
            "/repos/example/project/issues?state=all&per_page=100&since=",
            json!({"message": "Service unavailable"}),
        ),
    ];
    let serve = async {
        for (index, (request_line, response)) in responses.into_iter().enumerate() {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            let headers = String::from_utf8(request).unwrap();
            let actual = headers.lines().next().unwrap();
            if request_line.ends_with("since=") {
                let target = actual.split_whitespace().nth(1).unwrap();
                assert!(target.starts_with(request_line), "{target}");
                let url = origin.join(target).unwrap();
                let (_, since) = url.query_pairs().find(|(key, _)| key == "since").unwrap();
                let since = chrono::DateTime::parse_from_rfc3339(&since).unwrap();
                let age = chrono::Utc::now() - since.to_utc();
                assert!(age.num_seconds() < 60);
            } else {
                assert_eq!(actual, request_line);
            }
            if request_line.starts_with("POST") {
                let length = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .unwrap()
                    .1
                    .trim()
                    .parse()
                    .unwrap();
                let mut payload = vec![0; length];
                stream.read_exact(&mut payload).await.unwrap();
                let payload: serde_json::Value = serde_json::from_slice(&payload).unwrap();
                assert!(
                    payload["query"]
                        .as_str()
                        .unwrap()
                        .contains("field: UPDATED_AT, direction: DESC")
                );
                let query = payload["query"].as_str().unwrap();
                assert!(query.contains("comments(first: 50)"));
                assert_eq!(query.matches("comments(").count(), 1);
                assert!(query.contains("answer { createdAt author { login } }"));
                assert_eq!(query.matches("answer {").count(), 1);
                assert_eq!(payload["variables"]["owner"], "example");
                assert_eq!(payload["variables"]["repo"], "project");
                assert_eq!(
                    payload["variables"]["cursor"],
                    if index == 2 {
                        json!("next-cursor")
                    } else {
                        json!(null)
                    }
                );
            }
            let body = response.to_string();
            let link = if request_line.contains("/pulls/11/comments?per_page=100 HTTP") {
                "Link: </repos/example/project/pulls/11/comments?per_page=100&page=2>; rel=\"next\"\r\n"
            } else if index == 13 {
                "Link: </unexpected-old-pulls>; rel=\"next\"\r\n"
            } else {
                ""
            };
            let status = if index == 16 {
                "503 Service Unavailable"
            } else {
                "200 OK"
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{link}\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    };
    let scrape = async {
        let mut scraper = Scraper::new(Some("test-token")).unwrap();
        for _ in 0..2 {
            scraper
                .scrape_at(&db, &origin, "example", "project")
                .await
                .unwrap();
        }
        let last_run = db.last_successful_sync("example/project").await.unwrap();
        let checkpoint = db
            .sync_started_at("example/project")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            db.pull_requests_started_at("example/project").await.unwrap(),
            Some(checkpoint)
        );
        assert!(last_run.as_ref().is_some_and(|timestamp| {
            chrono::DateTime::parse_from_rfc3339(timestamp).unwrap() > checkpoint
        }));
        assert!(matches!(
            scraper.scrape_at(&db, &origin, "example", "project").await,
            Err(ScrapeError::Status {
                status: StatusCode::SERVICE_UNAVAILABLE,
                ..
            })
        ));
        assert_eq!(
            db.last_successful_sync("example/project").await.unwrap(),
            last_run
        );
        assert_eq!(
            db.sync_started_at("example/project").await.unwrap(),
            Some(checkpoint)
        );
    };
    tokio::time::timeout(Duration::from_secs(35), async {
        tokio::join!(scrape, serve)
    })
    .await
    .unwrap();

    assert_eq!(db.issues().await.unwrap().len(), 2);
    assert_eq!(db.milestones().await.unwrap()[0].title, "Next release");
    let pull_requests = db.pull_requests().await.unwrap();
    assert_eq!(pull_requests.len(), 2);
    assert!(pull_requests.iter().any(|pull| pull.number == 9));
    let merged = pull_requests.iter().find(|pull| pull.number == 11).unwrap();
    assert_eq!(merged.repository, "example/project");
    assert!(merged.merged_at.is_some());
    let feedback = db.pull_request_feedback().await.unwrap();
    assert_eq!(feedback.len(), 1);
    assert_eq!(feedback[0].id, 202);
    assert_eq!(feedback[0].first_review_at, Some(first_review));
    assert_eq!(feedback[0].first_response_at, Some(first_comment));
    let mut numbers: Vec<_> = db
        .discussions()
        .await
        .unwrap()
        .iter()
        .map(|post| post.number)
        .collect();
    numbers.sort_unstable();
    assert_eq!(numbers, [12, 13]);
    for post in db.discussions().await.unwrap() {
        if post.number == 12 {
            assert_eq!(post.title, "Updated before REST failure");
        }
        assert_eq!(post.comments.len(), 1);
        assert_eq!(post.comments[0].author.as_ref().unwrap().login, "commenter");
        assert_eq!(post.answer.unwrap().author.unwrap().login, "answerer");
    }
    let snapshots = db.backlog_snapshots("example/project").await.unwrap();
    assert_eq!(snapshots[0].1, [1, 3]);
    assert_eq!(snapshots[1].1, [3]);
}

#[tokio::test]
async fn anonymous_sync_imports_public_feeds_and_leaves_discussions_for_authenticated_sync() {
    let db = Database::new(":memory:").await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let repository_url = "https://api.github.com/repos/example/project";
    let repository = Repository {
        id: 55,
        full_name: "example/project".into(),
        url: repository_url.into(),
        has_issues: true,
        has_discussions: Some(true),
        ..Default::default()
    };
    let issue = Issue {
        id: 1,
        state: "open".into(),
        repository_url: repository_url.into(),
        ..Default::default()
    };
    let updated = (Utc::now() - TimeDelta::days(7)).to_rfc3339();
    let pull = json!({
        "id": 2, "number": 2, "title": "Public pull request", "state": "open",
        "html_url": "https://github.com/example/project/pull/2",
        "created_at": updated, "updated_at": updated,
    });
    let discussion = json!({
        "id": "D_3", "number": 3, "title": "Prior discussion", "body": "Post",
        "url": "https://github.com/example/project/discussions/3",
        "createdAt": updated, "updatedAt": updated, "category": {"name": "General"},
    });
    let responses = [
        ("GET /repos/example/project ", json!(repository)),
        (
            "GET /repos/example/project/issues?state=open",
            json!([issue]),
        ),
        ("GET /repos/example/project/issues?state=closed", json!([])),
        ("GET /repos/example/project/pulls?", json!([pull])),
        ("GET /repos/example/project ", json!(repository)),
        (
            "POST /graphql ",
            json!({"data": {"repository": {"discussions": {
                "nodes": [discussion], "pageInfo": {"hasNextPage": false}
            }}}}),
        ),
        ("GET /repos/example/project/issues?state=all", json!([])),
        ("GET /repos/example/project/pulls?", json!([])),
        ("GET /repos/example/project ", json!(repository)),
        ("GET /repos/example/project/issues?state=all", json!([])),
        ("GET /repos/example/project/pulls?", json!([])),
    ];
    let serve = async {
        for (index, (prefix, body)) in responses.into_iter().enumerate() {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with(prefix), "{request}");
            assert_eq!(
                request.to_ascii_lowercase().contains("\nauthorization:"),
                (4..8).contains(&index)
            );
            let body = body.to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    };
    let scrape = async {
        Scraper::new(None)
            .unwrap()
            .scrape_at(&db, &origin, "example", "project")
            .await
            .unwrap();
        assert_eq!(db.issues().await.unwrap().len(), 1);
        assert_eq!(db.pull_requests().await.unwrap().len(), 1);
        assert!(db.discussions().await.unwrap().is_empty());
        assert!(
            db.sync_started_at("example/project")
                .await
                .unwrap()
                .is_some()
        );

        Scraper::new(Some("test-token"))
            .unwrap()
            .scrape_at(&db, &origin, "example", "project")
            .await
            .unwrap();
        assert_eq!(db.discussions().await.unwrap()[0].id, "D_3");
        let discussion_checkpoint = db
            .discussions_started_at("example/project", None)
            .await
            .unwrap()
            .unwrap();
        Scraper::new(Some(" "))
            .unwrap()
            .scrape_at(&db, &origin, "example", "project")
            .await
            .unwrap();
        assert_eq!(
            db.discussions_started_at("example/project", None)
                .await
                .unwrap(),
            Some(discussion_checkpoint)
        );
        assert!(
            db.sync_started_at("example/project")
                .await
                .unwrap()
                .unwrap()
                > discussion_checkpoint
        );
    };
    tokio::time::timeout(Duration::from_secs(22), async {
        tokio::join!(scrape, serve)
    })
    .await
    .unwrap();
}
