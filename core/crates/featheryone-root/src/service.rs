use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use featheryone::log::{log_with, Priority};
use featheryone::protocol::Envelope;
use featheryone::root::{
    decode_root_request, ActionGroup, JobInfo, Refusal, RootAction, RootReply,
};
use featheryone::status::local_naive;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{unix::OwnedWriteHalf, UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc};
use tokio::time::{sleep_until, Instant};

use crate::actions::{Actions, Progress};
use crate::config::{self, RootConfig};

const MODULE: &str = "root";

const FINISHED_KEEP: usize = 20;

pub struct Options<A> {
    pub config: PathBuf,
    pub shadow: bool,
    pub idle: Duration,
    pub actions: A,
}

pub async fn serve<A: Actions + 'static>(listener: UnixListener, options: Options<A>) {
    let (config, config_error) = match config::load(&options.config) {
        Ok(config) => (Some(config), None),
        Err(e) => {
            let message = format!("invalid root configuration: {e}");
            log_with(Priority::Error, MODULE, "config.invalid", &message, &[]);
            (None, Some(message))
        }
    };
    let state = Rc::new(RefCell::new(State {
        config,
        config_error,
        shadow: options.shadow,
        next_job: 1,
        connections: 0,
        running: 0,
        jobs: HashMap::new(),
    }));
    let actions = Rc::new(options.actions);
    let (activity, mut activity_rx) = mpsc::unbounded_channel::<()>();
    let mut idle_timer = Box::pin(sleep_until(Instant::now() + options.idle));
    let mut busy = false;
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    state.borrow_mut().connections += 1;
                    tokio::task::spawn_local(serve_connection(
                        stream,
                        state.clone(),
                        actions.clone(),
                        activity.clone(),
                    ));
                }
                Err(e) => log_with(
                    Priority::Warning,
                    MODULE,
                    "socket.accept-failed",
                    &format!("connection refused: {e}"),
                    &[],
                ),
            },
            Some(()) = activity_rx.recv() => {}
            _ = &mut idle_timer, if !busy => break,
        }

        busy = {
            let state = state.borrow();
            state.connections > 0 || state.running > 0
        };
        if !busy {
            idle_timer.as_mut().reset(Instant::now() + options.idle);
        }
    }
}

struct CloseGuard {
    state: Rc<RefCell<State>>,
    activity: mpsc::UnboundedSender<()>,
}

impl Drop for CloseGuard {
    fn drop(&mut self) {
        self.state.borrow_mut().connections -= 1;
        let _ = self.activity.send(());
    }
}

struct RunningGuard {
    state: Rc<RefCell<State>>,
    activity: mpsc::UnboundedSender<()>,
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.state.borrow_mut().running -= 1;
        let _ = self.activity.send(());
    }
}

#[derive(Clone)]
struct Caller {
    uid: u32,
    pid: u32,
    exe: String,
}

impl Caller {
    fn of(stream: &UnixStream) -> Self {
        let cred = stream.peer_cred().ok();
        let uid = cred.as_ref().map_or(u32::MAX, |c| c.uid());
        let pid = cred
            .as_ref()
            .and_then(|c| c.pid())
            .and_then(|pid| u32::try_from(pid).ok())
            .unwrap_or_default();
        Self {
            uid,
            pid,
            exe: exe_of(pid),
        }
    }
}

fn exe_of(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .map(|exe| exe.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[derive(PartialEq, Eq)]
enum LineEnd {
    Keep,
    ClientGone,
}

async fn serve_connection<A: Actions + 'static>(
    stream: UnixStream,
    state: Rc<RefCell<State>>,
    actions: Rc<A>,
    activity: mpsc::UnboundedSender<()>,
) {
    let _close = CloseGuard {
        state: state.clone(),
        activity: activity.clone(),
    };
    let caller = Caller::of(&stream);
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let LineEnd::ClientGone =
            serve_line(&line, &mut write, &state, &actions, &caller, &activity).await
        {
            break;
        }
    }
}

