//! The desired-state manifest (`~/.config/featheryone/manifest.toml`).
//!
//! Each section belongs to a module and is rejected if it has an unknown field: a typo in the
//! manifest shows up right away, with file and line, instead of silently becoming a default.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use toml::Spanned;

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("{}: does not exist", path.display())]
    Missing { path: PathBuf },
    #[error("could not read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{}:{line}: {message}", path.display())]
    Invalid {
        path: PathBuf,
        line: usize,
        message: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default)]
    pub notify: Notify,
    #[serde(default, rename = "launcher")]
    pub launchers: Vec<Launcher>,
    #[serde(default)]
    pub monitors: Monitors,
    #[serde(default)]
    pub session: Session,
    #[serde(default)]
    pub health: Health,
    #[serde(default)]
    pub integrity: Integrity,
    #[serde(default)]
    pub dual_boot: DualBoot,
    #[serde(default)]
    pub stream: Stream,
    #[serde(default)]
    pub panel: Panel,
}

/// Notifications: the app name shown in notifications and the unit whose active state means
/// "game open".
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Notify {
    pub app: String,
    pub game_unit: String,
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            app: "FeatheryOne".into(),
            game_unit: "gsr-replay.service".into(),
        }
    }
}

/// Monitors by model, never by connector: the connector name changes with the order of the
/// cards, the model does not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Monitors {
    /// Model of the main monitor; empty: the one with the highest refresh rate.
    pub main: String,
    /// Model of the top monitor; empty: the one that already had the role, or the best of the
    /// others.
    pub top: String,
}

/// Turns the optional parts of the session on and off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Session {
    /// TF2 focus guard: off by default, the unit never starts.
    pub tf2_focus_guard: bool,
}

/// PC health: the user units the check may restart without closing anything that is open. A
/// unit in the list that no longer exists is silently ignored (the check only consults the
/// list when a unit has failed), with no manifest error on the switch.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Health {
    pub safe_restart: Vec<String>,
}

impl Default for Health {
    fn default() -> Self {
        Self {
            safe_restart: [
                "wallpaper-sync.service",
                "theme-palette-sync.service",
                "wallpaper-sync.path",
                "theme-palette-sync.path",
                "steam-caelestia-theme.service",
                "notif-sound.service",
                "hypr-game-monitor.service",
                "bluetooth-agent.service",
                "pwsp-daemon.service",
                "equicord-reinject.service",
                "equicord-reinject.path",
                "millennium-hooks.path",
                "steam-glassdusk-sync.path",
                "trivo-install.path",
                "caelestia-icon-refresh.path",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        }
    }
}

/// The stream audio bus: which apps never go into a screen share and which apps' "system audio"
/// captures are pointed at the bus. Names match `application.process.binary` or
/// `application.name`, case-insensitively.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Stream {
    pub enabled: bool,
    /// `node.name` of the bus declared in the PipeWire configuration.
    pub bus: String,
    pub exclude: Vec<String>,
    pub exclude_roles: Vec<String>,
    pub system_capture: Vec<String>,
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            enabled: true,
            bus: "feathery_stream".into(),
            exclude: strings(&[
                "discord",
                "vesktop",
                "equibop",
                "legcord",
                "webcord",
                "armcord",
                "trivo",
                "teamspeak",
                "ts3client",
                "mumble",
                "telegram-desktop",
                "whatsie",
                "signal-desktop",
                "zoom",
                "skype",
                "element",
                "sd_generic",
                "sd_dummy",
                "speech-dispatcher",
                "pwsp",
                "pwsp-daemon",
                "pwsp-gui",
            ]),
            exclude_roles: strings(&["phone", "communication", "notification", "event"]),
            system_capture: strings(&[
                "helium",
                "chromium",
                "chromium-browser",
                "chrome",
                "google-chrome",
                "brave",
                "brave-browser",
                "msedge",
                "microsoft-edge",
                "vivaldi",
                "opera",
                "trivo",
            ]),
        }
    }
}

/// The tablet panel: the loopback HTTP server that the tablet app queries over USB. Validated
/// on load: an invalid port, package or limit rejects the manifest with the section line.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawPanel")]
pub struct Panel {
    pub enabled: bool,
    /// Port on 127.0.0.1, the same on the PC and tablet sides (`adb reverse` mirrors both).
    pub port: u16,
    /// The Android package of the panel app; a device without it is ignored.
    pub package: String,
    /// Requests per second, per token.
    pub rate_limit: u32,
    /// Also on the local network (private and link-local IPs only, always with a token): the
    /// tablet talks to the PC over Wi-Fi and the cable is kept for pairing and debugging. Off,
    /// loopback only (adb reverse).
    pub lan: bool,
}

