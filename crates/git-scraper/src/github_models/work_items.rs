use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct UserLogin {
    pub login: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

impl UserLogin {
    pub fn human_login(&self) -> Option<String> {
        let login = self.login.to_ascii_lowercase();
        (!login.is_empty() && !login.ends_with("[bot]") && self.kind.as_deref() != Some("Bot"))
            .then_some(login)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, sea_orm::FromJsonQueryResult)]
pub struct PullRequest {
    pub id: i64,
    pub number: i32,
    #[serde(default)]
    pub repository: String,
    pub title: String,
    pub body: Option<String>,
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    pub html_url: String,
    pub user: Option<UserLogin>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
    pub merged_at: Option<DateTime<Utc>>,
    /// Present on list responses; "blocked" and "dirty" mark unmergeable open PRs.
    #[serde(default)]
    pub mergeable_state: Option<String>,
}

impl PullRequest {
    /// Group the imported PRs for one repository by author, oldest first.
    pub fn contributor_history<'a>(
        pulls: impl IntoIterator<Item = &'a Self>,
    ) -> BTreeMap<String, Vec<&'a Self>> {
        let mut authors = BTreeMap::<_, Vec<_>>::new();
        for pull in pulls {
            if let Some(login) = pull.user.as_ref().and_then(UserLogin::human_login) {
                authors.entry(login).or_default().push(pull);
            }
        }
        for history in authors.values_mut() {
            history.sort_unstable_by_key(|pull| (pull.created_at, pull.id));
        }
        authors
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, sea_orm::FromJsonQueryResult)]
pub struct PullRequestFeedback {
    pub id: i64,
    pub checked_at: DateTime<Utc>,
    pub first_review_at: Option<DateTime<Utc>>,
    pub first_response_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct DiscussionCategory {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, sea_orm::FromJsonQueryResult)]
#[serde(rename_all = "camelCase")]
pub struct Discussion {
    pub id: String,
    pub number: i32,
    #[serde(default)]
    pub repository: String,
    pub title: String,
    pub body: String,
    pub url: String,
    pub author: Option<UserLogin>,
    pub category: DiscussionCategory,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
    pub answer_chosen_at: Option<DateTime<Utc>>,
    /// First page of comments; enough for first-response and participant metrics.
    #[serde(default, deserialize_with = "deserialize_discussion_comments")]
    pub comments: Vec<DiscussionComment>,
    #[serde(default)]
    pub answer: Option<DiscussionAnswer>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscussionComment {
    pub created_at: DateTime<Utc>,
    pub author: Option<UserLogin>,
}

fn deserialize_discussion_comments<'de, D>(
    deserializer: D,
) -> Result<Vec<DiscussionComment>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Comments {
        Connection {
            nodes: Vec<Option<DiscussionComment>>,
        },
        Stored(Vec<DiscussionComment>),
    }

    match Comments::deserialize(deserializer)? {
        Comments::Connection { nodes } => Ok(nodes.into_iter().flatten().collect()),
        Comments::Stored(comments) => Ok(comments),
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscussionAnswer {
    pub created_at: DateTime<Utc>,
    pub author: Option<UserLogin>,
}
