//! Read-only git queries for the Changes view: `git status` and per-file
//! diffs against `HEAD`, run with the `git` CLI (in the daemon image).
//!
//! Hardening: no optional locks (status never writes the index), no external
//! diff drivers or textconv, no fsmonitor hook, no terminal prompts, and a
//! time limit. The ownership check (`safe.directory`) is left on: the daemon
//! runs as the host user that owns the projects.

use serde::Serialize;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::process::Command;

/// Git's empty tree: the diff base of a repository without commits.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const TIMEOUT: Duration = Duration::from_secs(20);
/// Larger patches are not sent to the browser.
pub const MAX_PATCH: usize = 2 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("not a git repository")]
    NotARepo,
    #[error("git timed out")]
    Timeout,
    #[error("git failed: {0}")]
    Failed(String),
}

pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
}

/// Run `git -C dir <args>` with the hardening above.
pub async fn run(dir: &Path, args: &[&str]) -> Result<Output, GitError> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=false"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(TIMEOUT, cmd.output())
        .await
        .map_err(|_| GitError::Timeout)?
        .map_err(|e| GitError::Failed(e.to_string()))?;
    let code = out.status.code().unwrap_or(-1);
    if code == 128 {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("not a git repository") {
            return Err(GitError::NotARepo);
        }
        return Err(GitError::Failed(
            err.lines().next().unwrap_or("").to_owned(),
        ));
    }
    Ok(Output {
        code,
        stdout: out.stdout,
    })
}

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Status {
    /// Commit `HEAD` points to; `None` before the first commit.
    pub head: Option<String>,
    /// Branch name; `None` when detached.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: i64,
    pub behind: i64,
    pub files: Vec<FileStatus>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct FileStatus {
    pub path: String,
    /// Old path of a rename or copy.
    pub orig_path: Option<String>,
    /// modified | added | deleted | renamed | copied | untracked | conflicted | type_changed
    pub status: &'static str,
    /// Something is staged for this file.
    pub staged: bool,
    /// Lines added / removed against `HEAD` (`None` for binary or untracked files).
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
}

fn kind(xy: &str) -> &'static str {
    let mut c = xy.chars();
    let (x, y) = (c.next().unwrap_or('.'), c.next().unwrap_or('.'));
    // The working tree state wins, then the staged one.
    for s in [y, x] {
        match s {
            'D' => return "deleted",
            'A' => return "added",
            'R' => return "renamed",
            'C' => return "copied",
            'T' => return "type_changed",
            'M' => return "modified",
            _ => {}
        }
    }
    "modified"
}

