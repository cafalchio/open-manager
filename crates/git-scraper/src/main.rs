use std::process::ExitCode;

use chrono::{SecondsFormat, Utc};
use git_scraper::{
    db::Database,
    repository_storage::{RepositoryName, RepositoryStorage},
    scrapper_service::{ScrapeError, Scraper},
};

const DEFAULT_REPOSITORY: (&str, &str) = ("IBM", "mcp-context-forge");

struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!(
                "{} {} {}",
                Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
                record.level(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (owner, repo) = match args.as_slice() {
        [] => DEFAULT_REPOSITORY,
        [arg] if arg == "--help" || arg == "-h" => {
            println!(
                "Usage: git-scrapper [OWNER REPO]\nDefault repository: {}/{}",
                DEFAULT_REPOSITORY.0, DEFAULT_REPOSITORY.1,
            );
            return ExitCode::SUCCESS;
        }
        [owner, repo] => (owner.as_str(), repo.as_str()),
        _ => {
            eprintln!("Usage: git-scrapper [OWNER REPO]");
            return ExitCode::from(2);
        }
    };

    log::set_logger(&StderrLogger).expect("initialize scraper logger");
    log::set_max_level(log::LevelFilter::Info);
    if let Err(error) = scrape(owner, repo).await {
        log::error!("Scrape failed for {owner}/{repo}: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn scrape(owner: &str, repo: &str) -> Result<(), Box<dyn std::error::Error>> {
    let token = match std::env::var("GITHUB_TOKEN") {
        Ok(token) => Some(token),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => return Err(error.into()),
    };
    let mut scraper = Scraper::new(token.as_deref())?;
    let db = match std::env::var_os("DATABASE_PATH") {
        Some(path) => Database::new(path).await?,
        None => {
            let name = RepositoryName::parse(&format!("{owner}/{repo}"))
                .ok_or(ScrapeError::InvalidRepository)?;
            RepositoryStorage::from_env().open_for_scrape(&name).await?
        }
    };
    scraper.scrape_repository(&db, owner, repo).await?;
    Ok(())
}
