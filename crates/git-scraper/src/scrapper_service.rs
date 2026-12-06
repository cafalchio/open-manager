use std::{collections::HashSet, time::Duration};

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url, header};
use sea_orm::{EntityTrait, Iterable, PrimaryKeyToColumn, TransactionTrait, sea_query::OnConflict};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep_until};

use crate::{
    db::Database,
    github_models::{Discussion, Issue, PullRequest, Repository},
    models::{discussions, issues, milestones, pull_requests, repositories},
};

const REQUEST_INTERVAL: Duration = Duration::from_millis(200);
const DISCUSSIONS_QUERY: &str = r#"
    query Discussions($owner: String!, $repo: String!, $cursor: String) {
        repository(owner: $owner, name: $repo) {
            discussions(first: 100, after: $cursor, orderBy: {field: UPDATED_AT, direction: DESC}) {
                nodes {
                    id number title body url createdAt updatedAt closedAt answerChosenAt
                    author { login }
                    category { name }
                    comments(first: 50) { nodes { createdAt author { login } } }
                    answer { createdAt author { login } }
                }
                pageInfo { hasNextPage endCursor }
            }
        }
    }
"#;

macro_rules! upsert {
    ($connection:expr, $table:ident, $rows:expr $(, $updated_field:literal)?) => {
        $table::Entity::insert_many($rows.into_iter().map($table::ActiveModel::from))
            .on_conflict(
                OnConflict::columns(
                    $table::PrimaryKey::iter().map(PrimaryKeyToColumn::into_column),
                )
                .update_column($table::Column::Data)
                $(.action_and_where(sea_orm::sea_query::Expr::cust(format!(
                    "julianday(json_extract(excluded.data, '$.{0}')) >= julianday(json_extract(data, '$.{0}'))",
                    $updated_field,
                ))))?
                .to_owned(),
            )
            .try_insert()
            .exec_without_returning($connection)
            .await
    };
}

mod feedback;

