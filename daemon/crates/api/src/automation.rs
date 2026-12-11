//! Scheduled tasks and inbound webhooks. Both queue ordinary background tasks
//! as the user who set them up. That user's account, workspace role, the
//! project and the run options are checked again every time one fires, so a
//! removed member's schedule stops working instead of running with old rights.

use crate::{routes::live::resolve_for, state::AppState};
use codeport_store::{NewTask, Preset, Role, Schedule, Task, now};
use croner::Cron;
use serde_json::{Value, json};
use std::{str::FromStr, time::Duration};

/// Shortest allowed gap between two runs of a schedule.
pub const MIN_INTERVAL_SECS: i64 = 300;
/// How often the scheduler looks for due schedules.
const TICK: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------- cron

/// A parsed schedule: 5-field cron (or an alias like `@daily`) in a timezone.
#[derive(Debug, Clone)]
pub struct CronSpec {
    cron: Cron,
    tz: jiff::tz::TimeZone,
}

impl CronSpec {
    /// Parse and check. Errors are user-facing.
    pub fn parse(expr: &str, timezone: &str) -> Result<Self, String> {
        let expr = expr.trim();
        let fields = expr.split_whitespace().count();
        let alias = expr.starts_with('@');
        if !(alias && fields == 1) && fields != 5 {
            return Err(
                "Use 5 fields: minute hour day-of-month month day-of-week (e.g. `0 9 * * 1-5`)."
                    .into(),
            );
        }
        let cron = Cron::from_str(expr).map_err(|e| format!("Invalid schedule: {e}."))?;
        let tz = jiff::tz::TimeZone::get(timezone.trim()).map_err(|_| {
            format!("Unknown timezone `{timezone}` (use an IANA name like Europe/Berlin).")
        })?;
        let spec = Self { cron, tz };
        let runs = spec.next_runs(now(), 6)?;
        if runs.windows(2).any(|w| w[1] - w[0] < MIN_INTERVAL_SECS) {
            return Err("Runs must be at least 5 minutes apart.".into());
        }
        Ok(spec)
    }

    /// The next `n` run times strictly after `after` (unix seconds).
    pub fn next_runs(&self, after: i64, n: usize) -> Result<Vec<i64>, String> {
        let mut t = jiff::Timestamp::from_second(after)
            .map_err(|_| "Invalid time.".to_owned())?
            .to_zoned_datetime(self.tz.clone());
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            t = self
                .cron
                .find_next_occurrence(&t, false)
                .map_err(|_| "This schedule never runs.".to_owned())?;
            out.push(t.timestamp().as_second());
        }
        Ok(out)
    }

    pub fn next_run(&self, after: i64) -> Result<i64, String> {
        Ok(self.next_runs(after, 1)?[0])
    }

    /// Plain-English summary, e.g. "At 09:00 on Monday through Friday".
    pub fn describe(&self) -> String {
        let text = self.cron.describe();
        // croner writes "At every 5 minutes."; read it as "Every 5 minutes."
        match text.strip_prefix("At every ") {
            Some(rest) => format!("Every {rest}"),
            None => text,
        }
    }
}

// ------------------------------------------------------- queue as a user

/// Where a task came from.
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    Schedule(i64),
    Webhook {
        id: i64,
        callback_url: Option<&'a str>,
    },
}

