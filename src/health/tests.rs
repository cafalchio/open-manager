use super::config::ContributorConfig;
use super::*;

fn at(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value).unwrap().to_utc()
}

#[test]
fn period_boundaries_and_percentiles_are_explicit() {
    let now = at("2026-12-05T12:00:00Z");
    let range = Range::new(
        &ReportQuery {
            period: Some("7".into()),
            ..Default::default()
        },
        now,
        None,
    )
    .unwrap();
    assert_eq!(range.start, at("2026-11-29T00:00:00Z"));
    assert_eq!(range.end, now);
    assert!(!range.contains(now));
    assert_eq!(
        range.previous.unwrap(),
        (at("2026-11-22T12:00:00Z"), at("2026-11-29T00:00:00Z"))
    );
    assert_eq!(
        range.previous.map(|(start, end)| end - start),
        Some(range.end - range.start)
    );
    assert!(!range.in_previous(at("2026-11-22T11:59:59Z")));
    assert!(range.in_previous(at("2026-11-22T12:00:00Z")));
    assert!(!range.in_previous(range.start));
    let days = [1.0, 3.0, 9.0, 15.0, 21.0];
    assert_eq!(distribution(days).p50, Some(9.0));
    assert_eq!(distribution(days).p90, Some(21.0));
    assert_eq!(distribution([]).p50, None);
}

#[test]
fn explicit_id_beats_association_and_label_precedence_is_stable() {
    let config = Config {
        contributors: vec![ContributorConfig {
            id: Some(12),
            login: Some("previous-login".into()),
            group: Group::Partner,
            organization: Some("Acme".into()),
        }],
        ..Config::default()
    };
    let reporter = person(
        12,
        "new-login",
        "User",
        Some(&AuthorAssociation::Owner),
        &config,
    );
    assert_eq!(reporter.group, Group::Partner);
    assert_eq!(reporter.organization.as_deref(), Some("Acme"));
    assert_eq!(
        category(&config, &["bug", "SECURITY"], "Feature"),
        "Security"
    );
    assert_eq!(category(&config, &["custom"], "Custom"), "Uncategorized");
    assert_eq!(age_bucket(7), 0);
    assert_eq!(age_bucket(8), 1);
    assert_eq!(age_bucket(60), 2);
    assert_eq!(age_bucket(61), 3);
    assert_eq!(age_bucket(365), 5);
    assert_eq!(age_bucket(366), 6);
}

#[test]
fn history_marks_intervals_before_the_first_imported_issue() {
    let report = build(
        vec![Issue {
            id: 1,
            state: "open".into(),
            created_at: at("2026-03-06T19:21:49Z").fixed_offset(),
            ..Issue::default()
        }],
        vec![],
        vec![],
        vec![],
        false,
        vec![],
        None,
        vec![],
        None,
        vec![],
        &Config::default(),
        &ReportQuery {
            period: Some("365".into()),
            ..Default::default()
        },
        at("2026-12-05T12:00:00Z"),
    )
    .unwrap();
    let intervals = serde_json::to_value(report.intervals).unwrap();
    let january = &intervals[1];
    let march = &intervals[3];
    let april = &intervals[4];
    assert_eq!(january["date"], "2026-01-01");
    assert_eq!(january["has_history"], false);
    assert_eq!(march["date"], "2026-03-01");
    assert_eq!(march["has_history"], true);
    assert_eq!(march["partial"], true);
    assert_eq!(march["opened"], 1);
    assert_eq!(april["has_history"], true);
    assert_eq!(april["partial"], false);
    assert_eq!(april["opened"], 0);
}

#[test]
fn backlog_comparison_uses_snapshots_inside_both_periods() {
    let query = ReportQuery {
        period: Some("custom".into()),
        from: Some("2026-09-01".into()),
        to: Some("2026-09-30".into()),
        ..Default::default()
    };
    let previous = ("2026-08-25T00:00:00Z".into(), vec![1, 2]);
    let current = ("2026-09-25T00:00:00Z".into(), vec![1, 2, 3]);
    let later = ("2026-12-05T00:00:00Z".into(), vec![1, 2, 3, 4, 5]);
    let report = |snapshots| {
        build(
            vec![],
            vec![],
            vec![],
            vec![],
            false,
            vec![],
            None,
            vec![],
            None,
            snapshots,
            &Config::default(),
            &query,
            at("2026-12-05T12:00:00Z"),
        )
        .unwrap()
    };
    assert_eq!(
        report(vec![previous.clone(), current, later.clone()])
            .kpis
            .backlog_snapshot_change,
        Some(1)
    );
    assert_eq!(
        report(vec![previous, later]).kpis.backlog_snapshot_change,
        None
    );
}