async fn serve_line<A: Actions + 'static>(
    line: &str,
    write: &mut OwnedWriteHalf,
    state: &Rc<RefCell<State>>,
    actions: &Rc<A>,
    caller: &Caller,
    activity: &mpsc::UnboundedSender<()>,
) -> LineEnd {
    let config_error = state.borrow().config_error.clone();
    if let Some(message) = config_error {
        return refuse(write, caller, Refusal::Invalid { message }).await;
    }
    let authorized = {
        let state = state.borrow();
        state
            .config
            .as_ref()
            .is_some_and(|config| crate::authorized(config, caller.uid))
    };
    if !authorized {
        return refuse(write, caller, Refusal::Unauthorized).await;
    }
    let action = match decode_root_request(line) {
        Ok(action) => action,
        Err(message) => return refuse(write, caller, Refusal::Invalid { message }).await,
    };
    match action {
        RootAction::Ping => {
            let (shadow, jobs) = {
                let state = state.borrow();
                (state.shadow, state.running)
            };
            log_accepted(caller, "ping");
            reply(
                write,
                RootReply::Pong {
                    version: env!("CARGO_PKG_VERSION").to_owned(),
                    shadow,
                    jobs,
                },
            )
            .await
        }
        RootAction::Jobs => {
            let jobs = state.borrow().jobs_reply();
            log_accepted(caller, "root.jobs");
            reply(write, RootReply::Jobs { jobs }).await
        }
        RootAction::Attach { job } => {
            let events = {
                let state = state.borrow();
                state
                    .jobs
                    .get(&job)
                    .map(|record| record.progress.subscribe())
            };
            let Some(events) = events else {
                let message = format!("unknown job {job}");
                return refuse(write, caller, Refusal::Invalid { message }).await;
            };
            log_accepted(caller, &format!("root.attach (job {job})"));
            follow_job(state, write, job, events, 0).await
        }
        action => {
            let shadow = state.borrow().shadow;
            if shadow && action.mutates() {
                let plan = actions.plan(&action);
                return refuse(write, caller, Refusal::Shadow { plan }).await;
            }
            if let Some(group) = action.group() {
                let busy = {
                    let state = state.borrow();
                    state
                        .running_in_group(group)
                        .map(|record| (record.action.clone(), record.since.clone()))
                };
                if let Some((running, since)) = busy {
                    return refuse(
                        write,
                        caller,
                        Refusal::Busy {
                            action: running,
                            since,
                        },
                    )
                    .await;
                }
            }
            let (job, progress, events) = {
                let mut state = state.borrow_mut();
                state.create_job(&action)
            };
            let _ = activity.send(());
            log_accepted(caller, &format!("{} (job {job})", action.name()));

            tokio::task::spawn_local(run_job(
                state.clone(),
                actions.clone(),
                job,
                action,
                progress,
                caller.clone(),
                activity.clone(),
            ));
            if reply(write, RootReply::Accepted { job }).await == LineEnd::ClientGone {
                return LineEnd::ClientGone;
            }
            follow_job(state, write, job, events, 0).await
        }
    }
}

async fn run_job<A: Actions + 'static>(
    state: Rc<RefCell<State>>,
    actions: Rc<A>,
    job: u64,
    action: RootAction,
    progress: Progress,
    caller: Caller,
    activity: mpsc::UnboundedSender<()>,
) {
    let _finish = RunningGuard {
        state: state.clone(),
        activity,
    };
    let name = action.name().to_owned();
    let outcome = actions.run(action, progress).await;
    let (priority, event, message) = match &outcome {
        Ok(_) => (
            Priority::Info,
            "job.done",
            format!("job {job} ({name}) finished"),
        ),
        Err(error) => (
            Priority::Warning,
            "job.failed",
            format!("job {job} ({name}) failed: {error}"),
        ),
    };
    {
        let mut state = state.borrow_mut();
        if let Some(record) = state.jobs.get_mut(&job) {
            record.phase = match outcome {
                Ok(result) => JobPhase::Done(result),
                Err(error) => JobPhase::Failed(error),
            };
            record.progress.wake();
        }
        state.trim_finished();
    }
    log_request(priority, event, &caller, &message);
}

async fn follow_job(
    state: &Rc<RefCell<State>>,
    write: &mut OwnedWriteHalf,
    job: u64,
    mut events: broadcast::Receiver<()>,
    mut seen: usize,
) -> LineEnd {
    loop {
        let (lines, phase) = {
            let state = state.borrow();
            let Some(record) = state.jobs.get(&job) else {
                return LineEnd::Keep;
            };
            (record.progress.lines_from(seen), record.phase.clone())
        };
        seen += lines.len();
        for (phase, text) in lines {
            if reply(write, RootReply::Progress { job, phase, text }).await == LineEnd::ClientGone {
                return LineEnd::ClientGone;
            }
        }
        match phase {
            JobPhase::Running => {}
            JobPhase::Done(result) => return reply(write, RootReply::Done { job, result }).await,
            JobPhase::Failed(error) => return reply(write, RootReply::Failed { job, error }).await,
        }
        match events.recv().await {
            Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => return LineEnd::Keep,
        }
    }
}