/// Queue a task as `user_id` after checking, right now, that they may: an
/// active account, at least editor in the workspace (or admin), the project
/// still assigned with its folder enabled, and run options within the
/// workspace's rules. Errors are user-facing.
pub async fn queue_as(
    state: &AppState,
    user_id: i64,
    workspace_id: i64,
    preset: &Preset,
    prompt: &str,
    title: &str,
    source: Source<'_>,
) -> Result<Task, String> {
    let db = |e: codeport_store::StoreError| e.to_string();
    let user = state
        .store
        .user_by_id(user_id)
        .await
        .map_err(db)?
        .filter(|u| u.disabled_at.is_none())
        .ok_or("The person who set this up was removed or disabled.")?;
    let ws = state
        .store
        .workspace_by_id(workspace_id)
        .await
        .map_err(db)?
        .ok_or("The workspace was deleted.")?;
    if !user.is_admin {
        let role = state.store.member_role(ws.id, user.id).await.map_err(db)?;
        if role.is_none_or(|r| r < Role::Editor) {
            return Err(format!(
                "{} is no longer an editor of this workspace.",
                user.username
            ));
        }
    }
    let projects = state.store.workspace_projects(ws.id).await.map_err(db)?;
    let project = projects
        .iter()
        .find(|p| p.id == preset.project_id)
        .ok_or("The project is no longer part of this workspace.")?;
    let roots = state.store.list_roots().await.map_err(db)?;
    if !roots.iter().any(|r| r.id == project.root_id && r.enabled) {
        return Err("The project's folder is disabled.".into());
    }
    if prompt.trim().is_empty() {
        return Err("The prompt is empty.".into());
    }
    if prompt.chars().count() > crate::routes::live::MAX_PROMPT_CHARS {
        return Err("The prompt is too long.".into());
    }
    let options = crate::routes::live::RunOptions {
        model: preset.model.clone(),
        permission_mode: preset.permission_mode.clone(),
        max_budget_usd: preset.budget_usd,
    };
    let r = resolve_for(user.is_admin, &ws, &options).map_err(|e| e.message.into_owned())?;
    let (schedule_id, webhook_id, callback_url) = match source {
        Source::Schedule(id) => (Some(id), None, None),
        Source::Webhook { id, callback_url } => (None, Some(id), callback_url),
    };
    let task = state
        .store
        .create_task(&NewTask {
            workspace_id: ws.id,
            project_id: project.id,
            created_by: user.id,
            title,
            prompt,
            model: r.model.as_deref(),
            permission_mode: &r.permission_mode,
            budget_usd: r.max_budget_usd,
            use_worktree: preset.use_worktree,
            schedule_id,
            webhook_id,
            callback_url,
        })
        .await
        .map_err(db)?;
    let (action, target) = match source {
        Source::Schedule(id) => ("schedule.run", id),
        Source::Webhook { id, .. } => ("webhook.run", id),
    };
    state
        .audit(
            Some(user.id),
            None,
            action,
            Some(&target.to_string()),
            Some(json!({ "task_id": task.id, "workspace": ws.slug })),
        )
        .await;
    state.tasks.kick();
    Ok(task)
}

// ------------------------------------------------------------ scheduler

/// Run the scheduler forever.
pub fn spawn(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            if let Err(e) = tick(&state, now()).await {
                tracing::error!(error = %e, "scheduler");
            }
            tokio::time::sleep(TICK).await;
        }
    })
}

/// Queue every schedule due at `at`. Runs missed while the daemon was down
/// collapse into one; the next run is computed from `at`. Returns how many
/// tasks were queued.
pub async fn tick(state: &AppState, at: i64) -> Result<usize, codeport_store::StoreError> {
    let mut queued = 0;
    for s in state.store.due_schedules(at).await? {
        let (task_id, error) = match run_schedule(state, &s).await {
            Ok(t) => {
                queued += 1;
                (Some(t.id), None)
            }
            Err(e) => {
                tracing::info!(schedule = s.id, reason = e, "schedule did not queue a task");
                (None, Some(e))
            }
        };
        let next = CronSpec::parse(&s.cron, &s.timezone).and_then(|c| c.next_run(at));
        let (next, error) = match next {
            Ok(n) => (Some(n), error),
            Err(e) => (None, Some(format!("Disabled: {e}"))),
        };
        state
            .store
            .schedule_ran(s.id, at, task_id, error.as_deref(), next)
            .await?;
    }
    Ok(queued)
}

/// Queue one run now (also used by "Run now").
pub async fn run_schedule(state: &AppState, s: &Schedule) -> Result<Task, String> {
    if let Some(last) = s.last_task_id {
        if let Ok(Some(t)) = state.store.task(last).await {
            if matches!(t.status.as_str(), "queued" | "running") {
                return Err(format!(
                    "Skipped: the previous run (task #{}) has not finished.",
                    t.id
                ));
            }
        }
    }
    let preset = Preset {
        project_id: s.project_id,
        prompt: s.prompt.clone(),
        model: s.model.clone(),
        permission_mode: s.permission_mode.clone(),
        budget_usd: s.budget_usd,
        use_worktree: s.use_worktree,
    };
    queue_as(
        state,
        s.created_by,
        s.workspace_id,
        &preset,
        &s.prompt,
        &s.name,
        Source::Schedule(s.id),
    )
    .await
}

// ------------------------------------------------------------- webhooks

/// Prefix of webhook tokens, so leaked ones are easy to recognise.
pub const TOKEN_PREFIX: &str = "cpwh_";

/// A new random webhook token and its stored hash.
pub fn new_token() -> (String, Vec<u8>) {
    let token = format!(
        "{TOKEN_PREFIX}{}",
        codeport_auth::token::new_session_token()
    );
    let hash = token_hash(&token);
    (token, hash)
}

pub fn token_hash(token: &str) -> Vec<u8> {
    codeport_auth::token::hash_token(token)
}

/// The prompt for one webhook call: `{{input}}` in the template is replaced
/// by the input; otherwise the input is appended after a blank line; an empty
/// template uses the input alone.
pub fn webhook_prompt(template: &str, input: Option<&str>) -> String {
    let input = input.map(str::trim).filter(|s| !s.is_empty());
    let template = template.trim();
    match input {
        Some(i) if template.contains("{{input}}") => template.replace("{{input}}", i),
        Some(i) if template.is_empty() => i.to_owned(),
        Some(i) => format!("{template}\n\n{i}"),
        None => template.replace("{{input}}", "").trim().to_owned(),
    }
}

