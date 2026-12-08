//! The daily check: read and warn, without fixing. `rpm -V` over the manifest's list verifies
//! what belongs to the system; the rules verify what belongs to the home directory. Each
//! finding carries its cause and the command that resolves it; fixing is up to the owning
//! module (`updates`, `health`).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use featheryone::manifest::{Integrity, RuleKind};

use crate::rule::{self, Paths, Verdict};

/// Lines of rpm output per finding: a heavily modified package does not flood the report.
const MAX_RPM_LINES: usize = 20;
/// The retry policy: at most one attempt per hour.
const ATTEMPT_SPACING: u64 = 3_600;
/// The interval of the daily check.
pub const DAY: u64 = 24 * 60 * 60;

/// A finding from the check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// The cause (`integrity.rpm.<package>` or `integrity.<kind>:<path>`), for the notification
    /// and for the doctor.
    pub cause: String,
    /// The problem: the text of the notification and of the doctor.
    pub problem: String,
    /// The command that resolves it.
    pub fix: String,
}

/// The daily check's state in the daemon: when it last ran, what it found and where each
/// rule stands in the retry policy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyState {
    /// Unix seconds of the last check; `None` if it never ran.
    pub last: Option<u64>,
    /// The last check's findings, for the doctor between checks.
    pub findings: Vec<Finding>,
    /// The reapplication attempts per rule, keyed by cause.
    pub attempts: BTreeMap<String, Attempts>,
}

/// A rule's retry policy: at most one attempt per hour; three consecutive failures escalate
/// to an error until the rule verifies clean.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempts {
    /// Unix seconds of the last attempt; `None` if it never tried.
    pub last: Option<u64>,
    /// Consecutive failures.
    pub consecutive: u32,
}

impl Attempts {
    /// Whether another attempt is allowed now.
    pub fn allows(&self, now: u64) -> bool {
        self.last
            .is_none_or(|last| now.saturating_sub(last) >= ATTEMPT_SPACING)
    }

    pub fn failed(&mut self, now: u64) {
        self.last = Some(now);
        self.consecutive += 1;
    }

    pub fn succeeded(&mut self, now: u64) {
        self.last = Some(now);
        self.consecutive = 0;
    }

    /// Three consecutive failures: the rule is failing (an error in the doctor).
    pub fn is_failing(&self) -> bool {
        self.consecutive >= 3
    }
}

/// How long until the next check: none if it never ran or the last one is over 24 h old (the
/// daemon catches up after days of downtime).
pub fn delay_until_due(last: Option<u64>, now: u64) -> Duration {
    match last {
        Some(last) if now.saturating_sub(last) < DAY => Duration::from_secs(DAY - (now - last)),
        _ => Duration::ZERO,
    }
}

/// One day's check: `rpm -V` over the manifest's list and every rule, read-only. `rpm` is the
/// path resolved by the daemon (a fake one in the test bench).
pub fn check(integrity: &Integrity, paths: &Paths, rpm: Option<&Path>) -> Vec<Finding> {
    let mut findings = rpm_findings(&integrity.rpm_verify, rpm);
    findings.extend(rule_findings(integrity, paths));
    findings
}

/// The findings for the packages.
fn rpm_findings(packages: &[String], rpm: Option<&Path>) -> Vec<Finding> {
    packages
        .iter()
        .filter_map(|package| rpm_finding(package, rpm))
        .collect()
}

