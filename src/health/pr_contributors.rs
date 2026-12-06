use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, Utc};
use git_scraper::github_models::{PullRequest, PullRequestFeedback};
use serde::Serialize;

use super::history::{Distribution, Range, Unit, buckets, distribution};

#[derive(Serialize)]
pub(super) struct Contributors {
    history_backfilled: bool,
    total: Metrics,
    months: Vec<Month>,
}

#[derive(Serialize)]
struct Month {
    date: NaiveDate,
    has_history: bool,
    partial: bool,
    #[serde(flatten)]
    metrics: Metrics,
}

#[derive(Default, Serialize)]
struct Metrics {
    first_time: usize,
    returned: usize,
    one_pr: usize,
    feedback_checked: usize,
    reviewed: usize,
    responded: usize,
    awaiting_response: usize,
    first_response_hours: Distribution,
}

struct Newcomer<'a> {
    first: &'a PullRequest,
    returned: bool,
    feedback: Option<&'a PullRequestFeedback>,
}

pub(super) fn summarize(
    pulls: &[&PullRequest],
    feedback: &[PullRequestFeedback],
    range: &Range,
    observed_since: Option<DateTime<Utc>>,
    history_backfilled: bool,
    now: DateTime<Utc>,
) -> Contributors {
    let feedback: BTreeMap<_, _> = feedback.iter().map(|row| (row.id, row)).collect();
    let newcomers: Vec<_> = PullRequest::contributor_history(pulls.iter().copied())
        .into_values()
        .filter_map(|history| {
            let first = history[0];
            range.contains(first.created_at).then(|| Newcomer {
                first,
                returned: history
                    .get(1)
                    .is_some_and(|second| range.contains(second.created_at)),
                feedback: feedback.get(&first.id).copied().filter(|row| {
                    first.updated_at <= row.checked_at && row.checked_at <= now
                }),
            })
        })
        .collect();
    let total = metrics(newcomers.iter(), now);
    let months = observed_since
        .into_iter()
        .flat_map(|first| buckets(range, Unit::Month, first))
        .map(|bucket| Month {
            date: bucket.date,
            has_history: bucket.has_history,
            partial: bucket.partial,
            metrics: metrics(
                newcomers.iter().filter(|row| {
                    bucket.from <= row.first.created_at && row.first.created_at < bucket.until
                }),
                now,
            ),
        })
        .collect();
    Contributors { history_backfilled, total, months }
}

fn metrics<'a>(newcomers: impl Iterator<Item = &'a Newcomer<'a>>, now: DateTime<Utc>) -> Metrics {
    let mut totals = Metrics::default();
    let mut response_hours = Vec::new();
    for row in newcomers {
        totals.first_time += 1;
        if row.returned {
            totals.returned += 1;
        } else {
            totals.one_pr += 1;
        }

        let Some(feedback) = row.feedback else {
            continue;
        };
        let valid_event = |date| row.first.created_at <= date && date <= now;
        totals.feedback_checked += 1;
        totals.reviewed += usize::from(feedback.first_review_at.is_some_and(valid_event));
        if let Some(first_response) = feedback.first_response_at.filter(|date| valid_event(*date)) {
            totals.responded += 1;
            response_hours.push(
                (first_response - row.first.created_at).num_milliseconds() as f64 / 3_600_000.0,
            );
        } else if row.first.state == "open" {
            totals.awaiting_response += 1;
        }
    }
    totals.first_response_hours = distribution(response_hours);
    totals
}
