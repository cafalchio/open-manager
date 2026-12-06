mod config;
mod history;
mod pr_contributors;
mod summaries;
#[cfg(test)]
mod tests;
mod workstreams;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use git_scraper::github_models::{
    AuthorAssociation, Discussion, Issue, NullableMilestone, PullRequest, PullRequestFeedback,
    Repository, issue::StateReason,
};
use serde::Serialize;

pub use config::Config;
use config::{Group, Person, Priority, areas, category, labels, person, priority};
pub use history::ReportQuery;
use history::{Distribution, Interval, Range, Unit, distribution, intervals};
use summaries::{Alarm, Contributor, Milestone, Ownership};
use workstreams::{DiscussionHealth, PullRequestHealth};

const AGE_BUCKET_LIMITS: [i64; 6] = [7, 30, 60, 90, 180, 365];

#[derive(Serialize)]
pub struct Record {
    pub id: i64,
    pub number: i32,
    pub title: String,
    pub url: String,
    pub open: bool,
    pub completed: bool,
    pub not_planned: bool,
    pub created_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
    pub age_days: i64,
    pub idle_days: i64,
    pub age_bucket: usize,
    pub ancient: bool,
    pub category: String,
    pub areas: Vec<String>,
    pub priority: Priority,
    pub reporter: Option<Person>,
    pub closer: Option<Person>,
    pub owners: Vec<Person>,
    pub milestone_id: Option<i32>,
    pub unresolved_dependencies: Option<i32>,
    pub comments: i32,
    pub in_period_opened: bool,
    pub in_period_closed: bool,
    pub resolution_days: Option<f64>,
}

impl Record {
    pub fn reporter_group(&self) -> Group {
        self.reporter
            .as_ref()
            .map_or(Group::Unknown, |person| person.group)
    }
    pub fn unassigned(&self) -> bool {
        self.owners.is_empty()
    }
    pub fn critical(&self) -> bool {
        self.priority == Priority::Critical
    }
}

#[derive(Clone, Serialize)]
pub struct RepositoryInfo {
    pub name: String,
    pub url: String,
}

/// Every repository present in the import (repository rows plus issue URLs),
/// deduplicated case-insensitively and sorted by name for the dropdown.
pub fn available_repositories(repositories: &[Repository], issues: &[Issue]) -> Vec<RepositoryInfo> {
    let mut known: BTreeMap<String, RepositoryInfo> = BTreeMap::new();
    for repo in repositories {
        known
            .entry(repo.full_name.to_ascii_lowercase())
            .or_insert_with(|| RepositoryInfo {
                name: repo.full_name.clone(),
                url: repo.html_url.clone(),
            });
    }
    for issue in issues.iter().filter(|issue| issue.pull_request.is_none()) {
        if let Some(name) = issue
            .repository_url
            .strip_prefix("https://api.github.com/repos/")
        {
            known
                .entry(name.to_ascii_lowercase())
                .or_insert_with(|| RepositoryInfo {
                    name: name.into(),
                    url: format!("https://github.com/{name}"),
                });
        }
    }
    known.into_values().collect()
}

pub fn select_repository(
    available: &[RepositoryInfo],
    issues: &[Issue],
    config: &Config,
    requested: Option<&str>,
) -> Option<RepositoryInfo> {
    let find = |name: &str| {
        available
            .iter()
            .find(|repo| repo.name.eq_ignore_ascii_case(name))
            .cloned()
    };
    if let Some(name) = requested.map(str::trim).filter(|name| !name.is_empty())
        && let Some(repo) = find(name)
    {
        return Some(repo);
    }
    if let Some(name) = config.repository.as_deref() {
        return Some(find(name).unwrap_or_else(|| RepositoryInfo {
            name: name.into(),
            url: format!("https://github.com/{name}"),
        }));
    }
    // Without configuration, show the repository with the most imported issues.
    let mut counts = BTreeMap::new();
    for issue in issues.iter().filter(|issue| issue.pull_request.is_none()) {
        if let Some(name) = issue
            .repository_url
            .strip_prefix("https://api.github.com/repos/")
        {
            *counts.entry(name.to_ascii_lowercase()).or_insert(0) += 1;
        }
    }
    let fallback = counts
        .into_iter()
        .max_by_key(|(name, count)| (*count, name.clone()))
        .map(|(name, _)| name);
    match fallback {
        Some(name) => find(&name).or_else(|| available.first().cloned()),
        None => available.first().cloned(),
    }
}

