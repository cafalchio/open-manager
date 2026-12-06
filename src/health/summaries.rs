use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

use chrono::{DateTime, Utc};
use git_scraper::github_models::{NullableMilestone, nullable_milestone::State};
use serde::Serialize;

use super::{
    Kpis, Record,
    config::{Config, Group, Priority},
    history::{Distribution, distribution, pressure_start},
};

#[derive(Serialize)]
pub struct Contributor {
    group: Group,
    label: &'static str,
    reported: usize,
    unique_reporters: usize,
    first_observed_reporters: usize,
    open_reported: usize,
    open_assigned: usize,
    critical_assigned: usize,
    formally_closed: Option<usize>,
    resolution: Distribution,
}

pub fn contributors(records: &[Record]) -> Vec<Contributor> {
    let mut first_reported = BTreeMap::new();
    for row in records {
        if let Some(person) = &row.reporter {
            let first = first_reported.entry(&person.key).or_insert(row);
            if (row.created_at, row.id) < (first.created_at, first.id) {
                *first = row;
            }
        }
    }
    let has_closers = records
        .iter()
        .any(|row| row.in_period_closed && row.closer.is_some());
    Group::ALL
        .into_iter()
        .map(|group| {
            let reported = |row: &&Record| row.reporter_group() == group;
            let assigned =
                |row: &&Record| row.open && row.owners.iter().any(|owner| owner.group == group);
            let selected_reported = records
                .iter()
                .filter(reported)
                .filter(|row| row.in_period_opened);
            Contributor {
                group,
                label: group.label(),
                reported: selected_reported.clone().count(),
                unique_reporters: selected_reported
                    .filter_map(|row| row.reporter.as_ref().map(|user| &user.key))
                    .collect::<BTreeSet<_>>()
                    .len(),
                first_observed_reporters: first_reported
                    .values()
                    .filter(|row| row.in_period_opened && row.reporter_group() == group)
                    .count(),
                open_reported: records
                    .iter()
                    .filter(reported)
                    .filter(|row| row.open)
                    .count(),
                open_assigned: records.iter().filter(assigned).count(),
                critical_assigned: records
                    .iter()
                    .filter(assigned)
                    .filter(|row| row.critical())
                    .count(),
                formally_closed: has_closers.then(|| {
                    records
                        .iter()
                        .filter(|row| {
                            row.in_period_closed
                                && row.closer.as_ref().is_some_and(|user| user.group == group)
                        })
                        .count()
                }),
                resolution: distribution(
                    records
                        .iter()
                        .filter(reported)
                        .filter(|row| row.in_period_closed)
                        .filter_map(|row| row.resolution_days),
                ),
            }
        })
        .collect()
}

#[derive(Default, Serialize)]
pub struct Assignment {
    label: String,
    open: usize,
    critical: usize,
    ancient: usize,
    issue_ids: BTreeSet<i64>,
}

impl Assignment {
    fn add(&mut self, label: &str, issue: &Record) {
        if self.label.is_empty() {
            self.label = label.into();
        }
        self.open += 1;
        self.critical += usize::from(issue.critical());
        self.ancient += usize::from(issue.ancient);
        self.issue_ids.insert(issue.id);
    }
}

#[derive(Serialize)]
pub struct Ownership {
    groups: Vec<Assignment>,
    people: Vec<Assignment>,
    partners: Vec<Assignment>,
}

pub fn ownership(open: &[&Record]) -> Ownership {
    let mut people = BTreeMap::<&str, Assignment>::new();
    let mut groups = BTreeMap::<Group, Assignment>::new();
    let mut partners = BTreeMap::<&str, Assignment>::new();
    for issue in open {
        for owner in &issue.owners {
            people
                .entry(&owner.key)
                .or_default()
                .add(&owner.login, issue);
            groups
                .entry(owner.group)
                .or_default()
                .add(owner.group.label(), issue);
            if owner.group == Group::Partner {
                let name = owner
                    .organization
                    .as_deref()
                    .unwrap_or("Partner organization unknown");
                partners.entry(name).or_default().add(name, issue);
            }
        }
    }
    fn sorted<K: Ord>(assignments: BTreeMap<K, Assignment>) -> Vec<Assignment> {
        let mut rows: Vec<_> = assignments.into_values().collect();
        rows.sort_by(|a, b| b.open.cmp(&a.open).then(a.label.cmp(&b.label)));
        rows
    }
    Ownership {
        groups: sorted(groups),
        people: sorted(people),
        partners: sorted(partners),
    }
}

