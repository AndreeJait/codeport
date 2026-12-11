//! Background task runner (decision D12, revised by D27): a queued task becomes
//! a Codeport session with origin `task`, started without a browser, optionally
//! in its own git worktree. The prompt is sent like a web prompt, so logs,
//! permission prompts (answerable from any device) and follow-ups all use the
//! session view. When the CLI reports the turn's `result`, the outcome is
//! stored and the process is stopped to free its slot; sending a message to
//! the session later resumes it.

use crate::{
    git,
    live::{EventBody, LiveError, LiveEvent, LiveSession, StartSpec, Subscription},
    routes::live::{Resolved, build_launch},
    state::AppState,
};
use codeport_store::{Task, TaskOutcome};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Notify, broadcast::error::RecvError};

/// Longest result text kept with a task.
const MAX_RESULT: usize = 4000;
/// Where worktrees go, relative to the project (= repository top) folder.
pub const WORKTREE_DIR: &str = ".codeport/worktrees";

/// Wakes the runner when something changed (task queued, slot freed).
#[derive(Debug, Default)]
pub struct TaskQueue {
    notify: Notify,
}

impl TaskQueue {
    pub fn kick(&self) {
        self.notify.notify_one();
    }
}

/// Fail tasks a previous daemon left running, then run the queue forever.
pub fn spawn(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        match state
            .store
            .fail_orphaned_tasks("Codeport restarted while this task was running.")
            .await
        {
            Ok(0) => {}
            Ok(n) => tracing::warn!(tasks = n, "marked tasks of the previous run as failed"),
            Err(e) => tracing::error!(error = %e, "could not clean up running tasks"),
        }
        loop {
            if let Err(e) = tick(&state).await {
                tracing::error!(error = %e, "task runner");
            }
            tokio::select! {
                () = state.tasks.notify.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(10)) => {}
            }
        }
    })
}

/// Start every queued task that has room. Returns how many started.
pub async fn tick(state: &AppState) -> Result<usize, codeport_store::StoreError> {
    let mut started = 0;
    for task in state.store.queued_tasks().await? {
        match start(state, &task).await {
            Ok(true) => started += 1,
            Ok(false) => {} // no room yet: stays queued
            Err(error) => {
                tracing::warn!(task = task.id, %error, "task could not start");
                let o = TaskOutcome {
                    status: "failed",
                    error: Some(&error),
                    ..Default::default()
                };
                if state.store.finish_task(task.id, &o).await? {
                    on_task_end(state, task.id).await;
                }
            }
        }
    }
    Ok(started)
}

/// Room for one more process in the task's workspace and overall.
fn has_room(state: &AppState, ws: &codeport_store::Workspace) -> bool {
    if state.live.list().len() >= state.live.max_live() {
        return false;
    }
    ws.max_concurrent.filter(|c| *c > 0).is_none_or(|cap| {
        i64::try_from(state.live.count_in_workspace(ws.id)).unwrap_or(i64::MAX) < cap
    })
}

