//! The SMART data of the two disks: the failures in a fixed order (SMART failed, NVMe warnings,
//! ATA attributes with a raw value above zero) and a fix that says to save what matters. A
//! failing smartctl becomes a "not verified" warning instead of the disk silently vanishing
//! from the report.

use serde_json::Value;

use crate::Problem;

/// The disk name (the `model_name`, or the device when the JSON does not say) and the failures
/// found, in the order they are collected.
pub fn scan(json: &Value) -> (String, Vec<String>) {
    let device = json
        .get("device")
        .and_then(|d| d.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let name = json
        .get("model_name")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
        .unwrap_or(device)
        .to_owned();
    let mut bad = Vec::new();
    if json
        .get("smart_status")
        .and_then(|s| s.get("passed"))
        .map(|passed| passed == &Value::Bool(false))
        .unwrap_or(false)
    {
        bad.push("SMART failed".to_owned());
    }
    if let Some(nvme) = json.get("nvme_smart_health_information_log") {
        if let Some(warning) = nvme.get("critical_warning") {
            if featheryone::status::truthy(warning) {
                bad.push(format!("critical warning {}", plain(warning)));
            }
        }
        if let Some(errors) = nvme.get("media_errors") {
            if featheryone::status::truthy(errors) {
                bad.push(format!("{} media errors", plain(errors)));
            }
        }
        let used = nvme
            .get("percentage_used")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if used >= 80 {
            bad.push(format!("{used}% of life used"));
        }
    }
    if let Some(table) = json
        .get("ata_smart_attributes")
        .and_then(|a| a.get("table"))
        .and_then(Value::as_array)
    {
        for attribute in table {
            let id = attribute.get("id").and_then(Value::as_i64).unwrap_or(0);
            let raw = attribute
                .get("raw")
                .and_then(|r| r.get("value"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if (id == 5 || id == 197 || id == 198) && raw > 0 {
                let name = attribute
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("attribute");
                bad.push(format!("{name} = {raw}"));
            }
        }
    }
    (name, bad)
}

/// How Python shows a JSON value in an f-string: integers without decimals, text as it came.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "None".to_owned(),
        other => other.to_string(),
    }
}

/// The ok line of a healthy disk, so the shadow comparison can check the same disk.
pub fn ok_line(name: &str) -> String {
    format!("{name}: SMART ok")
}

/// The start of the failed-disk text; the shadow comparison uses it to find the disk name.
pub const PROBLEM_PREFIX: &str = "Disk ";

/// The disk name in a problem text, so the shadow comparison can check the same disk's ok line.
pub fn name_of_problem(text: &str) -> Option<&str> {
    let rest = text.strip_prefix(PROBLEM_PREFIX)?;
    let (name, _) = rest.split_once(": ")?;
    (!name.is_empty()).then_some(name)
}

/// The problem for a failed disk, with how to fix it; `None` is a healthy disk.
pub fn problem(name: &str, bad: &[String], device: &str) -> Option<Problem> {
    if bad.is_empty() {
        return None;
    }
    Some(Problem {
        level: crate::Level::Critical,
        text: format!("{PROBLEM_PREFIX}{name}: {}", bad.join(", ")),
        fix: format!(
            "Disk starting to fail. Copy photos/projects somewhere else.\n      sudo smartctl -a {device}"
        ),
        kind: String::new(),
    })
}

/// The "not verified" warning, so a failing smartctl is never silent.
pub fn unverified(device: &str) -> Problem {
    Problem {
        level: crate::Level::Warning,
        text: format!("{device}: SMART not verified (smartctl did not respond)"),
        fix: format!("sudo smartctl -a {device}   (check by hand)"),
        kind: String::new(),
    }
}