#[test]
fn workstream_health_summarizes_prs_and_discussions() {
    use git_scraper::github_models::{
        Discussion, DiscussionAnswer, DiscussionCategory, DiscussionComment, PullRequest, UserLogin,
    };
    let login = |name: &str| Some(UserLogin { login: name.into(), ..Default::default() });
    let pull = |id: i64, state: &str, draft: bool, created: &str, merged: Option<&str>, closed: Option<&str>, mergeable: Option<&str>| PullRequest {
        id,
        number: id as i32,
        repository: "o/r".into(),
        title: "t".into(),
        body: None,
        state: state.into(),
        draft,
        html_url: "https://example.com".into(),
        user: None,
        created_at: at(created),
        updated_at: at(created),
        closed_at: closed.map(at),
        merged_at: merged.map(at),
        mergeable_state: mergeable.map(str::to_owned),
    };
    let discussion = |id: &str, created: &str, comments: Vec<DiscussionComment>, answer: Option<DiscussionAnswer>| Discussion {
        id: id.into(),
        number: 1,
        repository: "o/r".into(),
        title: "t".into(),
        body: String::new(),
        url: "https://example.com".into(),
        author: login("alice"),
        category: DiscussionCategory { name: "Q&A".into() },
        created_at: at(created),
        updated_at: at(created),
        closed_at: None,
        answer_chosen_at: answer.as_ref().map(|_| at(created)),
        comments,
        answer,
    };
    let report = build(
        vec![],
        vec![],
        vec![
            pull(1, "open", false, "2026-09-01T00:00:00Z", None, None, Some("blocked")),
            pull(2, "open", true, "2026-09-01T00:00:00Z", None, None, None),
            pull(3, "closed", false, "2026-09-08T00:00:00Z", Some("2026-09-10T00:00:00Z"), Some("2026-09-10T00:00:00Z"), None),
            pull(4, "closed", false, "2026-09-08T00:00:00Z", None, Some("2026-09-12T00:00:00Z"), None),
        ],
        vec![],
        true,
        vec![
            discussion(
                "d1",
                "2026-09-01T00:00:00Z",
                vec![DiscussionComment { created_at: at("2026-09-01T12:00:00Z"), author: login("bob") }],
                Some(DiscussionAnswer { created_at: at("2026-09-02T00:00:00Z"), author: login("outsider") }),
            ),
            discussion("d2", "2026-09-02T00:00:00Z", vec![], None),
        ],
        None,
        vec![],
        None,
        vec![],
        &Config::default(),
        &ReportQuery { period: Some("custom".into()), from: Some("2026-09-01".into()), to: Some("2026-09-30".into()), ..Default::default() },
        at("2026-12-05T12:00:00Z"),
    )
    .unwrap();
    let pr = serde_json::to_value(report.pr_health).unwrap();
    assert_eq!(pr["imported"], 4);
    assert_eq!(pr["open"], 2);
    assert_eq!(pr["awaiting_review"], 1);
    assert_eq!(pr["blocked"], 1);
    assert_eq!(pr["merged"], 1);
    assert_eq!(pr["merge_time"], 2.0);
    assert_eq!(pr["acceptance"], 50.0);
    assert_eq!(pr["at_risk"], true);
    // One non-draft open PR out of two open: no review pressure.
    assert_eq!(pr["review_pressure"], false);
    let thresholds = serde_json::to_value(report.thresholds).unwrap();
    assert_eq!(thresholds["unassigned_percent"], 20.0);
    assert_eq!(thresholds["answer_rate_percent"], 70.0);
    let flow = pr["flow"].as_array().unwrap();
    assert_eq!(flow.len(), 30);
    assert_eq!(flow[0]["opened"], 2);
    assert_eq!(flow[9]["merged"], 1);
    assert_eq!(flow[11]["closed_unmerged"], 1);
    let posts = serde_json::to_value(report.discussion_health).unwrap();
    assert_eq!(posts["discussions"], 2);
    assert_eq!(posts["unanswered"], 1);
    assert_eq!(posts["first_response"], 12.0);
    assert_eq!(posts["answer_rate"], 50.0);
    assert_eq!(posts["participants"], 3);
    assert_eq!(posts["external_answers"], 100.0);
    assert_eq!(posts["at_risk"], true);
}

