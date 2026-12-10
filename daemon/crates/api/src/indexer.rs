//! TranscriptIndexer: keeps `sessions_index` in step with the transcripts in
//! `$CLAUDE_CONFIG_DIR/projects/*/<session-id>.jsonl`.
//!
//! It polls: each scan stats every transcript and re-parses only files whose
//! size or mtime changed, so an idle scan costs one `stat` per file. Polling
//! works the same on every host and bind mount (inotify events don't cross
//! every mount type) and picks up sessions started outside Codeport (host
//! CLI, desktop). Codeport's own session processes call [`Indexer::kick`]
//! for an immediate rescan.

use codeport_claude::transcript::Transcript;
use codeport_store::{FileStamp, IndexedSession, Store};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};
use tokio::sync::{Mutex, Notify};

/// Result of one scan.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScanStats {
    pub indexed: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub failed: usize,
}

#[derive(Debug)]
pub struct Indexer {
    projects_dir: PathBuf,
    store: Store,
    kick: Notify,
    /// One scan at a time.
    scanning: Mutex<()>,
}

/// A transcript file found on disk.
struct Found {
    path: PathBuf,
    session_id: String,
    stamp: FileStamp,
}

impl Indexer {
    /// Index the transcripts under `claude_dir/projects`.
    pub fn new(claude_dir: &Path, store: Store) -> Self {
        Self {
            projects_dir: claude_dir.join("projects"),
            store,
            kick: Notify::new(),
            scanning: Mutex::new(()),
        }
    }

    /// Ask the background loop to rescan now.
    pub fn kick(&self) {
        self.kick.notify_one();
    }

    /// Scan every `interval`, or sooner when kicked. Errors are logged.
    pub fn spawn(self: Arc<Self>, interval: Duration) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut first = true;
            loop {
                match self.scan().await {
                    Ok(s) if first || s.indexed + s.removed + s.failed > 0 => tracing::info!(
                        indexed = s.indexed,
                        removed = s.removed,
                        failed = s.failed,
                        unchanged = s.unchanged,
                        "transcript index updated"
                    ),
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %e, "transcript scan failed"),
                }
                first = false;
                tokio::select! {
                    () = tokio::time::sleep(interval) => {}
                    () = self.kick.notified() => {}
                }
            }
        })
    }

    /// Bring the index up to date with the files on disk.
    pub async fn scan(&self) -> Result<ScanStats, codeport_store::StoreError> {
        let _guard = self.scanning.lock().await;
        let known: HashMap<String, FileStamp> = self
            .store
            .indexed_file_stamps()
            .await?
            .into_iter()
            .map(|s| (s.jsonl_path.clone(), s))
            .collect();
        let dir = self.projects_dir.clone();
        let found = tokio::task::spawn_blocking(move || list_transcripts(&dir))
            .await
            .unwrap_or_default();

        let mut stats = ScanStats::default();
        let mut seen = std::collections::HashSet::new();
        for f in found {
            seen.insert(f.stamp.jsonl_path.clone());
            if known.get(&f.stamp.jsonl_path) == Some(&f.stamp) {
                stats.unchanged += 1;
                continue;
            }
            let path = f.path.clone();
            match tokio::task::spawn_blocking(move || Transcript::read(&path)).await {
                Ok(Ok(t)) => {
                    self.store.upsert_indexed_session(&to_indexed(f, t)).await?;
                    stats.indexed += 1;
                }
                Ok(Err(e)) => {
                    // Vanished between listing and reading, or unreadable.
                    tracing::debug!(path = %f.path.display(), error = %e, "cannot read transcript");
                    stats.failed += 1;
                }
                Err(e) => {
                    tracing::warn!(path = %f.path.display(), error = %e, "transcript parser panicked");
                    stats.failed += 1;
                }
            }
        }
        for path in known.keys().filter(|p| !seen.contains(*p)) {
            self.store.delete_indexed_path(path).await?;
            stats.removed += 1;
        }
        Ok(stats)
    }
}

fn to_indexed(f: Found, t: Transcript) -> IndexedSession {
    IndexedSession {
        session_id: f.session_id,
        jsonl_path: f.stamp.jsonl_path,
        cwd: t.cwd,
        title: t.title,
        first_prompt: t.first_prompt,
        last_prompt: t.last_prompt,
        model: t.model,
        git_branch: t.git_branch,
        cli_version: t.version,
        permission_mode: t.permission_mode,
        started_at: t.started_at,
        last_activity: t.last_activity,
        message_count: i64::try_from(t.message_count).unwrap_or(i64::MAX),
        cost_usd: t.cost_usd,
        input_tokens: t.usage.input_tokens,
        output_tokens: t.usage.output_tokens,
        cache_read_tokens: t.usage.cache_read_tokens,
        cache_write_tokens: t.usage.cache_write_tokens,
        file_size: f.stamp.file_size,
        file_mtime_ms: f.stamp.file_mtime_ms,
    }
}

