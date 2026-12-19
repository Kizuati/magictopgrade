//! Orchestrator client for the `magictopgrade-helper` named pipe.
//!
//! The privileged phase connects to the pipe, sends a single `run-phase
//! privileged` request with a run ID, relays progress lines into the journal,
//! and reads the result. If the helper is unreachable, the caller journals
//! `privileged: skipped (helper not installed)` and continues. There is no
//! runas fallback.

use std::io::{BufRead, BufReader, Write};

use crate::pipe::{encode_request, parse_response_line, Request, Response, DEFAULT_PIPE};

#[cfg(windows)]
use std::os::windows::io::FromRawHandle;
#[cfg(windows)]
use std::fs::File;

/// Result of trying to run the privileged phase through the helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperOutcome {
    /// The helper ran the phase and returned a result.
    Result { exit_code: i32, duration_ms: u64, timed_out: bool, message: Option<String> },
    /// The helper could not be reached (pipe missing, service not installed).
    Unreachable(String),
}

/// A progress line received from the helper while it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub event: String,
    pub message: String,
}

/// Connect to the helper pipe and run a helper phase (`privileged` or
/// `system`).
///
/// `on_progress` is called for each `Progress` line the helper streams before
/// the final `Result`/`Error`.
pub fn run_phase<F: FnMut(Progress)>(
    pipe_name: &str,
    phase: &str,
    run_id: &str,
    mut on_progress: F,
) -> HelperOutcome {
    match connect(pipe_name) {
        Ok(mut conn) => {
            let req = Request::RunPhase { phase: phase.to_string(), run_id: run_id.to_string() };
            if let Err(e) = conn.write_line(&encode_request(&req)) {
                return HelperOutcome::Unreachable(format!("helper write failed: {e}"));
            }
            loop {
                match conn.read_line() {
                    Ok(line) => match parse_response_line(&line) {
                        Some(Response::Progress { event, message }) => {
                            on_progress(Progress { event, message });
                        }
                        Some(Response::Result { exit_code, duration_ms, timed_out, message }) => {
                            return HelperOutcome::Result { exit_code, duration_ms, timed_out, message };
                        }
                        Some(Response::Error { code, message }) => {
                            return HelperOutcome::Result {
                                exit_code: 1,
                                duration_ms: 0,
                                timed_out: false,
                                message: Some(format!("helper error {code}: {message}")),
                            };
                        }
                        Some(_) | None => {
                            return HelperOutcome::Result {
                                exit_code: 1,
                                duration_ms: 0,
                                timed_out: false,
                                message: Some("helper sent an unexpected response".to_string()),
                            };
                        }
                    },
                    Err(_) => {
                        return HelperOutcome::Unreachable("helper closed the pipe".to_string());
                    }
                }
            }
        }
        Err(e) => HelperOutcome::Unreachable(e),
    }
}

/// Ping the helper; returns its version if reachable.
#[allow(dead_code)]
pub fn ping(pipe_name: &str) -> Option<String> {
    let mut conn = connect(pipe_name).ok()?;
    conn.write_line(&encode_request(&Request::Ping)).ok()?;
    let line = conn.read_line().ok()?;
    match parse_response_line(&line) {
        Some(Response::Pong { version }) => Some(version),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Transport: a named-pipe client file
// ---------------------------------------------------------------------------

struct Conn {
    #[cfg(windows)]
    file: File,
    #[cfg(not(windows))]
    _unused: (),
}

impl Conn {
    fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        let mut data = line.as_bytes().to_vec();
        data.push(b'\n');
        #[cfg(windows)]
        {
            self.file.write_all(&data)?;
            self.file.flush()
        }
        #[cfg(not(windows))]
        {
            let _ = data;
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "named pipes are Windows-only"))
        }
    }

    fn read_line(&mut self) -> std::io::Result<String> {
        let mut buf = String::new();
        #[cfg(windows)]
        {
            let mut reader = BufReader::new(&mut self.file);
            let n = reader.read_line(&mut buf)?;
            if n == 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof"));
            }
            Ok(buf.trim_end_matches(['\r', '\n']).to_string())
        }
        #[cfg(not(windows))]
        {
            let _ = &mut buf;
            Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "named pipes are Windows-only"))
        }
    }
}

#[cfg(windows)]
fn connect(pipe_name: &str) -> Result<Conn, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *mut core::ffi::c_void,
            creation: u32,
            flags: u32,
            template: *mut core::ffi::c_void,
        ) -> *mut core::ffi::c_void;
        fn WaitNamedPipeW(name: *const u16, timeout: u32) -> i32;
        fn GetLastError() -> u32;
    }
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const INVALID_HANDLE_VALUE: *mut core::ffi::c_void = -1isize as *mut core::ffi::c_void;

    let wide: Vec<u16> = OsStr::new(pipe_name).encode_wide().chain(std::iter::once(0)).collect();
    // Wait briefly if the pipe is busy; a missing pipe returns immediately.
    unsafe { WaitNamedPipeW(wide.as_ptr(), 2000) };
    let h = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        let code = unsafe { GetLastError() };
        return Err(format!("named pipe {pipe_name} unreachable (Win32 error {code})"));
    }
    let file = unsafe { File::from_raw_handle(h as std::os::windows::io::RawHandle) };
    Ok(Conn { file })
}

#[cfg(not(windows))]
fn connect(_pipe_name: &str) -> Result<Conn, String> {
    Err("named pipes are Windows-only".to_string())
}

/// Default pipe name for the client (overridable via `--helper-pipe`).
pub fn default_pipe() -> String {
    DEFAULT_PIPE.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreachable_pipe_is_reported_as_unreachable() {
        // A pipe name that cannot exist.
        let out = run_phase(r"\\.\pipe\magictopgrade-helper-nonexistent-xyz", "privileged", "run-1", |_| {});
        match out {
            HelperOutcome::Unreachable(_) => {}
            other => panic!("expected Unreachable, got {other:?}"),
        }
    }
}
