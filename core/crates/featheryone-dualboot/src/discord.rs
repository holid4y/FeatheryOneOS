//! discord-vc: the Discord call that travels along with the OS switch. `save` writes the
//! current channel to `discord.json` on the HDD (even with Discord closed), `restore` goes
//! back to the channel Windows saved and `status` shows both. It talks to Discord through the
//! localhost DevTools with the same JS as the Windows side; "is Discord open?" is answered
//! from `/proc`, the same answer as `pgrep -x Discord`.

use std::fs;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::net::TcpStream;
use tokio::time::sleep;

use crate::devtools::{self, DevtoolsError};
use crate::json::Json;

/// Maximum age of discord.json, in seconds.
pub const MAX_AGE: i64 = 15 * 60;
/// The hosts the network wait checks, the same as the script and the Windows side: the
/// Equicord theme's @import lives on refact0r.github.io.
const NETWORK_HOSTS: [&str; 2] = ["discord.com", "refact0r.github.io"];

const JS_CURRENT: &str = r#"(() => {
  const C = Vencord?.Webpack?.Common; if (!C?.UserStore?.getCurrentUser()) return {ready: false};
  const id = C.SelectedChannelStore.getVoiceChannelId();
  const ch = id ? C.ChannelStore.getChannel(id) : null;
  return {ready: true, channelId: id ?? null, guildId: ch?.guild_id ?? null, name: ch?.name ?? null};
})()"#;

const JS_JOIN: &str = r#"(async (channelId, guildId) => {
  const C = Vencord?.Webpack?.Common; if (!C?.UserStore?.getCurrentUser()) return 'not-ready';
  if (C.SelectedChannelStore.getVoiceChannelId()) return 'already-in-voice';
  let ch = C.ChannelStore.getChannel(channelId);
  for (let i = 0; i < 40 && !ch; i++) { await new Promise(r => setTimeout(r, 250)); ch = C.ChannelStore.getChannel(channelId); }
  if (!ch) return 'no-channel';
  const me = C.UserStore.getCurrentUser().id;
  const vs = C.VoiceStateStore?.getVoiceStatesForChannel(channelId) ?? {};
  if (!Object.values(vs).some(s => s.userId !== me)) return 'empty';
  C.FluxDispatcher.dispatch({type: 'VOICE_CHANNEL_SELECT', guildId: ch.guild_id ?? guildId ?? null, channelId});
  return 'joined';
})"#;

/// Where the progress lines go (`discord-vc:` prefix included): the CLI prints them on
/// stderr, the daemon records them in the shared log.
pub trait LineSink {
    fn line(&mut self, message: &str);
}

/// The CLI writing to stderr, like the original script.
pub struct StderrSink<W: Write> {
    out: W,
}

impl<W: Write> StderrSink<W> {
    pub fn new(out: W) -> Self {
        Self { out }
    }
}

impl<W: Write> LineSink for StderrSink<W> {
    fn line(&mut self, message: &str) {
        let _ = writeln!(self.out, "{message}");
    }
}

/// The restore timings, the original script's; tests inject smaller ones.
#[derive(Debug, Clone, Copy)]
pub struct RestoreTiming {
    /// The pause between attempts (3 s).
    pub attempt_pause: Duration,
    /// How long `empty` and `no-channel` are retried once Discord is ready (60 s).
    pub ready_grace: Duration,
    /// The cap on the whole loop (240 s): Discord can be slow to open or update.
    pub deadline: Duration,
    /// The network wait: total, between attempts and per connection.
    pub network_wait: Duration,
    pub network_retry: Duration,
    pub network_connect: Duration,
}

impl Default for RestoreTiming {
    fn default() -> Self {
        Self {
            attempt_pause: Duration::from_secs(3),
            ready_grace: Duration::from_secs(60),
            deadline: Duration::from_secs(240),
            network_wait: Duration::from_secs(25),
            network_retry: Duration::from_millis(500),
            network_connect: Duration::from_secs(2),
        }
    }
}

