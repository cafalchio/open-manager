use crate::{
    github_models::{
        Discussion, Issue, NullableMilestone, PullRequest, PullRequestFeedback, Repository,
    },
    models::{discussions, issues, milestones, pull_request_feedback, pull_requests, repositories},
};
use chrono::{DateTime, SecondsFormat, Utc};
use sea_orm::sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, RuntimeErr,
    SqlxSqliteConnector, Statement, TransactionTrait,
};
use std::{collections::BTreeSet, path::Path};

pub struct Database {
    connection: DatabaseConnection,
}

pub(crate) const REPOSITORY_SYNC_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS repository_sync (
        repository TEXT PRIMARY KEY, completed_at TEXT NOT NULL,
        started_at TEXT, discussions_started_at TEXT, pull_requests_started_at TEXT
    )";
pub(crate) const REPOSITORY_BACKLOG_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS repository_backlog (
        repository TEXT NOT NULL, observed_at TEXT NOT NULL, open_ids TEXT NOT NULL,
        PRIMARY KEY (repository, observed_at)
    )";

impl Database {
    pub async fn new(path: impl AsRef<Path>) -> Result<Self, DbErr> {
        let db = Self::connect(path, false).await?;
        db.connection
            .get_schema_registry(concat!(env!("CARGO_CRATE_NAME"), "::models::*"))
            .sync(&db.connection)
            .await?;
        Ok(db)
    }

    pub(crate) async fn open_read_only(path: impl AsRef<Path>) -> Result<Self, DbErr> {
        Self::connect(path, true).await
    }

