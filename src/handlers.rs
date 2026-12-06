use std::{collections::BTreeSet, fmt::Display, sync::Arc};

use axum::{
    Json,
    extract::{Query, State},
    http::{StatusCode, header},
    response::Html,
};
use chrono::Utc;
use git_scraper::{
    db::Database,
    repository_storage::{RepositoryName, RepositoryStorage},
};

use crate::health::{self, Config, Report, ReportQuery, RepositoryInfo};

#[cfg(test)]
mod tests;

pub enum ReportDatabases {
    Shared(Database),
    PerRepository {
        storage: RepositoryStorage,
        preferred: Vec<RepositoryName>,
    },
}

impl ReportDatabases {
    pub async fn load() -> Result<Self, Box<dyn std::error::Error>> {
        if let Some(path) = std::env::var_os("DATABASE_PATH") {
            return Ok(Self::Shared(Database::new(path).await?));
        }
        let storage = RepositoryStorage::from_env();
        let preferred = std::env::var("GITHUB_REPOSITORY")
            .unwrap_or_default()
            .split(',')
            .filter_map(RepositoryName::parse)
            .collect();
        Ok(Self::PerRepository { storage, preferred })
    }
}

pub async fn dashboard() -> Html<&'static str> {
    Html(include_str!("../frontend/index.html"))
}

pub async fn stylesheet() -> ([(header::HeaderName, &'static str); 1], &'static str) {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../frontend/dashboard.css"),
    )
}

pub async fn script() -> ([(header::HeaderName, &'static str); 1], &'static str) {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../frontend/dashboard.js"),
    )
}

pub async fn health(
    State(databases): State<Arc<ReportDatabases>>,
    Query(query): Query<ReportQuery>,
) -> Result<Json<Report>, (StatusCode, String)> {
    let config = Config::load().map_err(|err| report_error(err))?;
    let repository_db;
    let (db, issues, repository, available) = match &*databases {
        ReportDatabases::Shared(db) => {
            let issues = db.issues().await.map_err(report_error)?;
            let repositories = db.repositories().await.map_err(report_error)?;
            let available = health::available_repositories(&repositories, &issues);
            let requested = query
                .repo
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty());
            if requested.is_some_and(|name| {
                !available
                    .iter()
                    .any(|repo| repo.name.eq_ignore_ascii_case(name))
            }) {
                return Err(repository_not_found());
            }
            let repository = health::select_repository(&available, &issues, &config, requested);
            (Some(db), issues, repository, available)
        }
        ReportDatabases::PerRepository { storage, preferred } => {
            let (selected, available) =
                select_database(storage, preferred, &config, &query).await?;
            let (repository, selected_db) = selected.unzip();
            repository_db = selected_db;
            let db = repository_db.as_ref();
            let issues = match db {
                Some(db) => db.issues().await.map_err(report_error)?,
                None => Vec::new(),
            };
            (db, issues, repository, available)
        }
    };
    let (milestones, discussions, pull_requests, pull_request_feedback) = match db {
        Some(db) => (
            db.milestones().await.map_err(report_error)?,
            db.discussions().await.map_err(report_error)?,
            db.pull_requests().await.map_err(report_error)?,
            db.pull_request_feedback().await.map_err(report_error)?,
        ),
        None => Default::default(),
    };
    let (pr_history_backfilled, last_sync, backlog) = match (db, &repository) {
        (Some(db), Some(repository)) => (
            db.pull_requests_started_at(&repository.name)
                .await
                .map_err(report_error)?
                .is_some(),
            db.last_successful_sync(&repository.name)
                .await
                .map_err(report_error)?,
            db.backlog_snapshots(&repository.name)
                .await
                .map_err(report_error)?,
        ),
        _ => Default::default(),
    };
    health::build(
        issues,
        milestones,
        pull_requests,
        pull_request_feedback,
        pr_history_backfilled,
        discussions,
        repository,
        available,
        last_sync,
        backlog,
        &config,
        &query,
        Utc::now(),
    )
    .map(Json)
    .map_err(|error| (StatusCode::BAD_REQUEST, error.into()))
}

async fn select_database(
    storage: &RepositoryStorage,
    preferred: &[RepositoryName],
    config: &Config,
    query: &ReportQuery,
) -> Result<(Option<(RepositoryInfo, Database)>, Vec<RepositoryInfo>), (StatusCode, String)> {
    let names = storage.repositories().map_err(report_error)?;
    let repository_info = |name: &RepositoryName| RepositoryInfo {
        name: name.as_str().into(),
        url: format!("https://github.com/{}", name.as_str()),
    };
    let available = names.iter().map(repository_info).collect();
    if let Some(requested) = query.repo.as_deref().filter(|name| !name.trim().is_empty()) {
        let requested = RepositoryName::parse(requested)
            .filter(|name| names.contains(name))
            .ok_or_else(repository_not_found)?;
        let db = storage
            .open_for_report(&requested)
            .await
            .map_err(report_error)?;
        return Ok((Some((repository_info(&requested), db)), available));
    }

    let default = config.repository.as_deref().and_then(RepositoryName::parse);
    let mut tried = BTreeSet::new();
    for name in default.iter().chain(preferred).chain(&names) {
        if !names.contains(name) || !tried.insert(name) {
            continue;
        }
        match storage.open_for_report(name).await {
            Ok(db) => match db.has_imported_data().await {
                Ok(true) => return Ok((Some((repository_info(name), db)), available)),
                Ok(false) => {}
                Err(error) => {
                    eprintln!("Could not read repository {}: {error}", name.as_str());
                }
            },
            Err(error) => {
                eprintln!("Could not open repository {}: {error}", name.as_str());
            }
        }
    }
    Ok((None, available))
}

fn report_error(error: impl Display) -> (StatusCode, String) {
    eprintln!("Could not load repository health: {error}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Could not load repository health data".into(),
    )
}

fn repository_not_found() -> (StatusCode, String) {
    (
        StatusCode::NOT_FOUND,
        "Repository has no imported database.".into(),
    )
}
