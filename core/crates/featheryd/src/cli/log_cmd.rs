use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use featheryone::status::local_naive;
use serde_json::Value;

const USAGE: &str =
    "usage: feathery log [--module M] [--since yesterday|today|<date>] [--level error|warning|info]";

fn level_name(priority: &Value) -> &str {
    match priority.as_str() {
        Some("3") => "error",
        Some("4") => "warning",
        Some("6") => "info",
        Some(other) => other,
        None => "-",
    }
}

fn message(field: &Value) -> String {
    match field {
        Value::String(s) => s.clone(),
        Value::Array(bytes) => {
            let raw: Vec<u8> = bytes
                .iter()
                .filter_map(Value::as_u64)
                .map(|b| b as u8)
                .collect();
            String::from_utf8_lossy(&raw).into_owned()
        }
        _ => String::new(),
    }
}

fn when(timestamp: &Value) -> String {
    let Some(micros) = timestamp.as_str().and_then(|t| t.parse::<u64>().ok()) else {
        return "-".into();
    };

    let naive = local_naive(UNIX_EPOCH + Duration::from_micros(micros));
    format!("{}/{} {}", &naive[8..10], &naive[5..7], &naive[11..19])
}

pub fn run(args: &[String]) -> u8 {
    let mut module = None;
    let mut since = None;
    let mut level = None;
    let mut rest = args.iter();
    while let Some(option) = rest.next() {
        let target = match option.as_str() {
            "--module" => &mut module,
            "--since" => &mut since,
            "--level" => &mut level,
            _ => {
                eprintln!("{USAGE}");
                return 2;
            }
        };
        let Some(value) = rest.next() else {
            eprintln!("{USAGE}");
            return 2;
        };
        *target = Some(value.clone());
    }
    let priority = match level.as_deref() {
        Some("error") => Some("3"),
        Some("warning") => Some("4"),
        Some("info") => Some("6"),
        Some(_) => {
            eprintln!("{USAGE}");
            return 2;
        }
        None => None,
    };
    let mut journal = Command::new("journalctl");
    journal.args(["-o", "json", "--no-pager", "SYSLOG_IDENTIFIER=featheryd"]);
    if let Some(module) = module.as_deref() {
        journal.arg(format!("FEATHERY_MODULE={module}"));
    }
    if let Some(since) = since.as_deref() {
        journal.arg("--since").arg(since);
    }
    if let Some(priority) = priority {
        journal.arg("-p").arg(priority);
    }
    let output = match journal.output() {
        Ok(output) => output,
        Err(e) => {
            eprintln!("feathery log: could not run journalctl: {e}");
            return 1;
        }
    };
    if !output.status.success() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        return 1;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut printed = false;
    for line in stdout.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if !entry.is_object() {
            continue;
        }
        printed = true;
        let message = message(&entry["MESSAGE"]);
        let mut lines = message.lines();
        println!(
            "{} {} [{}] {}",
            when(&entry["__REALTIME_TIMESTAMP"]),
            level_name(&entry["PRIORITY"]),
            entry["FEATHERY_MODULE"].as_str().unwrap_or("-"),
            lines.next().unwrap_or_default()
        );
        for continuation in lines {
            println!("  {continuation}");
        }
    }
    if !printed {
        println!("no entries");
    }
    0
}
