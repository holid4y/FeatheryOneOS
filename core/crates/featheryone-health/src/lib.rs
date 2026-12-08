//! The PC health check, the legacy `pc-health` script brought into the core: the same checks
//! with the same texts and thresholds, the repairs through the usual channels (systemd D-Bus,
//! the root service socket, the Hyprland socket) and the report that humans and the mobile app
//! read.

pub mod btrfs;
pub mod compare;
pub mod crash;
pub mod disk_usage;
pub mod env;
pub mod firmware;
pub mod gpus;
pub mod journal;
pub mod mce;
pub mod mounts;
pub mod programs;
pub mod report;
pub mod root_client;
pub mod smart;
pub mod state;
pub mod systemd;
pub mod theme;
pub mod units;
pub mod waywallen;
pub mod window;

use featheryone::log::{log, Priority};
use featheryone::root::{RootAction, SmartDevice};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The level of a problem: the three levels, from mildest to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Warning,
    Error,
    Critical,
}

impl Level {
    /// The name as it goes into `problems.json`, the same as the legacy script's.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Critical => "critical",
        }
    }

    /// The matching level in the core's notifier.
    pub fn notice(self) -> featheryone::notify::Level {
        match self {
            Self::Warning => featheryone::notify::Level::Warning,
            Self::Error => featheryone::notify::Level::Error,
            Self::Critical => featheryone::notify::Level::Critical,
        }
    }
}

/// A problem found: level, text, how to fix it and the kind (the `kind` the mobile app uses to
/// avoid repeating disk warnings).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub level: Level,
    pub text: String,
    pub fix: String,
    pub kind: String,
}

/// What a round found, in the order the checks ran: the report only reorders when displaying.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub problems: Vec<Problem>,
    pub fixed: Vec<String>,
    pub ok: Vec<String>,
}

impl Outcome {
    pub fn problem(
        &mut self,
        level: Level,
        text: impl Into<String>,
        fix: impl Into<String>,
        kind: impl Into<String>,
    ) {
        self.problems.push(Problem {
            level,
            text: text.into(),
            fix: fix.into(),
            kind: kind.into(),
        });
    }

    pub fn fixed(&mut self, text: impl Into<String>) {
        self.fixed.push(text.into());
    }

    pub fn ok(&mut self, text: impl Into<String>) {
        self.ok.push(text.into());
    }

    /// The worst level of the round, which decides the warning and the exit code.
    pub fn worst(&self) -> Option<Level> {
        self.problems.iter().map(|p| p.level).max()
    }

    /// The problem texts in the order they came in: the body of the warning.
    pub fn texts(&self) -> Vec<&str> {
        self.problems.iter().map(|p| p.text.as_str()).collect()
    }
}

