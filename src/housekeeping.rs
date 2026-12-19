//! Phase 4 — housekeeping (Windows MVP).
//!
//! Runs as the `housekeeping` phase child (`magictopgrade run-phase housekeeping`),
//! after `privileged`. No elevation is needed.
//!
//! - log retention: delete log/journal-archive files in `log_dir` older than
//!   `log_retention_days` (mtime based), then rotate current phase logs to a
//!   numbered file and cap the count in `log_dir` to `max_log_files`.
//! - topgrade cleanup: the generated topgrade config already carries
//!   `[misc] cleanup = cleanup.enabled && cleanup.topgrade_cleanup`; this phase
//!   captures topgrade's own cleanup line from the phase output logs into the
//!   journal as a `step_result` for `cleanup`.
//! - `remove_installers`: clear `%TEMP%\WinGet` (only that; never the package
//!   cache) and journal what was removed.
//! - `max_backups`: no backup system exists yet; a no-op that journals
//!   `backups: none (not implemented)`.
//!
//! The active `journal.ndjson` and the lock file are never deleted or rotated.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::config;
use crate::journal::{Entry, Event, Journal, Status};

/// Name of the active journal file (never deleted/rotated by housekeeping).
const ACTIVE_JOURNAL: &str = "journal.ndjson";

/// What housekeeping did, for the phase summary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub logs_deleted: usize,
    pub logs_rotated: usize,
    pub installers_removed: usize,
    /// Topgrade's cleanup line found in the phase output logs, if any.
    pub cleanup_line: Option<String>,
}

impl Outcome {
    pub fn summary(&self, disabled: bool, backups_note: &str) -> String {
        if disabled {
            return "housekeeping: skipped (cleanup disabled)".to_string();
        }
        format!(
            "housekeeping: logs_deleted={} logs_rotated={} installers_removed={} backups={} cleanup={}",
            self.logs_deleted,
            self.logs_rotated,
            self.installers_removed,
            backups_note,
            self.cleanup_line.as_deref().unwrap_or("not reported"),
        )
    }
}

pub const BACKUPS_NOTE: &str = "none (not implemented)";

/// Run the housekeeping phase, journaling results. Returns the phase exit code.
pub fn run(ctx: &crate::orchestrator::Ctx, journal: &Journal, run_id: &str, boot_id: u64) -> i32 {
    let phase = crate::phases::Phase::Housekeeping;
    let cleanup = &ctx.config.cleanup;

    if !cleanup.enabled {
        let note = "housekeeping: skipped (cleanup disabled)";
        let _ = journal.append(
            &Entry::new(run_id, boot_id, Event::Skipped).phase(phase).status(Status::Skipped).message(note),
        );
        let _ = journal.append(
            &Entry::new(run_id, boot_id, Event::PhaseEnd).phase(phase).status(Status::Complete).message(note),
        );
        return 0;
    }

    let now = SystemTime::now();
    let outcome = perform(&ctx.config, &ctx.log_dir, temp_dir().as_deref(), now);

    // Capture topgrade's cleanup line as a step_result.
    let cleanup_msg = match &outcome.cleanup_line {
        Some(line) => line.clone(),
        None => format!(
            "topgrade cleanup: no cleanup line in phase output logs ([misc] cleanup = {})",
            cleanup.topgrade_cleanup
        ),
    };
    let _ = journal.append(
        &Entry::new(run_id, boot_id, Event::StepResult)
            .phase(phase)
            .step("cleanup")
            .message(cleanup_msg),
    );

    if !cleanup.remove_installers {
        let _ = journal.append(
            &Entry::new(run_id, boot_id, Event::Skipped)
                .phase(phase)
                .status(Status::Skipped)
                .message("installers: skipped (remove_installers = false)"),
        );
    }
    let _ = journal.append(
        &Entry::new(run_id, boot_id, Event::Skipped)
            .phase(phase)
            .status(Status::Skipped)
            .message(format!("backups: {BACKUPS_NOTE}")),
    );

    let summary = outcome.summary(false, BACKUPS_NOTE);
    let _ = journal.append(
        &Entry::new(run_id, boot_id, Event::PhaseEnd)
            .phase(phase)
            .status(Status::Complete)
            .message(summary),
    );
    0
}

