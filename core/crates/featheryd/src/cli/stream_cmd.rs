//! `feathery stream`: what goes into a screen share, the per-app choices, and a silent self-test
//! of the bus.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use featheryone::protocol::{Reply, Request};
use featheryone::stream::{Choice, Reason, Snapshot};

use super::client;

const USAGE: &str =
    "usage: feathery stream [status | include APP | exclude APP | reset APP | test]";
const RATE: usize = 48_000;
const FRAME_BYTES: usize = 8;
const INCLUDED_HZ: f64 = 1000.0;
const EXCLUDED_HZ: f64 = 1500.0;
const SELFTEST_SINK: &str = "feathery-selftest-sink";

pub fn run(args: &[String]) -> u8 {
    let app = args.get(1);
    match (args.first().map(String::as_str), app) {
        (None | Some("status"), _) => status(),
        (Some("include"), Some(app)) => choose(app, Some(Choice::Include)),
        (Some("exclude"), Some(app)) => choose(app, Some(Choice::Exclude)),
        (Some("reset"), Some(app)) => choose(app, None),
        (Some("test"), _) => self_test(),
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

/// What the daemon answers: enabled, the graph snapshot and the per-app choices.
type StreamState = (
    bool,
    Option<Snapshot>,
    std::collections::BTreeMap<String, Choice>,
);

fn reason_text(reason: &Reason) -> &'static str {
    match reason {
        Reason::Default => "default",
        Reason::NodeProperty => "stream property",
        Reason::Choice => "your choice",
        Reason::ExcludedApp => "call/voice app",
        Reason::ExcludedRole => "call or notification sound",
        Reason::Internal => "internal",
    }
}

fn fetch() -> Result<StreamState, String> {
    match client::request(Request::StreamStatus) {
        Ok(Reply::Stream {
            enabled,
            snapshot,
            choices,
        }) => Ok((enabled, snapshot, choices)),
        Ok(Reply::Error { message }) => Err(message),
        Ok(other) => Err(format!("unexpected response from featheryd: {other:?}")),
        Err(e) => Err(e.to_string()),
    }
}

fn status() -> u8 {
    let (enabled, snapshot, choices) = match fetch() {
        Ok(parts) => parts,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    if !enabled {
        println!("Stream bus disabled in the manifest ([stream] enabled = false).");
        return 0;
    }
    let Some(snapshot) = snapshot.filter(|s| s.connected) else {
        println!("Stream bus is not connected to PipeWire yet.");
        return 1;
    };
    match &snapshot.bus {
        Some(bus) if bus.consumers.is_empty() => {
            println!(
                "Stream: bus {} ready, nobody is streaming through it right now.",
                bus.name
            )
        }
        Some(bus) => println!(
            "Stream: bus {} is being recorded by: {}",
            bus.name,
            bus.consumers.join(", ")
        ),
        None => {
            println!("Stream: the bus does not exist in PipeWire (see feathery doctor).");
            return 1;
        }
    }
    if snapshot.apps.is_empty() {
        println!("No app is playing sound right now.");
    } else {
        println!("Apps playing now:");
        for app in &snapshot.apps {
            let mark = if app.decision.include { "in  " } else { "out " };
            let media = if app.media.is_empty() {
                String::new()
            } else {
                format!(" ({})", app.media)
            };
            println!(
                "  [{mark}] {}{media}: {}",
                app.app,
                reason_text(&app.decision.reason)
            );
        }
    }
    for capture in &snapshot.captures {
        let target = if capture.redirected {
            "bus"
        } else {
            "normal output"
        };
        println!("System sound capture of {}: {target}", capture.app);
    }
    if !choices.is_empty() {
        let list: Vec<String> = choices
            .iter()
            .map(|(app, c)| format!("{app}={}", if *c == Choice::Include { "in" } else { "out" }))
            .collect();
        println!("Choices: {}", list.join(", "));
    }
    let wrong = snapshot.mismatches();
    for app in &wrong {
        println!(
            "error: {} does not match what was decided ({} links)",
            app.app, app.links
        );
    }
    u8::from(!wrong.is_empty())
}

fn choose(app: &str, choice: Option<Choice>) -> u8 {
    let request = Request::StreamChoose {
        app: app.to_owned(),
        choice,
    };
    match client::request(request) {
        Ok(Reply::Stream { .. }) => {
            let what = match choice {
                Some(Choice::Include) => "goes into the stream",
                Some(Choice::Exclude) => "stays out of the stream",
                None => "back to default",
            };
            println!("{}: {what}", app.trim().to_lowercase());
            0
        }
        Ok(Reply::Error { message }) => {
            eprintln!("error: {message}");
            1
        }
        Ok(other) => {
            eprintln!("error: unexpected response from featheryd: {other:?}");
            1
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

/// Power of one frequency in the left channel, normalised so a full-scale sine reads 0.25.
fn tone_power(samples: &[f32], hz: f64) -> f64 {
    let k = 2.0 * (2.0 * std::f64::consts::PI * hz / RATE as f64).cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for &x in samples {
        let s0 = f64::from(x) + k * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let n = samples.len().max(1) as f64;
    (s1 * s1 + s2 * s2 - k * s1 * s2) / (n * n)
}

fn left_channel(raw: &[u8]) -> Vec<f32> {
    raw.as_chunks::<FRAME_BYTES>()
        .0
        .iter()
        .map(|f| f32::from_le_bytes([f[0], f[1], f[2], f[3]]))
        .collect()
}

/// Kills the helper processes and the test sink however the test ends.
struct Cleanup {
    children: Vec<Child>,
    module: Option<String>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(module) = self.module.take() {
            let _ = Command::new("pactl")
                .args(["unload-module", &module])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn tone(hz: f64, seconds: f64, props: &str) -> std::io::Result<Child> {
    let mut child = Command::new("pw-cat")
        .args([
            "--playback",
            "--raw",
            "--format=f32",
            "--rate=48000",
            "--channels=2",
            &format!("--target={SELFTEST_SINK}"),
            "-P",
            props,
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    std::thread::spawn(move || {
        let frames = (seconds * RATE as f64) as usize;
        let mut buffer = Vec::with_capacity(frames * FRAME_BYTES);
        for i in 0..frames {
            let v = (0.3 * (2.0 * std::f64::consts::PI * hz * i as f64 / RATE as f64).sin()) as f32;
            buffer.extend_from_slice(&v.to_le_bytes());
            buffer.extend_from_slice(&v.to_le_bytes());
        }
        let _ = stdin.write_all(&buffer);
    });
    Ok(child)
}

/// Records `seconds` of raw stereo f32 from `target`, with extra stream properties.
fn record(target: &str, props: &str, seconds: f64) -> std::io::Result<Vec<u8>> {
    let mut child = Command::new("pw-record")
        .args([
            "--raw",
            "--format=f32",
            "--rate=48000",
            "--channels=2",
            &format!("--target={target}"),
            "-P",
            props,
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let want = (seconds * RATE as f64) as usize * FRAME_BYTES;
    let deadline = Instant::now() + Duration::from_secs_f64(seconds + 4.0);
    let reader = std::thread::spawn(move || {
        let mut data = vec![0u8; want];
        let mut got = 0;
        while got < want {
            match stdout.read(&mut data[got..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => got += n,
            }
        }
        data.truncate(got);
        data
    });
    while !reader.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(reader.join().unwrap_or_default())
}

fn self_test() -> u8 {
    let (enabled, snapshot, _) = match fetch() {
        Ok(parts) => parts,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    let bus = match snapshot
        .filter(|s| enabled && s.connected)
        .and_then(|s| s.bus)
    {
        Some(bus) => bus,
        None => {
            eprintln!("error: bus unavailable (see feathery stream status)");
            return 1;
        }
    };
    if !bus.consumers.is_empty() {
        eprintln!(
            "test postponed: a stream is using the bus right now ({})",
            bus.consumers.join(", ")
        );
        return 1;
    }
    let mut cleanup = Cleanup {
        children: Vec::new(),
        module: None,
    };
    let loaded = Command::new("pactl")
        .args([
            "load-module",
            "module-null-sink",
            &format!("sink_name={SELFTEST_SINK}"),
            "sink_properties=device.description=feathery-selftest",
        ])
        .output();
    match loaded {
        Ok(out) if out.status.success() => {
            cleanup.module = Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        }
        _ => {
            eprintln!("error: could not create the test sink (pactl)");
            return 1;
        }
    }
    let tones = [
        (
            INCLUDED_HZ,
            "{ application.name = \"feathery-selftest-in\" feathery.stream = \"include\" }",
        ),
        (
            EXCLUDED_HZ,
            "{ application.name = \"feathery-selftest-out\" feathery.stream = \"exclude\" }",
        ),
    ];
    for (hz, props) in tones {
        match tone(hz, 6.0, props) {
            Ok(child) => cleanup.children.push(child),
            Err(e) => {
                eprintln!("error: pw-cat: {e}");
                return 1;
            }
        }
    }
    std::thread::sleep(Duration::from_millis(1200));

    let mut failures = 0;
    let check = |name: &str, raw: &[u8], want_in: bool, want_out: bool| -> bool {
        let left = left_channel(raw);
        let tail = &left[left.len() / 2..];
        let (p_in, p_out) = (tone_power(tail, INCLUDED_HZ), tone_power(tail, EXCLUDED_HZ));
        let has_in = p_in > 0.002;
        let has_out = p_out > 0.002;
        let ok = !tail.is_empty() && has_in == want_in && has_out == want_out;
        println!(
            "{} {name}: included app {}, excluded app {}",
            if ok { "ok:" } else { "error:" },
            if has_in { "present" } else { "absent" },
            if has_out { "present" } else { "absent" },
        );
        ok
    };
    match record(
        &bus.name,
        "{ application.name = \"feathery-selftest-recorder\" }",
        1.5,
    ) {
        Ok(raw) => {
            if !check("bus", &raw, true, false) {
                failures += 1;
            }
        }
        Err(e) => {
            eprintln!("error: pw-record: {e}");
            failures += 1;
        }
    }
    let monitor = "{ application.name = \"feathery-selftest-browser\" stream.capture.sink = true feathery.stream.capture = \"redirect\" }";
    match record(SELFTEST_SINK, monitor, 1.5) {
        Ok(raw) => {
            if !check("redirected system sound", &raw, true, false) {
                failures += 1;
            }
        }
        Err(e) => {
            eprintln!("error: pw-record: {e}");
            failures += 1;
        }
    }
    drop(cleanup);
    if failures == 0 {
        println!("Stream: audio separation working.");
    }
    u8::from(failures > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, amplitude: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| {
                amplitude * (2.0 * std::f64::consts::PI * hz * i as f64 / RATE as f64).sin() as f32
            })
            .collect()
    }

    #[test]
    fn tone_power_finds_the_tone_and_ignores_the_other() {
        let samples = sine(INCLUDED_HZ, 0.3, RATE);
        assert!(tone_power(&samples, INCLUDED_HZ) > 0.02);
        assert!(tone_power(&samples, EXCLUDED_HZ) < 0.0001);
        assert!(tone_power(&vec![0.0; RATE], INCLUDED_HZ) < 1e-9);
    }

    #[test]
    fn left_channel_takes_every_other_float() {
        let mut raw = Vec::new();
        for (l, r) in [(0.5f32, -1.0f32), (0.25, 2.0)] {
            raw.extend_from_slice(&l.to_le_bytes());
            raw.extend_from_slice(&r.to_le_bytes());
        }
        assert_eq!(left_channel(&raw), [0.5, 0.25]);
    }
}
