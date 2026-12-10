//! Files and changes of a project: directory listing, file viewer and git
//! status/diff (read-only). Everything is scoped to a workspace the user can
//! see and to one of its projects; every path is resolved and checked against
//! the project folder (`paths::resolve_within`).

use crate::{
    error::{ApiError, ApiResult, PathParams, QueryParams},
    git::{self, GitError},
    paths::{self, PathError},
    routes::{
        folders::{authorize_path, blocking},
        workspaces::{Action, WsAccess, access},
    },
    session::Authed,
    state::AppState,
};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

/// Files larger than this are not sent whole.
const MAX_FILE: u64 = 1024 * 1024;
/// Directory listings stop here.
const MAX_ENTRIES: usize = 5000;

impl From<GitError> for ApiError {
    fn from(e: GitError) -> Self {
        match e {
            GitError::NotARepo => {
                ApiError::conflict("not_a_repo", "This folder is not a git repository.")
            }
            GitError::Timeout => ApiError::new(
                axum::http::StatusCode::GATEWAY_TIMEOUT,
                "git_timeout",
                "git took too long.",
            ),
            GitError::Failed(m) => ApiError::internal(m),
        }
    }
}

/// The folder a request works in.
pub struct Workdir {
    pub access: WsAccess,
    /// Canonical folder: the project, or a task's worktree inside it.
    pub dir: PathBuf,
}

#[derive(Deserialize)]
pub struct DirParams {
    /// A task whose worktree to use instead of the project folder.
    task: Option<i64>,
}

/// Resolve the project (and optionally a task's worktree) for `action`.
pub async fn workdir(
    state: &AppState,
    a: &Authed,
    slug: &str,
    project_id: i64,
    task: Option<i64>,
    action: Action,
) -> ApiResult<Workdir> {
    let w = access(state, a, slug).await?;
    w.require(action)?;
    let project = state
        .store
        .workspace_projects(w.ws.id)
        .await?
        .into_iter()
        .find(|p| p.id == project_id)
        .ok_or_else(ApiError::not_found)?;
    // Root enabled and folder still there (admins see every project too).
    let allowed = authorize_path(state, &a.user, &project.path).await?;
    if allowed.as_ref().map(|p| p.id) != Some(project.id) {
        return Err(ApiError::conflict(
            "project_unavailable",
            "The project folder is missing or disabled.",
        ));
    }
    let base = PathBuf::from(&project.path);
    let dir = match task {
        None => base,
        Some(id) => {
            let t = state
                .store
                .task(id)
                .await?
                .filter(|t| t.workspace_id == w.ws.id && t.project_id == project.id)
                .ok_or_else(ApiError::not_found)?;
            let wt = t.worktree.ok_or_else(|| {
                ApiError::conflict("no_worktree", "This task runs in the project folder.")
            })?;
            let wt = blocking(move || std::fs::canonicalize(wt))
                .await?
                .map_err(|_| {
                    ApiError::conflict("worktree_missing", "The task's worktree was removed.")
                })?;
            if !paths::is_within(&base, &wt) {
                return Err(ApiError::not_found());
            }
            wt
        }
    };
    Ok(Workdir { access: w, dir })
}

/// A relative path from the client: no absolute paths, no `..`, no NUL.
/// Used where the file may not exist (deleted files in a diff).
fn clean_relative(raw: &str) -> ApiResult<String> {
    let p = Path::new(raw);
    let ok = !raw.is_empty()
        && !raw.contains('\0')
        && p.components().all(|c| matches!(c, Component::Normal(_)));
    if ok {
        Ok(raw.to_owned())
    } else {
        Err(PathError::Invalid.into())
    }
}