/// Do all the filesystem work. `temp_root` overrides `%TEMP%` in tests (`None`
/// uses the process temp dir).
pub fn perform(cfg: &config::Config, log_dir: &Path, temp_root: Option<&Path>, now: SystemTime) -> Outcome {
    let cleanup = &cfg.cleanup;
    let mut out = Outcome::default();

    // Topgrade's cleanup line is in the phase output logs; read it before rotation.
    out.cleanup_line = find_cleanup_line(log_dir);

    // 1. Retention: mtime older than log_retention_days.
    if cfg.log_retention_days > 0 {
        out.logs_deleted += retention_delete(log_dir, cfg.log_retention_days, now);
    }

    // 2. Installers: only %TEMP%\WinGet.
    if cleanup.remove_installers {
        if let Some(root) = temp_root {
            let (n, names) = remove_win_get_installers(root);
            out.installers_removed = n;
            if n > 0 {
                let _ = std::fs::write(
                    dir_marker(log_dir),
                    format!("installers_removed={n} {}\n", names.join(", ")),
                );
            }
        }
    }

    // 3. Rotate current phase logs to numbered files, then cap the count.
    out.logs_rotated += rotate_current_logs(log_dir);
    if cleanup.max_log_files > 0 {
        out.logs_deleted += cap_log_files(log_dir, cleanup.max_log_files as usize);
    }
    out
}

fn dir_marker(log_dir: &Path) -> PathBuf {
    log_dir.join("housekeeping-installers.txt")
}

/// The process temp dir (`TEMP`/`TMP` on Windows).
fn temp_dir() -> Option<PathBuf> {
    std::env::temp_dir().into()
}

/// Files housekeeping may delete or rotate: regular files in `log_dir` ending
/// in `.log` or `.ndjson`, except the active journal and the lock file.
fn log_candidates(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let name = match p.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        if name == ACTIVE_JOURNAL || name == "magictopgrade.lock" {
            continue;
        }
        if name.ends_with(".log") || name.ends_with(".ndjson") {
            out.push(p);
        }
    }
    out
}

fn mtime(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).ok().and_then(|m| m.modified().ok())
}

/// Delete candidate log files whose mtime is older than `retention_days`
/// before `now`. Returns how many were deleted.
pub fn retention_delete(dir: &Path, retention_days: u32, now: SystemTime) -> usize {
    if retention_days == 0 {
        // 0 = keep all logs.
        return 0;
    }
    let Some(cutoff) = now.checked_sub(std::time::Duration::from_secs(retention_days as u64 * 86_400)) else {
        return 0;
    };
    let mut n = 0;
    for p in log_candidates(dir) {
        if let Some(m) = mtime(&p) {
            if m < cutoff && fs::remove_file(&p).is_ok() {
                n += 1;
            }
        }
    }
    n
}

/// Split a rotated log name `"<group>.<n>.log"` into `(group, n)`.
/// `"per_user.out.log"` → group `"per_user.out"`, n = 0 (not numbered).
pub fn rotation_number(name: &str) -> (String, u32) {
    let stem = name.strip_suffix(".log").unwrap_or(name);
    if let Some((group, num)) = stem.rsplit_once('.') {
        if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(n) = num.parse::<u32>() {
                // `per_user.out.3` -> base `per_user.out`; a plain `foo.3` too.
                return (group.to_string(), n);
            }
        }
    }
    (stem.to_string(), 0)
}