/// The finding for one package; `None` when it is clean.
fn rpm_finding(package: &str, rpm: Option<&Path>) -> Option<Finding> {
    let cause = format!("integrity.rpm.{package}");
    let Some(rpm) = rpm else {
        return Some(Finding {
            cause,
            problem: format!("rpm is not in PATH to check {package}"),
            fix: "dnf install rpm".into(),
        });
    };
    let finding = match Command::new(rpm).arg("-V").arg(package).output() {
        Ok(o) if o.status.success() && o.stdout.is_empty() => return None,
        Ok(o) if !o.status.success() => {
            let stderr = String::from_utf8_lossy(&o.stderr);
            if stderr.contains("not installed") {
                Finding {
                    cause,
                    problem: format!("{package} is not installed"),
                    fix: format!("dnf install {package}"),
                }
            } else {
                Finding {
                    cause,
                    problem: format!("{package}: {}", first_lines(&o.stderr)),
                    fix: format!("dnf reinstall {package}"),
                }
            }
        }
        Ok(o) => Finding {
            cause,
            problem: format!(
                "{package} has modified file(s):\n{}",
                first_lines(&o.stdout)
            ),
            fix: format!("dnf reinstall {package}"),
        },
        Err(e) => Finding {
            cause,
            problem: format!("rpm failed to run for {package}: {e}"),
            fix: "dnf install rpm".into(),
        },
    };
    Some(finding)
}

/// The start of the output text, capped in lines.
fn first_lines(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= MAX_RPM_LINES {
        return lines.join("\n");
    }
    let mut short = lines[..MAX_RPM_LINES].join("\n");
    short.push('…');
    short
}

/// The findings for the rules: each drift with the rule's cause and the command that
/// resolves it. Out of scope is not a finding: the gate applies in both directions.
fn rule_findings(integrity: &Integrity, paths: &Paths) -> Vec<Finding> {
    integrity
        .rules
        .iter()
        .filter_map(|spanned| {
            let kind = spanned.get_ref().kind()?;
            let Verdict::Deviates { problem, .. } = rule::verify(kind, paths).ok()? else {
                return None;
            };
            Some(Finding {
                cause: format!("integrity.{}", rule_key(kind)),
                problem,
                fix: fix_command(kind),
            })
        })
        .collect()
}

/// The rule's key: the kind and the main path, stable across manifest reloads.
pub fn rule_key(kind: RuleKind<'_>) -> String {
    match kind {
        RuleKind::Symlink(r) => format!("symlink:{}", r.path.display()),
        RuleKind::Patch(r) => format!("patch:{}", r.patch.display()),
        RuleKind::File(r) => format!("file:{}", r.destination.display()),
        RuleKind::Cdm(r) => format!("cdm:{}", r.profile.display()),
        RuleKind::Inject(r) => format!("inject:{}", r.watch.display()),
        RuleKind::Theme(r) => format!("theme:{}", r.theme.display()),
        RuleKind::ReloadIcons => "reload-icons".into(),
        RuleKind::Prune => "prune".into(),
    }
}

/// The rule's cause: `integrity.<kind>:<path>`, the same one used by the notification, the
/// attempt and the doctor.
pub fn rule_cause(kind: RuleKind<'_>) -> String {
    format!("integrity.{}", rule_key(kind))
}

/// The command that resolves the finding: the same thing reapplication would do (for prune,
/// restarting the service).
fn fix_command(kind: RuleKind<'_>) -> String {
    match kind {
        RuleKind::Symlink(r) => {
            format!("ln -sfn {} {}", r.target.display(), r.path.display())
        }
        RuleKind::File(r) => {
            format!("cp {} {}", r.source.display(), r.destination.display())
        }
        RuleKind::Patch(r) => format!(
            "git -C {} apply --3way {}",
            r.repo.display(),
            r.patch.display()
        ),
        RuleKind::Cdm(r) => format!(
            "cp -a {}/* {}/WidevineCdm/",
            r.main.display(),
            r.profile.display()
        ),
        RuleKind::Inject(r) => format!(
            "cp {} {}/app-*/resources/app.asar",
            r.loader.display(),
            r.watch.display()
        ),
        // The prune runs as `ExecStartPre` when wireplumber starts.
        RuleKind::Prune => "systemctl --user restart wireplumber.service".into(),
        // Neither of these drifts: the generator belongs to `palette` and the reload is stateless.
        RuleKind::Theme(_) => "the theme generator belongs to `palette`".into(),
        RuleKind::ReloadIcons => "the reload is an event action, with no state".into(),
    }
}