/// Start one task. `Ok(false)`: no room; `Err`: the task can't run.
async fn start(state: &AppState, task: &Task) -> Result<bool, String> {
    let ws = state
        .store
        .workspace_by_id(task.workspace_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("The workspace was deleted.")?;
    if !has_room(state, &ws) {
        return Ok(false);
    }
    let project = project_dir(state, task).await?;
    let Some(user_id) = task.created_by else {
        return Err("The user who queued this task was deleted.".into());
    };
    let (cwd, worktree, branch) = if task.use_worktree {
        let (wt, branch) = create_worktree(&project, task.id).await?;
        (wt.clone(), Some(wt), Some(branch))
    } else {
        (project, None, None)
    };

    let session_id = uuid::Uuid::new_v4().to_string();
    let resolved = Resolved {
        permission_mode: task.permission_mode.clone(),
        model: task.model.clone(),
        max_budget_usd: task.budget_usd,
    };
    let spec = StartSpec {
        launch: build_launch(&ws, session_id.clone(), false, &resolved),
        cwd,
        workspace_id: ws.id,
        user_id,
    };
    let live = match state.live.start(spec) {
        Ok(l) => l,
        Err(LiveError::Busy(_)) => return Ok(false),
        Err(e) => return Err(format!("Claude could not start: {e}")),
    };
    let wt = worktree.as_ref().map(|p| p.to_string_lossy().into_owned());
    let db = |e: codeport_store::StoreError| e.to_string();
    if !state
        .store
        .start_task(task.id, &session_id, wt.as_deref(), branch.as_deref())
        .await
        .map_err(db)?
    {
        live.stop(); // cancelled meanwhile
        return Ok(false);
    }
    state
        .store
        .set_session_origin(&session_id, "task", Some(user_id), Some(ws.id))
        .await
        .map_err(db)?;
    let prompt_id = state
        .store
        .record_prompt(&session_id, user_id)
        .await
        .map_err(db)?;
    // Subscribe before prompting so no event is missed.
    let sub = live.subscribe(None);
    // Quiet: this turn's end is reported as the task's end, not as a reply.
    live.send_prompt_with(user_id, &task.prompt, Some(prompt_id), true)
        .map_err(|e| e.to_string())?;
    state
        .audit(
            Some(user_id),
            None,
            "task.start",
            Some(&task.id.to_string()),
            Some(json!({"session_id": session_id, "worktree": wt, "branch": branch})),
        )
        .await;
    tokio::spawn(watch(state.clone(), task.id, live, sub));
    Ok(true)
}

/// A task reached a final status: notify its owner and its webhook caller.
async fn on_task_end(state: &AppState, task_id: i64) {
    crate::push::task_ended(state, task_id).await;
    tokio::spawn(crate::automation::task_ended(state.clone(), task_id));
}

/// The task's project folder: still assigned, root enabled, folder present.
async fn project_dir(state: &AppState, task: &Task) -> Result<PathBuf, String> {
    let projects = state
        .store
        .workspace_projects(task.workspace_id)
        .await
        .map_err(|e| e.to_string())?;
    let p = projects
        .into_iter()
        .find(|p| p.id == task.project_id)
        .ok_or("The project is no longer part of this workspace.")?;
    let roots = state.store.list_roots().await.map_err(|e| e.to_string())?;
    if !roots.iter().any(|r| r.id == p.root_id && r.enabled) {
        return Err("The project's folder is disabled.".into());
    }
    let path = PathBuf::from(&p.path);
    if !tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_dir()) {
        return Err("The project folder is missing.".into());
    }
    Ok(path)
}