/// The paths and programs of discord-vc, as chosen by whoever runs it.
#[derive(Debug, Clone)]
pub struct DiscordEnv {
    /// The `discord.json` on the HDD (`OsSwitch/discord.json`).
    pub state: PathBuf,
    /// Discord's DevTools port.
    pub port: u16,
    /// The `systemd-run` that opens Discord in its own scope.
    pub systemd_run: PathBuf,
    /// The `gtk-launch` that opens Discord through its `.desktop` file with the DevTools port.
    pub gtk_launch: PathBuf,
}

/// The restore decision, pure: what to do with the file that was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreDecision {
    /// Nothing to do, with the text the original script logs.
    Nothing(&'static str),
    /// Join this channel: id and guild as they are in the file, plus the name for the log.
    Restore {
        channel: Json,
        guild: Option<Json>,
        name: Option<String>,
    },
}

/// Seconds since the epoch, like `int(time.time())`.
pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The decision, in the original script's order of checks: target and consumption before the
/// channel, and age only afterwards (a file without `time` is too old).
pub fn decide(data: &Json, now: i64) -> RestoreDecision {
    let wrong_target = data.get("for").and_then(Json::as_str) != Some("linux");
    let consumed = data.get("consumed").is_some_and(Json::truthy);
    let no_channel = !data.get("channelId").is_some_and(Json::truthy);
    if wrong_target || consumed || no_channel {
        return RestoreDecision::Nothing("nothing to restore");
    }
    let time = data.get("time").and_then(Json::as_i64).unwrap_or(0);
    if now - time > MAX_AGE {
        return RestoreDecision::Nothing("discord.json too old; ignored");
    }
    RestoreDecision::Restore {
        channel: data.get("channelId").cloned().unwrap_or(Json::Null),
        guild: data.get("guildId").cloned().filter(|v| *v != Json::Null),
        name: data.get("name").and_then(Json::as_str).map(str::to_owned),
    }
}

/// The file's parsed content, or the error from the failed read.
pub fn load_state(path: &Path) -> Result<Json, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    Json::parse(&text).map_err(|e| e.to_string())
}

/// Writes `discord.json` the way the script does: a temporary file alongside plus a rename,
/// `ensure_ascii=False` and an indent of 2.
pub fn save_state(path: &Path, data: &Json) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = tmp_of(path);
    let text = data.dump(Some(2), false);
    let outcome = fs::write(&tmp, text)
        .and_then(|()| fs::rename(&tmp, path))
        .map_err(|e| e.to_string());
    if outcome.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    outcome
}

