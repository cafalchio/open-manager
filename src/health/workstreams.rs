//! Pull request and discussion health summaries for the dashboard header cards.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use git_scraper::github_models::{Discussion, PullRequest};
use serde::Serialize;

use super::{
    config::{Config, Group, person},
    history::{Range, Unit, buckets, distribution},
    pr_contributors::Contributors,
};

/// Acceptance and answer rates below this percentage mark a workstream at risk.
/// Shared with the dashboard so card tones and badges use one threshold.
pub(super) const AT_RISK_PERCENT: f64 = 70.0;

#[derive(Serialize)]
pub struct PrFlowPoint {
    date: DateTime<Utc>,
    has_history: bool,
    partial: bool,
    opened: usize,
    merged: usize,
    closed_unmerged: usize,
}

/// One open non-draft PR waiting for review, for the attention list.
#[derive(Serialize)]
pub struct ReviewItem {
    number: i32,
    title: String,
    url: String,
    author: Option<String>,
    waiting_days: i64,
    blocked: bool,
}

#[derive(Serialize)]
pub struct PullRequestHealth {
    imported: usize,
    open: usize,
    merged: usize,
    merge_time: Option<f64>,
    awaiting_review: usize,
    blocked: usize,
    acceptance: Option<f64>,
    at_risk: bool,
    /// Non-draft open PRs are more than half of the open queue: review capacity
    /// is the bottleneck, even when nothing is blocked or failing acceptance.
    review_pressure: bool,
    /// Open non-draft PRs, oldest first, so the dashboard can link the ones
    /// waiting past the review threshold straight to GitHub.
    review_queue: Vec<ReviewItem>,
    flow: Vec<PrFlowPoint>,
    contributors: Contributors,
}

/// Open and blocked counts describe the current state; merged, merge time and
/// acceptance describe the selected period. `mergeable_state` is the only
/// review signal the Pulls list API supplies, so open non-draft PRs stand in
/// for "awaiting review".
pub fn pull_requests(
    pulls: &[&PullRequest],
    range: &Range,
    unit: Unit,
    observed_since: Option<DateTime<Utc>>,
    contributors: Contributors,
    now: DateTime<Utc>,
) -> PullRequestHealth {
    let open: Vec<_> = pulls
        .iter()
        .filter(|pull| pull.state == "open")
        .collect();
    let merged: Vec<_> = pulls
        .iter()
        .filter(|pull| pull.merged_at.is_some_and(|date| range.contains(date)))
        .collect();
    let closed_unmerged = pulls
        .iter()
        .filter(|pull| {
            pull.merged_at.is_none() && pull.closed_at.is_some_and(|date| range.contains(date))
        })
        .count();
    let decided = merged.len() + closed_unmerged;
    let acceptance = (decided > 0).then(|| 100.0 * merged.len() as f64 / decided as f64);
    let blocked = open
        .iter()
        .filter(|pull| {
            pull.mergeable_state
                .as_deref()
                .is_some_and(|state| state == "blocked" || state == "dirty")
        })
        .count();
    let merge_time = distribution(merged.iter().filter_map(|pull| {
        let merged_at = pull.merged_at?;
        (merged_at >= pull.created_at).then(|| {
            (merged_at - pull.created_at).num_milliseconds() as f64 / 86_400_000.0
        })
    }))
    .p50;
    let flow = observed_since
        .into_iter()
        .flat_map(|first| buckets(range, unit, first))
        .map(|bucket| {
            let within = |date| bucket.from <= date && date < bucket.until;
            PrFlowPoint {
                date: bucket.from,
                has_history: bucket.has_history,
                partial: bucket.partial,
                opened: pulls.iter().filter(|pull| within(pull.created_at)).count(),
                merged: pulls
                    .iter()
                    .filter(|pull| pull.merged_at.is_some_and(within))
                    .count(),
                closed_unmerged: pulls
                    .iter()
                    .filter(|pull| pull.merged_at.is_none() && pull.closed_at.is_some_and(within))
                    .count(),
            }
        })
        .collect();
    let awaiting_review = open.iter().filter(|pull| !pull.draft).count();
    let mut review_queue: Vec<_> = open
        .iter()
        .filter(|pull| !pull.draft)
        .map(|pull| ReviewItem {
            number: pull.number,
            title: pull.title.clone(),
            url: pull.html_url.clone(),
            author: pull.user.as_ref().map(|user| user.login.clone()),
            waiting_days: (now - pull.created_at).num_days().max(0),
            blocked: pull
                .mergeable_state
                .as_deref()
                .is_some_and(|state| state == "blocked" || state == "dirty"),
        })
        .collect();
    review_queue.sort_by_key(|item| (std::cmp::Reverse(item.waiting_days), item.number));
    PullRequestHealth {
        imported: pulls.len(),
        open: open.len(),
        merged: merged.len(),
        merge_time,
        awaiting_review,
        blocked,
        acceptance,
        at_risk: blocked > 0 || acceptance.is_some_and(|percent| percent < AT_RISK_PERCENT),
        review_pressure: awaiting_review * 2 > open.len(),
        review_queue,
        flow,
        contributors,
    }
}

