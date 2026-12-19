//! Test-only temp directory helper (replaces the `tempfile` crate, which pulls
//! windows-sys -> dlltool on the rust-mingw toolchain).
//!
//! Each `TempDir` is a uniquely named directory under the OS temp dir, removed
//! on drop. Tests must never touch the real user config or state.

#![cfg(test)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new() -> std::io::Result<TempDir> {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        let mut p = std::env::temp_dir();
        p.push(format!("magictopgrade-test-{pid}-{n}"));
        // Avoid collisions with a previous run that died.
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p)?;
        Ok(TempDir { path: p })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