impl Panel {
    pub const DEFAULT_PORT: u16 = 47810;
    pub const DEFAULT_PACKAGE: &'static str = "one.feathery.panel";
    pub const DEFAULT_RATE_LIMIT: u32 = 30;
    pub const MAX_RATE_LIMIT: u32 = 1000;
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            enabled: true,
            port: Self::DEFAULT_PORT,
            package: Self::DEFAULT_PACKAGE.into(),
            rate_limit: Self::DEFAULT_RATE_LIMIT,
            lan: true,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawPanel {
    enabled: bool,
    port: u16,
    package: String,
    rate_limit: u32,
    lan: bool,
}

impl Default for RawPanel {
    fn default() -> Self {
        let panel = Panel::default();
        Self {
            enabled: panel.enabled,
            port: panel.port,
            package: panel.package,
            rate_limit: panel.rate_limit,
            lan: panel.lan,
        }
    }
}

impl TryFrom<RawPanel> for Panel {
    type Error = String;

    fn try_from(raw: RawPanel) -> Result<Self, String> {
        // Low ports need privileges and 0 means "any": neither works for the reverse.
        if raw.port < 1024 {
            return Err(format!(
                "panel: port {} is outside the range 1024 to 65535",
                raw.port
            ));
        }
        if !android_package(&raw.package) {
            return Err(format!(
                "panel: \"{}\" is not an Android package name (use dot-separated parts, like one.feathery.panel)",
                raw.package
            ));
        }
        if raw.rate_limit == 0 || raw.rate_limit > Panel::MAX_RATE_LIMIT {
            return Err(format!(
                "panel: rate_limit {} is outside the range 1 to {}",
                raw.rate_limit,
                Panel::MAX_RATE_LIMIT
            ));
        }
        Ok(Self {
            enabled: raw.enabled,
            port: raw.port,
            package: raw.package,
            rate_limit: raw.rate_limit,
            lan: raw.lan,
        })
    }
}

/// Android package name: at least two dot-separated parts, each starting with a letter and
/// containing only letters, digits and `_`. The name goes into `adb shell` commands, so nothing
/// else gets through.
fn android_package(name: &str) -> bool {
    let mut parts = 0;
    for part in name.split('.') {
        let mut chars = part.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return false;
        }
        parts += 1;
    }
    parts >= 2
}

/// The Linux and Windows switch: the paths of the contract with the Windows side and the
/// Discord DevTools port.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DualBoot {
    /// Root of the HDD shared with Windows (`D:` there). Empty: none configured.
    pub hdd: PathBuf,
    /// The HDD drive letter on Windows (`D:`), only for the chkdsk text. Empty: the notice says
    /// "on the HDD letter".
    pub hdd_letter: String,
    /// Where the Windows C: drive mounts.
    pub windows_mount: PathBuf,
    /// The Windows account that receives the state (handoff rule: `Users/Administrator`).
    pub windows_user: String,
    /// The Discord DevTools port on localhost.
    pub discord_devtools_port: u16,
}

impl DualBoot {
    /// The disk shared with Windows; `None` when the manifest does not say which one it is, and
    /// the switch commands then refuse instead of guessing.
    pub fn shared_disk(&self) -> Option<&Path> {
        Some(self.hdd.as_path()).filter(|p| p.is_absolute())
    }
}

impl Default for DualBoot {
    fn default() -> Self {
        Self {
            hdd: PathBuf::new(),
            hdd_letter: String::new(),
            windows_mount: PathBuf::from("/mnt/windows"),
            windows_user: "Administrator".into(),
            discord_devtools_port: 9223,
        }
    }
}

/// The `[integrity]` section: the rules for the desired state that lives in the home directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Integrity {
    /// Packages checked with `rpm -V` in the daily check.
    #[serde(default)]
    pub rpm_verify: Vec<String>,
    #[serde(default, rename = "rule")]
    pub rules: Vec<Spanned<IntegrityRule>>,
}

