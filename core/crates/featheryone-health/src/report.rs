//! The report a human reads and the `problems.json` the mobile app reads: byte for byte what
//! the legacy `pc-health` script produces, with Python's 1-space indent and the level marks.

use serde::Serialize;

use crate::{Level, Outcome};

/// The report header: the title with today's local date (the em dash between the two is output
/// data, byte for byte as in the script).
pub fn header_of(local: &str) -> String {
    // `local` is the core's local time (`YYYY-MM-DDTHH:MM:SS`); the report uses `DD/MM/YYYY HH:MM`.
    let date = local.get(8..10).unwrap_or("");
    let month = local.get(5..7).unwrap_or("");
    let year = local.get(0..4).unwrap_or("");
    let hour = local.get(11..16).unwrap_or("");
    format!("PC Health \u{2014} {date}/{month}/{year} {hour}")
}

/// The mark for each level.
fn mark(level: Level) -> &'static str {
    match level {
        Level::Critical => "\u{203c}",
        Level::Error => "\u{2716}",
        Level::Warning => "\u{26a0}",
    }
}

/// The full report: problems from worst to least (arrival order among equals), the indented
/// fix, the repaired items, "All good." when nothing went wrong, and the OK line with what
/// passed.
pub fn text(outcome: &Outcome, header: &str) -> String {
    let mut lines = vec![header.to_owned(), String::new()];
    let mut sorted: Vec<&crate::Problem> = outcome.problems.iter().collect();
    sorted.sort_by_key(|problem| std::cmp::Reverse(problem.level));
    for problem in sorted {
        lines.push(format!("{} {}", mark(problem.level), problem.text));
        if !problem.fix.is_empty() {
            lines.push(format!("    \u{2192} {}", problem.fix));
        }
    }
    for fixed in &outcome.fixed {
        lines.push(format!("\u{2714} fixed automatically: {fixed}"));
    }
    if outcome.problems.is_empty() {
        lines.push("\u{2714} All good.".to_owned());
    }
    lines.push(String::new());
    lines.push(format!("OK: {}", outcome.ok.join("; ")));
    lines.join("\n")
}

/// The `problems.json` with the same schema and the same 1-space indent as Python's
/// `json.dumps`, with the trailing newline, byte for byte as the script writes it.
pub fn problems_json(time: f64, outcome: &Outcome) -> Result<String, serde_json::Error> {
    #[derive(Serialize)]
    struct File<'a> {
        time: f64,
        fixed: &'a [String],
        problems: &'a [crate::Problem],
    }
    let file = File {
        time,
        fixed: &outcome.fixed,
        problems: &outcome.problems,
    };
    let mut bytes = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut serializer = serde_json::ser::Serializer::with_formatter(&mut bytes, formatter);
    use serde::ser::Serialize as _;
    file.serialize(&mut serializer)?;
    let mut text = String::from_utf8(bytes).map_err(|e| {
        serde_json::Error::io(std::io::Error::other(format!("output is not UTF-8: {e}")))
    })?;
    text.push('\n');
    Ok(text)
}
