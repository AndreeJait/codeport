//! SessionManager: one `claude` stream-json process per live chat session
//! (DESIGN §4.1, docs/SPIKE.md).
//!
//! Each [`LiveSession`] owns a process, a writer task feeding its stdin, and
//! reader tasks for stdout/stderr. Every output message becomes a numbered
//! [`LiveEvent`], kept in a ring buffer and broadcast to subscribers, so a
//! reconnecting client can catch up from the last sequence number it saw.
//! Idle processes are stopped; the conversation lives on in the transcript
//! and is resumed with `--resume` on the next prompt.
//!
//! Authorization is the caller's job: this module trusts its inputs.

use crate::indexer::Indexer;
use codeport_claude::protocol::{self, Decision, Event, Launch, PermissionRequest};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::{broadcast, mpsc},
};

/// Limits and timings.
#[derive(Debug, Clone)]
pub struct ManagerConfig {
    /// The CLI binary (`CODEPORT_CLAUDE_BIN`, default `claude`).
    pub program: PathBuf,
    /// Arguments placed before the CLI's own (e.g. a script for an interpreter).
    pub args_prefix: Vec<String>,
    /// Stop a process after this long without activity, prompts or pending permissions.
    pub idle_timeout: Duration,
    /// How often to look for idle processes.
    pub reap_every: Duration,
    /// Events kept per session for reconnecting clients.
    pub ring_capacity: usize,
    /// Most processes running at once.
    pub max_live: usize,
}

impl Default for ManagerConfig {
    fn default() -> Self {
        Self {
            program: PathBuf::from("claude"),
            args_prefix: Vec::new(),
            idle_timeout: Duration::from_secs(15 * 60),
            reap_every: Duration::from_secs(30),
            ring_capacity: 10_000,
            max_live: 8,
        }
    }
}

