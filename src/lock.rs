//! Single-instance lock: PID + boot ID (DESIGN.md §3.5, §4.2).
//!
//! The lock is a small JSON file in `log_dir`. It is *not* trusted on file
//! presence alone: a lock is stale when the recorded PID is no longer alive or
//! the recorded boot ID differs from the current boot. Stale-lock recovery is
//! therefore PID-liveness + boot-ID match, never "file exists".

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LockInfo {
    pub pid: u32,
    pub boot_id: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Acquire {
    /// This process now holds the lock.
    Acquired,
    /// Another live instance on this boot holds the lock; exit quietly.
    Held { pid: u32 },
    /// A stale lock (dead PID or different boot) was removed and this process
    /// now holds the lock.
    Recovered { stale_pid: u32, stale_boot: u64 },
}

/// Path of the lock file under `log_dir`.
pub fn lock_path(log_dir: &Path) -> PathBuf {
    log_dir.join("magictopgrade.lock")
}

/// Whether a process with `pid` is alive (best-effort, cross-platform).
pub fn pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        // Raw kernel32 bindings (see Cargo.toml note): OpenProcess with
        // PROCESS_QUERY_LIMITED_INFORMATION (0x1000), then GetExitCodeProcess.
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
            fn GetExitCodeProcess(handle: *mut core::ffi::c_void, code: *mut u32) -> i32;
            fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
        }
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        // SAFETY: OpenProcess with a valid access mask; the handle is checked
        // for null before use and closed on every path below.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(h, &mut code) != 0;
            CloseHandle(h);
            ok && code == STILL_ACTIVE
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

/// Try to acquire the lock. On `Acquired`/`Recovered` the lock file is written
/// with this PID + boot ID.
pub fn acquire(log_dir: &Path, boot_id: u64) -> std::io::Result<Acquire> {
    std::fs::create_dir_all(log_dir)?;
    let path = lock_path(log_dir);
    let me = LockInfo { pid: std::process::id(), boot_id };

    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(existing) = serde_json::from_str::<LockInfo>(&text) {
            let live_and_same_boot = existing.boot_id == boot_id && pid_alive(existing.pid);
            if live_and_same_boot {
                return Ok(Acquire::Held { pid: existing.pid });
            }
            // Stale: different boot (even if the PID number is reused) or dead PID.
            write_lock(&path, &me)?;
            return Ok(Acquire::Recovered { stale_pid: existing.pid, stale_boot: existing.boot_id });
        }
        // Unparseable lock file: treat as stale, overwrite.
        write_lock(&path, &me)?;
        return Ok(Acquire::Recovered { stale_pid: 0, stale_boot: 0 });
    }

    // create_new guards against a race with a second instance starting at the
    // same instant.
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut f) => {
            use std::io::Write;
            writeln!(f, "{}", serde_json::to_string(&me).unwrap())?;
            Ok(Acquire::Acquired)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // Someone won the race; re-read.
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let pid = serde_json::from_str::<LockInfo>(&text).map(|l| l.pid).unwrap_or(0);
            Ok(Acquire::Held { pid })
        }
        Err(e) => Err(e),
    }
}

/// Release the lock if this process owns it. Does not remove a lock owned by
/// another PID.
pub fn release(log_dir: &Path) {
    let path = lock_path(log_dir);
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(existing) = serde_json::from_str::<LockInfo>(&text) {
            if existing.pid == std::process::id() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

fn write_lock(path: &Path, info: &LockInfo) -> std::io::Result<()> {
    std::fs::write(path, serde_json::to_string(info).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_acquire_succeeds() {
        let d = crate::testutil::TempDir::new().unwrap();
        let boot = 123;
        assert_eq!(acquire(d.path(), boot).unwrap(), Acquire::Acquired);
        release(d.path());
    }

    #[test]
    fn second_acquire_same_boot_same_pid_is_held() {
        let d = crate::testutil::TempDir::new().unwrap();
        let boot = 123;
        acquire(d.path(), boot).unwrap();
        // Simulate a live holder: our own PID is alive.
        match acquire(d.path(), boot).unwrap() {
            Acquire::Held { pid } => assert_eq!(pid, std::process::id()),
            other => panic!("expected Held, got {other:?}"),
        }
        release(d.path());
    }

    #[test]
    fn stale_lock_different_boot_is_recovered() {
        let d = crate::testutil::TempDir::new().unwrap();
        let path = lock_path(d.path());
        std::fs::create_dir_all(d.path()).unwrap();
        std::fs::write(&path, serde_json::to_string(&LockInfo { pid: 999_999, boot_id: 1 }).unwrap())
            .unwrap();
        match acquire(d.path(), 2).unwrap() {
            Acquire::Recovered { stale_pid, stale_boot } => {
                assert_eq!(stale_pid, 999_999);
                assert_eq!(stale_boot, 1);
            }
            other => panic!("expected Recovered, got {other:?}"),
        }
        release(d.path());
    }

    #[test]
    fn stale_lock_dead_pid_same_boot_is_recovered() {
        let d = crate::testutil::TempDir::new().unwrap();
        let path = lock_path(d.path());
        std::fs::create_dir_all(d.path()).unwrap();
        // A PID that does not exist on this boot.
        std::fs::write(&path, serde_json::to_string(&LockInfo { pid: 4_000_000, boot_id: 42 }).unwrap())
            .unwrap();
        match acquire(d.path(), 42).unwrap() {
            Acquire::Recovered { stale_pid, .. } => assert_eq!(stale_pid, 4_000_000),
            other => panic!("expected Recovered, got {other:?}"),
        }
        release(d.path());
    }

    #[test]
    fn release_does_not_remove_foreign_lock() {
        let d = crate::testutil::TempDir::new().unwrap();
        let path = lock_path(d.path());
        std::fs::create_dir_all(d.path()).unwrap();
        let foreign = LockInfo { pid: 4_000_001, boot_id: 7 };
        std::fs::write(&path, serde_json::to_string(&foreign).unwrap()).unwrap();
        release(d.path());
        assert!(path.exists(), "must not delete a lock owned by another PID");
    }
}