/// Files that commonly hold secrets: only editors and owners may open them.
pub fn is_sensitive(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    if name == ".env"
        || (name.starts_with(".env.")
            && !matches!(
                name.as_str(),
                ".env.example" | ".env.sample" | ".env.template" | ".env.dist"
            ))
    {
        return true;
    }
    if [
        ".netrc",
        ".npmrc",
        ".pypirc",
        ".pgpass",
        "credentials",
        "credentials.json",
    ]
    .contains(&name.as_str())
    {
        return true;
    }
    if name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || name.starts_with("id_dsa")
    {
        return !name.ends_with(".pub");
    }
    [".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".kdbx"]
        .iter()
        .any(|ext| name.ends_with(ext))
}

fn require_sensitive(w: &WsAccess, path: &str) -> ApiResult<()> {
    if is_sensitive(path) && w.require(Action::Operate).is_err() {
        return Err(ApiError::forbidden(
            "sensitive_file",
            "This file may contain secrets. Ask an editor to open it.",
        ));
    }
    Ok(())
}

fn rel_of(base: &Path, p: &Path) -> String {
    p.strip_prefix(base)
        .map(|r| r.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn mtime(m: &std::fs::Metadata) -> Option<i64> {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok())
}

#[derive(Deserialize)]
pub struct TreeParams {
    #[serde(default)]
    path: String,
    task: Option<i64>,
}

#[derive(Serialize)]
pub struct TreeEntry {
    name: String,
    /// dir | file | symlink | other
    kind: &'static str,
    size: Option<u64>,
    modified: Option<i64>,
}

#[derive(Serialize)]
pub struct Tree {
    /// Relative to the project ("" is the project folder).
    path: String,
    entries: Vec<TreeEntry>,
    truncated: bool,
}

fn list_dir(base: &Path, rel: &str) -> ApiResult<Tree> {
    let dir = if rel.is_empty() {
        base.to_path_buf()
    } else {
        paths::resolve_within(base, rel)?
    };
    if !dir.is_dir() {
        return Err(PathError::NotADirectory.into());
    }
    let mut entries = Vec::new();
    let mut truncated = false;
    for e in std::fs::read_dir(&dir).map_err(|_| ApiError::not_found())? {
        let Ok(e) = e else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        if entries.len() >= MAX_ENTRIES {
            truncated = true;
            break;
        }
        let Ok(m) = e.metadata() else { continue };
        let ft = m.file_type();
        let kind = if ft.is_symlink() {
            "symlink"
        } else if ft.is_dir() {
            "dir"
        } else if ft.is_file() {
            "file"
        } else {
            "other"
        };
        entries.push(TreeEntry {
            name,
            kind,
            size: ft.is_file().then_some(m.len()),
            modified: mtime(&m),
        });
    }
    entries.sort_by(|a, b| {
        (a.kind != "dir")
            .cmp(&(b.kind != "dir"))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(Tree {
        path: rel_of(base, &dir),
        entries,
        truncated,
    })
}

/// `GET /api/workspaces/{slug}/projects/{pid}/tree?path=&task=`: one folder level.
pub async fn tree(
    State(state): State<AppState>,
    a: Authed,
    PathParams((slug, pid)): PathParams<(String, i64)>,
    QueryParams(q): QueryParams<TreeParams>,
) -> ApiResult<Json<Tree>> {
    let w = workdir(&state, &a, &slug, pid, q.task, Action::View).await?;
    let base = w.dir;
    let rel = q.path.trim_matches('/').to_owned();
    Ok(Json(blocking(move || list_dir(&base, &rel)).await??))
}

#[derive(Serialize)]
pub struct FileView {
    path: String,
    size: u64,
    modified: Option<i64>,
    /// Not UTF-8 text: no content is sent.
    binary: bool,
    /// Only the first `MAX_FILE` bytes are in `content`.
    truncated: bool,
    content: Option<String>,
}

fn read_file(base: &Path, rel: &str) -> ApiResult<FileView> {
    let p = paths::resolve_within(base, rel)?;
    let m = std::fs::metadata(&p).map_err(|_| ApiError::not_found())?;
    if !m.is_file() {
        return Err(ApiError::bad_request("not_a_file", "This is not a file."));
    }
    let mut buf = Vec::new();
    std::fs::File::open(&p)
        .and_then(|f| f.take(MAX_FILE).read_to_end(&mut buf))
        .map_err(|_| ApiError::not_found())?;
    let truncated = m.len() > MAX_FILE;
    let has_nul = buf[..buf.len().min(8192)].contains(&0);
    let mut text = match String::from_utf8(buf) {
        Ok(s) => Some(s),
        // A cut in the middle of a multi-byte character is still text.
        Err(e) if truncated && e.utf8_error().error_len().is_none() => {
            let valid = e.utf8_error().valid_up_to();
            let mut b = e.into_bytes();
            b.truncate(valid);
            String::from_utf8(b).ok()
        }
        Err(_) => None,
    };
    if has_nul {
        text = None;
    }
    Ok(FileView {
        path: rel_of(base, &p),
        size: m.len(),
        modified: mtime(&m),
        binary: text.is_none(),
        truncated,
        content: text,
    })
}

#[derive(Deserialize)]
pub struct FileParams {
    path: String,
    task: Option<i64>,
}

/// `GET /api/workspaces/{slug}/projects/{pid}/file?path=&task=`: a text file.
pub async fn file(
    State(state): State<AppState>,
    a: Authed,
    PathParams((slug, pid)): PathParams<(String, i64)>,
    QueryParams(q): QueryParams<FileParams>,
) -> ApiResult<Json<FileView>> {
    let w = workdir(&state, &a, &slug, pid, q.task, Action::View).await?;
    let rel = clean_relative(q.path.trim_matches('/'))?;
    let base = w.dir.clone();
    let rel2 = rel.clone();
    let view = blocking(move || read_file(&base, &rel2)).await??;
    // Check the resolved name too (a symlink can point at a secrets file).
    require_sensitive(&w.access, &rel)?;
    require_sensitive(&w.access, &view.path)?;
    Ok(Json(view))
}

/// `GET /api/workspaces/{slug}/projects/{pid}/git/status?task=`
pub async fn git_status(
    State(state): State<AppState>,
    a: Authed,
    PathParams((slug, pid)): PathParams<(String, i64)>,
    QueryParams(q): QueryParams<DirParams>,
) -> ApiResult<Json<git::Status>> {
    let w = workdir(&state, &a, &slug, pid, q.task, Action::View).await?;
    Ok(Json(git::status(&w.dir).await?))
}

#[derive(Deserialize)]
pub struct DiffParams {
    path: String,
    task: Option<i64>,
}

/// `GET /api/workspaces/{slug}/projects/{pid}/git/diff?path=&task=`: one file
/// against `HEAD`.
pub async fn git_diff(
    State(state): State<AppState>,
    a: Authed,
    PathParams((slug, pid)): PathParams<(String, i64)>,
    QueryParams(q): QueryParams<DiffParams>,
) -> ApiResult<Json<git::Diff>> {
    let w = workdir(&state, &a, &slug, pid, q.task, Action::View).await?;
    let rel = clean_relative(q.path.trim_matches('/'))?;
    require_sensitive(&w.access, &rel)?;
    let st = git::status(&w.dir).await?;
    let entry = st
        .files
        .iter()
        .find(|f| f.path == rel)
        .ok_or_else(ApiError::not_found)?;
    // An existing file must resolve inside the folder (no symlink escapes).
    if entry.status != "deleted" {
        let base = w.dir.clone();
        let r = rel.clone();
        blocking(move || paths::resolve_within(&base, &r)).await??;
    }
    Ok(Json(
        git::diff(&w.dir, &rel, entry.status == "untracked").await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_names() {
        for p in [
            ".env",
            "app/.env.local",
            "certs/server.KEY",
            "id_rsa",
            "x/id_ed25519",
            ".npmrc",
            "a/b/cert.pem",
        ] {
            assert!(is_sensitive(p), "{p}");
        }
        for p in [
            ".env.example",
            "id_rsa.pub",
            "src/env.rs",
            "README.md",
            "keys.ts",
        ] {
            assert!(!is_sensitive(p), "{p}");
        }
    }

    #[test]
    fn relative_paths() {
        assert!(clean_relative("src/main.rs").is_ok());
        for p in ["", "../x", "a/../../b", "/etc/passwd", "a\0b", "./a"] {
            assert!(clean_relative(p).is_err(), "{p:?}");
        }
    }
}