/// One numbered event of a live session.
#[derive(Debug, Clone, Serialize)]
pub struct LiveEvent {
    pub seq: u64,
    /// Unix milliseconds.
    pub at: i64,
    #[serde(flatten)]
    pub body: EventBody,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventBody {
    /// A message from the CLI, forwarded untouched.
    Claude { data: Value },
    /// A prompt sent through Codeport.
    Prompt { user_id: i64, text: String },
    /// A permission prompt was answered (or withdrawn by the CLI).
    PermissionResolved {
        request_id: String,
        by_user_id: Option<i64>,
        allowed: bool,
    },
    /// Process state changed (busy, pending prompts, alive).
    State { state: StateView },
    /// A line the CLI wrote to stderr.
    Stderr { line: String },
}

/// Snapshot of a live session for clients.
#[derive(Debug, Clone, Serialize)]
pub struct StateView {
    pub session_id: String,
    pub alive: bool,
    /// A turn is running.
    pub busy: bool,
    pub pending_permissions: Vec<PermissionRequest>,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub workspace_id: i64,
    pub started_by: i64,
    pub started_at: i64,
    pub last_seq: u64,
    pub exit_code: Option<i32>,
}

#[derive(Debug, thiserror::Error)]
pub enum LiveError {
    #[error("the session process has ended")]
    Gone,
    #[error("no such pending permission request")]
    NotPending,
    #[error("too many live sessions (limit {0})")]
    Busy(usize),
    #[error("could not start claude: {0}")]
    Spawn(std::io::Error),
}

enum Input {
    Line(String),
    Close,
}

struct Inner {
    ring: VecDeque<Arc<LiveEvent>>,
    next_seq: u64,
    alive: bool,
    busy: bool,
    pending: BTreeMap<String, PermissionRequest>,
    last_activity: Instant,
    model: Option<String>,
    permission_mode: Option<String>,
    exit_code: Option<i32>,
    /// Prompts sent but not yet echoed by the CLI: (text, stored prompt id).
    awaiting_echo: VecDeque<(String, Option<i64>)>,
    /// The process's running cost total, as last reported by a `result`.
    reported_cost: f64,
    /// Who sent the latest prompt: notices about this turn go to them.
    prompter: Option<i64>,
    /// When the current turn's first prompt was sent.
    turn_started: Option<Instant>,
    /// The current turn is reported elsewhere (a task): no turn notice.
    turn_quiet: bool,
}

/// Environment variables Claude must not see: Codeport's own settings and
/// secrets (encryption key, admin password, tunnel token, Access settings).
/// Everything else (PATH, HOME, git identity, GH_TOKEN, ...) is passed on.
pub fn hidden_env_keys(keys: impl Iterator<Item = std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    keys.filter(|k| {
        k.to_str().is_some_and(|k| {
            k.starts_with("CODEPORT_")
                || k.starts_with("CF_ACCESS_")
                || k.starts_with("CLOUDFLARE_")
                || matches!(k, "PUBLIC_URL" | "TRUST_PROXY" | "ACCESS_MODE")
        })
    })
    .collect()
}

/// Called when the CLI echoes a stored prompt: (prompt id, transcript uuid).
pub type EchoHook = Arc<dyn Fn(i64, String) + Send + Sync>;

/// Called after a turn with the cost it added: (session id, USD).
pub type CostHook = Arc<dyn Fn(&str, f64) + Send + Sync>;

/// Something the user who drives a session may want to hear about while away.
#[derive(Debug, Clone)]
pub struct Notice {
    pub session_id: String,
    pub workspace_id: i64,
    pub cwd: PathBuf,
    /// The user who sent the latest prompt (else who started the process).
    pub user_id: i64,
    pub kind: NoticeKind,
}

#[derive(Debug, Clone)]
pub enum NoticeKind {
    /// Claude asked for permission. It may be answered before anyone is told.
    Permission { request_id: String, tool: String },
    /// A turn ended after `elapsed`.
    TurnDone { elapsed: Duration, ok: bool },
}

/// Receives [`Notice`]s. Called with the session's lock released.
pub type NoticeHook = Arc<dyn Fn(Notice) + Send + Sync>;

/// A running `claude` process.
pub struct LiveSession {
    pub id: String,
    /// Changes with every process, so event ids from an earlier process
    /// (`<generation>:<seq>`) are recognized as stale.
    pub generation: String,
    pub cwd: PathBuf,
    pub workspace_id: i64,
    pub started_by: i64,
    pub started_at: i64,
    pid: Option<i32>,
    input: mpsc::UnboundedSender<Input>,
    events: broadcast::Sender<Arc<LiveEvent>>,
    ring_capacity: usize,
    inner: Mutex<Inner>,
    echo_hook: Option<EchoHook>,
    cost_hook: Option<CostHook>,
    notice_hook: Option<NoticeHook>,
}

impl std::fmt::Debug for LiveSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveSession")
            .field("id", &self.id)
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl LiveSession {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Append to the ring and broadcast, under the lock so order is total.
    fn publish_locked(&self, inner: &mut Inner, body: EventBody) {
        let ev = Arc::new(LiveEvent {
            seq: inner.next_seq,
            at: now_ms(),
            body,
        });
        inner.next_seq += 1;
        if inner.ring.len() == self.ring_capacity {
            inner.ring.pop_front();
        }
        inner.ring.push_back(ev.clone());
        let _ = self.events.send(ev); // no subscribers is fine
    }

    fn publish(&self, body: EventBody) {
        let mut inner = self.lock();
        self.publish_locked(&mut inner, body);
    }

    fn view_locked(&self, inner: &Inner) -> StateView {
        StateView {
            session_id: self.id.clone(),
            alive: inner.alive,
            busy: inner.busy,
            pending_permissions: inner.pending.values().cloned().collect(),
            model: inner.model.clone(),
            permission_mode: inner.permission_mode.clone(),
            workspace_id: self.workspace_id,
            started_by: self.started_by,
            started_at: self.started_at,
            last_seq: inner.next_seq.saturating_sub(1),
            exit_code: inner.exit_code,
        }
    }

    fn publish_state_locked(&self, inner: &mut Inner) {
        let state = self.view_locked(inner);
        self.publish_locked(inner, EventBody::State { state });
    }

    fn notice_locked(&self, inner: &Inner, kind: NoticeKind) -> Notice {
        Notice {
            session_id: self.id.clone(),
            workspace_id: self.workspace_id,
            cwd: self.cwd.clone(),
            user_id: inner.prompter.unwrap_or(self.started_by),
            kind,
        }
    }

    /// Hand a notice to the hook. Call without holding the lock.
    fn notify(&self, notice: Notice) {
        if let Some(hook) = &self.notice_hook {
            hook(notice);
        }
    }

    pub fn view(&self) -> StateView {
        self.view_locked(&self.lock())
    }

    pub fn is_alive(&self) -> bool {
        self.lock().alive
    }

    /// Events after `since` (all buffered events when `None`) plus a receiver
    /// for what follows, with no gap between them. `complete` is false when
    /// events after `since` were already dropped from the ring: the client
    /// should reload the history first.
    pub fn subscribe(&self, since: Option<u64>) -> Subscription {
        let inner = self.lock();
        let rx = self.events.subscribe();
        let first = inner.ring.front().map_or(inner.next_seq, |e| e.seq);
        let (backlog, complete) = match since {
            None => (inner.ring.iter().cloned().collect(), first == 0),
            Some(s) => (
                inner.ring.iter().filter(|e| e.seq > s).cloned().collect(),
                s + 1 >= first,
            ),
        };
        Subscription {
            backlog,
            complete,
            rx,
        }
    }

    /// For a client that just loaded the history: the state plus the events
    /// of the turn in progress (completed messages are in the transcript).
    pub fn subscribe_current_turn(&self) -> Subscription {
        let inner = self.lock();
        let rx = self.events.subscribe();
        let backlog = if inner.busy {
            let from = inner
                .ring
                .iter()
                .rposition(|e| matches!(e.body, EventBody::Prompt { .. }))
                .unwrap_or(0);
            inner.ring.iter().skip(from).cloned().collect()
        } else {
            Vec::new()
        };
        Subscription {
            backlog,
            complete: true,
            rx,
        }
    }

    fn write(&self, msg: &Value) -> Result<(), LiveError> {
        self.input
            .send(Input::Line(msg.to_string()))
            .map_err(|_| LiveError::Gone)
    }

    /// Send a prompt. Prompts sent during a turn are queued by the CLI.
    /// `prompt_id` (a stored prompt) is linked to the transcript when the CLI
    /// echoes the prompt back.
    pub fn send_prompt(
        &self,
        user_id: i64,
        text: &str,
        prompt_id: Option<i64>,
    ) -> Result<(), LiveError> {
        self.send_prompt_with(user_id, text, prompt_id, false)
    }

    /// [`Self::send_prompt`]; `quiet` skips the notice when this turn ends
    /// (the task runner reports it instead).
    pub fn send_prompt_with(
        &self,
        user_id: i64,
        text: &str,
        prompt_id: Option<i64>,
        quiet: bool,
    ) -> Result<(), LiveError> {
        let mut inner = self.lock();
        if !inner.alive {
            return Err(LiveError::Gone);
        }
        self.write(&protocol::user_message(text))?;
        inner.awaiting_echo.push_back((text.to_owned(), prompt_id));
        inner.prompter = Some(user_id);
        if inner.turn_started.is_none() {
            inner.turn_started = Some(Instant::now());
            inner.turn_quiet = quiet;
        }
        inner.busy = true;
        inner.last_activity = Instant::now();
        self.publish_locked(
            &mut inner,
            EventBody::Prompt {
                user_id,
                text: text.to_owned(),
            },
        );
        self.publish_state_locked(&mut inner);
        Ok(())
    }

    /// Answer a pending permission prompt.
    pub fn answer_permission(
        &self,
        request_id: &str,
        user_id: i64,
        decision: &Decision,
    ) -> Result<(), LiveError> {
        let mut inner = self.lock();
        if !inner.alive {
            return Err(LiveError::Gone);
        }
        if inner.pending.remove(request_id).is_none() {
            return Err(LiveError::NotPending);
        }
        self.write(&protocol::permission_answer(request_id, decision))?;
        inner.last_activity = Instant::now();
        self.publish_locked(
            &mut inner,
            EventBody::PermissionResolved {
                request_id: request_id.to_owned(),
                by_user_id: Some(user_id),
                allowed: matches!(decision, Decision::Allow { .. }),
            },
        );
        self.publish_state_locked(&mut inner);
        Ok(())
    }

    pub fn pending_permission(&self, request_id: &str) -> Option<PermissionRequest> {
        self.lock().pending.get(request_id).cloned()
    }

    /// Stop the current turn; the process stays up.
    pub fn interrupt(&self) -> Result<(), LiveError> {
        if !self.is_alive() {
            return Err(LiveError::Gone);
        }
        self.write(&protocol::interrupt(&format!(
            "int-{}",
            uuid::Uuid::new_v4()
        )))
    }

    /// Close stdin: the CLI finishes and exits.
    fn close(&self) {
        let _ = self.input.send(Input::Close);
    }

    /// End the process and its tool subprocesses: SIGTERM to the process
    /// group, SIGKILL after a grace period.
    pub fn stop(self: &Arc<Self>) {
        self.close();
        let Some(pid) = self.pid else { return };
        if !self.is_alive() {
            return;
        }
        signal_group(pid, nix::sys::signal::Signal::SIGTERM);
        let session = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            // Only while our process is known alive, so a reused pid is never hit.
            if session.is_alive() && signal_group(pid, nix::sys::signal::Signal::SIGKILL) {
                tracing::warn!(session = %session.id, "claude did not exit after SIGTERM; killed");
            }
        });
    }
}