/// Rotate every current (non-numbered) log file to the next numbered name in
/// its group (`per_user.out.log` -> `per_user.out.<max+1>.log`). Returns how
/// many were rotated. The active journal is untouched.
pub fn rotate_current_logs(dir: &Path) -> usize {
    let candidates = log_candidates(dir);
    let mut rotated = 0;
    // Compute the max number per group first.
    let mut groups: Vec<(String, u32)> = Vec::new();
    for p in &candidates {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
        let (g, n) = rotation_number(name);
        if n == 0 {
            continue;
        }
        match groups.iter_mut().find(|(gg, _)| *gg == g) {
            Some((_, m)) => *m = (*m).max(n),
            None => groups.push((g, n)),
        }
    }
    for p in &candidates {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
        let (g, n) = rotation_number(name);
        if n != 0 || !name.ends_with(".log") {
            continue;
        }
        let max = groups.iter().find(|(gg, _)| *gg == g).map(|(_, m)| *m).unwrap_or(0);
        let target = dir.join(format!("{g}.{}.log", max + 1));
        if fs::rename(p, &target).is_ok() {
            rotated += 1;
        }
    }
    rotated
}

/// Delete the oldest candidate log files until at most `max_files` remain.
/// Returns how many were deleted.
pub fn cap_log_files(dir: &Path, max_files: usize) -> usize {
    if max_files == 0 {
        return 0;
    }
    let mut files: Vec<(SystemTime, PathBuf)> = log_candidates(dir)
        .into_iter()
        .filter_map(|p| mtime(&p).map(|m| (m, p)))
        .collect();
    if files.len() <= max_files {
        return 0;
    }
    files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut n = 0;
    let to_delete = files.len() - max_files;
    for (_, p) in files.into_iter().take(to_delete) {
        if fs::remove_file(&p).is_ok() {
            n += 1;
        }
    }
    n
}

/// Clear the contents of `%TEMP%\WinGet` (files and subdirectories). Returns
/// (items removed, item names). Never touches anything else.
pub fn remove_win_get_installers(temp_root: &Path) -> (usize, Vec<String>) {
    let dir = temp_root.join("WinGet");
    let mut names = Vec::new();
    let mut count = 0;
    let Ok(rd) = fs::read_dir(&dir) else { return (0, names) };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let ok = if p.is_dir() { fs::remove_dir_all(&p).is_ok() } else { fs::remove_file(&p).is_ok() };
        if ok {
            count += 1;
            names.push(name);
        }
    }
    (count, names)
}