/// `git worktree add -b codeport/task-<id>` from `HEAD`, in
/// `<project>/.codeport/worktrees/task-<id>` (git-ignored through
/// `info/exclude`), so it stays inside the allowed folder. The project must be
/// the repository's top folder. Returns (worktree, branch).
async fn create_worktree(project: &Path, id: i64) -> Result<(PathBuf, String), String> {
    let out = |o: git::Output| String::from_utf8_lossy(&o.stdout).trim().to_owned();
    let fail = |e: git::GitError| match e {
        git::GitError::NotARepo => {
            "A worktree needs a git repository; run the task without one.".to_owned()
        }
        e => e.to_string(),
    };
    let top = git::run(project, &["rev-parse", "--show-toplevel"])
        .await
        .map_err(fail)?;
    let top = PathBuf::from(out(top));
    let same = |a: &Path, b: &Path| {
        std::fs::canonicalize(a)
            .ok()
            .is_some_and(|a| std::fs::canonicalize(b).ok() == Some(a))
    };
    if !same(&top, project) {
        return Err(
            "A worktree needs the project folder to be the repository's top folder.".into(),
        );
    }
    let head = git::run(project, &["rev-parse", "--verify", "--quiet", "HEAD"])
        .await
        .map_err(fail)?;
    if head.code != 0 {
        return Err("A worktree needs at least one commit.".into());
    }
    let common = git::run(
        project,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await
    .map_err(fail)?;
    let exclude = PathBuf::from(out(common)).join("info/exclude");
    let pattern = "/.codeport/";
    let current = tokio::fs::read_to_string(&exclude)
        .await
        .unwrap_or_default();
    if !current.lines().any(|l| l.trim() == pattern) {
        if let Some(dir) = exclude.parent() {
            let _ = tokio::fs::create_dir_all(dir).await;
        }
        let sep = if current.is_empty() || current.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        tokio::fs::write(&exclude, format!("{current}{sep}{pattern}\n"))
            .await
            .map_err(|e| format!("Could not update {}: {e}", exclude.display()))?;
    }
    let wt = project.join(WORKTREE_DIR).join(format!("task-{id}"));
    let branch = format!("codeport/task-{id}");
    let wt_s = wt.to_string_lossy().into_owned();
    let add = git::run(
        project,
        &["worktree", "add", "--quiet", "-b", &branch, &wt_s, "HEAD"],
    )
    .await
    .map_err(fail)?;
    if add.code != 0 {
        return Err(format!(
            "git worktree add failed (does the branch {branch} already exist?)"
        ));
    }
    Ok((wt, branch))
}

/// `git worktree remove --force`; the branch is kept (it may hold commits).
pub async fn remove_worktree(project: &Path, worktree: &Path) -> Result<(), String> {
    let wt = worktree.to_string_lossy().into_owned();
    let r = git::run(project, &["worktree", "remove", "--force", &wt])
        .await
        .map_err(|e| e.to_string())?;
    if r.code != 0 && tokio::fs::metadata(worktree).await.is_ok() {
        return Err("git worktree remove failed.".into());
    }
    let _ = git::run(project, &["worktree", "prune"]).await;
    Ok(())
}

/// What a `result` message means for the task.
#[derive(Debug, PartialEq)]
struct Ended {
    status: &'static str,
    cost_usd: Option<f64>,
    duration_ms: Option<i64>,
    num_turns: Option<i64>,
    result: Option<String>,
    error: Option<String>,
}

fn outcome(data: &Value) -> Ended {
    let is_error = data
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let subtype = data.get("subtype").and_then(Value::as_str).unwrap_or("");
    let status = if is_error || subtype != "success" {
        "failed"
    } else {
        "succeeded"
    };
    let mut result: Option<String> = data.get("result").and_then(Value::as_str).map(|r| {
        let mut r = r.to_owned();
        if r.len() > MAX_RESULT {
            let mut cut = MAX_RESULT;
            while !r.is_char_boundary(cut) {
                cut -= 1;
            }
            r.truncate(cut);
            r.push('…');
        }
        r
    });
    let error = (status == "failed").then(|| match subtype {
        "error_max_budget_usd" => "The task reached its budget.".to_owned(),
        "error_max_turns" => "The task reached its turn limit.".to_owned(),
        "error_during_execution" => "The run was interrupted.".to_owned(),
        _ => result
            .take()
            .unwrap_or_else(|| format!("The task failed ({subtype}).")),
    });
    Ended {
        status,
        cost_usd: data.get("total_cost_usd").and_then(Value::as_f64),
        duration_ms: data.get("duration_ms").and_then(Value::as_i64),
        num_turns: data.get("num_turns").and_then(Value::as_i64),
        result,
        error,
    }
}

/// Follow a task's session until its first turn ends, then record the outcome.
async fn watch(state: AppState, task_id: i64, live: Arc<LiveSession>, sub: Subscription) {
    let Subscription {
        backlog, mut rx, ..
    } = sub;
    let mut ended: Option<Value> = None;
    let mut handle = |e: &LiveEvent| -> bool {
        match &e.body {
            EventBody::Claude { data }
                if data.get("type").and_then(Value::as_str) == Some("result") =>
            {
                ended = Some(data.clone());
                true
            }
            EventBody::State { state } => !state.alive,
            _ => false,
        }
    };
    let mut done = backlog.iter().any(|e| handle(e));
    while !done {
        match rx.recv().await {
            Ok(e) => done = handle(&e),
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => break,
        }
    }
    let saved = match &ended {
        Some(data) => {
            let e = outcome(data);
            let o = TaskOutcome {
                status: e.status,
                cost_usd: e.cost_usd,
                duration_ms: e.duration_ms,
                num_turns: e.num_turns,
                result: e.result.as_deref(),
                error: e.error.as_deref(),
            };
            state.store.finish_task(task_id, &o).await
        }
        None => {
            let o = TaskOutcome {
                status: "failed",
                error: Some("Claude stopped before finishing the task."),
                ..Default::default()
            };
            state.store.finish_task(task_id, &o).await
        }
    };
    match saved {
        Ok(true) => on_task_end(&state, task_id).await,
        Ok(false) => {} // cancelled meanwhile: the user did that themselves
        Err(e) => tracing::error!(task = task_id, error = %e, "could not save the task's outcome"),
    }
    live.stop(); // free the slot; a follow-up message resumes the session
    state.tasks.kick();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes() {
        let ok = json!({"type":"result","subtype":"success","is_error":false,"result":"Done.",
                        "total_cost_usd":0.25,"duration_ms":1200,"num_turns":3});
        assert_eq!(
            outcome(&ok),
            Ended {
                status: "succeeded",
                cost_usd: Some(0.25),
                duration_ms: Some(1200),
                num_turns: Some(3),
                result: Some("Done.".into()),
                error: None,
            }
        );
        let budget = json!({"type":"result","subtype":"error_max_budget_usd","is_error":true});
        let e = outcome(&budget);
        assert_eq!(
            (e.status, e.error.as_deref()),
            ("failed", Some("The task reached its budget."))
        );
        let long = json!({"subtype":"success","result":"é".repeat(MAX_RESULT)});
        assert!(outcome(&long).result.unwrap().ends_with('…'));
    }
}