/// An integrity rule: exactly one of the 8 kinds. The `parse` validation rejects a rule with
/// no kind or with two.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegrityRule {
    #[serde(default)]
    symlink: Option<SymlinkRule>,
    #[serde(default)]
    patch: Option<PatchRule>,
    #[serde(default)]
    file: Option<FileRule>,
    #[serde(default)]
    cdm: Option<CdmRule>,
    #[serde(default)]
    inject: Option<InjectRule>,
    #[serde(default)]
    theme: Option<ThemeRule>,
    #[serde(default, rename = "reload-icons")]
    reload_icons: Option<ReloadIconsRule>,
    #[serde(default)]
    prune: Option<PruneRule>,
}

/// An exact symlink: the path points to the target, or nothing exists there.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SymlinkRule {
    /// The symlink to ensure (`~/...` is accepted).
    pub path: PathBuf,
    /// The exact target, character by character (the steamrt64 hook points to `/run/host/...`
    /// on purpose: inside the container that is the host root).
    pub target: PathBuf,
    /// Gate: the rule only applies while this path exists (Millennium installed).
    #[serde(default)]
    pub requires: Option<PathBuf>,
}

/// A git patch applied to a clone in the home directory, checked and reapplied per file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchRule {
    /// The clone (git repository) where the patch lives.
    pub repo: PathBuf,
    /// The `.patch` file (one per rule, generated by the capture).
    pub patch: PathBuf,
    /// The clone files the patch touches, relative to the clone.
    pub files: Vec<String>,
}

/// A file copied from a canonical source to the destination.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRule {
    /// The canonical copy (the source of truth outside the clone).
    pub source: PathBuf,
    pub destination: PathBuf,
}

/// The Widevine CDM copied from the main profile to an app profile.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CdmRule {
    /// Where the CDM versions live in the main profile (`WidevineCdm`).
    pub main: PathBuf,
    /// The profile of the app that needs the CDM.
    pub profile: PathBuf,
}

/// A loader injected in place of the original file, identified by its content.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InjectRule {
    /// The loader to install when the target is not injected.
    pub loader: PathBuf,
    /// The injected marker, searched for in the target content.
    pub marker: String,
    /// The watched directory; the targets are the `app-*/resources` inside it.
    pub watch: PathBuf,
}

/// A theme regenerated by a registered generator when the original files change.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeRule {
    /// The theme directory.
    pub theme: PathBuf,
    /// The registered generator (`glass-dusk` belongs to `palette`).
    pub generator: String,
}

/// The shell icon reload: fixed fields (the two `icon-theme.cache` files and the waits).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReloadIconsRule {}

/// The WirePlumber state cleanup: fixed fields (the state directory and the filters).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PruneRule {}

