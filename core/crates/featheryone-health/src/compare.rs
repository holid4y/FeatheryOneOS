//! The shadow comparison of the findings: what the legacy `pc-health` script wrote to
//! `problems.json` against a round of the same checks in this module. A problem present on both
//! sides is clean; what the script repaired and the core's probe confirms is clean (the repair
//! itself is proven on the test bench); a probe that did not conclude, and state that changed in
//! the window between the two rounds, are undetermined; the rest is a divergence with detail.

use featheryone::shadow::Comparison;

use crate::{
    btrfs, crash, disk_usage, firmware, gpus, mce, mounts, smart, theme, units, waywallen, Outcome,
    Problem,
};

/// The legacy script's side: what its `problems.json` says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptSide {
    pub problems: Vec<Problem>,
    pub fixed: Vec<String>,
}

/// Reads the script's side from the text of its `problems.json` (the `time` does not matter
/// here); `None` when unreadable, and the caller records the undetermined result.
pub fn script_side(text: &str) -> Option<ScriptSide> {
    #[derive(serde::Deserialize)]
    struct File {
        #[serde(default)]
        fixed: Vec<String>,
        problems: Vec<Problem>,
    }
    let file: File = serde_json::from_str(text).ok()?;
    Some(ScriptSide {
        problems: file.problems,
        fixed: file.fixed,
    })
}

/// The check that owns a problem text, among those the round of the same checks performs: it
/// decides which probe confirms the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    Units,
    Disk,
    Btrfs,
    Smart,
    Hdd,
    Waywallen,
    Theme,
    Gpus,
    Mce,
    Crash,
}

impl Check {
    /// The name in the isolation failure text ("{check} failed: ...").
    fn name(self) -> &'static str {
        match self {
            Check::Units => "units",
            Check::Disk => "disk",
            Check::Btrfs => "btrfs",
            Check::Smart => "smart",
            Check::Hdd => "hdd",
            Check::Waywallen => "waywallen",
            Check::Theme => "theme",
            Check::Gpus => "gpus",
            Check::Mce => "mce",
            Check::Crash => "crash",
        }
    }
}

/// The check name in the isolation failure text; `None` for any other problem.
fn failure_name(text: &str) -> Option<&str> {
    let (name, _) = text.split_once(" failed: ")?;
    name.strip_prefix("check_")
}

/// The check that owns a legacy problem text; `None` for an unknown text.
fn owning_check(text: &str) -> Option<Check> {
    if text.starts_with(units::PROBLEM_PREFIX) {
        return Some(Check::Units);
    }
    if disk_usage::label_of_problem(text).is_some() {
        return Some(Check::Disk);
    }
    if text == "No passwordless sudo: disks not verified"
        || text.starts_with("Read/write errors on the NVMe")
        || text.starts_with("The last btrfs scrub found corrupted files")
    {
        return Some(Check::Btrfs);
    }
    if smart::name_of_problem(text).is_some() {
        return Some(Check::Smart);
    }
    if text.ends_with(mounts::HDD_PROBLEM_SUFFIX) {
        return Some(Check::Hdd);
    }
    if text == waywallen::problem().text {
        return Some(Check::Waywallen);
    }
    if text == theme::unreadable_problem().text || text.starts_with(theme::PLAIN_PREFIX) {
        return Some(Check::Theme);
    }
    if gpus::is_missing_text(text) || text.starts_with(gpus::HANGS_PREFIX) {
        return Some(Check::Gpus);
    }
    if text == mce::problem().text {
        return Some(Check::Mce);
    }
    text.starts_with(crash::TEXT_PREFIX).then_some(Check::Crash)
}

