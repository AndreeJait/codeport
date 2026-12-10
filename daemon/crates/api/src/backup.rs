//! SQLite backups: consistent online copies of the database in
//! `<data dir>/backups`, made on a schedule and by `codeport-daemon backup`.
//!
//! A backup holds password hashes, session tokens and encrypted 2FA secrets.
//! Restoring needs the same `secret.key` (or `CODEPORT_SECRET_KEY`), which is
//! not part of the copy.

use codeport_store::{Store, now};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DIR: &str = "backups";
const PREFIX: &str = "codeport-";
const SUFFIX: &str = ".db";

/// `codeport-YYYYMMDD-HHMMSS.db` (UTC), so names sort by time.
pub fn file_name(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{PREFIX}{y:04}{m:02}{d:02}-{:02}{:02}{:02}{SUFFIX}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// Days since 1970-01-01 to a (year, month, day) date (proleptic Gregorian).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

fn is_backup(name: &str) -> bool {
    name.starts_with(PREFIX) && name.ends_with(SUFFIX)
}

/// Backup files in `dir`, oldest first.
pub fn list(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.file_name().to_str().is_some_and(is_backup))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Delete all but the newest `keep` backups; returns how many were removed.
pub fn prune(dir: &Path, keep: usize) -> usize {
    let all = list(dir);
    let extra = all.len().saturating_sub(keep);
    all.iter()
        .take(extra)
        .filter(|p| std::fs::remove_file(p).is_ok())
        .count()
}

/// Make a backup in `<data_dir>/backups` and prune old ones.
pub async fn create(store: &Store, data_dir: &Path, keep: usize) -> Result<PathBuf, String> {
    let dir = data_dir.join(DIR);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .await
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let path = dir.join(file_name(now()));
    // Written under a temporary name, so a crash never leaves a half backup
    // that looks complete.
    let part = path.with_extension("db.part");
    let _ = tokio::fs::remove_file(&part).await;
    store.backup_to(&part).await.map_err(|e| e.to_string())?;
    tokio::fs::rename(&part, &path)
        .await
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let d = dir.clone();
    let removed = tokio::task::spawn_blocking(move || prune(&d, keep.max(1)))
        .await
        .unwrap_or(0);
    tracing::info!(path = %path.display(), removed, "database backup written");
    Ok(path)
}

/// Seconds since the newest backup was written, if any.
fn newest_age(dir: &Path) -> Option<u64> {
    let newest = list(dir).pop()?;
    let modified = std::fs::metadata(newest).ok()?.modified().ok()?;
    modified.elapsed().ok().map(|d| d.as_secs())
}

/// Back up every `every_hours` (checked hourly, so restarts don't skip or
/// repeat backups). Does nothing when `every_hours` is 0.
pub fn spawn(
    store: Store,
    data_dir: PathBuf,
    every_hours: u64,
    keep: usize,
) -> Option<tokio::task::JoinHandle<()>> {
    if every_hours == 0 {
        tracing::info!("scheduled database backups are off (CODEPORT_BACKUP_INTERVAL_HOURS=0)");
        return None;
    }
    let every = every_hours * 3600;
    Some(tokio::spawn(async move {
        // Let startup (migrations, first index) settle first.
        tokio::time::sleep(Duration::from_secs(120)).await;
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tick.tick().await;
            let dir = data_dir.join(DIR);
            let due = tokio::task::spawn_blocking(move || newest_age(&dir))
                .await
                .ok()
                .flatten()
                .is_none_or(|age| age + 60 >= every);
            if due && let Err(e) = create(&store, &data_dir, keep).await {
                tracing::error!(error = %e, "database backup failed");
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_by_time() {
        assert_eq!(file_name(0), "codeport-19700101-000000.db");
        assert_eq!(file_name(951_782_400), "codeport-20000229-000000.db");
        assert_eq!(file_name(1_798_761_599), "codeport-20261231-235959.db");
        assert!(file_name(1_000) < file_name(100_000));
    }

    #[test]
    fn prune_keeps_newest() {
        let dir = tempfile::tempdir().unwrap();
        for t in [1, 2, 3, 4] {
            std::fs::write(dir.path().join(file_name(t * 86_400)), b"x").unwrap();
        }
        std::fs::write(dir.path().join("other.txt"), b"x").unwrap();
        assert_eq!(prune(dir.path(), 2), 2);
        let left: Vec<String> = list(dir.path())
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, [file_name(3 * 86_400), file_name(4 * 86_400)]);
        assert!(dir.path().join("other.txt").exists());
    }

    #[tokio::test]
    async fn backup_is_a_working_copy() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        store
            .audit(&codeport_store::NewAudit {
                action: "test.marker",
                ..Default::default()
            })
            .await
            .unwrap();
        let path = create(&store, dir.path(), 3).await.unwrap();
        store.close().await;

        // Open the backup as a database of its own.
        let restored = tempfile::tempdir().unwrap();
        std::fs::copy(&path, restored.path().join(codeport_store::DB_FILE)).unwrap();
        let copy = Store::open(restored.path()).await.unwrap();
        let found = copy
            .list_audit(&codeport_store::AuditQuery {
                before_id: None,
                user_id: None,
                action: Some("test.marker"),
                limit: 10,
            })
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