/// Parse `git status --porcelain=v2 --branch -z`.
pub fn parse_status(raw: &[u8]) -> Status {
    let text = String::from_utf8_lossy(raw);
    let mut fields = text.split('\0').filter(|f| !f.is_empty());
    let mut st = Status::default();
    while let Some(f) = fields.next() {
        if let Some(h) = f.strip_prefix("# ") {
            let (key, val) = h.split_once(' ').unwrap_or((h, ""));
            match key {
                "branch.oid" if val != "(initial)" => st.head = Some(val.to_owned()),
                "branch.head" if val != "(detached)" => st.branch = Some(val.to_owned()),
                "branch.upstream" => st.upstream = Some(val.to_owned()),
                "branch.ab" => {
                    for part in val.split(' ') {
                        if let Some(n) = part.strip_prefix('+') {
                            st.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = part.strip_prefix('-') {
                            st.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let file =
            |path: &str, orig: Option<String>, status: &'static str, staged: bool| FileStatus {
                path: path.to_owned(),
                orig_path: orig,
                status,
                staged,
                additions: None,
                deletions: None,
            };
        match f.as_bytes().first() {
            Some(b'1') => {
                // 1 XY sub mH mI mW hH hI path
                let p: Vec<&str> = f.splitn(9, ' ').collect();
                if p.len() == 9 {
                    st.files
                        .push(file(p[8], None, kind(p[1]), !p[1].starts_with('.')));
                }
            }
            Some(b'2') => {
                // 2 XY sub mH mI mW hH hI Xscore path, then origPath as its own field
                let p: Vec<&str> = f.splitn(10, ' ').collect();
                let orig = fields.next().map(str::to_owned);
                if p.len() == 10 {
                    st.files
                        .push(file(p[9], orig, kind(p[1]), !p[1].starts_with('.')));
                }
            }
            Some(b'u') => {
                // u XY sub m1 m2 m3 mW h1 h2 h3 path
                let p: Vec<&str> = f.splitn(11, ' ').collect();
                if p.len() == 11 {
                    st.files.push(file(p[10], None, "conflicted", false));
                }
            }
            Some(b'?') => st.files.push(file(&f[2..], None, "untracked", false)),
            _ => {}
        }
    }
    st
}

/// Parse `git diff --numstat -z` into (path, additions, deletions); binary
/// files have `None`.
pub fn parse_numstat(raw: &[u8]) -> Vec<(String, Option<i64>, Option<i64>)> {
    let text = String::from_utf8_lossy(raw);
    let mut out = Vec::new();
    let mut fields = text.split('\0');
    while let Some(f) = fields.next() {
        let mut p = f.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (p.next(), p.next(), p.next()) else {
            continue;
        };
        let path = if path.is_empty() {
            // Rename: the old and the new path follow as their own fields.
            let _old = fields.next();
            fields.next().unwrap_or("").to_owned()
        } else {
            path.to_owned()
        };
        out.push((path, a.parse().ok(), d.parse().ok()));
    }
    out
}

/// The diff base: `HEAD`, or the empty tree before the first commit.
fn base(st: &Status) -> &str {
    if st.head.is_some() {
        "HEAD"
    } else {
        EMPTY_TREE
    }
}

pub async fn status(dir: &Path) -> Result<Status, GitError> {
    let out = run(
        dir,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ],
    )
    .await?;
    if out.code != 0 {
        return Err(GitError::Failed(format!(
            "git status exited with {}",
            out.code
        )));
    }
    let mut st = parse_status(&out.stdout);
    let b = base(&st).to_owned();
    let num = run(
        dir,
        &[
            "diff",
            "--numstat",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            &b,
        ],
    )
    .await?;
    for (path, a, d) in parse_numstat(&num.stdout) {
        if let Some(f) = st.files.iter_mut().find(|f| f.path == path) {
            f.additions = a;
            f.deletions = d;
        }
    }
    Ok(st)
}

#[derive(Debug, Serialize)]
pub struct Diff {
    pub path: String,
    /// Unified diff (`git diff` output); empty when there is no change.
    pub patch: String,
    pub binary: bool,
    pub too_large: bool,
}

/// Diff of one file against `HEAD` (staged and unstaged together); untracked
/// files are diffed against nothing. `path` must already be validated.
pub async fn diff(dir: &Path, path: &str, untracked: bool) -> Result<Diff, GitError> {
    let out = if untracked {
        run(
            dir,
            &[
                "diff",
                "--no-index",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--",
                "/dev/null",
                path,
            ],
        )
        .await?
    } else {
        let st = status_head(dir).await?;
        let literal = format!(":(literal){path}");
        run(
            dir,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                st.as_deref().unwrap_or(EMPTY_TREE),
                "--",
                &literal,
            ],
        )
        .await?
    };
    // `--no-index` exits 1 when files differ.
    if out.code > 1 {
        return Err(GitError::Failed(format!(
            "git diff exited with {}",
            out.code
        )));
    }
    let too_large = out.stdout.len() > MAX_PATCH;
    let patch = if too_large {
        String::new()
    } else {
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let binary = patch
        .lines()
        .any(|l| l.starts_with("Binary files ") && l.ends_with(" differ"));
    Ok(Diff {
        path: path.to_owned(),
        patch,
        binary,
        too_large,
    })
}

/// `HEAD`'s commit, or `None` before the first commit (`Some("HEAD")` is enough
/// for `git diff`).
async fn status_head(dir: &Path) -> Result<Option<String>, GitError> {
    let out = run(dir, &["rev-parse", "--verify", "--quiet", "HEAD"]).await?;
    Ok((out.code == 0).then(|| "HEAD".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_porcelain_v2() {
        let raw = b"# branch.oid 1234abcd\0# branch.head main\0# branch.upstream origin/main\0\
# branch.ab +2 -1\0\
1 .M N... 100644 100644 100644 aaaa bbbb src/lib.rs\0\
1 A. N... 000000 100644 100644 0000 cccc new file.txt\0\
2 R. N... 100644 100644 100644 dddd dddd R100 b.txt\0a.txt\0\
u UU N... 100644 100644 100644 100644 e f g conflict.rs\0\
? notes/todo.md\0";
        let st = parse_status(raw);
        assert_eq!(st.head.as_deref(), Some("1234abcd"));
        assert_eq!(st.branch.as_deref(), Some("main"));
        assert_eq!(st.upstream.as_deref(), Some("origin/main"));
        assert_eq!((st.ahead, st.behind), (2, 1));
        let got: Vec<_> = st
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.orig_path.as_deref(), f.status, f.staged))
            .collect();
        assert_eq!(
            got,
            vec![
                ("src/lib.rs", None, "modified", false),
                ("new file.txt", None, "added", true),
                ("b.txt", Some("a.txt"), "renamed", true),
                ("conflict.rs", None, "conflicted", false),
                ("notes/todo.md", None, "untracked", false),
            ]
        );
    }

    #[test]
    fn status_initial_and_detached() {
        let st = parse_status(b"# branch.oid (initial)\0# branch.head (detached)\0");
        assert_eq!((st.head, st.branch), (None, None));
    }

    #[test]
    fn numstat_with_binary_and_rename() {
        let raw = b"3\t1\tsrc/a.rs\0-\t-\timg.png\0" as &[u8];
        let mut v = raw.to_vec();
        v.extend_from_slice(b"0\t0\t\0old.txt\0new.txt\0");
        assert_eq!(
            parse_numstat(&v),
            vec![
                ("src/a.rs".into(), Some(3), Some(1)),
                ("img.png".into(), None, None),
                ("new.txt".into(), Some(0), Some(0)),
            ]
        );
    }
}
