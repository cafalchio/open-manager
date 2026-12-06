use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::db::Database;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct RepositoryName(String);

impl RepositoryName {
    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim();
        let (owner, repo) = name.split_once('/')?;
        [owner, repo]
            .into_iter()
            .all(|part| {
                !part.is_empty()
                    && !matches!(part, "." | "..")
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
            })
            .then(|| Self(name.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn path_in(&self, directory: &Path) -> PathBuf {
        let (owner, repo) = self.0.split_once('/').unwrap();
        directory.join(owner).join(format!("{repo}.db"))
    }
}

pub struct RepositoryStorage {
    directory: PathBuf,
}

impl RepositoryStorage {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    pub fn from_env() -> Self {
        Self::new(std::env::var_os("DATABASE_DIR").map_or_else(|| "repos".into(), PathBuf::from))
    }

    pub fn repositories(&self) -> io::Result<Vec<RepositoryName>> {
        let owners = match fs::read_dir(&self.directory) {
            Ok(owners) => owners,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut repositories = Vec::new();
        for owner in owners {
            let owner = owner?;
            if !owner.file_type()?.is_dir() {
                continue;
            }
            for file in fs::read_dir(owner.path())? {
                let file = file?;
                let name = file.file_name();
                if file.file_type()?.is_file()
                    && let Some(repo) = name.to_str().and_then(|name| name.strip_suffix(".db"))
                    && let Some(name) = RepositoryName::parse(&format!(
                        "{}/{repo}",
                        owner.file_name().to_string_lossy()
                    ))
                    && name.path_in(&self.directory) == file.path()
                {
                    repositories.push(name);
                }
            }
        }
        repositories.sort();
        Ok(repositories)
    }

    pub async fn open_for_report(&self, name: &RepositoryName) -> Result<Database, sea_orm::DbErr> {
        Database::open_read_only(name.path_in(&self.directory)).await
    }

    pub async fn open_for_scrape(
        &self,
        name: &RepositoryName,
    ) -> Result<Database, Box<dyn std::error::Error>> {
        let path = name.path_in(&self.directory);
        fs::create_dir_all(path.parent().unwrap())?;
        Ok(Database::new(path).await?)
    }
}
