//! Path jail: every filesystem path from a request is canonicalized (symlinks
//! resolved) and must sit inside an allowed folder (DESIGN §3.2).

use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("path must be absolute")]
    NotAbsolute,
    #[error("path does not exist or is not readable")]
    NotFound,
    #[error("path is not a directory")]
    NotADirectory,
    #[error("path is outside the allowed folder")]
    Outside,
    #[error("this folder cannot be shared: {0}")]
    Forbidden(&'static str),
    #[error("invalid path")]
    Invalid,
}

impl PathError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotAbsolute => "path_not_absolute",
            Self::NotFound => "path_not_found",
            Self::NotADirectory => "path_not_directory",
            Self::Outside => "path_outside_allowed",
            Self::Forbidden(_) => "path_forbidden",
            Self::Invalid => "path_invalid",
        }
    }
}

/// `child` is `base` or inside it (component-wise, both canonical).
pub fn is_within(base: &Path, child: &Path) -> bool {
    child.starts_with(base)
}

/// Canonicalize an absolute path to an existing directory.
pub fn canonical_dir(raw: &str) -> Result<PathBuf, PathError> {
    if raw.contains('\0') {
        return Err(PathError::Invalid);
    }
    let p = Path::new(raw);
    if !p.is_absolute() {
        return Err(PathError::NotAbsolute);
    }
    let c = std::fs::canonicalize(p).map_err(|_| PathError::NotFound)?;
    if !c.is_dir() {
        return Err(PathError::NotADirectory);
    }
    Ok(c)
}

/// Resolve `rel` (relative to `base`, which must be canonical) to an existing
/// path inside `base`. `..`, absolute paths and symlinks pointing outside are
/// rejected after resolution, not by string matching.
pub fn resolve_within(base: &Path, rel: &str) -> Result<PathBuf, PathError> {
    if rel.contains('\0') {
        return Err(PathError::Invalid);
    }
    let rel = Path::new(rel);
    if rel.is_absolute() || rel.components().any(|c| matches!(c, Component::Prefix(_))) {
        return Err(PathError::Outside);
    }
    let joined = base.join(rel);
    let c = std::fs::canonicalize(&joined).map_err(|_| PathError::NotFound)?;
    if is_within(base, &c) {
        Ok(c)
    } else {
        Err(PathError::Outside)
    }
}

/// Folders that hold secrets or the system: a root may not be one of them,
/// contain one, or sit inside one.
fn sensitive(config_paths: &[PathBuf]) -> Vec<(PathBuf, &'static str)> {
    let mut v: Vec<(PathBuf, &'static str)> = [
        "/etc",
        "/proc",
        "/sys",
        "/dev",
        "/boot",
        "/root",
        "/var/lib/codeport",
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
    ]
    .iter()
    .map(|p| (PathBuf::from(p), "system folder"))
    .collect();
    for p in config_paths {
        // Compare canonical forms when the folder exists.
        let c = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
        v.push((c, "holds Codeport or Claude credentials"));
    }
    v
}

/// Validate a new allowed root: an existing directory that does not overlap
/// system folders, the Codeport data dir or the Claude config dir. Note the
/// home folder itself is refused (it contains `~/.claude`); share a subfolder.
pub fn validate_root(raw: &str, protected: &[PathBuf]) -> Result<PathBuf, PathError> {
    let c = canonical_dir(raw)?;
    if c.parent().is_none() {
        return Err(PathError::Forbidden("filesystem root"));
    }
    for (s, why) in sensitive(protected) {
        if is_within(&s, &c) || is_within(&c, &s) {
            return Err(PathError::Forbidden(why));
        }
    }
    Ok(c)
}

/// The deepest root that contains `path` (both canonical).
pub fn containing_root<'a, T>(
    path: &Path,
    roots: &'a [T],
    root_path: impl Fn(&T) -> &str,
) -> Option<&'a T> {
    roots
        .iter()
        .filter(|r| is_within(Path::new(root_path(r)), path))
        .max_by_key(|r| root_path(r).len())
}

