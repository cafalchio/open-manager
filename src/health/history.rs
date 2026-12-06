use chrono::{DateTime, Datelike, Days, Months, NaiveDate, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

use super::Record;

#[derive(Default, Deserialize)]
pub struct ReportQuery {
    pub repo: Option<String>,
    pub period: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Serialize)]
pub struct Range {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub period: String,
    #[serde(skip)]
    pub previous: Option<(DateTime<Utc>, DateTime<Utc>)>,
}

fn at_start(date: NaiveDate) -> DateTime<Utc> {
    date.and_hms_opt(0, 0, 0).unwrap().and_utc()
}

impl Range {
    pub fn new(
        query: &ReportQuery,
        now: DateTime<Utc>,
        first: Option<DateTime<Utc>>,
    ) -> Result<Self, &'static str> {
        let period = query.period.as_deref().unwrap_or("90");
        let today = now.date_naive();
        let (from, to) = match period {
            "all" => (
                first.map_or(today, |date| date.date_naive().min(today)),
                today,
            ),
            "custom" => {
                let from = query
                    .from
                    .as_deref()
                    .and_then(|value| value.parse::<NaiveDate>().ok())
                    .ok_or("Enter a valid start date")?;
                let to = query
                    .to
                    .as_deref()
                    .and_then(|value| value.parse::<NaiveDate>().ok())
                    .ok_or("Enter a valid end date")?;
                if from > to || to > today || from.year() < 2008 {
                    return Err(
                        "Choose an ascending date range ending today or earlier, starting in 2008 or later",
                    );
                }
                (from, to)
            }
            "7" | "30" | "90" | "365" => {
                (today - Days::new(period.parse::<u64>().unwrap() - 1), today)
            }
            _ => return Err("Invalid reporting period"),
        };
        let start = at_start(from);
        let end = at_start(to + Days::new(1)).min(now);
        // Compare equal durations even when today's data covers a partial day.
        let previous = (period != "all").then(|| (start - (end - start), start));
        Ok(Self {
            start,
            end,
            period: period.into(),
            previous,
        })
    }

    pub fn contains(&self, instant: DateTime<Utc>) -> bool {
        self.start <= instant && instant < self.end
    }
    pub fn in_previous(&self, instant: DateTime<Utc>) -> bool {
        self.previous
            .is_some_and(|(start, end)| start <= instant && instant < end)
    }
}

#[derive(Clone, Copy, Default, Serialize)]
pub struct Distribution {
    pub p50: Option<f64>,
    pub p90: Option<f64>,
    pub sample: usize,
}

pub fn distribution(days: impl IntoIterator<Item = f64>) -> Distribution {
    let mut values: Vec<_> = days.into_iter().collect();
    values.sort_unstable_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        return Distribution::default();
    }
    Distribution {
        sample: n,
        p50: Some((values[(n - 1) / 2] + values[n / 2]) / 2.0),
        p90: Some(values[(n * 9).div_ceil(10) - 1]),
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Day,
    Week,
    Month,
}

impl Unit {
    fn floor(self, date: NaiveDate) -> NaiveDate {
        match self {
            Self::Day => date,
            Self::Week => date - Days::new(date.weekday().num_days_from_monday().into()),
            Self::Month => date.with_day(1).unwrap(),
        }
    }
    fn next(self, date: NaiveDate) -> NaiveDate {
        match self {
            Self::Day => date + Days::new(1),
            Self::Week => date + Days::new(7),
            Self::Month => date + Months::new(1),
        }
    }
}

#[derive(Serialize)]
pub struct Interval {
    pub date: NaiveDate,
    pub from: DateTime<Utc>,
    pub until: DateTime<Utc>,
    pub has_history: bool,
    pub partial: bool,
    pub opened: usize,
    pub completed: usize,
    pub not_planned: usize,
    pub other_closed: usize,
    pub closed: usize,
    pub balance: i64,
    pub closure_ratio: Option<f64>,
    pub estimated_backlog: i64,
    pub resolution: Distribution,
    pub by_category: std::collections::BTreeMap<String, Distribution>,
    pub by_priority: std::collections::BTreeMap<String, Distribution>,
    pub by_reporter: std::collections::BTreeMap<String, Distribution>,
}

