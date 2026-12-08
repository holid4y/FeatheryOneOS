//! Shadow mode for the integrity pieces: after each run of the legacy piece (the end of its
//! job in systemd) and at login, the resulting state is checked against the plan of the
//! rules themselves, without acting on anything. Each comparison goes into the shadow
//! history; until the switchover, the legacy piece is the one that acts.

use featheryone::launch_env::expand;
use featheryone::manifest::{Integrity, RuleKind, ThemeRule};
use featheryone::shadow::Comparison;

use crate::rule::{self, Paths, Verdict};

const PIECE_MILLENNIUM: &str = "millennium-hooks";
const PIECE_EQUICORD: &str = "equicord-reinject";
const PIECE_GLASSDUSK: &str = "steam-glassdusk-sync";
const PIECE_WIDEVINE: &str = "widevine";
const PIECE_PATCHES: &str = "Caelestia patches";
const PIECE_NEXUS: &str = "Nexus page";
const PIECE_RELOAD: &str = "icon reload";
const PIECE_PRUNE: &str = "wireplumber";

/// The comparison for the legacy unit that just ran: the state the piece left behind against
/// its rules' plan. `None` for units from other modules and for pieces with no rule in the
/// manifest (nothing from this module to compare).
pub fn unit_comparison(
    unit: &str,
    result: &str,
    integrity: &Integrity,
    paths: &Paths,
) -> Option<Comparison> {
    match unit {
        "millennium-hooks.service" => {
            let rules = rules_of(integrity, "symlink");
            (!rules.is_empty()).then(|| piece(PIECE_MILLENNIUM, &rules, paths))
        }
        "equicord-reinject.service" => {
            let rules = rules_of(integrity, "inject");
            (!rules.is_empty()).then(|| piece(PIECE_EQUICORD, &rules, paths))
        }
        "steam-glassdusk-sync.service" => {
            let rules = rules_of(integrity, "theme");
            (!rules.is_empty()).then(|| piece(PIECE_GLASSDUSK, &rules, paths))
        }
        "caelestia-icon-refresh.service" => reload(result, integrity),
        _ => None,
    }
}

/// The wireplumber start has finished (the legacy piece's prune is an `ExecStartPre` and
/// already ran before the job completed): is there any line left in the state that the core
/// would remove?
pub fn wireplumber_comparison(integrity: &Integrity, paths: &Paths) -> Option<Comparison> {
    let rules = rules_of(integrity, "prune");
    (!rules.is_empty()).then(|| piece(PIECE_PRUNE, &rules, paths))
}

/// The login comparisons: one per piece present in the manifest, in the pieces' fixed order.
/// Login guarantees the minimum comparison for each day, even for a piece the legacy setup does
/// not run. The prune is not included: the wireplumber start, which already happens in every
/// session, is what compares it, and at login the saved state is still the previous
/// session's.
pub fn login_comparisons(integrity: &Integrity, paths: &Paths) -> Vec<Comparison> {
    const PIECES: [(&str, &str); 7] = [
        ("symlink", PIECE_MILLENNIUM),
        ("inject", PIECE_EQUICORD),
        ("theme", PIECE_GLASSDUSK),
        ("cdm", PIECE_WIDEVINE),
        ("patch", PIECE_PATCHES),
        ("file", PIECE_NEXUS),
        ("reload-icons", PIECE_RELOAD),
    ];
    PIECES
        .iter()
        .filter_map(|(kind, name)| {
            let rules = rules_of(integrity, kind);
            (!rules.is_empty()).then(|| piece(name, &rules, paths))
        })
        .collect()
}

/// The comparison for a single rule: for the event of a watched file of a piece with no
/// legacy unit (patches, Nexus page, widevine), where the post-event state is already the
/// comparison; pieces with a unit wait for the unit to finish before comparing.
pub fn lone_comparison(kind: RuleKind<'_>, paths: &Paths) -> Comparison {
    piece(label_of(kind), std::slice::from_ref(&kind), paths)
}

/// The piece name for a rule.
fn label_of(kind: RuleKind<'_>) -> &'static str {
    match kind {
        RuleKind::Symlink(_) => PIECE_MILLENNIUM,
        RuleKind::Inject(_) => PIECE_EQUICORD,
        RuleKind::Theme(_) => PIECE_GLASSDUSK,
        RuleKind::Cdm(_) => PIECE_WIDEVINE,
        RuleKind::Patch(_) => PIECE_PATCHES,
        RuleKind::File(_) => PIECE_NEXUS,
        RuleKind::ReloadIcons => PIECE_RELOAD,
        RuleKind::Prune => PIECE_PRUNE,
    }
}

/// The icon reload has no state to check: the unit's result is what counts. The 20 s wait,
/// the screen lock and the closed game are the same criteria on both sides, so a unit that
/// finished reloaded what the core would reload.
fn reload(result: &str, integrity: &Integrity) -> Option<Comparison> {
    let rules = rules_of(integrity, "reload-icons");
    if rules.is_empty() {
        return None;
    }
    if result == "done" {
        Some(Comparison::Clean)
    } else {
        Some(Comparison::Differs(format!(
            "{PIECE_RELOAD}: the unit finished as {result}; the core would restart Caelestia"
        )))
    }
}

/// The comparison for a piece: each rule reports what it found. Out of scope counts as clean
/// for both sides (the legacy piece would not do anything either); a drift becomes a
/// difference carrying the problem. For a theme rule in the expected state, the outputs are
/// still checked for existence: the content is covered by the `palette` test bench and the
/// generator does not run in shadow mode.
fn piece(name: &str, rules: &[RuleKind<'_>], paths: &Paths) -> Comparison {
    let mut problems: Vec<String> = Vec::new();
    for kind in rules {
        match rule::verify(*kind, paths) {
            Ok(Verdict::Met) => {
                if let RuleKind::Theme(theme_rule) = *kind {
                    let mut missing = missing_theme_outputs(theme_rule, paths);
                    if !missing.is_empty() {
                        missing.sort();
                        problems.push(format!("missing theme outputs: {}", missing.join(", ")));
                    }
                }
            }
            Ok(Verdict::OutOfScope(_)) => {}
            Ok(Verdict::Deviates { problem, .. }) => problems.push(problem),
            Err(e) => return Comparison::Undetermined(format!("{name}: could not verify ({e})")),
        }
    }
    if problems.is_empty() {
        Comparison::Clean
    } else {
        Comparison::Differs(format!("{name}: {}", problems.join("; ")))
    }
}

/// The generator outputs that do not exist in the rule's theme.
fn missing_theme_outputs(rule: &ThemeRule, paths: &Paths) -> Vec<String> {
    let theme = expand(&rule.theme, &paths.home);
    rule::theme_outputs()
        .iter()
        .filter(|output| !theme.join(*output).is_file())
        .map(|output| (*output).to_owned())
        .collect()
}

/// The manifest's rules of the requested kind, in the order they are declared.
fn rules_of<'a>(integrity: &'a Integrity, want: &str) -> Vec<RuleKind<'a>> {
    integrity
        .rules
        .iter()
        .filter(|rule| rule.get_ref().kind_name() == want)
        .filter_map(|rule| rule.get_ref().kind())
        .collect()
}