/// The script's temporary name: the last suffix is dropped, so `discord.json` becomes
/// `discord.tmp` (and a name without a suffix gets one).
fn tmp_of(path: &Path) -> PathBuf {
    let name = path.file_name().map_or_else(
        || "discord.json".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let tmp = match name.rsplit_once('.') {
        Some((stem, _)) => format!("{stem}.tmp"),
        None => format!("{name}.tmp"),
    };
    path.with_file_name(tmp)
}

/// The current voice channel, via DevTools.
pub async fn current_channel(env: &DiscordEnv) -> Result<Json, DevtoolsError> {
    devtools::evaluate(env.port, "discord.com", JS_CURRENT).await
}

/// `discord-vc save [target]`: saves the current channel; with Discord closed, it saves a
/// null channel all the same.
pub async fn save(env: &DiscordEnv, target: &str, sink: &mut dyn LineSink) {
    let current = current_channel(env).await;
    let current = match current {
        Ok(value) => value,
        Err(e) => {
            sink.line(&format!(
                "discord-vc: could not read Discord ({e}); the call will not carry over"
            ));
            Json::Null
        }
    };
    let data = Json::obj([
        ("from", Json::str("linux")),
        ("for", Json::str(target)),
        ("time", Json::num(now_unix())),
        ("consumed", Json::Bool(false)),
        (
            "channelId",
            current.get("channelId").cloned().unwrap_or(Json::Null),
        ),
        (
            "guildId",
            current.get("guildId").cloned().unwrap_or(Json::Null),
        ),
        ("name", current.get("name").cloned().unwrap_or(Json::Null)),
    ]);
    if let Err(e) = save_state(&env.state, &data) {
        sink.line(&format!("discord-vc: {e}"));
        return;
    }
    let name = current
        .get("name")
        .and_then(Json::as_str)
        .unwrap_or("no call");
    sink.line(&format!("discord-vc: saved: {name}"));
}

/// `discord-vc restore`: reads the file, decides and joins the saved channel.
pub async fn restore(env: &DiscordEnv, timing: &RestoreTiming, sink: &mut dyn LineSink) {
    let data = match load_state(&env.state) {
        Ok(data) => data,
        Err(_) => {
            sink.line("discord-vc: no discord.json");
            return;
        }
    };
    match decide(&data, now_unix()) {
        RestoreDecision::Nothing(reason) => sink.line(&format!("discord-vc: {reason}")),
        RestoreDecision::Restore { .. } => restore_channel(env, timing, &data, sink).await,
    }
}

/// Joins the file's channel and marks `discord.json` as consumed. The file arrives already
/// read and decided on: in the daemon the decision is made at startup; here we only act.
pub async fn restore_channel(
    env: &DiscordEnv,
    timing: &RestoreTiming,
    data: &Json,
    sink: &mut dyn LineSink,
) {
    let channel = data.get("channelId").cloned().unwrap_or(Json::Null);
    let guild = data.get("guildId").cloned().filter(|v| *v != Json::Null);
    let name = data.get("name").and_then(Json::as_str).map(str::to_owned);
    if !discord_open() {
        if !wait_network(timing).await {
            sink.line("discord-vc: network did not answer within 25 s; opening Discord anyway");
        }
        open_discord(env, now_unix());
        sink.line("discord-vc: Discord opened to rejoin the call");
    }
    let result = join_loop(env, timing, &channel, guild.as_ref()).await;
    let mut after = data.clone();
    after.set("consumed", Json::Bool(true));
    after.set("result", Json::str(result.as_deref().unwrap_or("timeout")));
    if let Err(e) = save_state(&env.state, &after) {
        sink.line(&format!("discord-vc: {e}"));
        return;
    }
    // A null name becomes "None" in the text, like the script's f-string.
    sink.line(&format!(
        "discord-vc: restore {}: {}",
        name.as_deref().unwrap_or("None"),
        result.as_deref().unwrap_or("timeout")
    ));
}

/// The restore loop: waits for Discord to become ready, joins the channel and stops at the
/// right result or at the deadline. Errors are swallowed: Discord still opening must not
/// abort the restore.
async fn join_loop(
    env: &DiscordEnv,
    timing: &RestoreTiming,
    channel: &Json,
    guild: Option<&Json>,
) -> Option<String> {
    let deadline = Instant::now() + timing.deadline;
    let mut ready_at: Option<Instant> = None;
    let mut result: Option<String> = None;
    while Instant::now() < deadline {
        if let Ok(current) = current_channel(env).await {
            if current.get("ready").and_then(Json::as_bool) == Some(true) {
                let started = ready_at.get_or_insert_with(Instant::now);
                if let Ok(value) = join(env, channel, guild).await {
                    if let Some(text) = value.as_str() {
                        result = Some(text.to_owned());
                    }
                }
                let stop = matches!(result.as_deref(), Some("joined") | Some("already-in-voice"))
                    || Instant::now() - *started > timing.ready_grace;
                if stop {
                    break;
                }
            }
        }
        sleep(timing.attempt_pause).await;
    }
    result
}

/// `JS_JOIN(channelId, guildId)` with the values formatted like `json.dumps`.
async fn join(
    env: &DiscordEnv,
    channel: &Json,
    guild: Option<&Json>,
) -> Result<Json, DevtoolsError> {
    let guild = guild.unwrap_or(&Json::Null);
    let expression = format!(
        "{}({}, {})",
        JS_JOIN,
        channel.dump(None, false),
        guild.dump(None, false)
    );
    devtools::evaluate(env.port, "discord.com", &expression).await
}

/// The network wait the restore does before opening Discord: same hosts, same cadence.
pub async fn wait_network(timing: &RestoreTiming) -> bool {
    let deadline = Instant::now() + timing.network_wait;
    loop {
        if Instant::now() >= deadline {
            return false;
        }
        let mut ok = true;
        for host in NETWORK_HOSTS {
            let connect =
                tokio::time::timeout(timing.network_connect, TcpStream::connect((host, 443))).await;
            if connect.is_err() || connect.is_ok_and(|r| r.is_err()) {
                ok = false;
                break;
            }
        }
        if ok {
            return true;
        }
        sleep(timing.network_retry).await;
    }
}

/// Whether any process named "Discord" exists in `/proc`, the same answer as `pgrep -x Discord`.
pub fn discord_open() -> bool {
    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(status) = fs::read_to_string(entry.path().join("status")) else {
            continue;
        };
        if status
            .lines()
            .any(|line| line.split_whitespace().collect::<Vec<_>>() == ["Name:", "Discord"])
        {
            return true;
        }
    }
    false
}