/// Signal a process group. Returns whether it still existed.
fn signal_group(pid: i32, sig: nix::sys::signal::Signal) -> bool {
    nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), sig).is_ok()
}

/// See [`LiveSession::subscribe`].
pub struct Subscription {
    pub backlog: Vec<Arc<LiveEvent>>,
    pub complete: bool,
    pub rx: broadcast::Receiver<Arc<LiveEvent>>,
}

/// How to start a session (authorization already done).
#[derive(Debug, Clone)]
pub struct StartSpec {
    pub launch: Launch,
    pub cwd: PathBuf,
    pub workspace_id: i64,
    pub user_id: i64,
}

type Registry = Arc<Mutex<HashMap<String, Arc<LiveSession>>>>;

pub struct SessionManager {
    cfg: ManagerConfig,
    sessions: Registry,
    indexer: Option<Arc<Indexer>>,
    echo_hook: Option<EchoHook>,
    cost_hook: Option<CostHook>,
    notice_hook: Option<NoticeHook>,
}

impl std::fmt::Debug for SessionManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionManager")
            .field("cfg", &self.cfg)
            .finish_non_exhaustive()
    }
}

fn lock_map(m: &Registry) -> MutexGuard<'_, HashMap<String, Arc<LiveSession>>> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl SessionManager {
    pub fn new(cfg: ManagerConfig, indexer: Option<Arc<Indexer>>) -> Self {
        Self {
            cfg,
            sessions: Arc::default(),
            indexer,
            echo_hook: None,
            cost_hook: None,
            notice_hook: None,
        }
    }

    /// Call `hook` when a stored prompt is echoed (prompt attribution).
    #[must_use]
    pub fn with_cost_hook(mut self, hook: CostHook) -> Self {
        self.cost_hook = Some(hook);
        self
    }

    pub fn with_notice_hook(mut self, hook: NoticeHook) -> Self {
        self.notice_hook = Some(hook);
        self
    }

    pub fn with_echo_hook(mut self, hook: EchoHook) -> Self {
        self.echo_hook = Some(hook);
        self
    }

    /// Most processes allowed at once.
    pub fn max_live(&self) -> usize {
        self.cfg.max_live
    }

    pub fn get(&self, session_id: &str) -> Option<Arc<LiveSession>> {
        lock_map(&self.sessions).get(session_id).cloned()
    }

    pub fn list(&self) -> Vec<Arc<LiveSession>> {
        lock_map(&self.sessions).values().cloned().collect()
    }

    /// Start a process for `spec`, or return the one already running for the session.
    pub fn start(&self, spec: StartSpec) -> Result<Arc<LiveSession>, LiveError> {
        let mut map = lock_map(&self.sessions);
        if let Some(s) = map.get(&spec.launch.session_id) {
            return Ok(s.clone());
        }
        if map.len() >= self.cfg.max_live {
            return Err(LiveError::Busy(self.cfg.max_live));
        }

        let mut cmd = Command::new(&self.cfg.program);
        for key in hidden_env_keys(std::env::vars_os().map(|(k, _)| k)) {
            cmd.env_remove(key);
        }
        let mut child = cmd
            .args(&self.cfg.args_prefix)
            .args(protocol::args(&spec.launch))
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0) // so stop() reaches tool subprocesses too
            .kill_on_drop(true)
            .spawn()
            .map_err(LiveError::Spawn)?;
        let pid = child.id().and_then(|p| i32::try_from(p).ok());
        let (stdin, stdout, stderr) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (input, input_rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(1024);
        let session = Arc::new(LiveSession {
            id: spec.launch.session_id.clone(),
            generation: uuid::Uuid::new_v4().simple().to_string()[..12].to_owned(),
            cwd: spec.cwd,
            workspace_id: spec.workspace_id,
            started_by: spec.user_id,
            started_at: now_ms() / 1000,
            pid,
            input,
            events,
            ring_capacity: self.cfg.ring_capacity.max(16),
            inner: Mutex::new(Inner {
                ring: VecDeque::new(),
                next_seq: 0,
                alive: true,
                busy: false,
                pending: BTreeMap::new(),
                last_activity: Instant::now(),
                model: spec.launch.model.clone(),
                permission_mode: Some(spec.launch.permission_mode.clone()),
                exit_code: None,
                awaiting_echo: VecDeque::new(),
                reported_cost: 0.0,
                prompter: None,
                turn_started: None,
                turn_quiet: false,
            }),
            echo_hook: self.echo_hook.clone(),
            cost_hook: self.cost_hook.clone(),
            notice_hook: self.notice_hook.clone(),
        });
        tracing::info!(session = %session.id, pid, resume = spec.launch.resume, "claude started");

        if let Some(stdin) = stdin {
            tokio::spawn(writer(stdin, input_rx, session.id.clone()));
        }
        if let Some(stderr) = stderr {
            tokio::spawn(stderr_reader(stderr, session.clone()));
        }
        tokio::spawn(stdout_reader(
            child,
            stdout,
            session.clone(),
            self.sessions.clone(),
            self.indexer.clone(),
        ));
        let _ = session.write(&protocol::initialize(&format!("init-{}", session.id)));
        session.publish_state_locked(&mut session.lock());
        map.insert(session.id.clone(), session.clone());
        Ok(session)
    }

    /// Stop idle processes every `reap_every`.
    pub fn spawn_reaper(self: Arc<Self>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(self.cfg.reap_every);
            loop {
                tick.tick().await;
                self.reap_idle();
            }
        })
    }

    /// Close processes with no turn running, no pending prompt and no recent activity.
    pub fn reap_idle(&self) -> usize {
        let idle: Vec<_> = self
            .list()
            .into_iter()
            .filter(|s| {
                let i = s.lock();
                i.alive
                    && !i.busy
                    && i.pending.is_empty()
                    && i.last_activity.elapsed() >= self.cfg.idle_timeout
            })
            .collect();
        for s in &idle {
            tracing::info!(session = %s.id, "stopping idle claude process");
            s.stop();
        }
        idle.len()
    }

    /// Processes running for a workspace (its `max_concurrent` cap).
    pub fn count_in_workspace(&self, workspace_id: i64) -> usize {
        self.list()
            .iter()
            .filter(|s| s.workspace_id == workspace_id && s.is_alive())
            .count()
    }

    /// Stop every process (daemon shutdown).
    pub fn stop_all(&self) {
        for s in self.list() {
            s.stop();
        }
    }
}