#[derive(Serialize)]
struct BacklogObservation {
    observed_at: DateTime<Utc>,
    issue_ids: Vec<i64>,
}

/// Alarm and card thresholds the dashboard needs to tone values consistently
/// with the backend; keep them here instead of hardcoding them in JavaScript.
#[derive(Serialize)]
struct Thresholds {
    unassigned_percent: f64,
    answer_rate_percent: f64,
    review_overdue_days: i64,
}

#[derive(Serialize)]
pub struct Report {
    repository: Option<RepositoryInfo>,
    repositories: Vec<RepositoryInfo>,
    last_sync: Option<String>,
    as_of: DateTime<Utc>,
    range: Range,
    observed_since: Option<DateTime<Utc>>,
    unit: Unit,
    intervals: Vec<Interval>,
    backlog_observations: Vec<Option<BacklogObservation>>,
    kpis: Kpis,
    thresholds: Thresholds,
    pr_health: PullRequestHealth,
    discussion_health: DiscussionHealth,
    alarms: Vec<Alarm>,
    contributors: Vec<Contributor>,
    ownership: Ownership,
    milestones: Vec<Milestone>,
    records: Vec<Record>,
}

#[derive(Serialize)]
struct Kpis {
    backlog: usize,
    backlog_snapshot_change: Option<i64>,
    completed: usize,
    completed_change_percent: Option<f64>,
    resolution: Distribution,
    previous_resolution: Distribution,
    resolution_change_percent: Option<f64>,
    critical: usize,
    critical_unassigned: usize,
    ancient: usize,
    ancient_days: i64,
    age_bucket_limits: &'static [i64],
    unassigned: usize,
    unassigned_bugs: usize,
    unassigned_ancient: usize,
    median_age: Option<f64>,
    min_resolution_sample: usize,
}