/// The kind of a rule, with its data; exactly one per rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind<'a> {
    Symlink(&'a SymlinkRule),
    Patch(&'a PatchRule),
    File(&'a FileRule),
    Cdm(&'a CdmRule),
    Inject(&'a InjectRule),
    Theme(&'a ThemeRule),
    ReloadIcons,
    Prune,
}

impl IntegrityRule {
    /// The rule kind; `None` before the `parse` validation (a rule with no kind or with two).
    pub fn kind(&self) -> Option<RuleKind<'_>> {
        let present = [
            self.symlink.is_some(),
            self.patch.is_some(),
            self.file.is_some(),
            self.cdm.is_some(),
            self.inject.is_some(),
            self.theme.is_some(),
            self.reload_icons.is_some(),
            self.prune.is_some(),
        ];
        if present.iter().filter(|p| **p).count() != 1 {
            return None;
        }
        if let Some(r) = self.symlink.as_ref() {
            return Some(RuleKind::Symlink(r));
        }
        if let Some(r) = self.patch.as_ref() {
            return Some(RuleKind::Patch(r));
        }
        if let Some(r) = self.file.as_ref() {
            return Some(RuleKind::File(r));
        }
        if let Some(r) = self.cdm.as_ref() {
            return Some(RuleKind::Cdm(r));
        }
        if let Some(r) = self.inject.as_ref() {
            return Some(RuleKind::Inject(r));
        }
        if let Some(r) = self.theme.as_ref() {
            return Some(RuleKind::Theme(r));
        }
        if self.reload_icons.is_some() {
            return Some(RuleKind::ReloadIcons);
        }
        self.prune.is_some().then_some(RuleKind::Prune)
    }

    /// The kind name, as in the manifest.
    pub fn kind_name(&self) -> &'static str {
        match self.kind() {
            Some(RuleKind::Symlink(_)) => "symlink",
            Some(RuleKind::Patch(_)) => "patch",
            Some(RuleKind::File(_)) => "file",
            Some(RuleKind::Cdm(_)) => "cdm",
            Some(RuleKind::Inject(_)) => "inject",
            Some(RuleKind::Theme(_)) => "theme",
            Some(RuleKind::ReloadIcons) => "reload-icons",
            Some(RuleKind::Prune) => "prune",
            None => "no kind",
        }
    }

    pub fn symlink(&self) -> Option<&SymlinkRule> {
        self.symlink.as_ref()
    }

    pub fn patch(&self) -> Option<&PatchRule> {
        self.patch.as_ref()
    }

    pub fn file(&self) -> Option<&FileRule> {
        self.file.as_ref()
    }

    pub fn cdm(&self) -> Option<&CdmRule> {
        self.cdm.as_ref()
    }

    pub fn inject(&self) -> Option<&InjectRule> {
        self.inject.as_ref()
    }

    pub fn theme(&self) -> Option<&ThemeRule> {
        self.theme.as_ref()
    }
}

/// A valid rule path: absolute or inside the home directory (`~/...`).
fn rule_path_valid(path: &Path) -> bool {
    path.is_absolute() || path.strip_prefix("~").is_ok()
}

/// Validates an integrity rule; `Err` carries the reason, ready for the error message.
fn validate_rule(rule: &IntegrityRule) -> Result<(), String> {
    let Some(kind) = rule.kind() else {
        return Err(format!(
            "no kind (use one of: {})",
            [
                "symlink",
                "patch",
                "file",
                "cdm",
                "inject",
                "theme",
                "reload-icons",
                "prune",
            ]
            .join(", ")
        ));
    };
    let mut paths: Vec<(&Path, &str)> = Vec::new();
    match kind {
        RuleKind::Symlink(r) => {
            paths.push((&r.path, "path"));
            paths.push((&r.target, "target"));
            if let Some(requires) = r.requires.as_deref() {
                paths.push((requires, "requires"));
            }
        }
        RuleKind::Patch(r) => {
            paths.push((&r.repo, "repo"));
            paths.push((&r.patch, "patch"));
        }
        RuleKind::File(r) => {
            paths.push((&r.source, "source"));
            paths.push((&r.destination, "destination"));
        }
        RuleKind::Cdm(r) => {
            paths.push((&r.main, "main"));
            paths.push((&r.profile, "profile"));
        }
        RuleKind::Inject(r) => {
            paths.push((&r.loader, "loader"));
            paths.push((&r.watch, "watch"));
        }
        RuleKind::Theme(r) => paths.push((&r.theme, "theme")),
        RuleKind::ReloadIcons | RuleKind::Prune => {}
    }
    for (path, name) in paths {
        if !rule_path_valid(path) {
            return Err(format!(
                "{name} must be an absolute path or ~/..., not \"{}\"",
                path.display()
            ));
        }
    }
    if let RuleKind::Patch(r) = kind {
        if r.files.is_empty() {
            return Err("patch without files (list the files the patch touches)".into());
        }
        if let Some(file) = r.files.iter().find(|f| Path::new(f).is_absolute()) {
            return Err(format!(
                "patch files must be relative to the clone, not \"{file}\""
            ));
        }
    }
    Ok(())
}

/// An app opened by the launcher: program, fixed arguments, environment and how it runs.
///
/// In `args`, `env` and `env_default`, `{home}` becomes the caller's home directory.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launcher {
    name: Spanned<String>,
    /// Program to run: an absolute path, `~/...` (in the home directory) or a name looked up in
    /// PATH.
    #[serde(default)]
    pub exec: Option<PathBuf>,
    /// The program is the caller's first argument (and the others go to it).
    #[serde(default)]
    pub exec_from_args: bool,
    /// Runs another launcher from the manifest, with this one's arguments and environment first.
    #[serde(default)]
    pub via: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Value used when the variable does not exist or is empty.
    #[serde(default)]
    pub env_default: BTreeMap<String, String>,
    /// Item appended to the end of a `:`-separated list, if it is not already in it.
    #[serde(default)]
    pub env_append: BTreeMap<String, String>,
    #[serde(default)]
    pub unset: Vec<String>,
    /// Holds the screen lock (org.freedesktop.ScreenSaver) while the app runs; the text is the
    /// name shown to anyone asking who is holding it.
    #[serde(default)]
    pub inhibit_idle: Option<String>,
    /// Reason for the held screen lock (default: "in use").
    #[serde(default = "default_inhibit_reason")]
    pub inhibit_reason: String,
    /// Opens and returns right away, without waiting for the app (and without tying its output
    /// to the caller's).
    #[serde(default)]
    pub detach: bool,
    /// If the program is missing, shows an error notification with this title and exits with 1.
    #[serde(default)]
    pub if_missing: Option<String>,
    /// When called by a process with NoNewPrivs (Discord, Steam), the app starts in its own
    /// user systemd unit: without the inheritance and outside the caller's cgroup.
    #[serde(default)]
    pub no_new_privs: Option<OwnUnit>,
    /// With the app closed and only arguments of this kind, starts the app clean and hands over
    /// the arguments once it is ready (otherwise it keeps the arguments and repeats them on
    /// every restart).
    #[serde(default)]
    pub start_first: Option<StartFirst>,
    /// Electron app that gets a script inside its main process: the launcher opens the app with
    /// `--inspect` on a loopback port picked on the spot, injects the script through the
    /// inspector and closes the inspector. Since the launcher has to stay alive for this, it
    /// does not work with `via`, `detach`, `inhibit_idle` or `start_first`.
    #[serde(default)]
    pub inspect_inject: Option<InspectInject>,
    /// Links that open in another launcher (the first one that matches).
    #[serde(default, rename = "route")]
    pub routes: Vec<Route>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnUnit {
    /// Prefix of the unit name; the caller's pid goes at the end.
    pub unit: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectInject {
    /// The JavaScript to inject (`~/...` is accepted); it is read on every launch, so an edit
    /// takes effect on the next one.
    pub script: PathBuf,
    /// Seconds to wait for the inspector and the app's main module.
    pub timeout: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartFirst {
    pub args_prefix: String,
    /// File with the pid of the running instance (`~/...` is accepted).
    pub pidfile: PathBuf,
    /// Process that indicates the interface is ready.
    pub ready: String,
    /// Seconds to wait for `ready`.
    pub timeout: u64,
    /// Extra seconds after `ready`.
    pub settle: u64,
}

/// An `http(s)://<host>...` link that opens in another launcher.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub to: String,
    pub hosts: Vec<String>,
    /// Fragments that, anywhere after the host, keep the link in this launcher.
    #[serde(default)]
    pub keep_if: Vec<String>,
    #[serde(default)]
    pub vars: BTreeMap<String, VarRule>,
    #[serde(rename = "path")]
    pub paths: Vec<RoutePath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutePath {
    /// An exact path, or one ending in `{name}` to capture the last segment. `/` also matches
    /// the empty path.
    #[serde(rename = "match")]
    pub pattern: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VarRule {
    /// Accepted characters, with ranges: `A-Za-z0-9_-` (a trailing `-` is a literal hyphen).
    pub chars: String,
    pub max: usize,
}

impl VarRule {
    fn accepts(&self, value: &str) -> bool {
        let set: Vec<char> = self.chars.chars().collect();
        let ok = |c: char| {
            let mut i = 0;
            while i < set.len() {
                if i + 2 < set.len() && set[i + 1] == '-' {
                    if (set[i]..=set[i + 2]).contains(&c) {
                        return true;
                    }
                    i += 3;
                } else {
                    if set[i] == c {
                        return true;
                    }
                    i += 1;
                }
            }
            false
        };
        (1..=self.max).contains(&value.chars().count()) && value.chars().all(ok)
    }
}

impl Route {
    fn matches(&self, url: &str) -> Option<Vec<String>> {
        let rest = self.hosts.iter().find_map(|host| {
            ["http://", "https://"]
                .iter()
                .find_map(|scheme| url.strip_prefix(scheme)?.strip_prefix(host.as_str()))
        })?;
        if self.keep_if.iter().any(|k| rest.contains(k.as_str())) {
            return None;
        }
        let path = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
        for p in &self.paths {
            if let Some((prefix, var)) =
                p.pattern.strip_suffix('}').and_then(|s| s.rsplit_once('{'))
            {
                let Some(value) = path.strip_prefix(prefix) else {
                    continue;
                };
                let value = value.strip_suffix('/').unwrap_or(value);
                let rule = self.vars.get(var)?;
                if !rule.accepts(value) {
                    // The wrapper gives up on the link here (it does not try other paths).
                    return None;
                }
                let placeholder = format!("{{{var}}}");
                return Some(
                    p.args
                        .iter()
                        .map(|a| a.replace(&placeholder, value))
                        .collect(),
                );
            }
            let same = path == p.pattern || (p.pattern == "/" && path.is_empty());
            if same {
                return Some(p.args.clone());
            }
        }
        None
    }
}

fn default_inhibit_reason() -> String {
    "in use".into()
}

impl Launcher {
    pub fn name(&self) -> &str {
        self.name.get_ref()
    }

    /// Where these arguments go, if they are a link matching some route: the destination
    /// launcher and the arguments for it. Only applies with exactly one argument that is not an
    /// option (`-...`).
    pub fn route(&self, args: &[String]) -> Option<(&str, Vec<String>)> {
        let mut plain = args.iter().filter(|a| !a.starts_with('-'));
        let url = plain.next()?;
        if plain.next().is_some() {
            return None;
        }
        self.routes
            .iter()
            .find_map(|r| r.matches(url).map(|a| (r.to.as_str(), a)))
    }
}

pub fn load(path: &Path) -> Result<Manifest, ManifestError> {
    let text = fs::read_to_string(path).map_err(|source| match source.kind() {
        io::ErrorKind::NotFound => ManifestError::Missing { path: path.into() },
        _ => ManifestError::Read {
            path: path.into(),
            source,
        },
    })?;
    parse(path, &text)
}

/// Parses the text of a manifest; `path` only appears in error messages.
pub fn parse(path: &Path, text: &str) -> Result<Manifest, ManifestError> {
    let invalid = |span: Option<Range<usize>>, message: String| ManifestError::Invalid {
        path: path.into(),
        line: line_at(text, span.map_or(0, |s| s.start)),
        message,
    };
    let manifest: Manifest =
        toml::from_str(text).map_err(|e| invalid(e.span(), e.message().to_owned()))?;
    let names: BTreeSet<&str> = manifest.launchers.iter().map(Launcher::name).collect();
    let mut seen = BTreeSet::new();
    for launcher in &manifest.launchers {
        let span = Some(launcher.name.span());
        let name = launcher.name();
        let refuse =
            |why: String| Err(invalid(span.clone(), format!("launcher \"{name}\": {why}")));
        if name.is_empty() {
            return Err(invalid(span, "launcher without a name".into()));
        }
        let ways = [
            launcher.exec.is_some(),
            launcher.exec_from_args,
            launcher.via.is_some(),
        ];
        if ways.iter().filter(|w| **w).count() != 1 {
            return refuse("use exactly one of exec, exec_from_args or via".into());
        }
        if launcher.detach && launcher.inhibit_idle.is_some() {
            return refuse(
                "detach does not wait for the app, so it cannot hold inhibit_idle".into(),
            );
        }
        if let Some(inject) = &launcher.inspect_inject {
            if launcher.via.is_some() {
                return refuse(
                    "inspect_inject does not work with via (the app belongs to the other launcher)"
                        .into(),
                );
            }
            if launcher.detach || launcher.inhibit_idle.is_some() || launcher.start_first.is_some()
            {
                return refuse(
                    "inspect_inject has to wait for the app: it does not combine with detach, \
                     inhibit_idle or start_first"
                        .into(),
                );
            }
            if !rule_path_valid(&inject.script) {
                return refuse(format!(
                    "inspect_inject.script must be an absolute path or ~/..., not \"{}\"",
                    inject.script.display()
                ));
            }
            if inject.timeout == 0 {
                return refuse("inspect_inject.timeout must be at least 1 second".into());
            }
        }
        let targets = launcher
            .via
            .iter()
            .chain(launcher.routes.iter().map(|r| &r.to));
        for target in targets {
            if !names.contains(target.as_str()) || target == name {
                return refuse(format!(
                    "points to \"{target}\", which is not another launcher"
                ));
            }
        }
        if !seen.insert(name) {
            return Err(invalid(span, format!("launcher \"{name}\" is repeated")));
        }
    }
    for entry in &manifest.integrity.rules {
        let span = Some(entry.span());
        if let Err(why) = validate_rule(entry.get_ref()) {
            return Err(invalid(span, format!("integrity rule: {why}")));
        }
    }
    Ok(manifest)
}

fn line_at(text: &str, offset: usize) -> usize {
    let end = offset.min(text.len());
    text.as_bytes()[..end]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}
