use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use featheryone::log::{log, Priority};
use futures_util::StreamExt;
use tokio::process::Command;
use tokio::sync::{oneshot, Mutex};
use zbus::message::Type;
use zbus::{MatchRule, MessageStream, ObjectPath, OwnedVariant, Variant};

pub const AGENT_PATH: &str = "/org/bluez/agent/featheryone";

const BLUEZ: &str = "org.bluez";
const MANAGER_PATH: &str = "/org/bluez";
const MANAGER_IFACE: &str = "org.bluez.AgentManager1";
const DEVICE_IFACE: &str = "org.bluez.Device1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

const CAPABILITY: &str = "KeyboardDisplay";
const NOTIFY_NAME: &str = "org.freedesktop.Notifications";
const NOTIFY_PATH: &str = "/org/freedesktop/Notifications";
const APP_NAME: &str = "Bluetooth";
const APP_ICON: &str = "bluetooth";

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum PairingError {
    Rejected(String),

    Canceled(String),

    #[zbus(error)]
    Zbus(zbus::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Accepted,

    Always,

    Rejected,

    Canceled,
}

struct Pending {
    gen: u64,
    notice: u32,
    reply: Option<oneshot::Sender<Answer>>,
}

#[derive(Default)]
struct Shared {
    pending: Mutex<Option<Pending>>,
    gen: AtomicU64,

    display: Mutex<u32>,
}

struct Pairing {
    system: zbus::Connection,
    session: zbus::Connection,
    kdialog: PathBuf,
    shared: Arc<Shared>,
}

impl Pairing {
    async fn alias(&self, device: &ObjectPath<'_>) -> String {
        match self
            .system
            .call_method(
                Some(BLUEZ),
                device.as_str(),
                Some(PROPERTIES),
                "Get",
                &(DEVICE_IFACE, "Alias"),
            )
            .await
        {
            Ok(reply) => match reply.body().deserialize::<OwnedVariant>() {
                Ok(value) => String::try_from(value).unwrap_or_else(|_| device.as_str().to_owned()),
                Err(_) => device.as_str().to_owned(),
            },
            Err(_) => device.as_str().to_owned(),
        }
    }

    async fn set_trusted(&self, device: &ObjectPath<'_>) -> zbus::Result<()> {
        self.system
            .call_method(
                Some(BLUEZ),
                device.as_str(),
                Some(PROPERTIES),
                "Set",
                &(DEVICE_IFACE, "Trusted", Variant::Bool(true)),
            )
            .await?;
        Ok(())
    }

    async fn notify(
        &self,
        replaces: u32,
        summary: &str,
        body: &str,
        actions: &[&str],
    ) -> zbus::Result<u32> {
        let hints: HashMap<&str, Variant<'_>> = HashMap::new();
        let reply = self
            .session
            .call_method(
                Some(NOTIFY_NAME),
                NOTIFY_PATH,
                Some(NOTIFY_NAME),
                "Notify",
                &(
                    APP_NAME, replaces, APP_ICON, summary, body, actions, hints, 0i32,
                ),
            )
            .await?;
        reply.body().deserialize()
    }

    async fn close_notice(&self, notice: u32) {
        if notice != 0 {
            let _ = self
                .session
                .call_method(
                    Some(NOTIFY_NAME),
                    NOTIFY_PATH,
                    Some(NOTIFY_NAME),
                    "CloseNotification",
                    &(notice,),
                )
                .await;
        }
    }

    async fn take_slot(&self, reply: Option<oneshot::Sender<Answer>>) -> u64 {
        let gen = self.shared.gen.fetch_add(1, Ordering::Relaxed) + 1;
        let old = {
            let mut pending = self.shared.pending.lock().await;
            pending.replace(Pending {
                gen,
                notice: 0,
                reply,
            })
        };
        if let Some(old) = old {
            self.close_notice(old.notice).await;
            if let Some(reply) = old.reply {
                let _ = reply.send(Answer::Canceled);
            }
        }
        gen
    }

    async fn set_notice(&self, gen: u64, notice: u32) -> bool {
        let mut pending = self.shared.pending.lock().await;
        match pending.as_mut() {
            Some(p) if p.gen == gen => {
                p.notice = notice;
                true
            }
            _ => false,
        }
    }

    async fn finish(&self, gen: u64) {
        let mut pending = self.shared.pending.lock().await;
        if pending.as_ref().is_some_and(|p| p.gen == gen) {
            *pending = None;
        }
    }

    async fn cancel_pending(&self) {
        let pending = self.shared.pending.lock().await.take();
        let Some(pending) = pending else { return };
        self.close_notice(pending.notice).await;
        if let Some(reply) = pending.reply {
            let _ = reply.send(Answer::Canceled);
        }
    }

    async fn ask_notice(
        &self,
        summary: &str,
        body: &str,
        actions: &[&str],
        accept: &[(&str, Answer)],
    ) -> Result<Answer, PairingError> {
        let (tx, mut rx) = oneshot::channel();
        let gen = self.take_slot(Some(tx)).await;

        let mut invoked = notice_stream(&self.session, "ActionInvoked").await?;
        let mut closed = notice_stream(&self.session, "NotificationClosed").await?;
        let id = match self.notify(0, summary, body, actions).await {
            Ok(id) => id,
            Err(e) => {
                self.finish(gen).await;
                log(
                    Priority::Warning,
                    "session",
                    "bluetooth.notice-failed",
                    &format!("pairing notification failed ({e})"),
                );
                return Err(PairingError::Zbus(e));
            }
        };
        if !self.set_notice(gen, id).await {
            self.close_notice(id).await;
            return Err(PairingError::Canceled("canceled".to_owned()));
        }

        let answer = loop {
            tokio::select! {
                biased;
                answer = &mut rx => break answer.unwrap_or(Answer::Canceled),
                message = invoked.next() => {
                    let Some(Ok(message)) = message else { break Answer::Canceled };
                    let Ok((invoked_id, action)) =
                        message.body().deserialize::<(u32, String)>()
                    else { continue };
                    if invoked_id != id { continue; }
                    break match accept.iter().find(|(key, _)| *key == action) {
                        Some((_, answer)) => *answer,
                        None => Answer::Rejected,
                    };
                }
                message = closed.next() => {
                    let Some(Ok(message)) = message else { break Answer::Canceled };
                    let Ok((closed_id, _reason)) =
                        message.body().deserialize::<(u32, u32)>()
                    else { continue };
                    if closed_id == id { break Answer::Rejected; }
                }
            }
        };
        self.finish(gen).await;
        Ok(answer)
    }

    async fn show_code(&self, summary: &str, body: &str) {
        let gen = self.take_slot(None).await;
        let replaces = *self.shared.display.lock().await;
        match self.notify(replaces, summary, body, &[]).await {
            Ok(id) => {
                if self.set_notice(gen, id).await {
                    *self.shared.display.lock().await = id;
                } else {
                    self.close_notice(id).await;
                }
            }
            Err(e) => {
                self.finish(gen).await;
                log(
                    Priority::Warning,
                    "session",
                    "bluetooth.notice-failed",
                    &format!("code notification failed ({e})"),
                );
            }
        }
    }

    async fn ask_text(&self, text: &str) -> Result<String, PairingError> {
        let (tx, mut rx) = oneshot::channel();
        let gen = self.take_slot(Some(tx)).await;
        let spawned = Command::new(&self.kdialog)
            .arg("--title")
            .arg(APP_NAME)
            .arg("--inputbox")
            .arg(text)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn();
        let child = match spawned {
            Ok(child) => child,
            Err(e) => {
                self.finish(gen).await;
                log(
                    Priority::Warning,
                    "session",
                    "bluetooth.kdialog-failed",
                    &format!("no pairing text box ({e})"),
                );
                return Err(PairingError::Canceled(format!("kdialog: {e}")));
            }
        };
        let output = tokio::select! {
            answer = &mut rx => {
                let _ = answer;
                self.finish(gen).await;
                return Err(PairingError::Canceled("canceled".to_owned()));
            }
            output = child.wait_with_output() => {
                self.finish(gen).await;
                match output {
                    Ok(out) if out.status.success() => {
                        String::from_utf8_lossy(&out.stdout).trim().to_owned()
                    }

                    Ok(_) => {
                        return Err(PairingError::Rejected("canceled in the box".to_owned()))
                    }
                    Err(e) => {
                        return Err(PairingError::Canceled(format!("kdialog: {e}")));
                    }
                }
            }
        };

        if output.is_empty() {
            return Err(PairingError::Rejected("empty box".to_owned()));
        }
        Ok(output)
    }
}

async fn notice_stream(session: &zbus::Connection, member: &str) -> zbus::Result<MessageStream> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(NOTIFY_NAME)
        .interface(NOTIFY_NAME)
        .path(NOTIFY_PATH)
        .member(member)
        .build()?;
    MessageStream::for_match_rule(rule, session, None).await
}