pub fn build(
    issues: Vec<Issue>,
    milestones: Vec<NullableMilestone>,
    pull_requests: Vec<PullRequest>,
    pull_request_feedback: Vec<PullRequestFeedback>,
    pr_history_backfilled: bool,
    discussions: Vec<Discussion>,
    repository: Option<RepositoryInfo>,
    repositories: Vec<RepositoryInfo>,
    last_sync: Option<String>,
    backlog: Vec<(String, Vec<i64>)>,
    config: &Config,
    query: &ReportQuery,
    now: DateTime<Utc>,
) -> Result<Report, &'static str> {
    let repo_path = repository
        .as_ref()
        .map(|repo| format!("https://api.github.com/repos/{}", repo.name));
    let issues: Vec<_> = issues
        .into_iter()
        .filter(|issue| {
            issue.pull_request.is_none()
                && repo_path
                    .as_ref()
                    .is_none_or(|url| issue.repository_url.eq_ignore_ascii_case(url))
        })
        .collect();
    let observed_since = issues.iter().map(|issue| issue.created_at.to_utc()).min();
    let repository_name = repository.as_ref().map(|repo| repo.name.as_str());
    let pull_requests: Vec<_> = pull_requests
        .iter()
        .filter(|pull| {
            repository_name.is_none_or(|name| pull.repository.eq_ignore_ascii_case(name))
        })
        .collect();
    let first_pr = pull_requests.iter().map(|pull| pull.created_at).min();
    let first_activity = observed_since.into_iter().chain(first_pr).min();
    let range = Range::new(query, now, first_activity)?;
    let records = records(issues, config, &range, now);
    let open: Vec<_> = records.iter().filter(|row| row.open).collect();
    let (unit, intervals) = intervals(&records, &range, observed_since);
    let mut snapshots: Vec<_> = backlog
        .into_iter()
        .filter_map(|(observed_at, issue_ids)| {
            let observed_at = DateTime::parse_from_rfc3339(&observed_at).ok()?.to_utc();
            Some(BacklogObservation {
                observed_at,
                issue_ids,
            })
        })
        .collect();
    snapshots.sort_by_key(|snapshot| snapshot.observed_at);
    let backlog_snapshot_change = snapshots
        .iter()
        .rev()
        .find(|snapshot| range.contains(snapshot.observed_at))
        .zip(
            snapshots
                .iter()
                .rev()
                .find(|snapshot| range.in_previous(snapshot.observed_at)),
        )
        .map(|(latest, previous)| latest.issue_ids.len() as i64 - previous.issue_ids.len() as i64);
    let backlog_observations = intervals
        .iter()
        .map(|interval| {
            snapshots
                .iter()
                .rev()
                .find(|snapshot| {
                    interval.from <= snapshot.observed_at && snapshot.observed_at < interval.until
                })
                .map(|snapshot| BacklogObservation {
                    observed_at: snapshot.observed_at,
                    issue_ids: snapshot.issue_ids.clone(),
                })
        })
        .collect();
    let previous_covered = range
        .previous
        .is_some_and(|(from, _)| observed_since.is_some_and(|first| first <= from));
    let completed = records
        .iter()
        .filter(|row| row.completed && row.in_period_closed)
        .count();
    let previous_completed = records
        .iter()
        .filter(|row| row.completed && row.closed_at.is_some_and(|date| range.in_previous(date)))
        .count();
    let resolution = distribution(
        records
            .iter()
            .filter(|row| row.in_period_closed)
            .filter_map(|row| row.resolution_days),
    );
    let previous_resolution = distribution(
        records
            .iter()
            .filter(|row| row.closed_at.is_some_and(|date| range.in_previous(date)))
            .filter_map(|row| row.resolution_days),
    );
    let resolution_change_percent = if previous_covered
        && resolution.sample.min(previous_resolution.sample) >= config.min_resolution_sample
    {
        change(resolution.p50.unwrap(), previous_resolution.p50.unwrap())
    } else {
        None
    };
    let kpis = Kpis {
        backlog: open.len(),
        backlog_snapshot_change,
        completed,
        completed_change_percent: previous_covered
            .then(|| change(completed as f64, previous_completed as f64))
            .flatten(),
        resolution,
        previous_resolution,
        resolution_change_percent,
        critical: open.iter().filter(|row| row.critical()).count(),
        critical_unassigned: open
            .iter()
            .filter(|row| row.critical() && row.unassigned())
            .count(),
        ancient: open.iter().filter(|row| row.ancient).count(),
        ancient_days: config.ancient_days,
        age_bucket_limits: &AGE_BUCKET_LIMITS,
        unassigned: open.iter().filter(|row| row.unassigned()).count(),
        unassigned_bugs: open
            .iter()
            .filter(|row| row.unassigned() && row.category == "Bugs")
            .count(),
        unassigned_ancient: open
            .iter()
            .filter(|row| row.unassigned() && row.ancient)
            .count(),
        median_age: distribution(open.iter().map(|row| row.age_days as f64)).p50,
        min_resolution_sample: config.min_resolution_sample,
    };
    let pr_contributors = pr_contributors::summarize(
        &pull_requests,
        &pull_request_feedback,
        &range,
        first_pr,
        pr_history_backfilled,
        now,
    );
    let pr_health =
        workstreams::pull_requests(&pull_requests, &range, unit, first_pr, pr_contributors, now);
    let discussion_health = workstreams::discussions(&discussions, repository_name, config, now);
    let milestones = summaries::milestones(&records, milestones, repo_path.as_deref(), now);
    let alarms = summaries::alarms(&records, &open, &milestones, &kpis, config, now);
    let contributors = summaries::contributors(&records);
    let ownership = summaries::ownership(&open);
    Ok(Report {
        repository,
        repositories,
        last_sync,
        as_of: now,
        range,
        observed_since,
        unit,
        intervals,
        backlog_observations,
        kpis,
        thresholds: Thresholds {
            unassigned_percent: config.unassigned_percent,
            answer_rate_percent: workstreams::AT_RISK_PERCENT,
            review_overdue_days: config.review_overdue_days,
        },
        pr_health,
        discussion_health,
        alarms,
        contributors,
        ownership,
        milestones,
        records,
    })
}