/// Does the core's probe say the thing is fine now (the post-repair state checks out)?
fn confirms(check: Check, text: &str, ours: &Outcome) -> bool {
    let has_ok = |line: &str| ours.ok.iter().any(|ok| ok == line);
    match check {
        // The exhaustive check (units lists every failed unit) and the deterministic one
        // (a running waywallen is silence) prove the good state by the absence of the problem.
        Check::Units | Check::Waywallen => !ours.problems.iter().any(|p| p.text == text),
        Check::Disk => disk_usage::label_of_problem(text).is_some_and(|label| {
            ours.ok
                .iter()
                .any(|ok| ok.starts_with(&format!("{label}: ")))
        }),
        Check::Btrfs => has_ok(btrfs::OK_LINE),
        Check::Smart => smart::name_of_problem(text)
            .is_some_and(|name| ours.ok.iter().any(|ok| *ok == smart::ok_line(name))),
        Check::Hdd => ours.ok.iter().any(|ok| *ok == mounts::hdd_ok_line()),
        Check::Theme => ours.ok.iter().any(|ok| ok.starts_with(theme::OK_PREFIX)),
        Check::Gpus => ours.ok.iter().any(|ok| ok.ends_with(gpus::OK_SUFFIX)),
        Check::Mce => has_ok(mce::OK_LINE),
        // The shutdown delta depends on each side's memory: absence proves nothing.
        Check::Crash => false,
    }
}

/// Did the core's probe fail in this check?
fn our_check_failed(check: Check, ours: &Outcome) -> bool {
    ours.problems
        .iter()
        .any(|p| failure_name(&p.text) == Some(check.name()))
}

/// What the core's probe said about the script's repair.
enum FixedVerdict {
    /// The post-repair state checks out.
    Confirmed,
    /// The probe saw the problem again: the window between the two rounds explains it, and the
    /// text is our own problem, which does not count as a divergence.
    Changed(String, String),
    /// It cannot be judged, with the reason.
    Unverifiable(String),
}

/// The script's repair against the core's probe.
fn fixed_state(entry: &str, ours: &Outcome) -> FixedVerdict {
    let changed = || format!("the state changed in the window between the rounds ({entry})");
    let unverifiable = || FixedVerdict::Unverifiable("the repair could not be verified".to_owned());
    let has_problem = |text: &str| ours.problems.iter().any(|p| p.text == text);
    let hdd_problem = || {
        ours.problems
            .iter()
            .find(|p| p.text.ends_with(mounts::HDD_PROBLEM_SUFFIX))
    };
    if let Some(unit) = entry.strip_suffix(units::FIXED_SUFFIX) {
        if our_check_failed(Check::Units, ours) {
            return unverifiable();
        }
        let text = format!("{}{unit}", units::PROBLEM_PREFIX);
        return if has_problem(&text) {
            FixedVerdict::Changed(changed(), text)
        } else {
            FixedVerdict::Confirmed
        };
    }
    match entry {
        e if e.starts_with(mounts::HDD_FIXED_PREFIX) => {
            if our_check_failed(Check::Hdd, ours) {
                unverifiable()
            } else if let Some(problem) = hdd_problem() {
                FixedVerdict::Changed(changed(), problem.text.clone())
            } else if ours.ok.iter().any(|ok| *ok == mounts::hdd_ok_line()) {
                FixedVerdict::Confirmed
            } else {
                unverifiable()
            }
        }
        e if e == waywallen::REOPENED => {
            if our_check_failed(Check::Waywallen, ours) {
                unverifiable()
            } else if has_problem(&waywallen::problem().text) {
                FixedVerdict::Changed(changed(), waywallen::problem().text)
            } else {
                FixedVerdict::Confirmed
            }
        }
        e if e == theme::REPAIRED => {
            if our_check_failed(Check::Theme, ours) {
                unverifiable()
            } else if ours.ok.iter().any(|ok| ok.starts_with(theme::OK_PREFIX)) {
                FixedVerdict::Confirmed
            } else {
                let again = ours.problems.iter().find(|p| {
                    p.text == theme::unreadable_problem().text
                        || p.text.starts_with(theme::PLAIN_PREFIX)
                });
                match again {
                    Some(p) => FixedVerdict::Changed(changed(), p.text.clone()),
                    None => unverifiable(),
                }
            }
        }
        _ => unverifiable(),
    }
}

