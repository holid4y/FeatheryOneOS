use featheryone::status::{self, Sources, ALL_PARTS};
use serde_json::Value;

fn text(v: &Value) -> String {
    match v {
        Value::Null => "never".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn bytes(v: &Value) -> Option<String> {
    let n = v.as_f64()?;
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let (mut size, mut unit) = (n, 0);
    while size >= 1024.0 && unit < units.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    Some(format!("{size:.1} {}", units[unit]))
}

fn print_text(s: &Value) {
    let opt = |e: &Value| {
        if e["optional"] == true {
            " (optional)"
        } else {
            ""
        }
    };
    if let Some(backup) = s["backup"].as_object() {
        for (d, e) in backup {
            let mut line = format!("backup {d}{}: last good {}", opt(e), text(&e["last_ok"]));
            if !e["last_error"].is_null() {
                line += &format!(" · last error: {}", text(&e["last_error"]));
            }
            println!("{line}");
        }
    }
    if let Some(home) = s["home_backup"].as_object() {
        for (d, e) in home {
            let mut line = format!("home {d}{}: last good {}", opt(e), text(&e["last_ok"]));
            if let Some(b) = bytes(&e["covered_bytes"]) {
                line += &format!(" · {b} covered");
            }
            if !e["last_error"].is_null() {
                line += &format!(" · last error: {}", text(&e["last_error"]));
            }
            if !e["check"].is_null() {
                line += &format!(" · check: {}", text(&e["check"]));
            }
            println!("{line}");
        }
    }
    if let Some(snaps) = s.get("snapshots") {
        match snaps {
            Value::Null => println!("snapshots: list unavailable"),
            snaps => println!(
                "snapshots: {} total · last daily {} · {} pre-dnf",
                snaps["count"],
                text(&snaps["last_daily"]),
                snaps["pre_dnf"]
            ),
        }
    }
    if let Some(pending) = s["auto_update"]["pending"].as_array() {
        if pending.is_empty() {
            println!("auto-update: nothing pending");
        } else {
            let names: Vec<String> = pending.iter().map(text).collect();
            println!(
                "auto-update: pending for the next boot: {}",
                names.join(", ")
            );
        }
    }
    if let Some(git) = s["git"].as_object() {
        match git["public_dirty"].as_u64() {
            Some(n) => println!(
                "git: {n} item(s) outside the last commit · last commit: {}",
                text(&git["public_last"])
            ),
            None => println!("git: not a git repository"),
        }
    }
    for w in s["warnings"].as_array().into_iter().flatten() {
        println!("warning: {}", text(w));
    }
}

pub fn run(args: &[String]) -> u8 {
    let mut json = false;
    let mut only = ALL_PARTS.to_owned();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--only" => match rest.next() {
                Some(parts) => only = parts.clone(),
                None => {
                    eprintln!("feathery status: missing the parts list for --only");
                    return 2;
                }
            },
            other => {
                eprintln!("feathery status: unknown option: {other}");
                return 2;
            }
        }
    }
    let Some(sources) = Sources::from_env() else {
        eprintln!("feathery status: missing environment variable HOME");
        return 2;
    };
    let report = status::build(&sources, &only);
    if json {
        println!("{report}");
    } else {
        print_text(&report);
    }
    0
}
