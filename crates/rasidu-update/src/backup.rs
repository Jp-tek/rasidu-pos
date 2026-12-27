//! The database backup before an install, and the rotation of these backups.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rusqlite::{Connection, OpenFlags};

/// The name prefix of a backup before an update.
pub const BACKUP_PREFIX: &str = "rasidu-before-update-";
/// The number of backups before an update that stay in the folder.
pub const KEEP_BACKUPS: usize = 5;

/// `rasidu-before-update-<version>-<stamp>.db`. Example stamp: `20261227-101500`.
pub fn backup_file_name(version: &str, stamp: &str) -> String {
    format!("{BACKUP_PREFIX}{version}-{stamp}.db")
}

/// Copies the database `db` to the backups folder with the SQLite online backup API.
///
/// The copy is one consistent file: it includes the committed pages that are still in
/// the `-wal` file, so the `-wal` and `-shm` files are not necessary. The function
/// then checks the copy (`PRAGMA quick_check`) and moves the WAL pages into the main
/// database file (`wal_checkpoint(TRUNCATE)`). Then it keeps the newest 5 backups.
///
/// Call it when the app makes no other write (the app runs it on its database worker
/// thread, so no other database call runs at the same time).
pub fn backup_database(
    db: &Path,
    backups_dir: &Path,
    version: &str,
    stamp: &str,
) -> Result<PathBuf, String> {
    if !db.is_file() {
        return Err(format!("the database {} does not exist", db.display()));
    }
    std::fs::create_dir_all(backups_dir)
        .map_err(|e| format!("cannot make the backup folder: {e}"))?;
    let dest = backups_dir.join(backup_file_name(version, stamp));
    let src = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| format!("cannot open the database: {e}"))?;
    src.busy_timeout(std::time::Duration::from_secs(10))
        .map_err(|e| e.to_string())?;
    {
        let mut dst =
            Connection::open(&dest).map_err(|e| format!("cannot make the backup file: {e}"))?;
        let backup = rusqlite::backup::Backup::new(&src, &mut dst).map_err(|e| e.to_string())?;
        backup
            .run_to_completion(1024, std::time::Duration::from_millis(5), None)
            .map_err(|e| format!("the backup failed: {e}"))?;
    }
    // The copy must open and pass the check. Else the install does not start.
    let check: String = Connection::open_with_flags(&dest, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|c| c.query_row("PRAGMA quick_check", [], |r| r.get(0)))
        .map_err(|e| format!("cannot check the backup: {e}"))?;
    if check != "ok" {
        let _ = std::fs::remove_file(&dest);
        return Err(format!("the backup check failed: {check}"));
    }
    // Not an error when it cannot complete: the WAL file stays and SQLite reads it at the next start.
    let _ = src.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    drop(src);
    let _ = rotate_backups(backups_dir, KEEP_BACKUPS);
    Ok(dest)
}

/// The backups to delete: all but the `keep` newest. Each item is (file name, modified time).
/// Equal times sort by name.
pub fn old_backups(mut items: Vec<(String, SystemTime)>, keep: usize) -> Vec<String> {
    items.retain(|(n, _)| n.starts_with(BACKUP_PREFIX) && n.ends_with(".db"));
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    items.into_iter().skip(keep).map(|(n, _)| n).collect()
}

/// Deletes the old backups before an update in `dir`. Other files stay.
/// Returns the deleted paths.
pub fn rotate_backups(dir: &Path, keep: usize) -> std::io::Result<Vec<PathBuf>> {
    let mut items = Vec::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let modified = e
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        items.push((name, modified));
    }
    let mut removed = Vec::new();
    for name in old_backups(items, keep) {
        let path = dir.join(&name);
        if std::fs::remove_file(&path).is_ok() {
            removed.push(path);
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn rotation_keeps_the_newest_five() {
        let dir = tempfile::tempdir().expect("dir");
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        // Seven backups. The version in the name does not give the order; the time does.
        for i in 0..7u64 {
            let name = backup_file_name(&format!("0.{}.0", 9 - i), &format!("2026122{i}-100000"));
            let path = dir.path().join(&name);
            std::fs::write(&path, b"db").expect("w");
            let f = std::fs::File::options()
                .write(true)
                .open(&path)
                .expect("open");
            f.set_modified(base + Duration::from_secs(i * 60))
                .expect("mtime");
        }
        // Files that are not backups before an update stay.
        std::fs::write(dir.path().join("rasidu-20261201-090000.db"), b"manual").expect("w");
        std::fs::write(dir.path().join("rasidu-before-update-notes.txt"), b"x").expect("w");
        let removed = rotate_backups(dir.path(), KEEP_BACKUPS).expect("rotate");
        assert_eq!(removed.len(), 2);
        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .expect("dir")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        assert_eq!(left.len(), 7);
        // The two oldest (i = 0 and 1) are gone.
        assert!(!left.contains(&backup_file_name("0.9.0", "20261220-100000")));
        assert!(!left.contains(&backup_file_name("0.8.0", "20261221-100000")));
        assert!(left.contains(&backup_file_name("0.3.0", "20261226-100000")));
        assert!(left.contains(&"rasidu-20261201-090000.db".to_string()));
    }

    #[test]
    fn old_backups_sorts_by_time_then_name() {
        let t = SystemTime::UNIX_EPOCH;
        let items = vec![
            (backup_file_name("1.0.0", "a"), t),
            (backup_file_name("1.0.0", "b"), t),
            ("other.db".to_string(), t),
        ];
        assert_eq!(old_backups(items, 1), vec![backup_file_name("1.0.0", "a")]);
    }

    #[test]
    fn backup_copies_committed_wal_data() {
        let dir = tempfile::tempdir().expect("dir");
        let db = dir.path().join("rasidu.db");
        let live = Connection::open(&db).expect("open");
        live.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE sale(id INTEGER PRIMARY KEY, total INTEGER);
             INSERT INTO sale(total) VALUES (100), (250);",
        )
        .expect("setup");
        // The live connection stays open, so the rows are still in the -wal file.
        let backups = dir.path().join("backups");
        let path = backup_database(&db, &backups, "0.2.0", "20261227-101500").expect("backup");
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("rasidu-before-update-0.2.0-20261227-101500.db")
        );
        // The backup is a complete database without its own -wal file.
        let copy = Connection::open(&path).expect("copy");
        let sum: i64 = copy
            .query_row("SELECT SUM(total) FROM sale", [], |r| r.get(0))
            .expect("sum");
        assert_eq!(sum, 350);
        drop(copy);
        // The live database still works after the backup.
        live.execute("INSERT INTO sale(total) VALUES (5)", [])
            .expect("insert");
        assert!(backup_database(&dir.path().join("missing.db"), &backups, "0.2.0", "x").is_err());
    }
}