/// Compares the findings of the two sides into a single conclusion for the shadow history.
pub fn compare(script: &ScriptSide, ours: &Outcome) -> Comparison {
    let mut ours_taken = vec![false; ours.problems.len()];
    let mut script_taken = vec![false; script.problems.len()];
    // A problem present on both sides, same level and text.
    for (i, problem) in script.problems.iter().enumerate() {
        let hit = ours
            .problems
            .iter()
            .enumerate()
            .find(|(j, p)| !ours_taken[*j] && p.level == problem.level && p.text == problem.text)
            .map(|(j, _)| j);
        if let Some(j) = hit {
            script_taken[i] = true;
            ours_taken[j] = true;
        }
    }
    // A check that failed on both sides matches by name: the error itself is never the same
    // across the two implementations, the finding is that the check broke.
    for (i, problem) in script.problems.iter().enumerate() {
        if script_taken[i] {
            continue;
        }
        let Some(name) = failure_name(&problem.text) else {
            continue;
        };
        let hit = ours
            .problems
            .iter()
            .enumerate()
            .find(|(j, p)| !ours_taken[*j] && failure_name(&p.text) == Some(name))
            .map(|(j, _)| j);
        if let Some(j) = hit {
            script_taken[i] = true;
            ours_taken[j] = true;
        }
    }
    let mut only_script: Vec<String> = Vec::new();
    let mut only_ours: Vec<String> = Vec::new();
    let mut undetermined: Vec<String> = Vec::new();
    // What the script repaired and the probe saw broken again is not a divergence: the window
    // between the two rounds explains it, and our problem drops out of the ones only the core
    // found.
    for entry in &script.fixed {
        match fixed_state(entry, ours) {
            FixedVerdict::Confirmed => {}
            FixedVerdict::Changed(reason, explained) => {
                if let Some(j) = ours
                    .problems
                    .iter()
                    .enumerate()
                    .find(|(j, p)| !ours_taken[*j] && p.text == explained)
                    .map(|(j, _)| j)
                {
                    ours_taken[j] = true;
                }
                undetermined.push(reason);
            }
            FixedVerdict::Unverifiable(reason) => undetermined.push(reason),
        }
    }
    for (i, problem) in script.problems.iter().enumerate() {
        if script_taken[i] {
            continue;
        }
        match owning_check(&problem.text) {
            Some(check) if our_check_failed(check, ours) => {
                undetermined.push(format!("the {} check failed in the core", check.name()))
            }
            Some(check) if confirms(check, &problem.text, ours) => {}
            _ => only_script.push(problem.text.clone()),
        }
    }
    for (j, problem) in ours.problems.iter().enumerate() {
        // The BIOS is a new check in the core: the legacy script has no counterpart for it.
        if !ours_taken[j] && !firmware::is_problem_text(&problem.text) {
            only_ours.push(problem.text.clone());
        }
    }
    if only_script.is_empty() && only_ours.is_empty() {
        return if undetermined.is_empty() {
            Comparison::Clean
        } else {
            Comparison::Undetermined(undetermined.join("; "))
        };
    }
    let mut parts: Vec<String> = Vec::new();
    if !only_script.is_empty() {
        parts.push(format!("only in pc-health: {}", quoted(&only_script)));
    }
    if !only_ours.is_empty() {
        parts.push(format!("only in the core: {}", quoted(&only_ours)));
    }
    Comparison::Differs(format!("different findings ({})", parts.join("; ")))
}