async fn reply(write: &mut OwnedWriteHalf, reply: RootReply) -> LineEnd {
    let mut line = match serde_json::to_string(&Envelope::new(reply)) {
        Ok(line) => line,
        Err(e) => {
            log_with(
                Priority::Error,
                MODULE,
                "socket.reply-unserializable",
                &format!("could not serialize the response: {e}"),
                &[],
            );
            return LineEnd::ClientGone;
        }
    };
    line.push('\n');
    if write.write_all(line.as_bytes()).await.is_ok() {
        LineEnd::Keep
    } else {
        LineEnd::ClientGone
    }
}

async fn refuse(write: &mut OwnedWriteHalf, caller: &Caller, reason: Refusal) -> LineEnd {
    let detail = match &reason {
        Refusal::Unauthorized => "not authorized".to_owned(),
        Refusal::Invalid { message } => message.clone(),
        Refusal::Busy { action, since } => format!("ocupado com {action} desde {since}"),
        Refusal::Shadow { plan } => format!("shadow: {plan}"),
    };

    let priority = match reason {
        Refusal::Shadow { .. } => Priority::Info,
        _ => Priority::Warning,
    };
    log_request(
        priority,
        "request.refused",
        caller,
        &format!("request refused: {detail}"),
    );
    reply(write, RootReply::Refused { reason }).await
}

fn log_accepted(caller: &Caller, what: &str) {
    log_request(
        Priority::Info,
        "request.accepted",
        caller,
        &format!("request accepted: {what}"),
    );
}

fn log_request(priority: Priority, event: &str, caller: &Caller, message: &str) {
    let uid = caller.uid.to_string();
    let pid = caller.pid.to_string();
    log_with(
        priority,
        MODULE,
        event,
        message,
        &[
            ("FEATHERY_CALLER_UID", uid.as_str()),
            ("FEATHERY_CALLER_PID", pid.as_str()),
            ("FEATHERY_CALLER_EXE", caller.exe.as_str()),
        ],
    );
}

struct State {
    config: Option<RootConfig>,
    config_error: Option<String>,
    shadow: bool,
    next_job: u64,
    connections: usize,
    running: usize,
    jobs: HashMap<u64, JobRecord>,
}

struct JobRecord {
    action: String,
    since: String,
    group: Option<ActionGroup>,
    phase: JobPhase,
    progress: Progress,
}

#[derive(Clone)]
enum JobPhase {
    Running,
    Done(Value),
    Failed(String),
}

impl JobRecord {
    fn running(&self) -> bool {
        matches!(self.phase, JobPhase::Running)
    }
}

impl State {
    fn create_job(&mut self, action: &RootAction) -> (u64, Progress, broadcast::Receiver<()>) {
        let job = self.next_job;
        self.next_job += 1;
        let (progress, events) = Progress::new();
        self.jobs.insert(
            job,
            JobRecord {
                action: action.name().to_owned(),
                since: local_naive(SystemTime::now()),
                group: action.group(),
                phase: JobPhase::Running,
                progress: progress.clone(),
            },
        );
        self.running += 1;
        (job, progress, events)
    }

    fn running_in_group(&self, group: ActionGroup) -> Option<&JobRecord> {
        self.jobs
            .iter()
            .filter(|(_, record)| record.group == Some(group) && record.running())
            .min_by_key(|(job, _)| **job)
            .map(|(_, record)| record)
    }

    fn jobs_reply(&self) -> Vec<JobInfo> {
        let mut jobs: Vec<JobInfo> = self
            .jobs
            .iter()
            .map(|(job, record)| JobInfo {
                job: *job,
                action: record.action.clone(),
                since: record.since.clone(),
                running: record.running(),
            })
            .collect();
        jobs.sort_by(|a, b| match (a.running, b.running) {
            (true, true) => a.job.cmp(&b.job),
            (false, false) => b.job.cmp(&a.job),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
        });
        jobs
    }

    fn trim_finished(&mut self) {
        let mut finished: Vec<u64> = self
            .jobs
            .iter()
            .filter(|(_, record)| !record.running())
            .map(|(job, _)| *job)
            .collect();
        if finished.len() > FINISHED_KEEP {
            finished.sort_unstable();
            let extra = finished.len() - FINISHED_KEEP;
            for job in &finished[..extra] {
                self.jobs.remove(job);
            }
        }
    }
}
