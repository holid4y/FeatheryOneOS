use featheryone::notify::Level;
use featheryone::protocol::{Reply, Request};

use super::client::{self, ClientError};

pub const USAGE: &str = "usage: feathery notify <info|success|warning|error|critical> <title> [body] [--app NAME] [--icon ICON]";

#[derive(Debug, PartialEq, Eq)]
pub struct UsageError(pub String);

pub fn parse(args: &[String]) -> Result<Request, UsageError> {
    if args.first().map(String::as_str) == Some("--flush") {
        return Ok(Request::NotifyFlush);
    }
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    let (level, title, body) = (arg(0), arg(1), arg(2));
    let mut app = None;
    let mut icon = None;
    let mut rest = args.iter().skip(3);
    while let Some(option) = rest.next() {
        let target = match option.as_str() {
            "--app" => &mut app,
            "--icon" => &mut icon,
            _ => {
                return Err(UsageError(format!(
                    "feathery notify: unknown option: {option}"
                )))
            }
        };
        let value = rest
            .next()
            .ok_or_else(|| UsageError(format!("feathery notify: missing value for {option}")))?;

        *target = Some(value.clone()).filter(|v| !v.is_empty());
    }
    let level: Level = level.parse().map_err(|_| UsageError(USAGE.into()))?;
    if title.is_empty() {
        return Err(UsageError("feathery notify: missing title".into()));
    }
    Ok(Request::Notify {
        level,
        title,
        body,
        app,
        icon,
        cause: None,
    })
}

pub fn run(args: &[String]) -> u8 {
    let request = match parse(args) {
        Ok(request) => request,
        Err(UsageError(message)) => {
            eprintln!("{message}");
            return 2;
        }
    };
    match client::request(request) {
        Ok(Reply::Notify { .. } | Reply::Flushed { .. }) => 0,
        Ok(Reply::Error { message }) => {
            eprintln!("feathery notify: {message}");
            1
        }
        Ok(other) => {
            eprintln!("feathery notify: unexpected response from featheryd: {other:?}");
            1
        }
        Err(e @ (ClientError::NotRunning(_) | ClientError::NoRuntimeDir)) => {
            eprintln!("feathery notify: {e}");
            3
        }
        Err(e) => {
            eprintln!("feathery notify: {e}");
            1
        }
    }
}