/// Each text in quotes, for the detail line.
fn quoted(texts: &[String]) -> String {
    texts
        .iter()
        .map(|text| format!("\"{text}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Level;

    fn problem(level: Level, text: &str) -> Problem {
        Problem {
            level,
            text: text.to_owned(),
            fix: String::new(),
            kind: String::new(),
        }
    }

    /// The test HDD, with a drive letter, as the test fstab declares it.
    fn shown() -> mounts::Shown {
        mounts::Shown {
            volume: featheryone::root::NtfsVolume::new("/run/media/user/Test-Disk"),
            device: "/dev/sdz1".to_owned(),
            letter: "D:".to_owned(),
        }
    }

    fn unit_failed(unit: &str) -> String {
        format!("{}{unit}", units::PROBLEM_PREFIX)
    }

    fn hdd_problem() -> Problem {
        mounts::hdd_problem(&shown())
    }

    fn hdd_fixed() -> String {
        mounts::hdd_fixed_line(&shown())
    }

    fn gpu() -> gpus::Gpu {
        gpus::Gpu {
            vendor: "abcd".to_owned(),
            id: "1234".to_owned(),
            name: "Model Card 100".to_owned(),
        }
    }

    fn side(problems: &[Problem], fixed: &[&str]) -> ScriptSide {
        ScriptSide {
            problems: problems.to_vec(),
            fixed: fixed.iter().map(|f| (*f).to_owned()).collect(),
        }
    }

    fn outcome(problems: &[Problem], ok: &[&str]) -> Outcome {
        let mut outcome = Outcome {
            problems: problems.to_vec(),
            ..Outcome::default()
        };
        for line in ok {
            outcome.ok(line.to_owned());
        }
        outcome
    }

    #[test]
    fn the_script_side_parses_the_legacy_problems_json() {
        let text = "{
 \"time\": 1733030045.8392596,
 \"fixed\": [
  \"wallpaper-sync.service had failed and was restarted\"
 ],
 \"problems\": [
  {
   \"level\": \"warning\",
   \"text\": \"Waywallen (wallpaper) is not running\",
   \"fix\": \"~/.local/bin/waywallen-start\",
   \"kind\": \"\"
  }
 ]
}
";
        let side = script_side(text).expect("readable");
        assert_eq!(
            side.fixed,
            ["wallpaper-sync.service had failed and was restarted"]
        );
        assert_eq!(side.problems.len(), 1);
        assert_eq!(side.problems[0].level, Level::Warning);
        assert_eq!(
            side.problems[0].text,
            "Waywallen (wallpaper) is not running"
        );
    }

    #[test]
    fn unreadable_script_side_is_none() {
        assert!(script_side("not json").is_none());
        assert!(script_side("{\"fixed\": []}").is_none());
    }

    #[test]
    fn the_same_problems_on_both_sides_are_clean() {
        let script = side(
            &[
                problem(Level::Error, &unit_failed("foo.service")),
                crash::problem(3),
            ],
            &[],
        );
        let ours = outcome(
            &[
                problem(Level::Error, &unit_failed("foo.service")),
                crash::problem(3),
            ],
            &[units::OK_LINE],
        );
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn a_problem_only_ours_is_a_difference_with_the_detail() {
        let script = side(&[], &[]);
        let ours = outcome(&[problem(Level::Error, &unit_failed("foo.service"))], &[]);
        match compare(&script, &ours) {
            Comparison::Differs(detail) => assert!(
                detail.contains("only in the core") && detail.contains(&unit_failed("foo.service")),
                "{detail}"
            ),
            other => panic!("expected a divergence, got {other:?}"),
        }
    }

    #[test]
    fn a_script_problem_without_evidence_is_a_difference() {
        let script = side(
            &[problem(
                Level::Critical,
                "Something that does not exist broke",
            )],
            &[],
        );
        let ours = outcome(&[], &[]);
        match compare(&script, &ours) {
            Comparison::Differs(detail) => assert!(
                detail.contains("only in pc-health")
                    && detail.contains("Something that does not exist broke"),
                "{detail}"
            ),
            other => panic!("expected a divergence, got {other:?}"),
        }
    }

    #[test]
    fn a_failed_check_matches_by_name_regardless_of_the_error() {
        let script = side(
            &[problem(Level::Warning, "check_gpus failed: python error")],
            &[],
        );
        let ours = outcome(
            &[problem(Level::Warning, "check_gpus failed: other error")],
            &[],
        );
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn a_failed_check_only_in_the_script_is_a_difference() {
        let script = side(&[problem(Level::Warning, "check_gpus failed: boom")], &[]);
        let ours = outcome(&[], &[&gpus::ok_line(&gpu())]);
        assert!(matches!(compare(&script, &ours), Comparison::Differs(_)));
    }

    #[test]
    fn our_failed_check_on_the_same_finding_is_a_difference_of_the_module() {
        let script = side(&[waywallen::problem()], &[]);
        let ours = outcome(
            &[problem(Level::Warning, "check_waywallen failed: error")],
            &[],
        );
        // The core's probe did not conclude where the script did: the module's failure is the
        // visible divergence, and the script's finding does not become "only in pc-health".
        match compare(&script, &ours) {
            Comparison::Differs(detail) => assert!(
                detail.contains("only in the core")
                    && detail.contains("check_waywallen failed")
                    && !detail.contains(&waywallen::problem().text),
                "{detail}"
            ),
            other => panic!("expected a divergence, got {other:?}"),
        }
    }

    #[test]
    fn the_units_problem_the_script_restarted_clean_by_absence() {
        let script = side(&[problem(Level::Error, &unit_failed("foo.service"))], &[]);
        // The units check is exhaustive: the unit not being failed now is the good state.
        let ours = outcome(&[], &[]);
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn the_waywallen_problem_the_script_restarted_clean_by_absence() {
        let script = side(&[waywallen::problem()], &[]);
        let ours = outcome(&[], &[]);
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn the_hdd_problem_with_our_mounted_ok_is_clean() {
        let script = side(&[hdd_problem()], &[]);
        let ours = outcome(&[], &[mounts::hdd_ok_line()]);
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn the_hdd_problem_without_evidence_is_a_difference() {
        let script = side(&[hdd_problem()], &[]);
        let ours = outcome(&[], &[]);
        assert!(matches!(compare(&script, &ours), Comparison::Differs(_)));
    }

    #[test]
    fn the_disk_problem_of_the_same_label_with_our_ok_is_clean() {
        let script = side(
            &[problem(
                Level::Warning,
                "System (/) almost full: 9 GB free (9%)",
            )],
            &[],
        );
        let ours = outcome(&[], &["System (/): 87 GB free"]);
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn the_disk_problem_of_a_disk_without_our_ok_is_a_difference() {
        let script = side(
            &[problem(
                Level::Error,
                "Test Disk almost full: 1 GB free (0%)",
            )],
            &[],
        );
        // The other disk's ok line does not confirm this one.
        let ours = outcome(&[], &["System (/): 87 GB free"]);
        assert!(matches!(compare(&script, &ours), Comparison::Differs(_)));
    }

    #[test]
    fn the_smart_problem_of_the_same_disk_with_our_ok_is_clean() {
        let script = side(
            &[problem(Level::Critical, "Disk Test NVMe 1TB: SMART failed")],
            &[],
        );
        let ours = outcome(&[], &["Test NVMe 1TB: SMART ok"]);
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn the_theme_gpus_and_mce_problems_with_our_ok_are_clean() {
        let script = side(
            &[
                theme::unreadable_problem(),
                gpus::missing_problem(&gpu()),
                gpus::hangs_problem(7),
                mce::problem(),
            ],
            &[],
        );
        let ours = outcome(
            &[],
            &[
                &format!("{}#d3869b)", theme::OK_PREFIX),
                &gpus::ok_line(&gpu()),
                mce::OK_LINE,
            ],
        );
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn the_theme_gpus_and_mce_problems_without_our_ok_are_differences() {
        let script = side(
            &[
                theme::unreadable_problem(),
                theme::plain_problem("ffffff"),
                gpus::missing_problem(&gpu()),
                gpus::hangs_problem(7),
                mce::problem(),
            ],
            &[],
        );
        let ours = outcome(&[], &[]);
        match compare(&script, &ours) {
            Comparison::Differs(detail) => {
                assert_eq!(detail.matches("only in pc-health").count(), 1, "{detail}")
            }
            other => panic!("expected a divergence, got {other:?}"),
        }
    }

    #[test]
    fn the_btrfs_problems_with_our_clean_stats_are_clean() {
        let script = side(
            &[
                problem(
                    Level::Critical,
                    "Read/write errors on the NVMe (btrfs device stats)",
                ),
                problem(
                    Level::Critical,
                    "The last btrfs scrub found corrupted files",
                ),
            ],
            &[],
        );
        let ours = outcome(&[], &[btrfs::OK_LINE]);
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn the_crash_problem_only_in_the_script_is_a_difference() {
        // The delta depends on each side's memory: without the same count, it is a visible divergence.
        let script = side(&[crash::problem(2)], &[]);
        let ours = outcome(&[], &[]);
        assert!(matches!(compare(&script, &ours), Comparison::Differs(_)));
    }

    #[test]
    fn the_units_fixed_confirmed_by_absence_is_clean() {
        let script = side(&[], &[&units::fixed_of("foo.service")]);
        let ours = outcome(&[], &[]);
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn the_hdd_fixed_with_our_mounted_ok_is_clean() {
        let script = side(&[], &[&hdd_fixed()]);
        let ours = outcome(&[], &[mounts::hdd_ok_line()]);
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn the_waywallen_and_theme_fixed_confirmed_are_clean() {
        let script = side(&[], &[waywallen::REOPENED, theme::REPAIRED]);
        let ours = outcome(&[], &[&format!("{}#d3869b)", theme::OK_PREFIX)]);
        assert_eq!(compare(&script, &ours), Comparison::Clean);
    }

    #[test]
    fn a_fixed_that_broke_again_in_the_window_is_undetermined() {
        let script = side(&[], &[&hdd_fixed()]);
        let ours = outcome(&[hdd_problem()], &[]);
        match compare(&script, &ours) {
            Comparison::Undetermined(why) => assert!(
                why.contains("the state changed in the window") && why.contains("HDD"),
                "{why}"
            ),
            other => panic!("esperava indeterminado, veio {other:?}"),
        }
    }

    #[test]
    fn an_unknown_fixed_is_undetermined() {
        let script = side(&[], &["something strange repaired"]);
        let ours = outcome(&[], &[]);
        match compare(&script, &ours) {
            Comparison::Undetermined(why) => assert!(why.contains("verified"), "{why}"),
            other => panic!("esperava indeterminado, veio {other:?}"),
        }
    }

    #[test]
    fn differences_win_over_undetermined_and_list_both_sides() {
        let script = side(
            &[
                problem(Level::Critical, "Something that does not exist broke"),
                hdd_problem(),
            ],
            &[&hdd_fixed()],
        );
        // The HDD broke again (undetermined because of the window) and each side has a finding of its own.
        let ours = outcome(
            &[
                hdd_problem(),
                problem(Level::Error, &unit_failed("bar.service")),
            ],
            &[],
        );
        match compare(&script, &ours) {
            Comparison::Differs(detail) => assert!(
                detail.contains("only in pc-health")
                    && detail.contains("Something that does not exist broke")
                    && detail.contains("only in the core")
                    && detail.contains(&unit_failed("bar.service")),
                "{detail}"
            ),
            other => panic!("expected a divergence, got {other:?}"),
        }
    }

    #[test]
    fn a_bios_problem_only_in_the_core_is_not_a_divergence() {
        let bios = problem(
            Level::Critical,
            "The BIOS went back to defaults (power loss?)\n- Memory at 2133 MT/s (was 3600)",
        );
        assert_eq!(
            compare(&side(&[], &[]), &outcome(&[bios], &[])),
            Comparison::Clean
        );
        // Any other extra finding is still a divergence.
        assert!(matches!(
            compare(
                &side(&[], &[]),
                &outcome(&[problem(Level::Error, &unit_failed("bar.service"))], &[])
            ),
            Comparison::Differs(_)
        ));
    }
}