#[test]
fn all_history_includes_pull_requests_before_the_first_issue() {
    let pull: PullRequest = serde_json::from_value(serde_json::json!({
        "id": 1, "number": 1, "repository": "owner/repo", "title": "Older PR",
        "state": "closed", "draft": false, "html_url": "https://example.com",
        "created_at": "2026-09-01T00:00:00Z", "updated_at": "2026-09-02T00:00:00Z",
        "closed_at": "2026-09-02T00:00:00Z", "merged_at": "2026-09-02T00:00:00Z"
    }))
    .unwrap();
    let issue = Issue {
        id: 2,
        state: "open".into(),
        created_at: at("2026-09-05T00:00:00Z").fixed_offset(),
        ..Issue::default()
    };
    for issues in [vec![], vec![issue]] {
        let report = build(
            issues,
            vec![],
            vec![pull.clone()],
            vec![],
            true,
            vec![],
            None,
            vec![],
            None,
            vec![],
            &Config::default(),
            &ReportQuery {
                period: Some("all".into()),
                ..Default::default()
            },
            at("2026-09-06T12:00:00Z"),
        )
        .unwrap();
        assert_eq!(report.range.start, at("2026-09-01T00:00:00Z"));
        let pr = serde_json::to_value(report.pr_health).unwrap();
        assert_eq!(pr["merged"], 1);
        assert_eq!(pr["flow"][1]["merged"], 1);
    }
}

#[test]
fn newcomer_cohorts_count_returns_in_the_selected_dates_and_later_feedback() {
    let pull = |id, login, created| {
        serde_json::from_value(serde_json::json!({
            "id": id, "number": id, "repository": "owner/repo", "title": "PR",
            "state": "open", "html_url": "https://example.com", "user": { "login": login },
            "created_at": created, "updated_at": created,
        }))
        .unwrap()
    };
    let report = |query, now| {
        let mut stale_feedback: PullRequest = pull(10, "Boundary", "2026-08-05T23:59:59Z");
        stale_feedback.updated_at = at("2026-08-07T00:00:00Z");
        build(
            vec![],
            vec![],
            vec![
                pull(1, "Earlier", "2026-07-14T23:59:59Z"),
                pull(2, "earlier", "2026-07-15T00:00:00Z"),
                pull(6, "returning", "2026-08-20T00:00:00Z"),
                pull(3, "Returning", "2026-07-15T00:00:00Z"),
                pull(4, "Once", "2026-07-18T00:00:00Z"),
                pull(11, "Once", "2026-10-25T00:00:00Z"),
                pull(5, "Outside", "2026-08-06T00:00:00Z"),
                pull(7, "helper[bot]", "2026-07-16T00:00:00Z"),
                pull(8, "CrossMonth", "2026-07-31T23:59:59Z"),
                pull(9, "CrossMonth", "2026-08-05T23:59:59Z"),
                stale_feedback,
                pull(12, "Boundary", "2026-08-06T00:00:00Z"),
            ],
            vec![
                PullRequestFeedback {
                    id: 3,
                    checked_at: at("2026-11-01T00:00:00Z"),
                    first_review_at: Some(at("2026-08-08T00:00:00Z")),
                    first_response_at: Some(at("2026-08-07T00:00:00Z")),
                },
                PullRequestFeedback {
                    id: 4,
                    checked_at: at("2026-11-01T00:00:00Z"),
                    first_review_at: None,
                    first_response_at: None,
                },
                PullRequestFeedback {
                    id: 10,
                    checked_at: at("2026-08-06T00:00:00Z"),
                    first_review_at: None,
                    first_response_at: None,
                },
            ],
            false,
            vec![],
            None,
            vec![],
            Some("2026-11-01T00:00:00Z".into()),
            vec![],
            &Config::default(),
            &query,
            at(now),
        )
        .unwrap()
    };
    let custom = report(
        ReportQuery {
            period: Some("custom".into()),
            from: Some("2026-07-15".into()),
            to: Some("2026-08-05".into()),
            ..Default::default()
        },
        "2026-12-05T12:00:00Z",
    );
    let pr = serde_json::to_value(custom.pr_health).unwrap();
    let metrics = &pr["contributors"];
    assert_eq!(metrics["history_backfilled"], false);
    assert_eq!(metrics["total"]["first_time"], 4);
    assert_eq!(metrics["total"]["returned"], 1);
    assert_eq!(metrics["total"]["one_pr"], 3);
    assert_eq!(metrics["total"]["feedback_checked"], 2);
    assert_eq!(metrics["total"]["awaiting_response"], 1);
    assert_eq!(metrics["total"]["reviewed"], 1);
    assert_eq!(metrics["total"]["responded"], 1);
    assert_eq!(metrics["total"]["first_response_hours"]["p50"], 552.0);
    assert_eq!(metrics["months"][0]["date"], "2026-07-01");
    assert_eq!(metrics["months"][0]["first_time"], 3);
    assert_eq!(metrics["months"][0]["returned"], 1);
    assert_eq!(metrics["months"][1]["date"], "2026-08-01");
    assert_eq!(metrics["months"][1]["first_time"], 1);
    assert_eq!(metrics["months"][1]["returned"], 0);

    for (period, now, returned) in [
        ("90", "2026-10-04T12:00:00Z", 4),
        ("365", "2026-12-05T12:00:00Z", 5),
    ] {
        let report = report(
            ReportQuery {
                period: Some(period.into()),
                ..Default::default()
            },
            now,
        );
        let pr = serde_json::to_value(report.pr_health).unwrap();
        assert_eq!(pr["contributors"]["total"]["first_time"], 6);
        assert_eq!(pr["contributors"]["total"]["returned"], returned);
    }
}