fn change(current: f64, previous: f64) -> Option<f64> {
    (previous > 0.0).then(|| (current - previous) / previous * 100.0)
}

fn records(issues: Vec<Issue>, config: &Config, range: &Range, now: DateTime<Utc>) -> Vec<Record> {
    let mut observed = BTreeMap::new();
    for issue in &issues {
        if let Some(user) = &issue.user {
            let identity = person(
                user.id,
                &user.login,
                &user.r#type,
                issue.author_association.as_ref(),
                config,
            );
            let date = issue.created_at;
            if identity.group != Group::Unknown
                && observed
                    .get(&identity.key)
                    .is_none_or(|(last, _)| date > *last)
            {
                observed.insert(identity.key, (date, identity.group));
            }
        }
    }
    let resolve = |id, login: &str, kind: &str, association: Option<&AuthorAssociation>| {
        let mut identity = person(id, login, kind, association, config);
        if identity.group == Group::Unknown
            && !identity.configured
            && association.is_none()
            && let Some((_, group)) = observed.get(&identity.key)
        {
            identity.group = *group;
        }
        identity
    };
    let mut records: Vec<_> = issues
        .into_iter()
        .map(|issue| {
            let open = issue.state == "open";
            let closed = issue.state == "closed";
            let created_at = issue.created_at.to_utc();
            let closed_at = if closed {
                issue.closed_at.map(|date| date.to_utc())
            } else {
                None
            };
            let completed = closed && issue.state_reason == Some(Some(StateReason::Completed));
            let not_planned = closed && issue.state_reason == Some(Some(StateReason::NotPlanned));
            let age_days = (now - created_at).num_days().max(0);
            let mut seen = BTreeSet::new();
            let mut owners: Vec<_> = issue
                .assignees
                .iter()
                .flatten()
                .map(|user| resolve(user.id, &user.login, &user.r#type, None))
                .filter(|person| seen.insert(person.key.clone()))
                .collect();
            if owners.is_empty()
                && let Some(user) = &issue.assignee
            {
                owners.push(resolve(user.id, &user.login, &user.r#type, None));
            }
            let reporter = issue.user.as_ref().map(|user| {
                resolve(
                    user.id,
                    &user.login,
                    &user.r#type,
                    issue.author_association.as_ref(),
                )
            });
            let closer = issue
                .closed_by
                .as_ref()
                .and_then(|user| user.as_ref())
                .map(|user| resolve(user.id, &user.login, &user.r#type, None));
            let labels = labels(&issue);
            let category = category(
                config,
                &labels,
                issue
                    .r#type
                    .as_ref()
                    .and_then(|value| value.as_ref())
                    .map_or("", |value| &value.name),
            )
            .to_owned();
            let areas = areas(config, &labels);
            let priority = priority(config, &labels);
            Record {
                id: issue.id,
                number: issue.number,
                title: issue.title,
                url: issue.html_url,
                open,
                completed,
                not_planned,
                created_at,
                closed_at,
                age_days,
                idle_days: (now - issue.updated_at.to_utc()).num_days().max(0),
                age_bucket: age_bucket(age_days),
                ancient: age_days > config.ancient_days,
                category,
                areas,
                priority,
                reporter,
                closer,
                owners,
                milestone_id: issue.milestone.as_ref().map(|milestone| milestone.id),
                unresolved_dependencies: issue
                    .issue_dependencies_summary
                    .as_deref()
                    .map(|summary| summary.blocked_by),
                comments: issue.comments,
                in_period_opened: range.contains(created_at),
                in_period_closed: closed_at.is_some_and(|date| range.contains(date)),
                resolution_days: closed_at
                    .filter(|date| completed && *date >= created_at)
                    .map(|date| (date - created_at).num_milliseconds() as f64 / 86_400_000.0),
            }
        })
        .collect();
    records.sort_by_key(|row| (row.priority, std::cmp::Reverse(row.age_days), row.number));
    records
}

fn age_bucket(days: i64) -> usize {
    AGE_BUCKET_LIMITS.partition_point(|limit| days > *limit)
}