/// A task's outcome as webhook callers see it (status endpoint and callback).
pub fn task_report(t: &Task) -> Value {
    json!({
        "id": t.id,
        "status": t.status,
        "title": t.title,
        "result": t.result,
        "error": t.error,
        "cost_usd": t.cost_usd,
        "duration_ms": t.duration_ms,
        "session_id": t.session_id,
        "branch": t.branch,
        "created_at": t.created_at,
        "started_at": t.started_at,
        "finished_at": t.finished_at,
    })
}

/// A task reached a final status: POST its outcome to the caller's callback
/// URL, if it gave one. Up to three attempts; redirects are not followed.
pub async fn task_ended(state: AppState, task_id: i64) {
    let Ok(Some(task)) = state.store.task(task_id).await else {
        return;
    };
    let (Some(url), Some(hook)) = (task.callback_url.clone(), task.webhook_id) else {
        return;
    };
    let body = task_report(&task);
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("Codeport/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_default();
    for (attempt, wait) in [0u64, 5, 30].into_iter().enumerate() {
        tokio::time::sleep(Duration::from_secs(wait)).await;
        let res = client
            .post(&url)
            .header("X-Codeport-Webhook", hook.to_string())
            .header("X-Codeport-Task", task.id.to_string())
            .json(&body)
            .send()
            .await;
        match res {
            Ok(r) if r.status().is_success() => return,
            Ok(r) => tracing::warn!(
                task = task.id,
                attempt,
                status = r.status().as_u16(),
                "webhook callback refused"
            ),
            Err(e) => {
                tracing::warn!(task = task.id, attempt, error = %e, "webhook callback failed")
            }
        }
    }
}

/// Callback URLs: http(s), no credentials in the URL, bounded length.
pub fn valid_callback(url: &str) -> bool {
    url.len() <= 2048
        && reqwest::Url::parse(url).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.username().is_empty()
                && u.password().is_none()
                && u.host_str().is_some()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cron_parsing_and_runs() {
        let c = CronSpec::parse("0 9 * * 1-5", "UTC").unwrap();
        // Friday 2026-01-02 10:00 UTC -> Monday 2026-01-05 09:00 UTC.
        let fri = 1_767_348_000;
        assert_eq!(c.next_run(fri).unwrap(), 1_767_603_600);
        assert!(c.describe().contains("09:00"), "{}", c.describe());
        let every = CronSpec::parse("*/5 * * * *", "UTC").unwrap().describe();
        assert!(every.starts_with("Every 5 minutes"), "{every}");

        // Timezones shift the run.
        let berlin = CronSpec::parse("0 9 * * *", "Europe/Berlin").unwrap();
        assert_eq!(
            berlin.next_run(fri).unwrap() % 86_400,
            8 * 3600,
            "09:00 CET = 08:00 UTC"
        );

        assert!(CronSpec::parse("@daily", "UTC").is_ok());
        for bad in [
            "* * * * *",
            "*/2 * * * *",
            "0 9 * *",
            "0 0 9 * * *",
            "61 * * * *",
            "nonsense",
        ] {
            assert!(CronSpec::parse(bad, "UTC").is_err(), "{bad}");
        }
        assert!(CronSpec::parse("*/5 * * * *", "UTC").is_ok());
        assert!(CronSpec::parse("0 9 * * *", "Mars/Olympus").is_err());
    }

    #[test]
    fn webhook_prompts() {
        assert_eq!(
            webhook_prompt("Review PR {{input}} now", Some(" #42 ")),
            "Review PR #42 now"
        );
        assert_eq!(
            webhook_prompt("Summarize this:", Some("text")),
            "Summarize this:\n\ntext"
        );
        assert_eq!(webhook_prompt("", Some("do it")), "do it");
        assert_eq!(
            webhook_prompt("Run the nightly check", None),
            "Run the nightly check"
        );
        assert_eq!(webhook_prompt("Fix {{input}}", None), "Fix");
        assert_eq!(webhook_prompt("", None), "");
    }

    #[test]
    fn tokens_and_callbacks() {
        let (t, h) = new_token();
        assert!(t.starts_with(TOKEN_PREFIX) && t.len() > 40);
        assert_eq!(token_hash(&t), h);
        assert_ne!(new_token().0, t);
        assert!(valid_callback(
            "https://n8n.example.com/webhook-waiting/123"
        ));
        assert!(valid_callback("http://n8n:5678/webhook-waiting/123"));
        for bad in [
            "ftp://x/y",
            "https://user:pw@x/y",
            "not a url",
            "mailto:a@b.c",
        ] {
            assert!(!valid_callback(bad), "{bad}");
        }
    }
}