/// Opens Discord in its own scope, detached from the caller: systemd would otherwise close
/// Discord together with the service when it was started directly.
fn open_discord(env: &DiscordEnv, epoch: i64) {
    let _ = Command::new(&env.systemd_run)
        .args(["--user", "--scope", "--quiet", "--collect"])
        .arg(format!("--unit=app-discord-vc-{epoch}"))
        .arg(&env.gtk_launch)
        .arg("discord")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
}

/// `discord-vc status`: the current channel and the raw file.
pub async fn status(env: &DiscordEnv, out: &mut dyn Write) {
    match current_channel(env).await {
        Ok(current) => {
            let _ = writeln!(out, "now: {}", current.py_repr());
        }
        Err(e) => {
            let _ = writeln!(out, "now: DevTools unavailable: {e}");
        }
    }
    let text = fs::read_to_string(&env.state)
        .unwrap_or_else(|_| "—".to_owned())
        .trim_end_matches('\n')
        .to_owned();
    let _ = writeln!(out, "file: {text}");
}

/// `discord-vc save|restore|status` by argument; wrong usage exits 2, like the script.
pub async fn run(
    env: &DiscordEnv,
    timing: &RestoreTiming,
    args: &[String],
    out: &mut dyn Write,
    sink: &mut dyn LineSink,
) -> u8 {
    match args.first().map(String::as_str) {
        Some("save") => {
            let target = args.get(1).map(String::as_str).unwrap_or("windows");
            save(env, target, sink).await;
            0
        }
        Some("restore") => {
            restore(env, timing, sink).await;
            0
        }
        Some("status") => {
            status(env, out).await;
            0
        }
        _ => {
            // The script's usage message has no prefix.
            sink.line("usage: discord-vc save|restore|status");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(fields: &[(&str, Json)]) -> Json {
        Json::Obj(
            fields
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }

    fn pending() -> Json {
        file(&[
            ("from", Json::str("windows")),
            ("for", Json::str("linux")),
            ("time", Json::num(1_000_000)),
            ("consumed", Json::Bool(false)),
            ("channelId", Json::str("123")),
            ("guildId", Json::str("456")),
            ("name", Json::str("General")),
        ])
    }

    #[test]
    fn the_decision_table_of_the_original_script() {
        let now = 1_000_000 + 60;
        let fresh = decide(&pending(), now);
        assert_eq!(
            fresh,
            RestoreDecision::Restore {
                channel: Json::str("123"),
                guild: Some(Json::str("456")),
                name: Some("General".into()),
            }
        );

        let cases: [(Json, &str); 5] = [
            (
                {
                    let mut old = pending();
                    old.set("time", Json::num(1_000_000 - MAX_AGE - 1));
                    old
                },
                "discord.json too old; ignored",
            ),
            (
                {
                    let mut consumed = pending();
                    consumed.set("consumed", Json::Bool(true));
                    consumed
                },
                "nothing to restore",
            ),
            (
                {
                    let mut wrong = pending();
                    wrong.set("for", Json::str("windows"));
                    wrong
                },
                "nothing to restore",
            ),
            (
                {
                    let mut no_channel = pending();
                    no_channel.set("channelId", Json::Null);
                    no_channel
                },
                "nothing to restore",
            ),
            (
                {
                    let mut empty = pending();
                    empty.set("channelId", Json::str(""));
                    empty
                },
                "nothing to restore",
            ),
        ];
        for (data, reason) in cases {
            assert_eq!(
                decide(&data, now),
                RestoreDecision::Nothing(reason),
                "{data}"
            );
        }

        // Without "time" (or with zero), the file is too old, like the script's get('time', 0).
        let mut no_time = pending();
        no_time.set("time", Json::num(0));
        assert_eq!(
            decide(&no_time, now),
            RestoreDecision::Nothing("discord.json too old; ignored")
        );
        // Consumed for any truthy value, like the script's `or data.get('consumed')`.
        let mut truthy = pending();
        truthy.set("consumed", Json::str("x"));
        assert_eq!(
            decide(&truthy, now),
            RestoreDecision::Nothing("nothing to restore")
        );
    }

    #[test]
    fn the_state_file_matches_the_script_format_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("discord.json");
        let data = Json::obj([
            ("from", Json::str("linux")),
            ("for", Json::str("windows")),
            ("time", Json::num(1_730_000_000)),
            ("consumed", Json::Bool(false)),
            ("channelId", Json::str("123456")),
            ("guildId", Json::str("789")),
            ("name", Json::str("General")),
        ]);
        save_state(&path, &data).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "{\n  \"from\": \"linux\",\n  \"for\": \"windows\",\n  \"time\": 1730000000,\n  \
             \"consumed\": false,\n  \"channelId\": \"123456\",\n  \"guildId\": \"789\",\n  \
             \"name\": \"General\"\n}"
        );
        assert_eq!(load_state(&path).unwrap(), data);
        // The script's temporary file is discord.tmp and it is not left behind.
        assert!(!dir.path().join("discord.tmp").exists());
    }

    #[test]
    fn the_tmp_name_follows_the_script_suffix_rule() {
        let path = Path::new("/hdd/OsSwitch/discord.json");
        assert_eq!(tmp_of(path), PathBuf::from("/hdd/OsSwitch/discord.tmp"));
    }

    #[test]
    fn the_join_expression_carries_the_values_like_json_dumps() {
        let expression = format!(
            "{}({}, {})",
            "JOIN",
            Json::str("123").dump(None, false),
            Json::Null.dump(None, false)
        );
        assert_eq!(expression, "JOIN(\"123\", null)");
    }

    struct Capture(Vec<String>);

    impl LineSink for Capture {
        fn line(&mut self, message: &str) {
            self.0.push(message.to_owned());
        }
    }

    #[test]
    fn the_save_without_devtools_still_writes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let env = DiscordEnv {
            state: dir.path().join("discord.json"),
            // Port 1: nobody listens, so DevTools does not answer.
            port: 1,
            systemd_run: PathBuf::from("systemd-run"),
            gtk_launch: PathBuf::from("gtk-launch"),
        };
        let mut sink = Capture(Vec::new());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(save(&env, "windows", &mut sink));
        let saved = load_state(&env.state).unwrap();
        assert_eq!(saved.get("channelId"), Some(&Json::Null));
        assert_eq!(saved.get("name"), Some(&Json::Null));
        assert_eq!(saved.get("consumed"), Some(&Json::Bool(false)));
        assert_eq!(saved.get("for").and_then(Json::as_str), Some("windows"));
        assert_eq!(
            sink.0[0],
            "discord-vc: could not read Discord (Connection refused (os error 111)); the call will not carry over",
            "the message with the transport error in the middle"
        );
        assert_eq!(sink.0[1], "discord-vc: saved: no call");
    }

    #[test]
    fn the_restore_without_a_file_only_logs() {
        let dir = tempfile::tempdir().unwrap();
        let env = DiscordEnv {
            state: dir.path().join("discord.json"),
            port: 1,
            systemd_run: PathBuf::from("systemd-run"),
            gtk_launch: PathBuf::from("gtk-launch"),
        };
        let mut sink = Capture(Vec::new());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(restore(&env, &RestoreTiming::default(), &mut sink));
        assert_eq!(sink.0, ["discord-vc: no discord.json"]);
        assert!(!env.state.exists());
    }
}
