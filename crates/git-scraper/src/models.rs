//! Tables for GitHub records with their own identifiers. The typed JSON column
//! preserves the generated API payload, including nested and nullable values.

macro_rules! github_entity {
    ($module:ident, $table:literal, $payload:ident, $key:ident: $key_type:ty) => {
        pub mod $module {
            use crate::github_models::$payload;
            use sea_orm::{Set, entity::prelude::*};

            #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
            #[sea_orm(table_name = $table)]
            pub struct Model {
                #[sea_orm(primary_key, auto_increment = false)]
                pub $key: $key_type,
                #[sea_orm(column_type = "Json")]
                pub data: $payload,
            }

            #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
            pub enum Relation {}

            impl ActiveModelBehavior for ActiveModel {}

            impl From<$payload> for ActiveModel {
                fn from(data: $payload) -> Self {
                    Self {
                        $key: Set(data.$key.to_owned()),
                        data: Set(data),
                    }
                }
            }
        }
    };
}

github_entity!(discussions, "discussions", Discussion, id: String);
// The prototype's `issues` table is keyed by repository-local issue number.
github_entity!(issues, "github_issues", Issue, id: i64);
github_entity!(milestones, "milestones", NullableMilestone, id: i32);
github_entity!(pull_requests, "pull_requests", PullRequest, id: i64);
github_entity!(pull_request_feedback, "pull_request_feedback", PullRequestFeedback, id: i64);
github_entity!(repositories, "repositories", Repository, id: i64);