/// Find topgrade's cleanup line in the phase output/error logs in `log_dir`.
/// Looks for the summary line `Cleanup: ...` (topgrade prints "Cleanup is
/// disabled" when the cleanup step is off).
pub fn find_cleanup_line(dir: &Path) -> Option<String> {
    let Ok(rd) = fs::read_dir(dir) else { return None };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.ends_with(".log") && !n.contains(".1.") && !n.contains(".2.") && !n.contains(".3."))
                    .unwrap_or(false)
        })
        .collect();
    files.sort();
    let mut found = None;
    for p in files {
        let Ok(text) = fs::read_to_string(&p) else { continue };
        for line in text.lines() {
            let t = line.trim();
            let lower = t.to_ascii_lowercase();
            if lower.starts_with("cleanup:") || lower.starts_with("cleanup is disabled") {
                found = Some(t.to_string());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::time::Duration;

    fn touch(p: &Path, secs_ago: u64) {
        fs::write(p, b"x").unwrap();
        let t = SystemTime::now() - Duration::from_secs(secs_ago);
        // set mtime via std: write_at is not available; use filetime via File::set_modified (std 1.75+)
        let f = fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(t).unwrap();
    }

    fn mk() -> TempDir {
        TempDir::new().unwrap()
    }

    #[test]
    fn retention_deletes_old_files_only() {
        let td = mk();
        let d = td.path();
        let old = d.join("old.log");
        let fresh = d.join("fresh.log");
        let journal = d.join("journal.ndjson");
        touch(&old, 20 * 86_400);
        touch(&fresh, 60);
        touch(&journal, 20 * 86_400);
        let n = retention_delete(d, 14, SystemTime::now());
        assert_eq!(n, 1);
        assert!(!old.exists(), "old log should be deleted");
        assert!(fresh.exists(), "fresh log must stay");
        assert!(journal.exists(), "active journal must never be deleted");
    }

    #[test]
    fn retention_zero_days_keeps_everything() {
        let td = mk();
        let old = td.path().join("old.log");
        touch(&old, 400 * 86_400);
        assert_eq!(retention_delete(td.path(), 0, SystemTime::now()), 0);
        assert!(old.exists());
    }

    #[test]
    fn max_log_files_caps_the_count() {
        let td = mk();
        let d = td.path();
        for i in 0..8u64 {
            touch(&d.join(format!("f{i}.log")), (8 - i) * 60);
        }
        touch(&d.join("journal.ndjson"), 0);
        let deleted = cap_log_files(d, 4);
        // 9 log candidates (8 + journal is excluded) -> 8 files -> delete 4 oldest.
        assert_eq!(deleted, 4);
        let left: Vec<String> = fs::read_dir(d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left.iter().filter(|n| n.ends_with(".log")).count(), 4, "{left:?}");
        assert!(!d.join("f0.log").exists());
        assert!(!d.join("f3.log").exists());
        assert!(d.join("f4.log").exists());
        assert!(d.join("f7.log").exists());
    }

    #[test]
    fn rotation_numbers_current_logs_and_keeps_them() {
        let td = mk();
        let d = td.path();
        touch(&d.join("per_user.out.log"), 10);
        touch(&d.join("per_user.out.1.log"), 20);
        let r = rotate_current_logs(d);
        assert_eq!(r, 1);
        assert!(!d.join("per_user.out.log").exists());
        assert!(d.join("per_user.out.2.log").exists(), "rotated to max+1");
    }

    #[test]
    fn remove_installers_clears_winget_temp_only() {
        let td = mk();
        let temp = td.path();
        let wg = temp.join("WinGet");
        fs::create_dir_all(wg.join("sub")).unwrap();
        fs::write(wg.join("a.msi"), b"x").unwrap();
        fs::write(wg.join("sub").join("b.exe"), b"x").unwrap();
        let other = temp.join("OtherApp");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("keep.txt"), b"x").unwrap();

        let (n, mut names) = remove_win_get_installers(temp);
        names.sort();
        assert_eq!(n, 2, "{names:?}");
        assert_eq!(names, vec!["a.msi".to_string(), "sub".to_string()]);
        assert!(wg.exists(), "the WinGet dir itself stays");
        assert_eq!(fs::read_dir(&wg).unwrap().count(), 0);
        assert!(other.join("keep.txt").exists(), "other temp files untouched");

        // Missing dir is not an error.
        let (n2, _) = remove_win_get_installers(&td.path().join("nope"));
        assert_eq!(n2, 0);
    }

    #[test]
    fn cleanup_line_found_in_phase_log() {
        let td = mk();
        let d = td.path();
        fs::write(d.join("per_user.out.log"), "x\nCleanup: OK\nmore\n").unwrap();
        assert_eq!(find_cleanup_line(d).as_deref(), Some("Cleanup: OK"));
        // Disabled line is also captured.
        fs::write(d.join("per_user.out.log"), "cleanup is disabled\n").unwrap();
        assert_eq!(find_cleanup_line(d).as_deref(), Some("cleanup is disabled"));
        let td2 = mk();
        assert_eq!(find_cleanup_line(td2.path()), None);
    }

    #[test]
    fn outcome_summary_has_counts() {
        let o = Outcome { logs_deleted: 3, logs_rotated: 2, installers_removed: 1, cleanup_line: Some("Cleanup: OK".into()) };
        let s = o.summary(false, BACKUPS_NOTE);
        assert!(s.contains("logs_deleted=3"), "{s}");
        assert!(s.contains("logs_rotated=2"), "{s}");
        assert!(s.contains("installers_removed=1"), "{s}");
        assert!(s.contains("backups=none (not implemented)"), "{s}");
        assert!(s.contains("cleanup=Cleanup: OK"), "{s}");
        assert_eq!(o.summary(true, BACKUPS_NOTE), "housekeeping: skipped (cleanup disabled)");
    }
}
