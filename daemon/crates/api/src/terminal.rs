//! Web terminals: a shell or an interactive `claude` in a pseudo-terminal,
//! owned by one user. A terminal keeps running while no browser is attached;
//! on reconnect its scrollback is replayed, so it can be picked up from
//! another device.

use crate::live::hidden_env_keys;
use serde::Serialize;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{broadcast, mpsc},
};

/// Who may open terminals (`CODEPORT_TERMINAL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    Off,
    /// Admins only (default).
    Admins,
    /// Editors and owners of the workspace, and admins.
    Editors,
}

impl Policy {
    pub fn parse(raw: Option<&str>) -> Option<Self> {
        match raw.map(str::trim) {
            None | Some("admins" | "admin") => Some(Self::Admins),
            Some("editors" | "editor") => Some(Self::Editors),
            Some("off" | "false" | "0") => Some(Self::Off),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TerminalConfig {
    /// Most terminals at once, for everyone.
    pub max_total: usize,
    /// Most terminals at once per person.
    pub max_per_user: usize,
    /// End a terminal nobody has watched for this long (`None`: never).
    pub detached_timeout: Option<Duration>,
    /// Keep an exited terminal (to show its last output) for this long.
    pub keep_exited: Duration,
    /// Bytes of output kept for replay.
    pub scrollback: usize,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            max_total: 8,
            max_per_user: 4,
            detached_timeout: Some(Duration::from_secs(60 * 60)),
            keep_exited: Duration::from_secs(10 * 60),
            scrollback: 256 * 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Shell,
    Claude,
}

/// What to start.
#[derive(Debug, Clone)]
pub struct Spec {
    pub user_id: i64,
    pub workspace_id: i64,
    pub workspace: String,
    pub project_id: i64,
    pub cwd: PathBuf,
    pub kind: Kind,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// A Claude session this terminal resumes.
    pub resume: Option<String>,
    pub title: String,
    pub rows: u16,
    pub cols: u16,
}

#[derive(Debug, thiserror::Error)]
pub enum TermError {
    #[error("{0} terminals are already open on this server")]
    Busy(usize),
    #[error("you already have {0} terminals open")]
    UserBusy(usize),
    #[error("could not start the terminal: {0}")]
    Spawn(String),
}

/// Output for attached browsers.
#[derive(Debug, Clone)]
pub enum Out {
    /// Bytes ending at output offset `end`.
    Data { end: u64, bytes: Arc<[u8]> },
    /// The program exited (code, if it exited normally).
    Exit(Option<i32>),
}

enum Input {
    Data(Vec<u8>),
    Resize(u16, u16),
}

struct Inner {
    /// The last `scrollback` bytes of output.
    buf: VecDeque<u8>,
    /// Bytes of output so far (the offset after `buf`).
    total: u64,
    /// `Some(code)` once the program exited.
    exit: Option<Option<i32>>,
    exited_at: Option<Instant>,
    /// Browsers attached right now.
    attached: usize,
    /// Since when nobody is attached.
    detached_since: Option<Instant>,
    /// When access was last checked again (see `routes::terminal`).
    checked_at: Instant,
    /// The size last given to the terminal (rows, cols).
    size: (u16, u16),
}

pub struct Terminal {
    pub id: String,
    pub user_id: i64,
    pub workspace_id: i64,
    pub workspace: String,
    pub project_id: i64,
    pub kind: Kind,
    pub title: String,
    pub cwd: PathBuf,
    pub resume: Option<String>,
    pub created_at: i64,
    pid: Option<i32>,
    input: mpsc::UnboundedSender<Input>,
    events: broadcast::Sender<Out>,
    scrollback: usize,
    inner: Mutex<Inner>,
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("id", &self.id)
            .field("user_id", &self.user_id)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// What a browser sees when it attaches.
pub struct Attach {
    /// Output to replay first.
    pub backlog: Vec<u8>,
    /// The offset after `backlog`.
    pub end: u64,
    /// The browser's screen must be cleared before the replay (its cursor
    /// was too old or missing).
    pub reset: bool,
    pub exit: Option<Option<i32>>,
    pub rx: broadcast::Receiver<Out>,
    pub guard: AttachGuard,
}

/// Counts an attached browser while alive.
pub struct AttachGuard(Arc<Terminal>);

impl Drop for AttachGuard {
    fn drop(&mut self) {
        let mut inner = self.0.lock();
        inner.attached = inner.attached.saturating_sub(1);
        if inner.attached == 0 {
            inner.detached_since = Some(Instant::now());
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TerminalView {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub workspace: String,
    pub project_id: i64,
    pub resume: Option<String>,
    pub created_at: i64,
    pub alive: bool,
    pub exit_code: Option<i32>,
    pub attached: usize,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

impl Terminal {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn view(&self) -> TerminalView {
        let inner = self.lock();
        TerminalView {
            id: self.id.clone(),
            kind: self.kind,
            title: self.title.clone(),
            workspace: self.workspace.clone(),
            project_id: self.project_id,
            resume: self.resume.clone(),
            created_at: self.created_at,
            alive: inner.exit.is_none(),
            exit_code: inner.exit.flatten(),
            attached: inner.attached,
        }
    }

    pub fn is_alive(&self) -> bool {
        self.lock().exit.is_none()
    }

    /// Attach a browser that has seen output up to `after` (if anything).
    pub fn attach(self: &Arc<Self>, after: Option<u64>) -> Attach {
        let mut inner = self.lock();
        let start = inner.total - inner.buf.len() as u64;
        let (from, reset) = match after {
            Some(a) if a >= start && a <= inner.total => {
                (usize::try_from(a - start).unwrap_or(0), false)
            }
            _ => (0, true),
        };
        let backlog: Vec<u8> = inner.buf.iter().skip(from).copied().collect();
        // Subscribed under the same lock output is published under: nothing
        // is lost or sent twice between the backlog and the live stream.
        let rx = self.events.subscribe();
        inner.attached += 1;
        inner.detached_since = None;
        Attach {
            backlog,
            end: inner.total,
            reset,
            exit: inner.exit,
            rx,
            guard: AttachGuard(self.clone()),
        }
    }

    pub fn write(&self, bytes: Vec<u8>) -> bool {
        self.is_alive() && self.input.send(Input::Data(bytes)).is_ok()
    }

    /// Resize, if the size changes. Every resize makes full-screen programs
    /// and shells redraw, so unchanged sizes are not passed on.
    pub fn resize(&self, rows: u16, cols: u16) -> bool {
        {
            let mut inner = self.lock();
            if inner.exit.is_some() {
                return false;
            }
            if inner.size == (rows, cols) {
                return true;
            }
            inner.size = (rows, cols);
        }
        self.input.send(Input::Resize(rows, cols)).is_ok()
    }

    /// Whether access was checked within `every`; if not, mark it checked now.
    pub fn needs_check(&self, every: Duration) -> bool {
        let mut inner = self.lock();
        if inner.checked_at.elapsed() < every {
            return false;
        }
        inner.checked_at = Instant::now();
        true
    }

    /// End the program and everything it started (its process group).
    pub fn kill(&self) {
        let Some(pid) = self.pid else { return };
        if !self.is_alive() {
            return;
        }
        use nix::sys::signal::{Signal, killpg};
        use nix::unistd::Pid;
        let _ = killpg(Pid::from_raw(pid), Signal::SIGHUP);
        let pgid = Pid::from_raw(pid);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let _ = killpg(pgid, Signal::SIGKILL);
        });
    }

    fn output(&self, bytes: &[u8]) {
        let mut inner = self.lock();
        inner.buf.extend(bytes);
        let over = inner.buf.len().saturating_sub(self.scrollback);
        if over > 0 {
            inner.buf.drain(..over);
        }
        inner.total += bytes.len() as u64;
        let _ = self.events.send(Out::Data {
            end: inner.total,
            bytes: Arc::from(bytes),
        });
    }

    fn exited(&self, code: Option<i32>) {
        let mut inner = self.lock();
        inner.exit = Some(code);
        inner.exited_at = Some(Instant::now());
        let _ = self.events.send(Out::Exit(code));
    }
}

/// Why a terminal was closed (for the audit log).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    Idle,
    Exited,
}

#[derive(Debug, Default)]
pub struct TerminalManager {
    cfg: TerminalConfig,
    map: Mutex<HashMap<String, Arc<Terminal>>>,
}

impl TerminalManager {
    pub fn new(cfg: TerminalConfig) -> Self {
        Self {
            cfg,
            map: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<Terminal>>> {
        self.map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn get(&self, id: &str) -> Option<Arc<Terminal>> {
        self.lock().get(id).cloned()
    }

    pub fn list(&self) -> Vec<Arc<Terminal>> {
        let mut all: Vec<_> = self.lock().values().cloned().collect();
        all.sort_by_key(|t| t.created_at);
        all
    }

    /// Whether a running terminal resumes this Claude session.
    pub fn holds_session(&self, session_id: &str) -> bool {
        self.lock()
            .values()
            .any(|t| t.resume.as_deref() == Some(session_id) && t.is_alive())
    }

    /// Start a terminal. Must run inside a Tokio runtime.
    pub fn start(&self, spec: Spec) -> Result<Arc<Terminal>, TermError> {
        let mut map = self.lock();
        let alive: Vec<_> = map.values().filter(|t| t.is_alive()).collect();
        if alive.len() >= self.cfg.max_total {
            return Err(TermError::Busy(self.cfg.max_total));
        }
        if alive.iter().filter(|t| t.user_id == spec.user_id).count() >= self.cfg.max_per_user {
            return Err(TermError::UserBusy(self.cfg.max_per_user));
        }

        let spawn = |e: pty_process::Error| TermError::Spawn(e.to_string());
        let (pty, pts) = pty_process::open().map_err(spawn)?;
        pty.resize(pty_process::Size::new(spec.rows, spec.cols))
            .map_err(spawn)?;
        let mut cmd = pty_process::Command::new(&spec.program);
        for key in hidden_env_keys(std::env::vars_os().map(|(k, _)| k)) {
            cmd = cmd.env_remove(key);
        }
        let mut child = cmd
            .args(&spec.args)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .current_dir(&spec.cwd)
            .kill_on_drop(true)
            .spawn(pts)
            .map_err(spawn)?;
        let pid = child.id().and_then(|p| i32::try_from(p).ok());

        let (input, mut input_rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(512);
        let term = Arc::new(Terminal {
            id: uuid::Uuid::new_v4().simple().to_string(),
            user_id: spec.user_id,
            workspace_id: spec.workspace_id,
            workspace: spec.workspace,
            project_id: spec.project_id,
            kind: spec.kind,
            title: spec.title,
            cwd: spec.cwd,
            resume: spec.resume,
            created_at: now(),
            pid,
            input,
            events,
            scrollback: self.cfg.scrollback.max(4096),
            inner: Mutex::new(Inner {
                buf: VecDeque::new(),
                total: 0,
                exit: None,
                exited_at: None,
                attached: 0,
                detached_since: Some(Instant::now()),
                checked_at: Instant::now(),
                size: (spec.rows, spec.cols),
            }),
        });
        tracing::info!(terminal = %term.id, pid, kind = ?term.kind, "terminal started");

        let (mut reader, mut writer) = pty.into_split();
        tokio::spawn(async move {
            while let Some(msg) = input_rx.recv().await {
                match msg {
                    Input::Data(bytes) => {
                        if writer.write_all(&bytes).await.is_err() {
                            break;
                        }
                    }
                    Input::Resize(rows, cols) => {
                        let _ = writer.resize(pty_process::Size::new(rows, cols));
                    }
                }
            }
        });
        let t = term.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 16 * 1024];
            let code = loop {
                tokio::select! {
                    n = reader.read(&mut buf) => match n {
                        Ok(n) if n > 0 => t.output(&buf[..n]),
                        // EOF or EIO: every holder of the terminal is gone.
                        _ => break child.wait().await.ok().and_then(|s| s.code()),
                    },
                    status = child.wait() => {
                        // Give the last output a moment to arrive.
                        let drain = async {
                            while let Ok(n) = reader.read(&mut buf).await {
                                if n == 0 { break; }
                                t.output(&buf[..n]);
                            }
                        };
                        let _ = tokio::time::timeout(Duration::from_millis(300), drain).await;
                        break status.ok().and_then(|s| s.code());
                    }
                }
            };
            t.exited(code);
            tracing::info!(terminal = %t.id, code, "terminal exited");
        });

        map.insert(term.id.clone(), term.clone());
        Ok(term)
    }

    /// Close a terminal: end its program and forget it.
    pub fn remove(&self, id: &str) -> Option<Arc<Terminal>> {
        let t = self.lock().remove(id)?;
        t.kill();
        Some(t)
    }

    /// End terminals nobody watched for too long, and forget ones that
    /// exited a while ago. Returns the terminals closed and why.
    pub fn sweep(&self) -> Vec<(Arc<Terminal>, CloseReason)> {
        let mut closed = Vec::new();
        self.lock().retain(|_, t| {
            let inner = t.lock();
            if let Some(at) = inner.exited_at {
                if at.elapsed() >= self.cfg.keep_exited {
                    closed.push((t.clone(), CloseReason::Exited));
                    return false;
                }
                return true;
            }
            let idle = matches!(
                (inner.detached_since, self.cfg.detached_timeout),
                (Some(since), Some(limit)) if since.elapsed() >= limit
            );
            if idle {
                closed.push((t.clone(), CloseReason::Idle));
            }
            !idle
        });
        for (t, reason) in &closed {
            if *reason == CloseReason::Idle {
                t.kill();
            }
        }
        closed
    }

    /// End every terminal (shutdown).
    pub fn stop_all(&self) {
        for t in self.lock().drain().map(|(_, t)| t) {
            t.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(cmd: &str, user_id: i64) -> Spec {
        Spec {
            user_id,
            workspace_id: 1,
            workspace: "demo".into(),
            project_id: 1,
            cwd: std::env::temp_dir(),
            kind: Kind::Shell,
            program: "/bin/sh".into(),
            args: vec!["-c".into(), cmd.into()],
            resume: None,
            title: "Shell".into(),
            rows: 24,
            cols: 80,
        }
    }

    async fn read_until(a: &mut Attach, needle: &str) -> (String, Option<Option<i32>>) {
        let mut seen = String::from_utf8_lossy(&a.backlog).into_owned();
        let mut exit = a.exit;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !seen.contains(needle) && exit.is_none() {
            match tokio::time::timeout_at(deadline, a.rx.recv()).await {
                Ok(Ok(Out::Data { bytes, .. })) => seen.push_str(&String::from_utf8_lossy(&bytes)),
                Ok(Ok(Out::Exit(code))) => exit = Some(code),
                _ => break,
            }
        }
        (seen, exit)
    }

    #[test]
    fn policy_values() {
        assert_eq!(Policy::parse(None), Some(Policy::Admins));
        assert_eq!(Policy::parse(Some("editors")), Some(Policy::Editors));
        assert_eq!(Policy::parse(Some(" off ")), Some(Policy::Off));
        assert_eq!(Policy::parse(Some("everyone")), None);
    }

    #[tokio::test]
    async fn runs_echoes_input_and_replays() {
        let m = TerminalManager::new(TerminalConfig::default());
        let t = m
            .start(spec(
                "stty -echo; read line; echo \"got:$line\"; echo \"tty:$(tty)\"; echo done:",
                1,
            ))
            .unwrap();
        let mut a = t.attach(None);
        assert!(t.write(b"hello\n".to_vec()));
        let (out, exit) = read_until(&mut a, "done:").await;
        assert!(out.contains("got:hello"), "{out}");
        assert!(out.contains("tty:/dev/pts/"), "{out}");
        drop(a);

        // A browser that comes back later gets the output again, then the exit.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut again = t.attach(None);
        assert!(again.reset);
        let (replay, exit2) = read_until(&mut again, "\u{0}never").await;
        assert!(replay.contains("got:hello"), "{replay}");
        assert_eq!(exit.or(exit2).or(again.exit), Some(Some(0)));
        assert!(
            !t.write(b"late\n".to_vec()),
            "writes after exit are refused"
        );

        // Resuming from the end replays nothing.
        let end = again.end;
        let tail = t.attach(Some(end));
        assert!(!tail.reset && tail.backlog.is_empty());
    }

    #[tokio::test]
    async fn limits_and_idle_sweep() {
        let cfg = TerminalConfig {
            max_total: 3,
            max_per_user: 2,
            detached_timeout: Some(Duration::from_millis(200)),
            ..TerminalConfig::default()
        };
        let m = TerminalManager::new(cfg);
        let a = m.start(spec("sleep 30", 1)).unwrap();
        let _b = m.start(spec("sleep 30", 1)).unwrap();
        assert!(matches!(
            m.start(spec("sleep 30", 1)),
            Err(TermError::UserBusy(2))
        ));
        let c = m.start(spec("sleep 30", 2)).unwrap();
        assert!(matches!(
            m.start(spec("sleep 30", 3)),
            Err(TermError::Busy(3))
        ));

        // An attached terminal survives the sweep; detached ones are ended.
        let watching = c.attach(None);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let closed = m.sweep();
        assert_eq!(closed.len(), 2);
        assert!(closed.iter().all(|(_, r)| *r == CloseReason::Idle));
        assert!(m.get(&c.id).is_some());
        assert!(m.get(&a.id).is_none());
        drop(watching);

        // Killed processes exit.
        let deadline = Instant::now() + Duration::from_secs(5);
        while a.is_alive() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!a.is_alive());
        m.stop_all();
    }
}