/// One open discussion without a chosen answer, for the attention list.
#[derive(Serialize)]
pub struct DiscussionItem {
    number: i32,
    title: String,
    url: String,
    author: Option<String>,
    age_days: i64,
    comments: usize,
}

#[derive(Serialize)]
pub struct DiscussionHealth {
    imported: usize,
    discussions: usize,
    unanswered: usize,
    first_response: Option<f64>,
    answer_rate: Option<f64>,
    participants: usize,
    external_answers: Option<f64>,
    at_risk: bool,
    /// Unanswered open discussions in age buckets: 0-7, 8-30, 31+ days.
    unanswered_age: Vec<usize>,
    /// Unanswered open discussions, oldest first, with direct GitHub links.
    unanswered_posts: Vec<DiscussionItem>,
}

/// All imported discussions for the repository, independent of the reporting
/// period: discussion volume is small enough that period slices hide the
/// unanswered backlog. First response uses the earliest comment or answer.
pub fn discussions(
    posts: &[Discussion],
    repository: Option<&str>,
    config: &Config,
    now: DateTime<Utc>,
) -> DiscussionHealth {
    let posts: Vec<_> = posts
        .iter()
        .filter(|post| {
            repository.is_none_or(|name| post.repository.eq_ignore_ascii_case(name))
        })
        .collect();
    let answered: Vec<_> = posts
        .iter()
        .filter(|post| post.answer_chosen_at.is_some() || post.answer.is_some())
        .collect();
    let answer_rate = (!posts.is_empty()).then(|| 100.0 * answered.len() as f64 / posts.len() as f64);
    let first_response = distribution(posts.iter().filter_map(|post| {
        let first = post
            .comments
            .iter()
            .map(|comment| comment.created_at)
            .chain(post.answer.as_ref().map(|answer| answer.created_at))
            .filter(|date| *date >= post.created_at)
            .min()?;
        Some((first - post.created_at).num_milliseconds() as f64 / 3_600_000.0)
    }))
    .p50;
    let mut participants = BTreeSet::new();
    for post in &posts {
        for login in post
            .author
            .iter()
            .chain(post.comments.iter().filter_map(|comment| comment.author.as_ref()))
            .chain(post.answer.iter().filter_map(|answer| answer.author.as_ref()))
        {
            participants.insert(login.login.to_ascii_lowercase());
        }
    }
    let external_answers = answered.iter().filter_map(|post| {
        let author = post.answer.as_ref()?.author.as_ref()?;
        Some(matches!(
            person(0, &author.login, "User", None, config).group,
            Group::External | Group::Unknown
        ))
    });
    let external: Vec<bool> = external_answers.collect();
    let external_percent =
        (!external.is_empty()).then(|| 100.0 * external.iter().filter(|value| **value).count() as f64 / external.len() as f64);
    let unanswered: Vec<_> = posts
        .iter()
        .filter(|post| post.closed_at.is_none() && post.answer_chosen_at.is_none() && post.answer.is_none())
        .collect();
    let mut unanswered_age = vec![0; 3];
    let mut unanswered_posts: Vec<_> = unanswered
        .iter()
        .map(|post| {
            let days = (now - post.created_at).num_days().max(0);
            unanswered_age[[7, 30].partition_point(|limit| days > *limit)] += 1;
            DiscussionItem {
                number: post.number,
                title: post.title.clone(),
                url: post.url.clone(),
                author: post.author.as_ref().map(|user| user.login.clone()),
                age_days: days,
                comments: post.comments.len(),
            }
        })
        .collect();
    unanswered_posts.sort_by_key(|item| (std::cmp::Reverse(item.age_days), item.number));
    DiscussionHealth {
        imported: posts.len(),
        discussions: posts.len(),
        unanswered: unanswered.len(),
        first_response,
        answer_rate,
        participants: participants.len(),
        external_answers: external_percent,
        at_risk: answer_rate.is_some_and(|percent| percent < AT_RISK_PERCENT),
        unanswered_age,
        unanswered_posts,
    }
}