pub struct BluetoothOptions {
    pub kdialog: PathBuf,
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl Pairing {
    async fn release(&self) -> Result<(), PairingError> {
        self.cancel_pending().await;
        self.system
            .object_server()
            .remove::<Pairing, _>(AGENT_PATH)
            .await?;
        Ok(())
    }

    async fn request_pin_code(&self, device: ObjectPath<'_>) -> Result<String, PairingError> {
        let alias = self.alias(&device).await;
        let text = format!("Enter the PIN code to pair with {alias}:");
        self.ask_text(&text).await
    }

    async fn display_pin_code(&self, device: ObjectPath<'_>, pin_code: String) {
        let alias = self.alias(&device).await;
        let summary = format!("Pairing with {alias}");
        let body = format!("Enter the code {pin_code} on the device.");
        self.show_code(&summary, &body).await;
    }

    async fn request_passkey(&self, device: ObjectPath<'_>) -> Result<u32, PairingError> {
        let alias = self.alias(&device).await;
        let text = format!("Enter the numeric passkey to pair with {alias}:");
        let answer = self.ask_text(&text).await?;

        answer
            .parse()
            .map_err(|_| PairingError::Rejected(format!("non-numeric passkey: {answer}")))
    }

    async fn display_passkey(&self, device: ObjectPath<'_>, passkey: u32, _entered: u16) {
        let alias = self.alias(&device).await;
        let summary = format!("Pairing with {alias}");
        let body = format!("Enter the code {passkey:06} on the device.");
        self.show_code(&summary, &body).await;
    }

    async fn request_confirmation(
        &self,
        device: ObjectPath<'_>,
        passkey: u32,
    ) -> Result<(), PairingError> {
        let alias = self.alias(&device).await;
        let summary = format!("Pair with {alias}?");
        let body = format!("Confirm the code {passkey:06}.");
        match self
            .ask_notice(
                &summary,
                &body,
                &["pair", "Pair", "reject", "Reject"],
                &[("pair", Answer::Accepted)],
            )
            .await?
        {
            Answer::Accepted => Ok(()),
            Answer::Rejected => Err(PairingError::Rejected(
                "rejected in the notification".to_owned(),
            )),
            _ => Err(PairingError::Canceled("canceled".to_owned())),
        }
    }

    async fn request_authorization(&self, device: ObjectPath<'_>) -> Result<(), PairingError> {
        let alias = self.alias(&device).await;
        let summary = format!("Pair with {alias}?");
        let body = "The device asks for permission to pair.".to_owned();
        match self
            .ask_notice(
                &summary,
                &body,
                &["pair", "Pair", "reject", "Reject"],
                &[("pair", Answer::Accepted)],
            )
            .await?
        {
            Answer::Accepted => Ok(()),
            Answer::Rejected => Err(PairingError::Rejected(
                "rejected in the notification".to_owned(),
            )),
            _ => Err(PairingError::Canceled("canceled".to_owned())),
        }
    }

    async fn authorize_service(
        &self,
        device: ObjectPath<'_>,
        uuid: String,
    ) -> Result<(), PairingError> {
        let alias = self.alias(&device).await;
        let summary = format!("{alias} wants access");
        let body = format!("The device asks for the service {uuid}.");
        match self
            .ask_notice(
                &summary,
                &body,
                &["accept", "Accept", "always", "Always", "reject", "Reject"],
                &[("accept", Answer::Accepted), ("always", Answer::Always)],
            )
            .await?
        {
            Answer::Accepted => Ok(()),
            Answer::Always => {
                self.set_trusted(&device).await?;
                Ok(())
            }
            Answer::Rejected => Err(PairingError::Rejected(
                "rejected in the notification".to_owned(),
            )),
            Answer::Canceled => Err(PairingError::Canceled("canceled".to_owned())),
        }
    }

    async fn cancel(&self) {
        self.cancel_pending().await;
    }
}

pub async fn serve(
    system: &zbus::Connection,
    session: &zbus::Connection,
    opts: BluetoothOptions,
) -> zbus::Result<()> {
    let path = ObjectPath::from_static_str(AGENT_PATH)?;
    system
        .object_server()
        .at(
            AGENT_PATH,
            Pairing {
                system: system.clone(),
                session: session.clone(),
                kdialog: opts.kdialog,
                shared: Arc::new(Shared::default()),
            },
        )
        .await?;
    system
        .call_method(
            Some(BLUEZ),
            MANAGER_PATH,
            Some(MANAGER_IFACE),
            "RegisterAgent",
            &(path.clone(), CAPABILITY),
        )
        .await?;
    system
        .call_method(
            Some(BLUEZ),
            MANAGER_PATH,
            Some(MANAGER_IFACE),
            "RequestDefaultAgent",
            &(path,),
        )
        .await?;
    Ok(())
}