/// `projects/<slug>/<session-id>.jsonl`, one level deep (session folders with
/// subagent transcripts are skipped). A missing directory yields nothing.
fn list_transcripts(projects: &Path) -> Vec<Found> {
    let mut out = Vec::new();
    let Ok(slugs) = std::fs::read_dir(projects) else {
        return out;
    };
    for slug in slugs.flatten() {
        if !slug.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(slug.path()) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            let Some(session_id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|_| path.extension().is_some_and(|e| e == "jsonl"))
                .filter(|s| is_session_id(s))
                .map(str::to_owned)
            else {
                continue;
            };
            let Ok(meta) = file.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
            let Some(jsonl_path) = path.to_str().map(str::to_owned) else {
                continue;
            };
            out.push(Found {
                path,
                session_id,
                stamp: FileStamp {
                    jsonl_path,
                    file_size: i64::try_from(meta.len()).unwrap_or(i64::MAX),
                    file_mtime_ms: mtime_ms,
                },
            });
        }
    }
    out
}

/// Session ids are UUIDs; anything else in the folder is not a session.
pub fn is_session_id(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const S1: &str = "11111111-1111-4111-8111-111111111111";
    const S2: &str = "22222222-2222-4222-8222-222222222222";

    fn line(session: &str, uuid: &str, cwd: &str, text: &str) -> String {
        serde_json::json!({
            "type": "user", "uuid": uuid, "parentUuid": null, "sessionId": session,
            "cwd": cwd, "timestamp": "2026-12-01T10:00:00Z",
            "message": {"role": "user", "content": text}
        })
        .to_string()
            + "\n"
    }

    #[test]
    fn session_ids() {
        assert!(is_session_id(S1));
        assert!(!is_session_id("agent-abc"));
        assert!(!is_session_id("11111111-1111-4111-8111-11111111111g"));
    }

    #[tokio::test]
    async fn scan_indexes_changes_and_removals() {
        let tmp = tempfile::tempdir().unwrap();
        let slug = tmp.path().join("projects/-srv-app");
        std::fs::create_dir_all(slug.join(S1).join("subagents")).unwrap();
        std::fs::write(
            slug.join(format!("{S1}.jsonl")),
            line(S1, "a", "/srv/app", "hello"),
        )
        .unwrap();
        std::fs::write(slug.join(S1).join("subagents/agent-x.jsonl"), "{}").unwrap();
        std::fs::write(slug.join("notes.txt"), "x").unwrap();
        std::fs::write(slug.join(format!("{S2}.jsonl")), "not json\n").unwrap();

        let store = Store::open_in_memory().await.unwrap();
        let ix = Indexer::new(tmp.path(), store.clone());
        let s = ix.scan().await.unwrap();
        assert_eq!((s.indexed, s.unchanged, s.removed), (2, 0, 0));
        let got = store.claude_session(S1).await.unwrap().unwrap();
        assert_eq!(got.cwd.as_deref(), Some("/srv/app"));
        assert_eq!(got.title.as_deref(), Some("hello"));
        assert_eq!(got.message_count, 1);
        assert_eq!(
            store
                .claude_session(S2)
                .await
                .unwrap()
                .unwrap()
                .message_count,
            0
        );

        assert_eq!(ix.scan().await.unwrap().unchanged, 2);

        // Append a prompt: only that file is re-read.
        let mut more = line(S1, "a", "/srv/app", "hello");
        more.push_str(&line(S1, "b", "/srv/app", "second").replace("null", "\"a\""));
        std::fs::write(slug.join(format!("{S1}.jsonl")), more).unwrap();
        let s = ix.scan().await.unwrap();
        assert_eq!((s.indexed, s.unchanged), (1, 1));
        assert_eq!(
            store
                .claude_session(S1)
                .await
                .unwrap()
                .unwrap()
                .message_count,
            2
        );

        std::fs::remove_file(slug.join(format!("{S2}.jsonl"))).unwrap();
        assert_eq!(ix.scan().await.unwrap().removed, 1);
        assert!(store.claude_session(S2).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn missing_directory_is_empty() {
        let store = Store::open_in_memory().await.unwrap();
        let ix = Indexer::new(Path::new("/nonexistent/codeport"), store);
        assert_eq!(ix.scan().await.unwrap(), ScanStats::default());
    }
}