/// Child directories of `dir` (names only), sorted, at most `limit`.
pub fn list_dirs(dir: &Path, limit: usize) -> Result<Vec<String>, PathError> {
    let rd = std::fs::read_dir(dir).map_err(|_| PathError::NotFound)?;
    let mut out: Vec<String> = rd
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    out.sort_unstable();
    out.truncate(limit);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Tree {
        _dir: tempfile::TempDir,
        root: PathBuf,
        outside: PathBuf,
    }

    fn tree() -> Tree {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let root = base.join("root");
        let outside = base.join("outside");
        fs::create_dir_all(root.join("app/src")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(root.join("app/readme.md"), "x").unwrap();
        fs::write(outside.join("secret"), "s").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("app/escape")).unwrap();
            std::os::unix::fs::symlink(root.join("app/src"), root.join("app/inner")).unwrap();
        }
        Tree {
            _dir: dir,
            root,
            outside,
        }
    }

    #[test]
    fn resolves_inside_and_blocks_escapes() {
        let t = tree();
        let app = t.root.join("app");
        assert_eq!(resolve_within(&app, "src").unwrap(), app.join("src"));
        assert_eq!(resolve_within(&app, "").unwrap(), app);
        assert_eq!(
            resolve_within(&app, "src/../readme.md").unwrap(),
            app.join("readme.md")
        );
        assert_eq!(resolve_within(&app, "../outside"), Err(PathError::NotFound));
        assert_eq!(
            resolve_within(&app, "../../outside/secret"),
            Err(PathError::Outside)
        );
        assert_eq!(resolve_within(&app, "/etc/passwd"), Err(PathError::Outside));
        assert_eq!(resolve_within(&app, "a\0b"), Err(PathError::Invalid));
        assert_eq!(resolve_within(&app, "missing"), Err(PathError::NotFound));
        #[cfg(unix)]
        {
            assert_eq!(
                resolve_within(&app, "escape/secret"),
                Err(PathError::Outside)
            );
            assert_eq!(resolve_within(&app, "inner").unwrap(), app.join("src"));
        }
        // Prefix trick: /x/root-evil is not inside /x/root.
        let evil = t.root.with_file_name("root-evil");
        fs::create_dir_all(&evil).unwrap();
        assert!(!is_within(&t.root, &evil));
        let _ = &t.outside;
    }

    #[test]
    fn root_validation() {
        let t = tree();
        let root = t.root.to_str().unwrap();
        assert_eq!(validate_root(root, &[]).unwrap(), t.root);
        assert_eq!(
            validate_root("relative/path", &[]),
            Err(PathError::NotAbsolute)
        );
        assert_eq!(
            validate_root("/", &[]),
            Err(PathError::Forbidden("filesystem root"))
        );
        assert!(matches!(
            validate_root("/etc", &[]),
            Err(PathError::Forbidden(_))
        ));
        let file = t.root.join("app/readme.md");
        assert_eq!(
            validate_root(file.to_str().unwrap(), &[]),
            Err(PathError::NotADirectory)
        );
        // Overlapping a protected folder, either way round.
        let claude = t.root.join("app/.claude");
        fs::create_dir_all(&claude).unwrap();
        assert!(matches!(
            validate_root(root, std::slice::from_ref(&claude)),
            Err(PathError::Forbidden(_))
        ));
        assert!(matches!(
            validate_root(claude.to_str().unwrap(), std::slice::from_ref(&claude)),
            Err(PathError::Forbidden(_))
        ));
    }

    #[test]
    fn deepest_root_wins_and_dirs_listed() {
        let t = tree();
        let roots = vec![
            t.root.to_string_lossy().into_owned(),
            t.root.join("app").to_string_lossy().into_owned(),
        ];
        let found = containing_root(&t.root.join("app/src"), &roots, String::as_str).unwrap();
        assert!(found.ends_with("/app"));
        assert!(containing_root(&t.outside, &roots, String::as_str).is_none());
        let dirs = list_dirs(&t.root.join("app"), 100).unwrap();
        assert!(dirs.contains(&"src".to_owned()));
        assert!(!dirs.contains(&"readme.md".to_owned()));
    }
}