#[derive(Debug, thiserror::Error)]
pub enum ScrapeError {
    #[error("invalid GitHub repository owner or name")]
    InvalidRepository,
    #[error("could not access synchronization state: {0}")]
    SyncRecord(#[source] sea_orm::DbErr),
    #[error("invalid GitHub token")]
    InvalidToken,
    #[error("could not initialize GitHub HTTP client: {0}")]
    Client(reqwest::Error),
    #[error("GitHub request failed for {url}: {source}")]
    Request { url: Url, source: reqwest::Error },
    #[error("GitHub returned {status} for {url}")]
    Status { url: Url, status: StatusCode },
    #[error("invalid or repeated GitHub pagination link on {0}")]
    Pagination(Url),
    #[error("invalid or repeated GitHub Discussions pagination cursor")]
    DiscussionPagination,
    #[error("GitHub Discussions GraphQL request failed: {0}")]
    Graphql(String),
    #[error("could not import GitHub response from {url}: {source}")]
    Import { url: Url, source: Box<ImportError> },
}

impl ScrapeError {
    fn import(url: &Url, source: impl Into<ImportError>) -> Self {
        Self::Import {
            url: url.clone(),
            source: Box::new(source.into()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("invalid GitHub response: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
}

/// One sequential GitHub request stream. Reuse it across repository imports to
/// keep request starts at least 200 milliseconds apart across imports as well.
pub struct Scraper {
    client: Client,
    next_request: Option<Instant>,
    authenticated: bool,
}

impl Scraper {
    pub fn new(token: Option<&str>) -> Result<Self, ScrapeError> {
        let token = token.filter(|token| !token.trim().is_empty());
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::ACCEPT,
            header::HeaderValue::from_static("application/vnd.github+json"),
        );
        headers.insert(
            "x-github-api-version",
            header::HeaderValue::from_static("2022-11-28"),
        );
        if let Some(token) = token {
            let mut auth = header::HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| ScrapeError::InvalidToken)?;
            auth.set_sensitive(true);
            headers.insert(header::AUTHORIZATION, auth);
        }
        let client = Client::builder()
            .user_agent("git-analysis")
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(ScrapeError::Client)?;
        Ok(Self {
            client,
            next_request: None,
            authenticated: token.is_some(),
        })
    }

    /// Import issues, pull requests, and discussions for one repository.
    /// The first pass imports full history. Later passes resume from successful
    /// synchronization checkpoints.
    /// An unauthenticated run imports public issues and pull requests.
    /// Discussions require an authenticated GitHub client and have their own checkpoint.
    /// A failed page ends the pass. Committed pages can be upserted on a rerun.
    ///
    /// ```no_run
    /// use git_scraper::{db::Database, scrapper_service::Scraper};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let db = Database::new("repos/owner/repo.db").await?;
    /// let token = std::env::var("GITHUB_TOKEN").ok();
    /// let mut scraper = Scraper::new(token.as_deref())?;
    /// scraper.scrape_repository(&db, "owner", "repo").await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn scrape_repository(
        &mut self,
        db: &Database,
        owner: &str,
        repo: &str,
    ) -> Result<(), ScrapeError> {
        let api = Url::parse("https://api.github.com/").unwrap();
        self.scrape_at(db, &api, owner, repo).await
    }

    async fn scrape_at(
        &mut self,
        db: &Database,
        api: &Url,
        owner: &str,
        repo: &str,
    ) -> Result<(), ScrapeError> {
        validate_repository(owner, repo)?;
        let started_at = Utc::now();
        log::info!("Starting scrape for {owner}/{repo}");
        if !self.authenticated {
            log::info!("{owner}/{repo}: using unauthenticated GitHub REST API for public data");
        }
        let repository = api.join(&format!("repos/{owner}/{repo}")).unwrap();
        let mut metadata: Repository = self
            .send_json(&repository, self.client.get(repository.clone()))
            .await?;
        metadata.temp_clone_token = None;
        let has_issues = metadata.has_issues;
        let has_pull_requests = metadata.has_pull_requests != Some(false);
        let has_discussions = metadata.has_discussions != Some(false);
        let full_name = metadata.full_name.clone();
        let repository_url = metadata.url.clone();
        let previous_start = db
            .sync_started_at(&full_name)
            .await
            .map_err(ScrapeError::SyncRecord)?;
        let since = sync_cutoff(started_at, previous_start);
        match since {
            Some(since) => log::info!(
                "{full_name}: fetching updates since {}",
                since.to_rfc3339_opts(SecondsFormat::Secs, true)
            ),
            None => log::info!("{full_name}: first pass, importing full history"),
        }
        upsert!(db.connection(), repositories, [metadata])
            .map_err(|error| ScrapeError::import(&repository, error))?;

        let discussion_result = if has_discussions && self.authenticated {
            self.sync_discussions(db, api, owner, repo, &full_name, started_at, previous_start)
                .await
                .inspect_err(|error| log::error!("{full_name}: {error}"))
                .map(|()| true)
        } else {
            if has_discussions {
                log::info!(
                    "{full_name}: skipping discussions because GITHUB_TOKEN is unset or blank"
                );
            }
            Ok(false)
        };

        let mut base = repository;
        base.path_segments_mut().unwrap().push("");
        let backlog = if has_issues {
            let url = if let Some(since) = since {
                let mut url = base.join("issues?state=all&per_page=100").unwrap();
                url.query_pairs_mut()
                    .append_pair("since", &since.to_rfc3339_opts(SecondsFormat::Secs, true))
                    .append_pair("sort", "updated")
                    .append_pair("direction", "asc");
                url
            } else {
                log::info!("{full_name}: importing open issues for the initial backlog");
                self.scrape_endpoint(
                    db,
                    base.join("issues?state=open&per_page=100").unwrap(),
                    Table::Issues,
                )
                .await?;
                base.join("issues?state=closed&per_page=100").unwrap()
            };
            log::info!("{full_name}: importing issues");
            self.scrape_endpoint(db, url, Table::Issues).await?;
            let open_ids = db
                .open_issue_ids(&repository_url)
                .await
                .map_err(ScrapeError::SyncRecord)?;
            Some((Utc::now().to_rfc3339(), open_ids))
        } else {
            None
        };
        if has_pull_requests {
            let previous_pr_start = db
                .pull_requests_started_at(&full_name)
                .await
                .map_err(ScrapeError::SyncRecord)?;
            let pr_since = sync_cutoff(started_at, previous_pr_start);
            if pr_since.is_some() {
                log::info!("{full_name}: importing updated pull requests");
            } else {
                log::info!("{full_name}: backfilling pull request history");
            }
            self.scrape_endpoint(
                db,
                base.join("pulls?state=all&per_page=100&sort=updated&direction=desc")
                    .unwrap(),
                Table::PullRequests {
                    repository: &full_name,
                    since: pr_since,
                },
            )
            .await?;
        }
        db.record_successful_sync(
            &full_name,
            started_at,
            discussion_result?,
            has_pull_requests,
            backlog,
        )
        .await
        .map_err(ScrapeError::SyncRecord)?;
        log::info!("{full_name}: scrape complete, checkpoint saved");
        if has_pull_requests
            && self.authenticated
            && let Err(error) = self.sync_first_pr_feedback(db, &base, &full_name).await
        {
            log::warn!("{full_name}: first pull request feedback sync incomplete: {error}");
        }
        Ok(())
    }

    async fn send(&mut self, url: &Url, request: RequestBuilder) -> Result<Response, ScrapeError> {
        if let Some(ready_at) = self.next_request {
            sleep_until(ready_at).await;
        }
        self.next_request = Some(Instant::now() + REQUEST_INTERVAL);
        let response = request
            .send()
            .await
            .map_err(|source| ScrapeError::Request {
                url: url.clone(),
                source,
            })?;
        if !response.status().is_success() {
            return Err(ScrapeError::Status {
                url: url.clone(),
                status: response.status(),
            });
        }
        Ok(response)
    }

    async fn send_json<T: DeserializeOwned>(
        &mut self,
        url: &Url,
        request: RequestBuilder,
    ) -> Result<T, ScrapeError> {
        self.send(url, request)
            .await?
            .json()
            .await
            .map_err(|source| ScrapeError::Request {
                url: url.clone(),
                source,
            })
    }

    async fn scrape_endpoint(
        &mut self,
        db: &Database,
        endpoint: Url,
        table: Table<'_>,
    ) -> Result<(), ScrapeError> {
        let mut pages_seen = HashSet::new();
        let mut next = Some(endpoint.clone());
        while let Some(url) = next {
            let response = self.get_page(&endpoint, &mut pages_seen, &url).await?;
            let request_error = |source| ScrapeError::Request {
                url: url.clone(),
                source,
            };
            if response.status() == StatusCode::NO_CONTENT {
                next = next_page(&url, response.headers())?;
                continue;
            }
            let headers = response.headers().clone();
            let bytes = response.bytes().await.map_err(request_error)?;
            let reached_cutoff = import_page(db, table, &bytes)
                .await
                .map_err(|source| ScrapeError::import(&url, source))?;
            if reached_cutoff {
                break;
            }
            next = next_page(&url, &headers)?;
        }
        Ok(())
    }

    async fn get_page(
        &mut self,
        endpoint: &Url,
        pages_seen: &mut HashSet<Url>,
        url: &Url,
    ) -> Result<Response, ScrapeError> {
        if url.origin() != endpoint.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || !pages_seen.insert(url.clone())
        {
            return Err(ScrapeError::Pagination(url.clone()));
        }
        self.send(url, self.client.get(url.clone())).await
    }

    async fn sync_discussions(
        &mut self,
        db: &Database,
        api: &Url,
        owner: &str,
        repo: &str,
        full_name: &str,
        started_at: DateTime<Utc>,
        previous_start: Option<DateTime<Utc>>,
    ) -> Result<(), ScrapeError> {
        let endpoint = api.join("graphql").unwrap();
        let previous_discussions = db
            .discussions_started_at(full_name, previous_start)
            .await
            .map_err(ScrapeError::SyncRecord)?;
        let since = sync_cutoff(started_at, previous_discussions);
        match since {
            Some(since) => log::info!(
                "{full_name}: importing discussions updated since {}",
                since.to_rfc3339_opts(SecondsFormat::Secs, true)
            ),
            None => log::info!("{full_name}: importing discussion history"),
        }
        let mut cursor = None::<String>;
        let mut cursors_seen = HashSet::new();
        let mut imported = 0;
        loop {
            let request = self.client.post(endpoint.clone()).json(&json!({
                "query": DISCUSSIONS_QUERY,
                "variables": { "owner": owner, "repo": repo, "cursor": cursor },
            }));
            let response: DiscussionResponse = self.send_json(&endpoint, request).await?;
            let page = response.into_page()?;
            let mut posts: Vec<_> = page.nodes.into_iter().flatten().collect();
            let reached_cutoff = since.is_some_and(|since| {
                trim_older_rows(&mut posts, since, |post| post.updated_at)
            });
            imported += posts.len();
            cursor = if !reached_cutoff && page.page_info.has_next_page {
                Some(
                    page.page_info
                        .end_cursor
                        .filter(|cursor| !cursor.is_empty() && cursors_seen.insert(cursor.clone()))
                        .ok_or(ScrapeError::DiscussionPagination)?,
                )
            } else {
                None
            };
            let posts = posts.into_iter().map(|mut post| {
                post.repository = full_name.to_owned();
                post
            });
            upsert!(db.connection(), discussions, posts, "updatedAt")
                .map_err(|error| ScrapeError::import(&endpoint, error))?;
            if cursor.is_none() {
                log::info!("{full_name}: processed {imported} discussions");
                return Ok(());
            }
        }
    }
}

fn sync_cutoff(
    started_at: DateTime<Utc>,
    previous_start: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    // No checkpoint means a full first import. GitHub timestamps have second
    // precision and the Issues filter is exclusive, so step back one second.
    previous_start.map(|start| start.min(started_at) - TimeDelta::seconds(1))
}

fn validate_repository(owner: &str, repo: &str) -> Result<(), ScrapeError> {
    for component in [owner, repo] {
        if component.is_empty()
            || matches!(component, "." | "..")
            || !component
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        {
            return Err(ScrapeError::InvalidRepository);
        }
    }
    Ok(())
}

fn next_page(url: &Url, headers: &header::HeaderMap) -> Result<Option<Url>, ScrapeError> {
    let invalid = || ScrapeError::Pagination(url.clone());
    for value in headers.get_all(header::LINK) {
        let mut links = value.to_str().map_err(|_| invalid())?.trim();
        while !links.is_empty() {
            let link = links.strip_prefix('<').ok_or_else(invalid)?;
            let (target, parameters) = link.split_once('>').ok_or_else(invalid)?;
            let (parameters, remaining) = parameters.split_once(',').unwrap_or((parameters, ""));
            let is_next = parameters.split(';').any(|parameter| {
                parameter
                    .trim()
                    .split_once('=')
                    .is_some_and(|(key, value)| {
                        key.trim().eq_ignore_ascii_case("rel")
                            && value
                                .trim()
                                .trim_matches('"')
                                .split_ascii_whitespace()
                                .any(|rel| rel == "next")
                    })
            });
            if is_next {
                let mut next = url.join(target).map_err(|_| invalid())?;
                next.set_fragment(None);
                return Ok(Some(next));
            }
            links = remaining.trim();
        }
    }
    Ok(None)
}

#[derive(Clone, Copy)]
enum Table<'a> {
    Issues,
    PullRequests {
        repository: &'a str,
        since: Option<DateTime<Utc>>,
    },
}

fn trim_older_rows<T>(
    rows: &mut Vec<T>,
    since: DateTime<Utc>,
    updated_at: impl Fn(&T) -> DateTime<Utc>,
) -> bool {
    // Both feeds are ordered newest first by GitHub.
    if let Some(first_old) = rows.iter().position(|row| updated_at(row) < since) {
        rows.truncate(first_old);
        return true;
    }
    false
}

async fn import_page(db: &Database, table: Table<'_>, bytes: &[u8]) -> Result<bool, ImportError> {
    match table {
        Table::Issues => {
            // The Issues API includes PR stubs. The Pulls API supplies the PR records.
            let rows: Vec<Value> = serde_json::from_slice(bytes)?;
            let issues: Vec<Issue> = rows
                .into_iter()
                .filter(|row| !row.is_null() && row["pull_request"].is_null())
                .map(serde_json::from_value)
                .collect::<Result<_, _>>()?;
            let embedded_milestones = issues
                .iter()
                .filter_map(|issue| issue.milestone.as_deref().cloned());
            let tx = db.connection().begin().await?;
            upsert!(&tx, milestones, embedded_milestones)?;
            upsert!(&tx, issues, issues, "updated_at")?;
            tx.commit().await?;
            Ok(false)
        }
        Table::PullRequests { repository, since } => {
            let pull_requests: Vec<Option<PullRequest>> = serde_json::from_slice(bytes)?;
            let mut pull_requests: Vec<_> = pull_requests.into_iter().flatten().collect();
            let reached_cutoff = since.is_some_and(|since| {
                trim_older_rows(&mut pull_requests, since, |pull| pull.updated_at)
            });
            let rows = pull_requests.into_iter().map(|mut pull_request| {
                pull_request.repository = repository.to_owned();
                pull_request
            });
            upsert!(db.connection(), pull_requests, rows, "updated_at")?;
            Ok(reached_cutoff)
        }
    }
}

#[derive(Deserialize)]
struct DiscussionResponse {
    data: Option<DiscussionData>,
    #[serde(default)]
    errors: Vec<GraphqlError>,
}

impl DiscussionResponse {
    fn into_page(self) -> Result<DiscussionPage, ScrapeError> {
        if !self.errors.is_empty() {
            let messages: Vec<_> = self.errors.into_iter().map(|error| error.message).collect();
            return Err(ScrapeError::Graphql(messages.join("; ")));
        }
        self.data
            .and_then(|data| data.repository)
            .map(|repository| repository.discussions)
            .ok_or_else(|| ScrapeError::Graphql("repository data is missing".into()))
    }
}

#[derive(Deserialize)]
struct GraphqlError {
    message: String,
}

#[derive(Deserialize)]
struct DiscussionData {
    repository: Option<DiscussionRepository>,
}

#[derive(Deserialize)]
struct DiscussionRepository {
    discussions: DiscussionPage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiscussionPage {
    nodes: Vec<Option<Discussion>>,
    page_info: DiscussionPageInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiscussionPageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

/// Endpoints used by the scraper, including repository metadata for the dashboard.
pub const ENDPOINT_TEMPLATES: &[&str] = &[
    "https://api.github.com/repos/{owner}/{repo}",
    "https://api.github.com/repos/{owner}/{repo}/issues?state=all&per_page=100",
    "https://api.github.com/repos/{owner}/{repo}/pulls?state=all&per_page=100",
    "https://api.github.com/graphql",
];

#[cfg(test)]
mod tests;
