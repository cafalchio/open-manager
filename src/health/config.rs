use git_scraper::github_models::{AuthorAssociation, Issue, IssueLabelsInner};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Managed,
    Partner,
    External,
    Bot,
    #[default]
    Unknown,
}

impl Group {
    pub const ALL: [Group; 5] = [
        Self::Managed,
        Self::Partner,
        Self::External,
        Self::Bot,
        Self::Unknown,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Managed => "Managed",
            Self::Partner => "Partners",
            Self::External => "External",
            Self::Bot => "Bots",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Critical,
    High,
    Normal,
}
impl Priority {
    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "Critical",
            Self::High => "High",
            Self::Normal => "Normal",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ContributorConfig {
    pub id: Option<i64>,
    pub login: Option<String>,
    pub group: Group,
    pub organization: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Mapping {
    pub name: String,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Config {
    pub repository: Option<String>,
    pub contributors: Vec<ContributorConfig>,
    pub categories: Vec<Mapping>,
    pub areas: Vec<Mapping>,
    pub critical_labels: Vec<String>,
    pub high_labels: Vec<String>,
    pub ancient_days: i64,
    pub critical_age_days: i64,
    pub review_overdue_days: i64,
    pub inactive_critical_days: i64,
    pub external_without_comments_days: i64,
    pub pressure_weeks: u32,
    pub resolution_increase_percent: f64,
    pub unassigned_percent: f64,
    pub unclassified_percent: f64,
    pub min_resolution_sample: usize,
}

impl Default for Config {
    fn default() -> Self {
        let mapping = |name: &str, types: &[&str], labels: &[&str]| Mapping {
            name: name.into(),
            types: types.iter().map(|x| (*x).into()).collect(),
            labels: labels.iter().map(|x| (*x).into()).collect(),
        };
        Self {
            repository: None,
            contributors: Vec::new(),
            categories: vec![
                mapping("Security", &["security"], &["security", "vulnerability"]),
                mapping(
                    "Documentation",
                    &["documentation"],
                    &["docs", "documentation"],
                ),
                mapping("Bugs", &["bug"], &["bug", "regression"]),
                mapping(
                    "Features and enhancements",
                    &["feature", "enhancement", "story", "epic"],
                    &["feature", "enhancement"],
                ),
                mapping(
                    "Technical debt",
                    &["technical debt"],
                    &["tech debt", "technical debt", "refactor"],
                ),
                mapping(
                    "Questions and support",
                    &["question", "support"],
                    &["question", "support"],
                ),
                mapping("Other", &["task", "other"], &["chore", "other"]),
            ],
            areas: vec![
                mapping("Performance", &[], &["performance"]),
                mapping(
                    "Infrastructure",
                    &[],
                    &["infrastructure", "devops", "ci/cd"],
                ),
                mapping("Security", &[], &["security"]),
            ],
            critical_labels: ["must", "critical", "p0", "priority: critical"]
                .map(str::to_owned)
                .into(),
            high_labels: ["should", "high", "p1", "priority: high"]
                .map(str::to_owned)
                .into(),
            ancient_days: 90,
            critical_age_days: 14,
            review_overdue_days: 7,
            inactive_critical_days: 7,
            external_without_comments_days: 7,
            pressure_weeks: 4,
            resolution_increase_percent: 20.0,
            unassigned_percent: 20.0,
            unclassified_percent: 30.0,
            min_resolution_sample: 5,
        }
    }
}

/// Parse a comma-separated login list (`alice, bob:acme`) into contributor rows.
/// The optional `:organization` suffix records a partner organization.
pub(super) fn parse_contributors(value: &str, group: Group) -> Vec<ContributorConfig> {
    value
        .split(',')
        .filter_map(|entry| {
            let entry = entry.trim();
            if entry.is_empty() {
                return None;
            }
            let (login, organization) = match entry.split_once(':') {
                Some((login, organization)) => (login.trim(), Some(organization.trim().to_owned())),
                None => (entry, None),
            };
            if login.is_empty() {
                return None;
            }
            Some(ContributorConfig {
                id: None,
                login: Some(login.to_owned()),
                group,
                organization: organization.filter(|org| !org.is_empty()),
            })
        })
        .collect()
}

impl Config {
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let mut config = match std::env::var_os("HEALTH_REPORT_CONFIG") {
            Some(path) => serde_json::from_slice(&std::fs::read(path)?)?,
            None => Self::default(),
        };
        // Env lists override matching logins from the file; without them the
        // report falls back to groups inferred from GitHub author associations.
        for (variable, group) in [("CONTRIBUTORS", Group::Managed), ("PARTNERS", Group::Partner)] {
            if let Ok(value) = std::env::var(variable) {
                for entry in parse_contributors(&value, group) {
                    config.contributors.retain(|row| {
                        row.login.as_deref().is_none_or(|login| {
                            !login.eq_ignore_ascii_case(entry.login.as_deref().unwrap_or_default())
                        })
                    });
                    config.contributors.push(entry);
                }
            }
        }
        if let Ok(repositories) = std::env::var("GITHUB_REPOSITORY")
            && let Some(first) = repositories
                .split(',')
                .next()
                .map(str::trim)
                .filter(|repo| !repo.is_empty())
        {
            config.repository = Some(first.to_owned());
        }
        if config.pressure_weeks == 0
            || config.pressure_weeks > 52
            || config.min_resolution_sample == 0
            || [
                config.ancient_days,
                config.critical_age_days,
                config.review_overdue_days,
                config.inactive_critical_days,
                config.external_without_comments_days,
            ]
            .into_iter()
            .any(|days| days < 0)
            || !(0.0..=100.0).contains(&config.unassigned_percent)
            || !(0.0..=100.0).contains(&config.unclassified_percent)
            || config.resolution_increase_percent < 0.0
        {
            return Err("invalid health report thresholds".into());
        }
        Ok(config)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Person {
    #[serde(skip)]
    pub configured: bool,
    pub key: String,
    pub login: String,
    pub group: Group,
    pub organization: Option<String>,
}

pub fn person(
    id: i64,
    login: &str,
    kind: &str,
    association: Option<&AuthorAssociation>,
    config: &Config,
) -> Person {
    let explicit = config
        .contributors
        .iter()
        .find(|row| id > 0 && row.id == Some(id))
        .or_else(|| {
            config.contributors.iter().find(|row| {
                (id <= 0 || row.id.is_none())
                    && !login.is_empty()
                    && row
                        .login
                        .as_deref()
                        .is_some_and(|name| name.eq_ignore_ascii_case(login))
            })
        });
    let group = explicit.map(|row| row.group).unwrap_or_else(|| {
        if kind.eq_ignore_ascii_case("bot") || login.to_ascii_lowercase().ends_with("[bot]") {
            return Group::Bot;
        }
        match association {
            Some(AuthorAssociation::Owner | AuthorAssociation::Member) => Group::Managed,
            Some(
                AuthorAssociation::Contributor
                | AuthorAssociation::FirstTimer
                | AuthorAssociation::FirstTimeContributor
                | AuthorAssociation::None,
            ) => Group::External,
            _ => Group::Unknown,
        }
    });
    Person {
        configured: explicit.is_some(),
        key: if id > 0 {
            format!("id:{id}")
        } else {
            login.to_ascii_lowercase()
        },
        login: login.into(),
        group,
        organization: explicit
            .filter(|row| row.group == Group::Partner)
            .and_then(|row| row.organization.clone()),
    }
}

pub fn labels(issue: &Issue) -> Vec<&str> {
    issue
        .labels
        .iter()
        .filter_map(|label| match label {
            IssueLabelsInner::String(name) => Some(name.as_str()),
            IssueLabelsInner::IssueLabelsInnerOneOf(label) => label.name.as_deref(),
        })
        .collect()
}

fn matches(values: &[String], value: &str) -> bool {
    values
        .iter()
        .any(|candidate| candidate.trim().eq_ignore_ascii_case(value.trim()))
}

fn mapped(mapping: &Mapping, labels: &[&str], kind: &str) -> bool {
    (!kind.is_empty() && matches(&mapping.types, kind))
        || labels.iter().any(|label| matches(&mapping.labels, label))
}

pub fn category<'a>(config: &'a Config, labels: &[&str], kind: &str) -> &'a str {
    config
        .categories
        .iter()
        .find(|rule| mapped(rule, labels, kind))
        .map_or("Uncategorized", |rule| rule.name.as_str())
}

pub fn areas(config: &Config, labels: &[&str]) -> Vec<String> {
    config
        .areas
        .iter()
        .filter(|rule| mapped(rule, labels, ""))
        .map(|rule| rule.name.clone())
        .collect()
}

pub fn priority(config: &Config, labels: &[&str]) -> Priority {
    if labels
        .iter()
        .any(|label| matches(&config.critical_labels, label))
    {
        Priority::Critical
    } else if labels
        .iter()
        .any(|label| matches(&config.high_labels, label))
    {
        Priority::High
    } else {
        Priority::Normal
    }
}