async fn writer(
    mut stdin: tokio::process::ChildStdin,
    mut rx: mpsc::UnboundedReceiver<Input>,
    session: String,
) {
    while let Some(Input::Line(line)) = rx.recv().await {
        let ok = async {
            stdin.write_all(line.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            stdin.flush().await
        }
        .await;
        if let Err(e) = ok {
            tracing::debug!(session, error = %e, "claude stdin closed");
            break;
        }
    }
    // Dropping stdin sends EOF.
}

async fn stderr_reader(stderr: tokio::process::ChildStderr, s: Arc<LiveSession>) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(mut line)) = lines.next_line().await {
        if let Some((i, _)) = line.char_indices().nth(2000) {
            line.truncate(i);
        }
        tracing::debug!(session = %s.id, line, "claude stderr");
        s.publish(EventBody::Stderr { line });
    }
}

async fn stdout_reader(
    mut child: tokio::process::Child,
    stdout: Option<tokio::process::ChildStdout>,
    s: Arc<LiveSession>,
    registry: Registry,
    indexer: Option<Arc<Indexer>>,
) {
    if let Some(stdout) = stdout {
        let mut lines = BufReader::new(stdout).lines();
        loop {
            let line = match lines.next_line().await {
                Ok(Some(l)) => l,
                Ok(None) => break,
                Err(e) => {
                    tracing::warn!(session = %s.id, error = %e, "cannot read claude output");
                    break;
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            let data = serde_json::from_str::<Value>(&line)
                .unwrap_or_else(|_| serde_json::json!({"type": "_raw", "line": line}));
            handle_output(&s, data, indexer.as_deref());
        }
    }
    let code = child.wait().await.ok().and_then(|st| st.code());
    tracing::info!(session = %s.id, code, "claude exited");
    {
        let mut inner = s.lock();
        inner.alive = false;
        inner.busy = false;
        inner.exit_code = code;
        let withdrawn: Vec<String> = std::mem::take(&mut inner.pending).into_keys().collect();
        for request_id in withdrawn {
            s.publish_locked(
                &mut inner,
                EventBody::PermissionResolved {
                    request_id,
                    by_user_id: None,
                    allowed: false,
                },
            );
        }
        s.publish_state_locked(&mut inner);
    }
    {
        let mut map = lock_map(&registry);
        if map.get(&s.id).is_some_and(|cur| Arc::ptr_eq(cur, &s)) {
            map.remove(&s.id);
        }
    }
    if let Some(ix) = indexer {
        ix.kick();
    }
}

fn handle_output(s: &LiveSession, data: Value, indexer: Option<&Indexer>) {
    let event = protocol::classify(&data);
    let mut inner = s.lock();
    inner.last_activity = Instant::now();
    s.publish_locked(&mut inner, EventBody::Claude { data });
    match event {
        Event::Init {
            model,
            permission_mode,
            ..
        } => {
            if model.is_some() {
                inner.model = model;
            }
            if permission_mode.is_some() {
                inner.permission_mode = permission_mode;
            }
            s.publish_state_locked(&mut inner);
        }
        Event::Permission(req) => {
            let kind = NoticeKind::Permission {
                request_id: req.request_id.clone(),
                tool: req
                    .display_name
                    .clone()
                    .unwrap_or_else(|| req.tool_name.clone()),
            };
            inner.pending.insert(req.request_id.clone(), req);
            s.publish_state_locked(&mut inner);
            let notice = s.notice_locked(&inner, kind);
            drop(inner);
            s.notify(notice);
        }
        Event::PermissionCancelled { request_id } => {
            if inner.pending.remove(&request_id).is_some() {
                s.publish_locked(
                    &mut inner,
                    EventBody::PermissionResolved {
                        request_id,
                        by_user_id: None,
                        allowed: false,
                    },
                );
                s.publish_state_locked(&mut inner);
            }
        }
        Event::Result {
            cost_usd, is_error, ..
        } => {
            inner.busy = false;
            inner.pending.clear();
            s.publish_state_locked(&mut inner);
            let started = inner.turn_started.take();
            let quiet = std::mem::take(&mut inner.turn_quiet);
            let notice = (!quiet).then(|| {
                s.notice_locked(
                    &inner,
                    NoticeKind::TurnDone {
                        elapsed: started.map_or(Duration::ZERO, |t| t.elapsed()),
                        ok: !is_error,
                    },
                )
            });
            // `total_cost_usd` is the process's running total: record the increase.
            let added = cost_usd
                .filter(|c| c.is_finite() && *c > inner.reported_cost)
                .map(|c| {
                    let d = c - inner.reported_cost;
                    inner.reported_cost = c;
                    d
                });
            drop(inner);
            if let (Some(d), Some(hook)) = (added, &s.cost_hook) {
                hook(&s.id, d);
            }
            if let Some(n) = notice {
                s.notify(n);
            }
            if let Some(ix) = indexer {
                ix.kick(); // the transcript changed
            }
        }
        Event::UserEcho {
            uuid: Some(uuid),
            text: Some(text),
        } => {
            // Echoes come back in sending order; other user messages (e.g. the
            // CLI's "[Request interrupted by user]") don't match and are skipped.
            if inner.awaiting_echo.front().is_some_and(|(t, _)| *t == text) {
                if let Some((_, Some(prompt_id))) = inner.awaiting_echo.pop_front() {
                    drop(inner);
                    if let Some(hook) = &s.echo_hook {
                        hook(prompt_id, uuid);
                    }
                }
            }
        }
        Event::UserEcho { .. } | Event::Other => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for `claude` that speaks just enough stream-json.
    const FAKE: &str = include_str!("../tests/fake_claude.sh");

    /// Run the fake through `sh`: executing a just-written file races with
    /// forks in parallel tests ("Text file busy").
    fn manager(dir: &std::path::Path, cfg: ManagerConfig) -> SessionManager {
        manager_with_echoes(dir, cfg).0
    }

    type Echoes = Arc<Mutex<Vec<(i64, String)>>>;

    /// Also returns the (prompt id, uuid) pairs the echo hook received.
    fn manager_with_echoes(dir: &std::path::Path, cfg: ManagerConfig) -> (SessionManager, Echoes) {
        let script = dir.join("fake-claude.sh");
        std::fs::write(&script, FAKE).unwrap();
        let echoes = Arc::new(Mutex::new(Vec::new()));
        let sink = echoes.clone();
        let m = SessionManager::new(
            ManagerConfig {
                program: "/bin/sh".into(),
                args_prefix: vec![script.to_string_lossy().into_owned()],
                ..cfg
            },
            None,
        )
        .with_echo_hook(Arc::new(move |id, uuid| {
            sink.lock().unwrap().push((id, uuid))
        }));
        (m, echoes)
    }

    #[test]
    fn hides_codeport_secrets_from_claude() {
        let keys = [
            "PATH",
            "HOME",
            "CODEPORT_SECRET_KEY",
            "CODEPORT_ADMIN_PASSWORD",
            "CF_ACCESS_AUD",
            "CLOUDFLARE_TUNNEL_TOKEN",
            "PUBLIC_URL",
            "GH_TOKEN",
            "GIT_AUTHOR_NAME",
            "CLAUDE_CONFIG_DIR",
        ];
        let hidden = hidden_env_keys(keys.iter().map(std::ffi::OsString::from));
        let hidden: Vec<_> = hidden.iter().map(|k| k.to_str().unwrap()).collect();
        assert_eq!(
            hidden,
            [
                "CODEPORT_SECRET_KEY",
                "CODEPORT_ADMIN_PASSWORD",
                "CF_ACCESS_AUD",
                "CLOUDFLARE_TUNNEL_TOKEN",
                "PUBLIC_URL"
            ]
        );
    }

    fn spec(dir: &std::path::Path, id: &str) -> StartSpec {
        StartSpec {
            launch: Launch {
                session_id: id.into(),
                permission_mode: "acceptEdits".into(),
                ..Launch::default()
            },
            cwd: dir.to_owned(),
            workspace_id: 1,
            user_id: 7,
        }
    }

    /// Wait for an event matching `f`.
    async fn wait_for(
        rx: &mut broadcast::Receiver<Arc<LiveEvent>>,
        f: impl Fn(&LiveEvent) -> bool,
    ) -> Arc<LiveEvent> {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let ev = rx.recv().await.expect("channel open");
                if f(&ev) {
                    return ev;
                }
            }
        })
        .await
        .expect("event in time")
    }

    fn is_result(ev: &LiveEvent) -> bool {
        matches!(&ev.body, EventBody::Claude { data } if data["type"] == "result")
    }

    #[tokio::test]
    async fn prompt_turn_and_catch_up() {
        let tmp = tempfile::tempdir().unwrap();
        let (m, echoes) = manager_with_echoes(tmp.path(), ManagerConfig::default());
        let s = m.start(spec(tmp.path(), "s1")).unwrap();
        assert!(
            Arc::ptr_eq(&s, &m.start(spec(tmp.path(), "s1")).unwrap()),
            "one process per session"
        );

        let mut sub = s.subscribe(None);
        s.send_prompt(7, "hello", Some(41)).unwrap();
        wait_for(&mut sub.rx, is_result).await;
        let v = s.view();
        assert!(!v.busy && v.alive);
        assert_eq!(v.model.as_deref(), Some("fake-model"));
        assert_eq!(*echoes.lock().unwrap(), [(41, "echo-1".to_owned())]);

        // A late subscriber catches up from any point without gaps.
        let all = s.subscribe(None);
        assert!(all.complete);
        let seqs: Vec<u64> = all.backlog.iter().map(|e| e.seq).collect();
        assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1));
        assert!(
            all.backlog.iter().any(
                |e| matches!(&e.body, EventBody::Prompt { user_id: 7, text } if text == "hello")
            )
        );
        assert!(
            all.backlog
                .iter()
                .any(|e| matches!(&e.body, EventBody::Claude { data } if data["type"] == "_raw"))
        );
        let tail = s.subscribe(Some(seqs[seqs.len() - 2]));
        assert_eq!(tail.backlog.len(), 1);
        assert!(
            s.subscribe_current_turn().backlog.is_empty(),
            "turn finished"
        );

        s.stop();
        let mut rx = sub.rx;
        wait_for(
            &mut rx,
            |e| matches!(&e.body, EventBody::State { state } if !state.alive),
        )
        .await;
        assert!(m.get("s1").is_none(), "ended sessions leave the registry");
        assert!(matches!(
            s.send_prompt(7, "again", None),
            Err(LiveError::Gone)
        ));
    }

    #[tokio::test]
    async fn permission_prompts_and_interrupt() {
        let tmp = tempfile::tempdir().unwrap();
        let (m, echoes) = manager_with_echoes(tmp.path(), ManagerConfig::default());
        let s = m.start(spec(tmp.path(), "s2")).unwrap();
        let mut sub = s.subscribe(None);

        s.send_prompt(7, "please ask-permission", None).unwrap();
        wait_for(&mut sub.rx, |e| matches!(&e.body, EventBody::State { state } if !state.pending_permissions.is_empty())).await;
        let p = s.pending_permission("perm-1").unwrap();
        assert_eq!(p.tool_name, "Bash");
        assert!(matches!(
            s.answer_permission(
                "nope",
                7,
                &Decision::Deny {
                    message: "x".into()
                }
            ),
            Err(LiveError::NotPending)
        ));
        s.answer_permission(
            "perm-1",
            9,
            &Decision::Allow {
                updated_input: p.input,
            },
        )
        .unwrap();
        wait_for(&mut sub.rx, is_result).await;
        assert!(s.view().pending_permissions.is_empty());

        s.send_prompt(7, "hang", None).unwrap();
        s.interrupt().unwrap();
        let ev = wait_for(&mut sub.rx, is_result).await;
        assert!(matches!(&ev.body, EventBody::Claude { data } if data["is_error"] == true));
        assert!(!s.view().busy);
        // Prompts without a stored id and the interrupt marker link nothing.
        assert!(echoes.lock().unwrap().is_empty());
        s.send_prompt(7, "after", Some(5)).unwrap();
        wait_for(&mut sub.rx, is_result).await;
        assert_eq!(*echoes.lock().unwrap(), [(5, "echo-3".to_owned())]);
        s.stop();
    }

    #[tokio::test]
    async fn limits_and_idle_reaping() {
        let tmp = tempfile::tempdir().unwrap();
        let m = manager(
            tmp.path(),
            ManagerConfig {
                max_live: 1,
                idle_timeout: Duration::ZERO,
                ..ManagerConfig::default()
            },
        );
        let s = m.start(spec(tmp.path(), "a")).unwrap();
        assert!(matches!(
            m.start(spec(tmp.path(), "b")),
            Err(LiveError::Busy(1))
        ));
        let mut rx = s.subscribe(None).rx;
        assert_eq!(m.reap_idle(), 1);
        wait_for(
            &mut rx,
            |e| matches!(&e.body, EventBody::State { state } if !state.alive),
        )
        .await;
        assert!(m.start(spec(tmp.path(), "b")).is_ok(), "slot freed");
        m.stop_all();
    }

    #[tokio::test]
    async fn missing_binary_is_a_spawn_error() {
        let m = SessionManager::new(
            ManagerConfig {
                program: "/nonexistent/claude".into(),
                ..ManagerConfig::default()
            },
            None,
        );
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            m.start(spec(tmp.path(), "x")),
            Err(LiveError::Spawn(_))
        ));
    }
}