#[derive(Serialize)]
pub struct Milestone {
    pub id: i32,
    title: String,
    url: String,
    due: Option<DateTime<Utc>>,
    closed_percent: Option<f64>,
    open: usize,
    critical: usize,
    unassigned: usize,
    pub overdue: bool,
    issue_ids: Vec<i64>,
}

pub fn milestones(
    records: &[Record],
    stored: Vec<NullableMilestone>,
    repo_url: Option<&str>,
    now: DateTime<Utc>,
) -> Vec<Milestone> {
    let mut reports = BTreeMap::new();
    for milestone in stored.into_iter().filter(|m| {
        m.state == State::Open
            && repo_url.is_none_or(|url| {
                m.url
                    .get(..url.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(url))
                    && m.url[url.len()..].starts_with("/milestones/")
            })
    }) {
        let due = milestone.due_on.map(|date| date.to_utc());
        let scoped: Vec<_> = records
            .iter()
            .filter(|row| row.milestone_id == Some(milestone.id))
            .collect();
        let open: Vec<_> = scoped.iter().filter(|row| row.open).collect();
        let closed = scoped.iter().filter(|row| row.closed_at.is_some()).count();
        reports.insert(
            milestone.id,
            Milestone {
                id: milestone.id,
                title: milestone.title,
                url: milestone.html_url,
                due,
                closed_percent: (!scoped.is_empty())
                    .then(|| closed as f64 * 100.0 / scoped.len() as f64),
                open: open.len(),
                critical: open.iter().filter(|row| row.critical()).count(),
                unassigned: open.iter().filter(|row| row.unassigned()).count(),
                overdue: due.is_some_and(|date| date < now),
                issue_ids: open.iter().map(|row| row.id).collect(),
            },
        );
    }
    let mut reports: Vec<_> = reports.into_values().collect();
    reports.sort_by_key(|row| {
        (
            !row.overdue,
            Reverse(row.critical),
            row.due.is_none(),
            row.due,
            row.id,
        )
    });
    reports
}

#[derive(Serialize)]
pub struct Alarm {
    severity: Priority,
    title: &'static str,
    explanation: String,
    action: &'static str,
    issue_ids: Vec<i64>,
    milestone_count: Option<usize>,
}