    async fn connect(path: impl AsRef<Path>, read_only: bool) -> Result<Self, DbErr> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(!read_only)
            .read_only(read_only);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(|error| DbErr::Conn(RuntimeErr::SqlxError(error.into())))?;
        let connection = SqlxSqliteConnector::from_sqlx_sqlite_pool(pool);
        Ok(Self { connection })
    }

    pub async fn has_imported_data(&self) -> Result<bool, DbErr> {
        let row = self
            .connection
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT EXISTS(SELECT 1 FROM repositories UNION ALL SELECT 1 FROM github_issues)",
            ))
            .await?;
        row.map_or(Ok(false), |row| row.try_get_by_index(0))
    }

    pub async fn issues(&self) -> Result<Vec<Issue>, DbErr> {
        let rows = issues::Entity::find().all(&self.connection).await?;
        Ok(rows.into_iter().map(|row| row.data).collect())
    }

    pub async fn pull_requests(&self) -> Result<Vec<PullRequest>, DbErr> {
        let rows = pull_requests::Entity::find().all(&self.connection).await?;
        Ok(rows.into_iter().map(|row| row.data).collect())
    }

    pub async fn pull_request_feedback(&self) -> Result<Vec<PullRequestFeedback>, DbErr> {
        let rows = pull_request_feedback::Entity::find()
            .all(&self.connection)
            .await?;
        Ok(rows.into_iter().map(|row| row.data).collect())
    }

    pub async fn discussions(&self) -> Result<Vec<Discussion>, DbErr> {
        let rows = discussions::Entity::find().all(&self.connection).await?;
        Ok(rows.into_iter().map(|row| row.data).collect())
    }

    pub async fn repositories(&self) -> Result<Vec<Repository>, DbErr> {
        Ok(repositories::Entity::find()
            .all(&self.connection)
            .await?
            .into_iter()
            .map(|row| row.data)
            .collect())
    }

    pub async fn milestones(&self) -> Result<Vec<NullableMilestone>, DbErr> {
        Ok(milestones::Entity::find()
            .all(&self.connection)
            .await?
            .into_iter()
            .map(|row| row.data)
            .collect())
    }

    pub(crate) async fn record_successful_sync(
        &self,
        repository: &str,
        started_at: DateTime<Utc>,
        synced_discussions: bool,
        synced_pull_requests: bool,
        backlog: Option<(String, BTreeSet<i64>)>,
    ) -> Result<(), DbErr> {
        let tx = self.connection.begin().await?;
        let repository = repository.to_ascii_lowercase();
        tx.execute_unprepared(REPOSITORY_SYNC_SCHEMA).await?;
        if !has_sync_column(&tx, "started_at").await? {
            tx.execute_unprepared("ALTER TABLE repository_sync ADD COLUMN started_at TEXT")
                .await?;
        }
        if !has_sync_column(&tx, "discussions_started_at").await? {
            tx.execute_unprepared(
                "ALTER TABLE repository_sync ADD COLUMN discussions_started_at TEXT;
                 UPDATE repository_sync SET discussions_started_at = started_at",
            )
            .await?;
        }
        if !has_sync_column(&tx, "pull_requests_started_at").await? {
            tx.execute_unprepared(
                "ALTER TABLE repository_sync ADD COLUMN pull_requests_started_at TEXT",
            )
            .await?;
        }
        let started_at = started_at.to_rfc3339_opts(SecondsFormat::Nanos, true);
        let discussions_started_at = synced_discussions.then(|| started_at.clone());
        let pull_requests_started_at = synced_pull_requests.then(|| started_at.clone());
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO repository_sync(repository, completed_at, started_at, discussions_started_at, pull_requests_started_at)
             VALUES (?, strftime('%Y-%m-%dT%H:%M:%fZ','now'), ?, ?, ?)
             ON CONFLICT(repository) DO UPDATE SET completed_at = excluded.completed_at,
                 started_at = max(coalesce(repository_sync.started_at, excluded.started_at), excluded.started_at),
                 discussions_started_at = max(
                    coalesce(repository_sync.discussions_started_at, excluded.discussions_started_at),
                    coalesce(excluded.discussions_started_at, repository_sync.discussions_started_at)
                 ), pull_requests_started_at = max(
                    coalesce(repository_sync.pull_requests_started_at, excluded.pull_requests_started_at),
                    coalesce(excluded.pull_requests_started_at, repository_sync.pull_requests_started_at)
                 )",
            [repository.clone().into(), started_at.into(), discussions_started_at.into(), pull_requests_started_at.into()],
        )).await?;
        if let Some((observed_at, open_ids)) = backlog {
            tx.execute_unprepared(REPOSITORY_BACKLOG_SCHEMA).await?;
            tx.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
                "INSERT INTO repository_backlog(repository, observed_at, open_ids) VALUES (?, ?, ?)",
                [repository.into(), observed_at.into(), serde_json::json!(open_ids).to_string().into()],
            )).await?;
        }
        tx.commit().await
    }

    pub(crate) async fn sync_started_at(
        &self,
        repository: &str,
    ) -> Result<Option<DateTime<Utc>>, DbErr> {
        self.read_sync_start(repository, "started_at").await
    }

    /// An existing checkpoint means a full PR history pass succeeded.
    pub async fn pull_requests_started_at(
        &self,
        repository: &str,
    ) -> Result<Option<DateTime<Utc>>, DbErr> {
        self.read_sync_start(repository, "pull_requests_started_at")
            .await
    }

    pub(crate) async fn discussions_started_at(
        &self,
        repository: &str,
        legacy_start: Option<DateTime<Utc>>,
    ) -> Result<Option<DateTime<Utc>>, DbErr> {
        if !has_sync_column(&self.connection, "discussions_started_at").await? {
            // Before anonymous runs were supported, this was a shared checkpoint.
            return Ok(legacy_start);
        }
        self.read_sync_start(repository, "discussions_started_at")
            .await
    }

    async fn read_sync_start(
        &self,
        repository: &str,
        column: &str,
    ) -> Result<Option<DateTime<Utc>>, DbErr> {
        if !has_sync_column(&self.connection, column).await? {
            return Ok(None);
        }
        let row = self
            .connection
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                format!("SELECT {column} FROM repository_sync WHERE repository = ?"),
                [repository.to_ascii_lowercase().into()],
            ))
            .await?;
        let started_at: Option<String> = match row {
            Some(row) => row.try_get_by_index(0)?,
            None => None,
        };
        started_at
            .map(|timestamp| {
                DateTime::parse_from_rfc3339(&timestamp)
                    .map(|date| date.to_utc())
                    .map_err(|error| DbErr::Custom(error.to_string()))
            })
            .transpose()
    }

    pub(crate) async fn open_issue_ids(
        &self,
        repository_url: &str,
    ) -> Result<BTreeSet<i64>, DbErr> {
        self.connection
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT id FROM github_issues
                 WHERE json_extract(data, '$.repository_url') = ? COLLATE NOCASE
                   AND json_extract(data, '$.state') = 'open'",
                [repository_url.into()],
            ))
            .await?
            .into_iter()
            .map(|row| row.try_get_by_index(0))
            .collect()
    }

    pub(crate) async fn has_table(&self, name: &str) -> Result<bool, DbErr> {
        Ok(self
            .connection
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?",
                [name.into()],
            ))
            .await?
            .is_some())
    }

    pub async fn last_successful_sync(&self, repository: &str) -> Result<Option<String>, DbErr> {
        if !self.has_table("repository_sync").await? {
            return Ok(None);
        }
        self.connection
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT completed_at FROM repository_sync WHERE repository = ?",
                [repository.to_ascii_lowercase().into()],
            ))
            .await?
            .map(|row| row.try_get_by_index(0))
            .transpose()
    }

    pub async fn backlog_snapshots(
        &self,
        repository: &str,
    ) -> Result<Vec<(String, Vec<i64>)>, DbErr> {
        if !self.has_table("repository_backlog").await? {
            return Ok(Vec::new());
        }
        self.connection.query_all_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "SELECT observed_at, open_ids FROM repository_backlog WHERE repository = ? ORDER BY observed_at", [repository.to_ascii_lowercase().into()]
        )).await?.into_iter().map(|row| {
            let observed_at = row.try_get_by_index(0)?;
            let encoded: String = row.try_get_by_index(1)?;
            let ids = serde_json::from_str(&encoded).map_err(|error| DbErr::Custom(error.to_string()))?;
            Ok((observed_at, ids))
        }).collect()
    }

    pub fn connection(&self) -> &DatabaseConnection {
        &self.connection
    }
}

async fn has_sync_column(connection: &impl ConnectionTrait, column: &str) -> Result<bool, DbErr> {
    Ok(connection
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT 1 FROM pragma_table_info('repository_sync') WHERE name = ?",
            [column.into()],
        ))
        .await?
        .is_some())
}