#[test]
fn repository_selection_honors_request_config_and_import_fallback() {
    let repo = |name: &str| Repository {
        full_name: name.into(),
        html_url: format!("https://github.com/{name}"),
        ..Default::default()
    };
    let issue = |name: &str| Issue {
        repository_url: format!("https://api.github.com/repos/{name}"),
        ..Default::default()
    };
    let repositories = vec![repo("b/two"), repo("a/one")];
    let issues = vec![issue("a/one"), issue("a/one"), issue("c/three")];
    let available = available_repositories(&repositories, &issues);
    assert_eq!(
        available.iter().map(|repo| repo.name.as_str()).collect::<Vec<_>>(),
        ["a/one", "b/two", "c/three"]
    );
    let config = Config {
        repository: Some("a/one".into()),
        ..Config::default()
    };
    let name = |requested: Option<&str>, config: &Config| {
        select_repository(&available, &issues, config, requested)
            .map(|repo| repo.name)
    };
    assert_eq!(name(None, &config).as_deref(), Some("a/one"));
    assert_eq!(name(Some("B/TWO"), &config).as_deref(), Some("b/two"));
    // Unknown requests fall back to the configured default.
    assert_eq!(name(Some("missing/repo"), &config).as_deref(), Some("a/one"));
    // Without configuration the busiest imported repository wins.
    assert_eq!(name(None, &Config::default()).as_deref(), Some("a/one"));
    assert_eq!(name(Some("c/three"), &Config::default()).as_deref(), Some("c/three"));
    assert!(available_repositories(&[], &[]).is_empty());
    assert!(select_repository(&[], &[], &Config::default(), None).is_none());
}

#[test]
fn contributor_env_lists_parse_logins_and_partner_orgs() {
    let rows = super::config::parse_contributors(" alice , bob:acme , ,carol:", Group::Partner);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].login.as_deref(), Some("alice"));
    assert_eq!(rows[0].organization, None);
    assert_eq!(rows[1].login.as_deref(), Some("bob"));
    assert_eq!(rows[1].organization.as_deref(), Some("acme"));
    assert_eq!(rows[2].login.as_deref(), Some("carol"));
    assert_eq!(rows[2].organization, None);
    assert!(rows.iter().all(|row| row.group == Group::Partner));
    assert!(super::config::parse_contributors(" , ", Group::Managed).is_empty());
}