pub fn alarms(
    records: &[Record],
    open: &[&Record],
    milestones: &[Milestone],
    kpis: &Kpis,
    config: &Config,
    now: DateTime<Utc>,
) -> Vec<Alarm> {
    use Priority::{Critical, High, Normal};
    let overdue: BTreeSet<_> = milestones
        .iter()
        .filter(|row| row.overdue)
        .map(|row| row.id)
        .collect();
    let in_overdue = |row: &Record| row.milestone_id.is_some_and(|id| overdue.contains(&id));
    let mut alarms = Vec::new();
    let mut push = |severity,
                    title,
                    explanation,
                    action,
                    issue_ids: Vec<i64>,
                    milestone_count: Option<usize>| {
        if !issue_ids.is_empty() || milestone_count.is_some_and(|count| count > 0) {
            alarms.push(Alarm {
                severity,
                title,
                explanation,
                action,
                issue_ids,
                milestone_count,
            });
        }
    };
    let ids = |matches: &dyn Fn(&Record) -> bool| {
        open.iter()
            .filter(|row| matches(row))
            .map(|row| row.id)
            .collect()
    };
    push(
        Critical,
        "Critical issues without owners",
        "Open critical issues have no current assignee.".into(),
        "Assign an accountable owner to each issue.",
        ids(&|row| row.critical() && row.unassigned()),
        None,
    );
    push(
        Critical,
        "Ageing critical issues",
        format!(
            "Open critical issues are older than {} days.",
            config.critical_age_days
        ),
        "Confirm a delivery plan or reassess the priority.",
        ids(&|row| row.critical() && row.age_days > config.critical_age_days),
        None,
    );
    push(
        Critical,
        "Overdue release blockers",
        "Critical issues remain open in milestones past their due date.".into(),
        "Review blockers and decide whether to adjust scope or the date.",
        ids(&|row| row.critical() && in_overdue(row)),
        None,
    );
    if let Some((from, end)) = pressure_start(records, now, config.pressure_weeks) {
        push(
            High,
            "Growing backlog pressure",
            format!(
                "Openings exceeded recorded closures for {} consecutive complete weeks.",
                config.pressure_weeks
            ),
            "Review incoming demand and agree on a triage plan.",
            records
                .iter()
                .filter(|row| from <= row.created_at && row.created_at < end)
                .map(|row| row.id)
                .collect(),
            None,
        );
    }
    if let Some(increase) = kpis
        .resolution_change_percent
        .filter(|change| *change > config.resolution_increase_percent)
    {
        push(
            High,
            "Increasing resolution time",
            format!(
                "Median completion time increased {increase:.0}% versus the previous equivalent period."
            ),
            "Review the completed issues that took longest to close.",
            records
                .iter()
                .filter(|row| row.in_period_closed && row.resolution_days.is_some())
                .map(|row| row.id)
                .collect(),
            None,
        );
    }
    push(
        High,
        "Ancient bugs",
        format!("Open bugs are older than {} days.", config.ancient_days),
        "Reproduce, assign, or explicitly close obsolete reports.",
        ids(&|row| row.ancient && row.category == "Bugs"),
        None,
    );
    let percent = |count| count as f64 * 100.0 / open.len().max(1) as f64;
    if percent(kpis.unassigned) > config.unassigned_percent {
        push(
            High,
            "High unassigned ratio",
            format!(
                "{:.0}% of the open backlog is unassigned (threshold {}%).",
                percent(kpis.unassigned),
                config.unassigned_percent
            ),
            "Assign owners, starting with critical and high-priority issues.",
            ids(&Record::unassigned),
            None,
        );
    }
    push(
        High,
        "Blocked priority issues",
        "Critical or high-priority issues have recorded unresolved dependencies.".into(),
        "Review blocking dependencies and coordinate with their owners.",
        ids(&|row| {
            row.priority != Normal && row.unresolved_dependencies.is_some_and(|count| count > 0)
        }),
        None,
    );
    push(
        High,
        "Overdue milestones",
        "Open milestones are past their due dates.".into(),
        "Review outstanding items and confirm new dates or revised scope.",
        ids(&in_overdue),
        Some(overdue.len()),
    );
    push(
        High,
        "Potentially inactive critical issues",
        format!(
            "No modification was recorded in the last {} days.",
            config.inactive_critical_days
        ),
        "Ask the owner for a status update and next action.",
        ids(&|row| row.critical() && row.idle_days >= config.inactive_critical_days),
        None,
    );
    push(
        Normal,
        "External issues without comments",
        format!(
            "External reports have been open for at least {} days and have zero recorded comments.",
            config.external_without_comments_days
        ),
        "Review the reports and ask for details where needed.",
        ids(&|row| {
            row.reporter_group() == Group::External
                && row.age_days >= config.external_without_comments_days
                && row.comments == 0
        }),
        None,
    );
    let unclassified = ids(&|row| row.category == "Uncategorized");
    if percent(unclassified.len()) > config.unclassified_percent {
        push(
            Normal,
            "Unclassified issues",
            format!(
                "{:.0}% of the open backlog has no recognized category (threshold {}%).",
                percent(unclassified.len()),
                config.unclassified_percent
            ),
            "Add an issue type or a recognized category label.",
            unclassified,
            None,
        );
    }
    alarms.sort_by_key(|alarm| {
        (
            alarm.severity,
            Reverse(
                alarm
                    .issue_ids
                    .len()
                    .max(alarm.milestone_count.unwrap_or(0)),
            ),
        )
    });
    alarms
}
