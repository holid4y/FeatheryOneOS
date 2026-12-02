use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::notify::Level;
use crate::status::{self, Sources, ALL_PARTS};

pub const KEEP_DAYS: i64 = 30;
pub const CLEAN_DAYS_FOR_SWITCH: u32 = 3;
const MAX_DIFFERENCES: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Comparison {
    Clean,
    Differs(String),

    Undetermined(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaySummary {
    pub clean: BTreeMap<String, u32>,
    pub differences: u32,
    pub undetermined: u32,
}

impl DaySummary {
    fn is_clean(&self) -> bool {
        self.differences == 0 && self.clean.values().sum::<u32>() > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Difference {
    pub time: String,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadowHistory {
    pub since: Option<String>,

    pub days: BTreeMap<String, DaySummary>,
    pub differences: Vec<Difference>,
}

impl ShadowHistory {
    pub fn record(&mut self, time: &str, kind: &str, comparison: &Comparison) {
        if self.since.is_none() {
            self.since = Some(time.to_owned());
        }
        let day = self.days.entry(day_of(time).to_owned()).or_default();
        match comparison {
            Comparison::Clean => *day.clean.entry(kind.to_owned()).or_default() += 1,
            Comparison::Undetermined(_) => day.undetermined += 1,
            Comparison::Differs(detail) => {
                day.differences += 1;
                self.differences.push(Difference {
                    time: time.to_owned(),
                    kind: kind.to_owned(),
                    detail: detail.clone(),
                });
                let excess = self.differences.len().saturating_sub(MAX_DIFFERENCES);
                self.differences.drain(..excess);
            }
        }
    }

    pub fn prune(&mut self, today: &str) {
        let Some(today) = day_number(today) else {
            return;
        };
        let keep = |day: &str| day_number(day).is_some_and(|d| today - d < KEEP_DAYS);
        self.days.retain(|day, _| keep(day));
        self.differences.retain(|d| keep(day_of(&d.time)));
    }

    pub fn clean_streak(&self, today: &str) -> u32 {
        let Some(today_n) = day_number(today) else {
            return 0;
        };
        if self.days.get(today).is_some_and(|d| d.differences > 0) {
            return 0;
        }
        let mut streak = 0;
        let mut day = today_n - 1;
        while self
            .days
            .get(&day_name(day))
            .is_some_and(DaySummary::is_clean)
        {
            streak += 1;
            day -= 1;
        }
        streak
    }

    pub fn criterion_met(&self, today: &str) -> bool {
        self.clean_streak(today) >= CLEAN_DAYS_FOR_SWITCH
    }

    pub fn total_comparisons(&self) -> u32 {
        self.days
            .values()
            .map(|d| d.clean.values().sum::<u32>() + d.differences + d.undetermined)
            .sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeSeen {
    Shown { urgency: Option<u8> },

    Queued,
}

pub fn judge_notice(
    level: Level,
    title: &str,
    seen: NoticeSeen,
    game_open: Option<bool>,
    game_changed_recently: bool,
) -> Comparison {
    let Some(open) = game_open else {
        return Comparison::Undetermined("unknown game state".into());
    };
    if game_changed_recently {
        return Comparison::Undetermined("the game state changed close to the notification".into());
    }
    let core_waits = level.waits_for_game() && open;
    match seen {
        NoticeSeen::Queued if core_waits => Comparison::Clean,
        NoticeSeen::Queued => Comparison::Differs(format!(
            "{level} \"{title}\": the script queued it, the core would show it now"
        )),
        NoticeSeen::Shown { .. } if core_waits => Comparison::Differs(format!(
            "{level} \"{title}\": the script showed it with a game open, the core would wait for the game to close"
        )),
        NoticeSeen::Shown {
            urgency: Some(urgency),
        } if urgency != level.urgency() => Comparison::Differs(format!(
            "{level} \"{title}\": urgency {urgency} in the script, {} in the core",
            level.urgency()
        )),
        NoticeSeen::Shown { .. } => Comparison::Clean,
    }
}

const MAX_VALUE_IN_DETAIL: usize = 300;

pub fn python_feathery(home: &Path) -> Option<PathBuf> {
    let path = home.join(".local/bin/feathery");
    path.exists().then_some(path)
}

pub fn compare_status(sources: &Sources, python: &Path) -> Comparison {
    let ours = without_time(status::build(sources, ALL_PARTS));
    let theirs = Command::new(python)
        .args(["status", "--json"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .map(without_time);
    match theirs {
        None => Comparison::Undetermined("the Python feathery did not answer status --json".into()),
        Some(theirs) if theirs == ours => Comparison::Clean,
        Some(theirs) => Comparison::Differs(describe_status_difference(&ours, &theirs)),
    }
}

fn without_time(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.remove("time");
    }
    v
}

fn describe_status_difference(ours: &Value, theirs: &Value) -> String {
    let empty = serde_json::Map::new();
    let ours = ours.as_object().unwrap_or(&empty);
    let theirs = theirs.as_object().unwrap_or(&empty);
    let mut keys: Vec<&String> = ours.keys().chain(theirs.keys()).collect();
    keys.sort();
    keys.dedup();
    let parts: Vec<String> = keys
        .into_iter()
        .filter(|k| ours.get(*k) != theirs.get(*k))
        .map(|k| {
            format!(
                "{k}: core {} / python {}",
                short(ours.get(k)),
                short(theirs.get(k))
            )
        })
        .collect();
    format!("status differs from the Python one ({})", parts.join("; "))
}

fn short(value: Option<&Value>) -> String {
    let text = value.map_or_else(|| "missing".to_owned(), Value::to_string);
    match text.char_indices().nth(MAX_VALUE_IN_DETAIL) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text,
    }
}

fn day_of(time: &str) -> &str {
    time.get(..10).unwrap_or(time)
}

fn day_number(day: &str) -> Option<i64> {
    let mut parts = day.get(..10)?.splitn(3, '-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn day_name(n: i64) -> String {
    let z = n + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_numbers_round_trip_across_leap_years_and_eras() {
        for day in [
            "1970-01-01",
            "2000-02-29",
            "2026-11-30",
            "2027-01-01",
            "2100-03-01",
        ] {
            assert_eq!(day_name(day_number(day).unwrap()), day);
        }
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(day_number("2026-13-01"), None);
    }
}