/// The sha1 in hexadecimal, matching Python's hashlib as used by the legacy script, which the
/// 20 h window key relies on. No new dependency and no copy of the whole input: full blocks are
/// processed directly and only the trailing remainder is padded.
pub fn sha1_hex(data: &[u8]) -> String {
    let mut digest = [
        0x6745_2301u32,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let (full, rest) = data.as_chunks::<64>();
    for chunk in full {
        compress(&mut digest, chunk.as_slice());
    }
    let bits = (data.len() as u64).wrapping_mul(8);
    // The end of the message: the 0x80 marker byte, zeros and the length in bits at the end of the block.
    let mut tail = [0u8; 128];
    tail[..rest.len()].copy_from_slice(rest);
    tail[rest.len()] = 0x80;
    let padded = if rest.len() < 56 { 64 } else { 128 };
    tail[padded - 8..padded].copy_from_slice(&bits.to_be_bytes());
    for block in tail[..padded].chunks(64) {
        let mut full = [0u8; 64];
        full.copy_from_slice(block);
        compress(&mut digest, &full);
    }
    let mut out = String::with_capacity(40);
    for word in digest {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

/// One sha1 compression round over a 64-byte block.
fn compress(digest: &mut [u32; 5], block: &[u8]) {
    let mut w = [0u32; 80];
    for (i, word) in w.iter_mut().take(16).enumerate() {
        let byte = |i: usize| u32::from(block[i]);
        *word = (byte(4 * i) << 24)
            | (byte(4 * i + 1) << 16)
            | (byte(4 * i + 2) << 8)
            | byte(4 * i + 3);
    }
    for i in 16..80 {
        w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
    }
    let (mut a, mut b, mut c, mut d, mut e) =
        (digest[0], digest[1], digest[2], digest[3], digest[4]);
    for (i, word) in w.iter().enumerate() {
        let (f, k) = match i {
            0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
            20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
            40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
            _ => (b ^ c ^ d, 0xCA62_C1D6),
        };
        let temp = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(*word);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = temp;
    }
    digest[0] = digest[0].wrapping_add(a);
    digest[1] = digest[1].wrapping_add(b);
    digest[2] = digest[2].wrapping_add(c);
    digest[3] = digest[3].wrapping_add(d);
    digest[4] = digest[4].wrapping_add(e);
}

/// One round of the checks in the legacy order (units, disk, btrfs, smart, hdd, waywallen,
/// theme, gpus, mce, crash), with C:, the journal and the BIOS (new) at the ends. The state is
/// changed in place (`unsafe_shutdowns` from crash); the caller persists it.
pub async fn run(env: &crate::env::Env, state: &mut state::HealthState) -> Outcome {
    let mut outcome = Outcome::default();
    units::check(
        &mut outcome,
        env.user_bus.as_ref(),
        env.system_bus.as_ref(),
        &env.safe_restart,
        env.hdd_unit().as_deref(),
        env.fixes,
    )
    .await;
    let mut nvme_smart: Option<Value> = None;
    if let Err(error) = disk(env, &mut outcome).await {
        outcome.problem(
            Level::Warning,
            format!("check_disk failed: {error}"),
            "",
            "",
        );
    }
    if let Err(error) = btrfs(env, &mut outcome).await {
        outcome.problem(
            Level::Warning,
            format!("check_btrfs failed: {error}"),
            "",
            "",
        );
    }
    if let Err(error) = smart(env, &mut outcome, &mut nvme_smart).await {
        outcome.problem(
            Level::Warning,
            format!("check_smart failed: {error}"),
            "",
            "",
        );
    }
    let mut relaunch_after_hdd = false;
    if let Err(error) = hdd(env, &mut outcome, &mut relaunch_after_hdd).await {
        outcome.problem(Level::Warning, format!("check_hdd failed: {error}"), "", "");
    }
    if let Err(error) = windows(env, &mut outcome).await {
        outcome.problem(
            Level::Warning,
            format!("check_windows failed: {error}"),
            "",
            "",
        );
    }
    if let Err(error) = waywallen(env, &mut outcome, relaunch_after_hdd).await {
        outcome.problem(
            Level::Warning,
            format!("check_waywallen failed: {error}"),
            "",
            "",
        );
    }
    if let Err(error) =
        theme::check(&mut outcome, &env.scheme, env.user_bus.as_ref(), env.fixes).await
    {
        outcome.problem(
            Level::Warning,
            format!("check_theme failed: {error}"),
            "",
            "",
        );
    }
    if let Err(error) = gpus(env, state, &mut outcome).await {
        outcome.problem(
            Level::Warning,
            format!("check_gpus failed: {error}"),
            "",
            "",
        );
    }
    if let Err(error) = mce(env, &mut outcome).await {
        outcome.problem(Level::Warning, format!("check_mce failed: {error}"), "", "");
    }
    if let Err(error) = crash(state, &mut outcome, nvme_smart.as_ref()).await {
        outcome.problem(
            Level::Warning,
            format!("check_crash failed: {error}"),
            "",
            "",
        );
    }
    if let Err(error) = journal(env, &mut outcome).await {
        outcome.problem(
            Level::Warning,
            format!("check_journal failed: {error}"),
            "",
            "",
        );
    }
    if let Err(error) = firmware::check(&mut outcome, &env.firmware) {
        outcome.problem(
            Level::Warning,
            format!("check_firmware failed: {error}"),
            "",
            "",
        );
    }
    outcome
}

/// Disk space: each mount in the list with its own threshold (the root at 10%, the HDD at
/// 5%); anything that is not mounted is skipped.
async fn disk(env: &crate::env::Env, outcome: &mut Outcome) -> Result<(), String> {
    for (path, label, min) in &env.disks {
        if !disk_usage::is_mount(path) {
            continue;
        }
        let Some(usage) = disk_usage::usage_of(path) else {
            return Err(format!("{}: statvfs did not respond", path.display()));
        };
        match disk_usage::problem(label, *min, &usage) {
            Some(problem) => outcome.problems.push(problem),
            None => outcome.ok(disk_usage::ok_line(label, usage.free)),
        }
    }
    Ok(())
}

/// The btrfs error counters and the scrub: a failing command is the "not verified" warning and
/// skips the scrub (the "no sudo" case); a non-zero counter is the critical, and the scrub
/// still runs then.
async fn btrfs(env: &crate::env::Env, outcome: &mut Outcome) -> Result<(), String> {
    let stats = env.root.ask(&RootAction::DiskBtrfsStats).await?;
    let exit = stats.get("exit").and_then(Value::as_i64).unwrap_or(-1) as i32;
    let stdout = stats
        .get("stdout")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let clean = matches!(
        btrfs::stats_verdict(exit, stdout),
        btrfs::StatsVerdict::Clean
    );
    match btrfs::stats_verdict(exit, stdout) {
        btrfs::StatsVerdict::Clean => {}
        btrfs::StatsVerdict::Counters(problem) => outcome.problems.push(problem),
        // The "no sudo" path: the warning and no scrub.
        btrfs::StatsVerdict::Failed(problem) => {
            outcome.problems.push(problem);
            return Ok(());
        }
    }
    let scrub = env.root.ask(&RootAction::DiskBtrfsScrubStatus).await;
    let scrub_text = scrub
        .ok()
        .and_then(|result| {
            result
                .get("stdout")
                .and_then(Value::as_str)
                .map(String::from)
        })
        .unwrap_or_default();
    match btrfs::scrub_problem(&scrub_text) {
        Some(problem) => outcome.problems.push(problem),
        // The ok line belongs to clean stats.
        None if clean => outcome.ok(btrfs::OK_LINE),
        None => {}
    }
    Ok(())
}

/// The SMART data of the two disks; the NVMe JSON is kept for the crash check (a single
/// request). A smartctl that does not respond is the "not verified" warning, never silence.
async fn smart(
    env: &crate::env::Env,
    outcome: &mut Outcome,
    nvme_smart: &mut Option<Value>,
) -> Result<(), String> {
    for (device, file) in [(SmartDevice::Nvme0, "nvme0n1"), (SmartDevice::Sda, "sda")] {
        if !env.disk_root.join(file).try_exists().unwrap_or(false) {
            continue;
        }
        let json = env
            .root
            .ask(&RootAction::DiskSmart { device })
            .await
            .ok()
            .and_then(|result| {
                result
                    .get("stdout")
                    .and_then(Value::as_str)
                    .and_then(|text| serde_json::from_str::<Value>(text).ok())
            });
        let Some(json) = json else {
            outcome
                .problems
                .push(smart::unverified(device.device_path()));
            continue;
        };
        let (name, bad) = smart::scan(&json);
        match smart::problem(&name, &bad, device.device_path()) {
            Some(problem) => outcome.problems.push(problem),
            None => outcome.ok(smart::ok_line(&name)),
        }
        if device == SmartDevice::Nvme0 {
            *nvme_smart = Some(json);
        }
    }
    Ok(())
}

/// The HDD through its mount unit; mounted again after the repair relaunches Waywallen (the
/// order is: the HDD repair, then Waywallen). Without an HDD in the manifest, or outside the
/// fstab, nothing.
async fn hdd(
    env: &crate::env::Env,
    outcome: &mut Outcome,
    relaunch: &mut bool,
) -> Result<(), String> {
    let Some((volume, letter)) = &env.hdd else {
        return Ok(());
    };
    let Some(shown) = env.shown(volume, letter) else {
        return Ok(());
    };
    let verdict =
        mounts::check(env.system_bus.as_ref(), &shown.volume, env.fixes, &env.root).await?;
    if verdict == mounts::MountVerdict::Fixed {
        *relaunch = true;
    }
    mounts::report(outcome, mounts::Role::Hdd, &shown, verdict);
    Ok(())
}

/// The Windows C: drive, the same question as for the HDD with the unit and the device the
/// fstab gives it; outside the fstab, nothing.
async fn windows(env: &crate::env::Env, outcome: &mut Outcome) -> Result<(), String> {
    let Some(shown) = env.shown(&env.windows, "C:") else {
        return Ok(());
    };
    let verdict =
        mounts::check(env.system_bus.as_ref(), &shown.volume, env.fixes, &env.root).await?;
    mounts::report(outcome, mounts::Role::Windows, &shown, verdict);
    Ok(())
}

/// Waywallen: without the Hyprland socket the check does not run. The relaunch also comes from
/// the HDD repair (`relaunch_after_hdd`), in the same order as the legacy script.
async fn waywallen(
    env: &crate::env::Env,
    outcome: &mut Outcome,
    relaunch_after_hdd: bool,
) -> Result<(), String> {
    if relaunch_after_hdd {
        if let Some(socket) = env.hyprland.as_deref() {
            let _ = featheryone::hypr::ask(socket, &env.relaunch_request()).await;
        }
    }
    let Some(socket) = env.hyprland.as_deref() else {
        return Ok(());
    };
    let running = programs::run(&env.pgrep, &["-x", "waywallen"], env.program_deadline).await;
    if running.success() {
        return Ok(());
    }
    let mut running_after = None;
    if env.fixes {
        let _ = featheryone::hypr::ask(socket, &env.relaunch_request()).await;
        tokio::time::sleep(env.waywallen_wait).await;
        let again = programs::run(&env.pgrep, &["-x", "waywallen"], env.program_deadline).await;
        running_after = Some(again.success());
    }
    waywallen::check(outcome, false, running_after);
    Ok(())
}

/// The GPU on the bus and in the kernel log. The card is the boot one (`boot_vga`) and is
/// remembered in the state: if it disappears from the bus, the remembered one is the one that
/// "went missing". With no boot card and none remembered, there is nothing to check.
async fn gpus(
    env: &crate::env::Env,
    state: &mut state::HealthState,
    outcome: &mut Outcome,
) -> Result<(), String> {
    if let Some(found) = gpus::Gpu::detect(&env.pci_devices, &env.pci_ids) {
        state.gpu = Some(found);
    }
    let Some(gpu) = state.gpu.as_ref() else {
        return Ok(());
    };
    let vendor = format!("{}:", gpu.vendor);
    let pci = programs::run(&env.lspci, &["-n", "-d", &vendor], env.program_deadline).await;
    let kernel = programs::run(
        &env.journalctl,
        &["-k", "-b", "--no-pager", "-o", "cat", "-p", "err"],
        env.program_deadline,
    )
    .await;
    gpus::check(outcome, gpu, &pci.stdout, &kernel.stdout);
    Ok(())
}

/// Hardware errors in this boot's kernel log, using journalctl's `-g` filter.
async fn mce(env: &crate::env::Env, outcome: &mut Outcome) -> Result<(), String> {
    let log = programs::run(
        &env.journalctl,
        &[
            "-k",
            "-b",
            "--no-pager",
            "-o",
            "cat",
            "-g",
            "\\[Hardware Error\\]",
        ],
        env.program_deadline,
    )
    .await;
    mce::check(outcome, &log.stdout);
    Ok(())
}

/// Unclean shutdowns, the delta of the NVMe SMART counter (the JSON check_smart already read;
/// without it, silence).
async fn crash(
    state: &mut state::HealthState,
    outcome: &mut Outcome,
    nvme_smart: Option<&Value>,
) -> Result<(), String> {
    let Some(nvme) = nvme_smart else {
        return Ok(());
    };
    match crash::scan(nvme, state)? {
        crash::Crash::Delta(delta) => outcome.problems.push(crash::problem(delta)),
        crash::Crash::Skipped | crash::Crash::Learned => {}
    }
    Ok(())
}

/// The journal against the journald cap: above it, a size vacuum in active mode (never delete
/// by glob); if the usage cannot be parsed or there is no cap, nothing, the finding stays
/// undetermined.
async fn journal(env: &crate::env::Env, outcome: &mut Outcome) -> Result<(), String> {
    let usage = programs::run(&env.journalctl, &["--disk-usage"], env.program_deadline).await;
    let Some(used) = journal::usage_mib(&usage.stdout) else {
        log(
            Priority::Info,
            "health",
            "journal.usage-unparsed",
            &format!("journalctl said: {}", usage.stdout.trim()),
        );
        return Ok(());
    };
    let confs = env
        .journald_conf
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .collect::<Vec<String>>();
    let Some(cap) = journal::cap_mib(&confs) else {
        return Ok(());
    };
    let mut vacuum = None;
    if used > cap && env.fixes {
        vacuum = Some(
            env.root
                .ask(&RootAction::JournalVacuum {
                    size_mib: u32::try_from(cap).unwrap_or(u32::MAX),
                })
                .await
                .is_ok(),
        );
    }
    journal::check(outcome, used, cap, vacuum);
    Ok(())
}
