//! The sources that cost something: PC stats (every 2 s), media (MPRIS), per-application volume
//! and the microphone (`pactl subscribe` plus `pw-dump`). They stay on only while a tablet is
//! watching (a request marked on the `Hub`) plus a grace period after the last one; with nobody
//! watching, the daemon reads and listens to nothing extra.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use featheryone::log::{log, Priority};
use futures_util::future::OptionFuture;
use futures_util::stream::{select, Stream, StreamExt};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::watch;
use tokio::time::{interval_at, sleep, Instant, Sleep};
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream};

use crate::audio;
use crate::media::{self, Mpris, Status};
use crate::pc::{PcPaths, PcSampler};
use crate::state::{Hub, Media, Pc};

const MODULE: &str = "panel";

#[derive(Debug, Clone)]
pub struct LiveOptions {
    /// How often the PC stats and the media position are read.
    pub tick: Duration,
    /// How long the sources stay on after the last tablet leaves: the app asks again within
    /// milliseconds, and restarting everything on each response would be worse than leaving it on.
    pub grace: Duration,
    /// Bursts of audio and media events collapse into a single read.
    pub debounce: Duration,
    pub pw_dump: PathBuf,
    pub pactl: PathBuf,
    pub wpctl: PathBuf,
    pub proc_root: PathBuf,
    pub pci_devices: PathBuf,
    pub hwmon: PathBuf,
}

impl LiveOptions {
    pub fn system(pw_dump: PathBuf, pactl: PathBuf, wpctl: PathBuf) -> Self {
        Self {
            tick: Duration::from_secs(2),
            grace: Duration::from_secs(10),
            debounce: Duration::from_millis(200),
            pw_dump,
            pactl,
            wpctl,
            proc_root: "/proc".into(),
            pci_devices: "/sys/bus/pci/devices".into(),
            hwmon: "/sys/class/hwmon".into(),
        }
    }
}

type MediaEvents = Pin<Box<dyn Stream<Item = zbus::Result<zbus::Message>> + Send>>;

/// The running `pactl subscribe`; the child dies together with this value.
struct Pactl {
    _child: Child,
    lines: tokio::io::Lines<BufReader<ChildStdout>>,
}

impl Pactl {
    fn spawn(program: &PathBuf) -> Option<Self> {
        let mut child = Command::new(program)
            .arg("subscribe")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                log(
                    Priority::Warning,
                    MODULE,
                    "audio.pactl-failed",
                    &format!(
                        "could not run {}: {e}; volume only changes through panel actions",
                        program.display()
                    ),
                );
            })
            .ok()?;
        let stdout = child.stdout.take()?;
        Some(Self {
            _child: child,
            lines: BufReader::new(stdout).lines(),
        })
    }
}

/// Watches the `Hub`'s interest and turns the sources on and off. Never returns.
pub async fn run(hub: Arc<Hub>, bus: Option<Connection>, options: LiveOptions) {
    let mut interest = hub.interest();
    loop {
        while *interest.borrow_and_update() == 0 {
            if interest.changed().await.is_err() {
                return;
            }
        }
        session(&hub, bus.as_ref(), &options, &mut interest).await;
        hub.set_live_ready(false);
        hub.update(|state| {
            state.pc = Pc::default();
            state.media = None;
            state.mic = None;
            state.volume.clear();
        });
    }
}

async fn media_events(bus: &Connection) -> Option<MediaEvents> {
    let changed = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface("org.freedesktop.DBus.Properties")
        .member("PropertiesChanged")
        .path(media::OBJECT_PATH)
        .build()
        .ok()?;
    let owners = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")
        .interface("org.freedesktop.DBus")
        .member("NameOwnerChanged")
        .arg0ns("org.mpris.MediaPlayer2")
        .build()
        .ok()?;
    let a = MessageStream::for_match_rule(changed, bus, None)
        .await
        .ok()?;
    let b = MessageStream::for_match_rule(owners, bus, None)
        .await
        .ok()?;
    Some(Box::pin(select(a, b)))
}