pub(super) struct Bucket {
    pub date: NaiveDate,
    pub from: DateTime<Utc>,
    pub until: DateTime<Utc>,
    pub has_history: bool,
    pub partial: bool,
}

pub(super) fn buckets(
    range: &Range,
    unit: Unit,
    observed_since: DateTime<Utc>,
) -> impl Iterator<Item = Bucket> {
    let first = unit.floor(range.start.date_naive());
    std::iter::successors(Some(first), move |date| Some(unit.next(*date)))
        .take_while(|date| at_start(*date) < range.end)
        .map(move |date| {
            let interval_start = at_start(date);
            let interval_end = at_start(unit.next(date));
            let (from, until) = (interval_start.max(range.start), interval_end.min(range.end));
            let has_history = observed_since < until;
            Bucket {
                date,
                from,
                until,
                has_history,
                partial: has_history
                    && (from != interval_start || until != interval_end || from < observed_since),
            }
        })
}

pub fn intervals(
    records: &[Record],
    range: &Range,
    observed_since: Option<DateTime<Utc>>,
) -> (Unit, Vec<Interval>) {
    let days = (range.end - range.start).num_days();
    let unit = if days <= 31 {
        Unit::Day
    } else if days <= 120 {
        Unit::Week
    } else {
        Unit::Month
    };
    let Some(observed_since) = observed_since else {
        return (unit, Vec::new());
    };
    let points = buckets(range, unit, observed_since)
        .map(|bucket| {
            let Bucket {
                date,
                from,
                until,
                has_history,
                partial,
            } = bucket;
            let inside = |instant| from <= instant && instant < until;
            let opened = records.iter().filter(|row| inside(row.created_at)).count();
            let closed: Vec<_> = records
                .iter()
                .filter(|row| row.closed_at.is_some_and(inside))
                .collect();
            let completed = closed.iter().filter(|row| row.completed).count();
            let not_planned = closed.iter().filter(|row| row.not_planned).count();
            let estimated_backlog = records
                .iter()
                .filter(|row| {
                    row.created_at < until && row.closed_at.is_none_or(|closed| closed >= until)
                })
                .count() as i64;
            let mut category_samples = std::collections::BTreeMap::<String, Vec<f64>>::new();
            let mut priority_samples = std::collections::BTreeMap::<String, Vec<f64>>::new();
            let mut reporter_samples = std::collections::BTreeMap::<String, Vec<f64>>::new();
            for record in &closed {
                if let Some(days) = record.resolution_days {
                    category_samples
                        .entry(record.category.clone())
                        .or_default()
                        .push(days);
                    priority_samples
                        .entry(record.priority.label().into())
                        .or_default()
                        .push(days);
                    reporter_samples
                        .entry(record.reporter_group().label().into())
                        .or_default()
                        .push(days);
                }
            }
            let summarize = |samples: std::collections::BTreeMap<String, Vec<f64>>| {
                samples
                    .into_iter()
                    .map(|(key, values)| (key, distribution(values)))
                    .collect()
            };
            Interval {
                date,
                from,
                until,
                has_history,
                partial,
                opened,
                completed,
                not_planned,
                other_closed: closed.len() - completed - not_planned,
                closed: closed.len(),
                balance: opened as i64 - closed.len() as i64,
                closure_ratio: (opened != 0).then(|| closed.len() as f64 / opened as f64),
                estimated_backlog,
                resolution: distribution(closed.iter().filter_map(|row| row.resolution_days)),
                by_category: summarize(category_samples),
                by_priority: summarize(priority_samples),
                by_reporter: summarize(reporter_samples),
            }
        })
        .collect();
    (unit, points)
}

pub fn pressure_start(
    records: &[Record],
    now: DateTime<Utc>,
    weeks: u32,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let end = at_start(Unit::Week.floor(now.date_naive()));
    let start = end - TimeDelta::weeks(weeks.into());
    if records.iter().map(|row| row.created_at).min()? > start {
        return None;
    }
    (0..weeks)
        .all(|week| {
            let from = start + TimeDelta::weeks(week.into());
            let to = from + TimeDelta::weeks(1);
            let opened = records
                .iter()
                .filter(|row| from <= row.created_at && row.created_at < to)
                .count();
            let closed = records
                .iter()
                .filter(|row| row.closed_at.is_some_and(|date| from <= date && date < to))
                .count();
            opened > closed
        })
        .then_some((start, end))
}
