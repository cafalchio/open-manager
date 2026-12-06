use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Utc};
use reqwest::{StatusCode, Url};
use sea_orm::{EntityTrait, Iterable, PrimaryKeyToColumn, sea_query::OnConflict};
use serde::Deserialize;

use super::{ScrapeError, Scraper, next_page};
use crate::{
    db::Database,
    github_models::{PullRequest, PullRequestFeedback, UserLogin},
    models::pull_request_feedback,
};

#[derive(Deserialize)]
struct FeedbackEvent {
    user: Option<UserLogin>,
    created_at: Option<DateTime<Utc>>,
    submitted_at: Option<DateTime<Utc>>,
    state: Option<String>,
}

impl Scraper {
    pub(super) async fn sync_first_pr_feedback(
        &mut self,
        db: &Database,
        base: &Url,
        repository: &str,
    ) -> Result<(), ScrapeError> {
        let pulls = db.pull_requests().await.map_err(ScrapeError::SyncRecord)?;
        let stored: BTreeMap<_, _> = db
            .pull_request_feedback()
            .await
            .map_err(ScrapeError::SyncRecord)?
            .into_iter()
            .map(|feedback| (feedback.id, feedback))
            .collect();
        let mut first_pulls: Vec<_> = PullRequest::contributor_history(
            pulls
                .iter()
                .filter(|pull| pull.repository.eq_ignore_ascii_case(repository)),
        )
        .into_iter()
        .map(|(author, history)| (author, history[0]))
        .collect();
        first_pulls.sort_by_key(|(_, first)| stored.get(&first.id).map(|row| row.checked_at));
        for (author, first) in first_pulls {
            if stored.get(&first.id).is_some_and(|feedback| {
                feedback.checked_at >= first.updated_at
                    && (first.state != "open"
                        || (feedback.first_review_at.is_some()
                            && feedback.first_response_at.is_some()))
            }) {
                continue;
            }
            match self.first_pr_feedback(base, first, &author).await {
                Ok(feedback) => {
                    upsert!(
                        db.connection(),
                        pull_request_feedback,
                        [feedback],
                        "checked_at"
                    )
                    .map_err(ScrapeError::SyncRecord)?;
                }
                Err(ScrapeError::Status {
                    status: StatusCode::NOT_FOUND,
                    url,
                }) => {
                    log::warn!("first pull request feedback unavailable at {url}");
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    async fn first_pr_feedback(
        &mut self,
        base: &Url,
        pull: &PullRequest,
        author: &str,
    ) -> Result<PullRequestFeedback, ScrapeError> {
        let checked_at = Utc::now();
        let number = pull.number;
        let reviews = base
            .join(&format!("pulls/{number}/reviews?per_page=100"))
            .unwrap();
        let first_review_at = self
            .first_feedback_event(reviews, pull.created_at, author, |event| {
                event
                    .submitted_at
                    .filter(|_| event.state.as_deref() != Some("PENDING"))
            })
            .await?;
        let mut first_response_at = first_review_at;
        for path in [
            format!("issues/{number}/comments"),
            format!("pulls/{number}/comments"),
        ] {
            let endpoint = base.join(&format!("{path}?per_page=100")).unwrap();
            let first_comment = self
                .first_feedback_event(endpoint, pull.created_at, author, |event| event.created_at)
                .await?;
            first_response_at = first_response_at.into_iter().chain(first_comment).min();
        }
        Ok(PullRequestFeedback {
            id: pull.id,
            checked_at,
            first_review_at,
            first_response_at,
        })
    }

    async fn first_feedback_event(
        &mut self,
        endpoint: Url,
        opened_at: DateTime<Utc>,
        author: &str,
        timestamp: impl Fn(FeedbackEvent) -> Option<DateTime<Utc>>,
    ) -> Result<Option<DateTime<Utc>>, ScrapeError> {
        let mut pages_seen = HashSet::new();
        let mut next = Some(endpoint.clone());
        let mut first = None;
        while let Some(url) = next {
            let response = self.get_page(&endpoint, &mut pages_seen, &url).await?;
            next = next_page(&url, response.headers())?;
            if response.status() == StatusCode::NO_CONTENT {
                continue;
            }
            let events: Vec<FeedbackEvent> = response
                .json()
                .await
                .map_err(|source| ScrapeError::Request { url, source })?;
            let earliest = events
                .into_iter()
                .filter(|event| {
                    event
                        .user
                        .as_ref()
                        .and_then(UserLogin::human_login)
                        .is_some_and(|login| login != author)
                })
                .filter_map(&timestamp)
                .filter(|date| *date >= opened_at)
                .min();
            first = first.into_iter().chain(earliest).min();
        }
        Ok(first)
    }
}