async fn refresh_audio(hub: &Hub, options: &LiveOptions, failing: &mut bool) {
    match audio::read_dump(&options.pw_dump).await {
        Ok(dump) => {
            *failing = false;
            let mic = audio::read_mic(&options.wpctl, &dump).await;
            audio::publish(hub, &dump, mic);
        }
        Err(e) => {
            // Once per run of failures: with PipeWire down, every event would repeat the line.
            if !*failing {
                log(
                    Priority::Warning,
                    MODULE,
                    "audio.dump-failed",
                    &format!("no reading from PipeWire: {e}"),
                );
            }
            *failing = true;
            hub.update(|state| {
                state.volume.clear();
                state.mic = None;
            });
        }
    }
}

async fn refresh_media(hub: &Hub, bus: Option<&Connection>, mpris: &mut Mpris) {
    let Some(bus) = bus else { return };
    let active: Option<Media> = mpris.active(bus).await.map(|(_, media)| media);
    hub.update(|state| state.media = active);
}

/// One stretch with the sources on: from the first read until the grace period runs out.
async fn session(
    hub: &Hub,
    bus: Option<&Connection>,
    options: &LiveOptions,
    interest: &mut watch::Receiver<usize>,
) {
    let mut sampler = PcSampler::new(PcPaths::discover(
        &options.proc_root,
        &options.pci_devices,
        &options.hwmon,
    ));
    let mut mpris = Mpris::new();
    let mut events = match bus {
        Some(bus) => media_events(bus).await,
        None => None,
    };
    let mut pactl = Pactl::spawn(&options.pactl);
    let mut audio_failing = false;

    hub.update(|state| state.pc = sampler.sample());
    refresh_media(hub, bus, &mut mpris).await;
    refresh_audio(hub, options, &mut audio_failing).await;
    hub.set_live_ready(true);

    let mut ticker = interval_at(Instant::now() + options.tick, options.tick);
    let mut audio_due: Option<Pin<Box<Sleep>>> = None;
    let mut media_due: Option<Pin<Box<Sleep>>> = None;
    let mut grace: Option<Pin<Box<Sleep>>> = None;
    if *interest.borrow_and_update() == 0 {
        grace = Some(Box::pin(sleep(options.grace)));
    }
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                hub.update(|state| state.pc = sampler.sample());
                // The track position never arrives in a signal: it is only read while playing.
                let playing = hub.read(|s| {
                    s.media.as_ref().and_then(|m| Status::parse(&m.status)) == Some(Status::Playing)
                });
                if playing {
                    refresh_media(hub, bus, &mut mpris).await;
                }
                if pactl.is_none() {
                    pactl = Pactl::spawn(&options.pactl);
                }
            }
            line = async {
                match pactl.as_mut() {
                    Some(p) => p.lines.next_line().await,
                    None => std::future::pending().await,
                }
            } => match line {
                Ok(Some(text)) => {
                    if audio::is_audio_event(&text) && audio_due.is_none() {
                        audio_due = Some(Box::pin(sleep(options.debounce)));
                    }
                }
                // `pactl` exited (the sound server restarted): it comes back on the next tick.
                Ok(None) | Err(_) => pactl = None,
            },
            Some(Ok(_)) = async {
                match events.as_mut() {
                    Some(stream) => stream.next().await,
                    None => std::future::pending().await,
                }
            } => {
                if media_due.is_none() {
                    media_due = Some(Box::pin(sleep(options.debounce)));
                }
            }
            Some(()) = OptionFuture::from(audio_due.as_mut()), if audio_due.is_some() => {
                audio_due = None;
                refresh_audio(hub, options, &mut audio_failing).await;
            }
            Some(()) = OptionFuture::from(media_due.as_mut()), if media_due.is_some() => {
                media_due = None;
                refresh_media(hub, bus, &mut mpris).await;
            }
            changed = interest.changed() => {
                if changed.is_err() {
                    return;
                }
                grace = (*interest.borrow_and_update() == 0)
                    .then(|| Box::pin(sleep(options.grace)));
            }
            Some(()) = OptionFuture::from(grace.as_mut()), if grace.is_some() => return,
        }
    }
}
