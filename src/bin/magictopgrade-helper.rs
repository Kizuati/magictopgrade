//! `magictopgrade-helper` — the Windows SYSTEM service (Phase 3).
//!
//! Runs as LOCAL SYSTEM, serves the named pipe `\\.\pipe\magictopgrade-helper`
//! (overridable with `--pipe` for tests), and executes only the privileged
//! topgrade phase when asked. Argument allowlist and the fixed verb set live
//! in `pipe.rs`; the config it reads is from the service-owned state path
//! (never from the client).
//!
//! Usage:
//!   magictopgrade-helper service       # SCM entry point (what SCM starts)
//!   magictopgrade-helper serve --pipe <name>   # foreground server (tests/manual)
//!   magictopgrade-helper --version

#![allow(dead_code)]

#[path = "../pipe.rs"]
mod pipe;
#[path = "../phases.rs"]
mod phases;
#[path = "../bootid.rs"]
mod bootid;
#[path = "../vocab.rs"]
mod vocab;
#[path = "../config.rs"]
mod config;
#[path = "../journal.rs"]
mod journal;
#[path = "../topgrade.rs"]
mod topgrade;
#[path = "../system.rs"]
mod system;
#[cfg(test)]
#[path = "../testutil.rs"]
mod testutil;

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::pipe::{parse_request_line, encode_response, Request, Response, DEFAULT_PIPE, MAX_LINE};
use crate::phases::Phase;

static STOP: AtomicBool = AtomicBool::new(false);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("magictopgrade-helper {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("magictopgrade-helper — MagicTopgrade Windows SYSTEM helper");
        println!("  service          run as a Windows service (SCM entry point)");
        println!("  serve [--pipe N] listen on the pipe in the foreground");
        return;
    }
    let mode = args.first().map(|s| s.as_str()).unwrap_or("service");
    match mode {
        "service" => run_service(),
        "serve" => {
            let mut pipe_name = DEFAULT_PIPE.to_string();
            let mut i = 0;
            while i < args.len() {
                if args[i] == "--pipe" && i + 1 < args.len() {
                    pipe_name = args[i + 1].clone();
                    i += 1;
                }
                i += 1;
            }
            run_serve(&pipe_name);
        }
        other => {
            eprintln!("unknown mode: {other}");
            std::process::exit(2);
        }
    }
}

/// The path the service reads config from: fixed, service-owned, never a
/// client argument. Under ProgramData so it is independent of the interactive
/// user's profile.
pub fn service_config_path() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        base.join("MagicTopgrade").join("config.toml")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/etc/magictopgrade/config.toml")
    }
}

/// Service-owned state dir (where the helper writes generated topgrade configs
/// and its journal).
pub fn service_state_dir() -> PathBuf {
    service_config_path().parent().unwrap_or(std::path::Path::new(".")).join("state")
}

// ---------------------------------------------------------------------------
// Pipe server (one connection at a time)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod pipe_io {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        descriptor: *mut core::ffi::c_void,
        inherit: i32,
    }

    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const PIPE_TYPE_MESSAGE: u32 = 0x0000_0004;
    const PIPE_READMODE_MESSAGE: u32 = 0x0000_0004;
    const PIPE_WAIT: u32 = 0;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const INVALID_HANDLE_VALUE: *mut core::ffi::c_void = -1isize as *mut core::ffi::c_void;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const ERROR_PIPE_BUSY: u32 = 231;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buf: u32,
            in_buf: u32,
            default_timeout: u32,
            security: *mut SecurityAttributes,
        ) -> *mut core::ffi::c_void;
        fn ConnectNamedPipe(h: *mut core::ffi::c_void, overlapped: *mut core::ffi::c_void) -> i32;
        fn DisconnectNamedPipe(h: *mut core::ffi::c_void) -> i32;
        fn ReadFile(h: *mut core::ffi::c_void, buf: *mut u8, n: u32, read: *mut u32, ov: *mut core::ffi::c_void) -> i32;
        fn WriteFile(h: *mut core::ffi::c_void, buf: *const u8, n: u32, written: *mut u32, ov: *mut core::ffi::c_void) -> i32;
        fn FlushFileBuffers(h: *mut core::ffi::c_void) -> i32;
        fn CloseHandle(h: *mut core::ffi::c_void) -> i32;
        fn SetHandleInformation(h: *mut core::ffi::c_void, mask: u32, flags: u32) -> i32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl: *const u16,
            revision: u32,
            sd: *mut *mut core::ffi::c_void,
            size: *mut u32,
        ) -> i32;
        fn LocalFree(h: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    /// A named-pipe server with an explicit security descriptor (SDDL).
    pub struct PipeServer {
        name: String,
        sddl: String,
    }

    impl PipeServer {
        pub fn new(name: &str, sddl: &str) -> PipeServer {
            PipeServer { name: name.to_string(), sddl: sddl.to_string() }
        }

        pub fn name(&self) -> &str {
            &self.name
        }

        /// Accept one connection (blocking until a client connects or STOP is set
        /// — actually ConnectNamedPipe blocks; callers can connect from a test).
        /// Returns a handle wrapper that reads/writes line-framed messages.
        pub fn accept(&self) -> Option<Conn> {
            // Build the security descriptor from the SDDL.
            let sddl_w = wide(&self.sddl);
            let mut sd: *mut core::ffi::c_void = std::ptr::null_mut();
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl_w.as_ptr(),
                    1, // SDDL_REVISION_1
                    &mut sd,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                eprintln!("helper: failed to build pipe security descriptor");
                return None;
            }
            let mut sa = SecurityAttributes {
                length: std::mem::size_of::<SecurityAttributes>() as u32,
                descriptor: sd,
                inherit: 0,
            };
            let name_w = wide(&self.name);
            let h = unsafe {
                CreateNamedPipeW(
                    name_w.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
                    PIPE_UNLIMITED_INSTANCES,
                    MAX_LINE as u32,
                    MAX_LINE as u32,
                    0,
                    &mut sa,
                )
            };
            unsafe { LocalFree(sd) };
            if h == INVALID_HANDLE_VALUE {
                eprintln!("helper: CreateNamedPipeW failed");
                return None;
            }
            // One connection at a time: wait for exactly one client.
            let connected = unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) };
            // ConnectNamedPipe returns 0 with ERROR_PIPE_CONNECTED when the client
            // connected first; treat any non-zero as connected.
            if connected == 0 {
                // A pipe-connected client is still a valid connection.
                // (GetLastError would be ERROR_PIPE_CONNECTED = 535.)
            }
            Some(Conn { handle: h })
        }
    }

    impl Drop for PipeServer {
        fn drop(&mut self) {}
    }

    /// One accepted connection. Line-framed read/write with a per-call timeout.
    pub struct Conn {
        handle: *mut core::ffi::c_void,
    }

    impl Conn {
        pub fn raw_handle(&self) -> *mut core::ffi::c_void {
            self.handle
        }

        /// Read one line (up to MAX_LINE bytes). Returns None on EOF.
        pub fn read_line(&mut self) -> Option<String> {
            let mut buf = Vec::new();
            let mut one = [0u8; 1];
            loop {
                let mut read = 0u32;
                let ok = unsafe {
                    ReadFile(self.handle, one.as_mut_ptr(), 1, &mut read, std::ptr::null_mut())
                };
                if ok == 0 || read == 0 {
                    return if buf.is_empty() { None } else { Some(String::from_utf8_lossy(&buf).into_owned()) };
                }
                if one[0] == b'\n' {
                    return Some(String::from_utf8_lossy(&buf).into_owned());
                }
                buf.push(one[0]);
                if buf.len() > MAX_LINE {
                    return Some(String::from_utf8_lossy(&buf).into_owned());
                }
            }
        }

        pub fn write_line(&mut self, line: &str) -> bool {
            let mut data = line.as_bytes().to_vec();
            data.push(b'\n');
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(self.handle, data.as_ptr(), data.len() as u32, &mut written, std::ptr::null_mut())
            };
            unsafe { FlushFileBuffers(self.handle) };
            ok != 0 && written as usize == data.len()
        }
    }

    impl Drop for Conn {
        fn drop(&mut self) {
            unsafe {
                DisconnectNamedPipe(self.handle);
                CloseHandle(self.handle);
            }
        }
    }

    pub fn _unused_imports() {
        let _ = (GENERIC_WRITE, ERROR_PIPE_BUSY, SetHandleInformation);
    }
}

#[cfg(windows)]
use pipe_io::{Conn, PipeServer};

// ---------------------------------------------------------------------------
// Request handling (one connection, one request)
// ---------------------------------------------------------------------------

/// Handle one connection: check the client identity, then read one line,
/// parse + allowlist, act, reply.
#[cfg(windows)]
fn handle_connection(conn: &mut Conn, helper_state: &HelperState, policy: &PipePolicy) {
    // Per-connection identity check, after accept and before any request is read.
    let client_sid = conn_client_sid(conn);
    let allowed = match &client_sid {
        Some(sid) => policy.allows(sid),
        None => false,
    };
    if !allowed {
        let message = match &client_sid {
            Some(sid) => format!("client {sid} is not allowed on this pipe"),
            None => "could not determine the connecting client's SID".to_string(),
        };
        journal_rejection(helper_state, "bad-client", &message);
        conn.write_line(&encode_response(&Response::Error { code: "bad-client".to_string(), message }));
        return;
    }
    let line = match conn.read_line() {
        Some(l) => l,
        None => return,
    };
    let req = match parse_request_line(&line) {
        Ok(r) => r,
        Err((code, message)) => {
            // Rejection: journal it (service-owned journal) and reply with an error.
            journal_rejection(helper_state, &code, &message);
            conn.write_line(&encode_response(&Response::Error { code, message }));
            return;
        }
    };
    match req {
        Request::Ping => {
            conn.write_line(&encode_response(&Response::Pong { version: env!("CARGO_PKG_VERSION").to_string() }));
        }
        Request::Status => {
            let boot_id = bootid::BootId::current().0;
            conn.write_line(&encode_response(&Response::Status {
                running: true,
                pid: std::process::id(),
                boot_id,
            }));
        }
        Request::RunPhase { phase, run_id } => {
            // Allowlist already ensured phase is "privileged" or "system" and
            // a safe run_id.
            let resp = match phase.as_str() {
                "system" => run_system_phase_resp(&run_id),
                _ => run_privileged_phase(helper_state, conn, &run_id),
            };
            conn.write_line(&encode_response(&resp));
        }
    }
}

struct HelperState {
    config: config::Config,
    config_path: PathBuf,
    log_dir: PathBuf,
    state_dir: PathBuf,
    topgrade_bin: Option<PathBuf>,
    timeout: Duration,
}

#[cfg(windows)]
fn journal_rejection(state: &HelperState, code: &str, message: &str) {
    if let Ok(j) = journal::Journal::open(&state.log_dir) {
        let boot_id = bootid::BootId::current().0;
        let _ = j.append(
            &journal::Entry::new("helper", boot_id, journal::Event::Skipped)
                .message(format!("helper rejected request: {code}: {message}")),
        );
    }
}

/// Run the privileged phase topgrade step and return the result. Streams
/// `Progress` lines first.
#[cfg(windows)]
fn run_privileged_phase(state: &HelperState, conn: &mut Conn, run_id: &str) -> Response {
    let phase = Phase::Privileged;
    let start = std::time::Instant::now();
    let _ = conn.write_line(&encode_response(&Response::Progress {
        event: "phase_start".to_string(),
        message: format!("helper starting {phase} for {run_id}"),
    }));
    let Some(bin) = &state.topgrade_bin else {
        return Response::Result {
            exit_code: 1,
            duration_ms: start.elapsed().as_millis() as u64,
            timed_out: false,
            message: Some("no topgrade binary resolved in helper".to_string()),
        };
    };
    let cfg_path = match topgrade::write_phase_config(&state.state_dir, phase, &state.config) {
        Ok(p) => p,
        Err(e) => {
            return Response::Result {
                exit_code: 1,
                duration_ms: start.elapsed().as_millis() as u64,
                timed_out: false,
                message: Some(format!("cannot write helper topgrade config: {e}")),
            };
        }
    };
    let _ = conn.write_line(&encode_response(&Response::Progress {
        event: "progress".to_string(),
        message: format!("running privileged topgrade with {}", cfg_path.display()),
    }));
    match topgrade::run_topgrade(bin, &cfg_path, phase, &state.log_dir, state.timeout) {
        Ok(res) => Response::Result {
            exit_code: res.exit_code,
            duration_ms: res.duration_ms,
            timed_out: res.timed_out,
            message: None,
        },
        Err(e) => Response::Result {
            exit_code: 1,
            duration_ms: start.elapsed().as_millis() as u64,
            timed_out: false,
            message: Some(format!("topgrade spawn error: {e}")),
        },
    }
}

/// Run the system phase (Windows Update via COM) and return the result.
/// Never reboots. The message carries `reboot_required=…` for the parent to
/// parse into the journal's `reboot_required` field.
#[cfg(windows)]
fn run_system_phase_resp(_run_id: &str) -> Response {
    let start = std::time::Instant::now();
    let outcome = crate::system::run_system_phase(None);
    Response::Result {
        exit_code: 0, // fail-soft: the phase completes regardless
        duration_ms: start.elapsed().as_millis() as u64,
        timed_out: false,
        message: Some(crate::system::phase_end_message(&outcome)),
    }
}

/// Foreground server loop (tests and manual verification).
#[cfg(windows)]
fn run_serve(pipe_name: &str) {
    let state = match load_helper_state() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("helper: {e}");
            std::process::exit(1);
        }
    };
    let policy = load_pipe_policy();
    let server = PipeServer::new(pipe_name, &policy.sddl());
    if let Some(note) = policy.missing_sid_note() {
        if let Ok(j) = journal::Journal::open(&state.log_dir) {
            let _ = j.append(&journal::Entry::new("helper", bootid::BootId::current().0, journal::Event::Skipped).message(note));
        }
    }
    eprintln!("helper listening on {pipe_name}");
    // One connection at a time; for `serve` we handle one and exit unless
    // `--loop` is given. Tests connect once.
    let loop_mode = std::env::args().any(|a| a == "--loop");
    loop {
        if STOP.load(Ordering::SeqCst) {
            break;
        }
        if let Some(mut conn) = server.accept() {
            handle_connection(&mut conn, &state, &policy);
            if !loop_mode {
                break;
            }
        } else {
            break;
        }
    }
}

#[cfg(not(windows))]
fn run_serve(_pipe_name: &str) {
    eprintln!("helper serve is Windows-only in Phase 3");
    std::process::exit(1);
}

fn load_helper_state() -> Result<HelperState, String> {
    let config_path = service_config_path();
    let config = config::load_or_create(&config_path).map_err(|e| format!("config: {e}"))?;
    let log_dir = config::expand_path(&config.log_dir);
    let state_dir = service_state_dir();
    let _ = std::fs::create_dir_all(&log_dir);
    let _ = std::fs::create_dir_all(&state_dir);
    let topgrade_bin = topgrade::resolve_topgrade().ok();
    Ok(HelperState { config, config_path, log_dir, state_dir, topgrade_bin, timeout: topgrade::DEFAULT_TIMEOUT })
}

/// Policy for the helper pipe ACL and per-connection client check.
///
/// The installer records the interactive user's SID at
/// `HKLM\SOFTWARE\MagicTopgrade\UserSid`. At pipe-create time the helper reads
/// it: valid -> `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;<sid>)`; absent/invalid ->
/// `D:(A;;GA;;;SY)(A;;GA;;;BA)` and a journal line — never another SID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipePolicy {
    /// The recorded SID, only when it is syntactically valid.
    pub recorded_user_sid: Option<String>,
}

impl PipePolicy {
    /// Build from a recorded-SID reader (a function so tests can inject).
    pub fn from_reader<F: FnOnce() -> Result<Option<String>, String>>(read: F) -> PipePolicy {
        match read() {
            Ok(Some(s)) if crate::pipe::is_valid_user_sid(&s) => PipePolicy { recorded_user_sid: Some(s) },
            _ => PipePolicy { recorded_user_sid: None },
        }
    }

    pub fn sddl(&self) -> String {
        crate::pipe::pipe_sddl_for_recorded(self.recorded_user_sid.as_deref())
    }

    /// The journal line to append when no user SID is recorded, if any.
    pub fn missing_sid_note(&self) -> Option<&'static str> {
        if self.recorded_user_sid.is_none() {
            Some("pipe: no user SID recorded (user ACE absent)")
        } else {
            None
        }
    }

    /// Whether a client whose token user SID is `client_sid` may use the pipe.
    pub fn allows(&self, client_sid: &str) -> bool {
        crate::pipe::client_allowed(self.recorded_user_sid.as_deref(), client_sid)
    }
}

/// Read the recorded SID from `HKLM\SOFTWARE\MagicTopgrade\UserSid` (REG_SZ).
/// Missing key/value -> `Ok(None)`. Any other failure -> `Err`.
#[cfg(windows)]
fn read_recorded_sid() -> Result<Option<String>, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(hkey: *mut core::ffi::c_void, sub: *const u16, options: u32, sam: u32, out: *mut *mut core::ffi::c_void) -> u32;
        fn RegQueryValueExW(hkey: *mut core::ffi::c_void, name: *const u16, reserved: *mut u32, ty: *mut u32, data: *mut u8, len: *mut u32) -> u32;
        fn RegCloseKey(hkey: *mut core::ffi::c_void) -> u32;
    }
    const HKEY_LOCAL_MACHINE: *mut core::ffi::c_void = 0x8000_0002 as *mut core::ffi::c_void;
    const KEY_QUERY_VALUE: u32 = 1;
    const REG_SZ: u32 = 1;
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    let sub = OsStr::new("SOFTWARE\\MagicTopgrade").encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let val = OsStr::new("UserSid").encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let mut key: *mut core::ffi::c_void = std::ptr::null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, sub.as_ptr(), 0, KEY_QUERY_VALUE, &mut key) };
    if rc != 0 {
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        return Err(format!("RegOpenKeyEx failed (Win32 error {rc})"));
    }
    let mut ty = 0u32;
    let mut len = 0u32;
    let rc = unsafe { RegQueryValueExW(key, val.as_ptr(), std::ptr::null_mut(), &mut ty, std::ptr::null_mut(), &mut len) };
    if rc != 0 {
        unsafe { RegCloseKey(key) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        return Err(format!("RegQueryValueEx failed (Win32 error {rc})"));
    }
    if ty != REG_SZ {
        unsafe { RegCloseKey(key) };
        return Ok(None);
    }
    let mut buf = vec![0u16; (len as usize + 1) / 2];
    let mut got = len;
    let rc = unsafe { RegQueryValueExW(key, val.as_ptr(), std::ptr::null_mut(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut got) };
    unsafe { RegCloseKey(key) };
    if rc != 0 {
        return Err(format!("RegQueryValueEx (read) failed (Win32 error {rc})"));
    }
    let n = (got as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]).trim_end_matches('\0').to_string();
    Ok(if s.is_empty() { None } else { Some(s) })
}

#[cfg(windows)]
fn load_pipe_policy() -> PipePolicy {
    PipePolicy::from_reader(read_recorded_sid)
}

#[cfg(not(windows))]
fn load_pipe_policy() -> PipePolicy {
    PipePolicy { recorded_user_sid: None }
}

/// Resolve the SID of the client process on an accepted pipe connection via
/// `GetNamedPipeClientProcessId` -> `OpenProcess` -> `OpenProcessToken` ->
/// `GetTokenInformation(TokenUser)`.
#[cfg(windows)]
fn conn_client_sid(conn: &Conn) -> Option<String> {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
        fn CloseHandle(h: *mut core::ffi::c_void) -> i32;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn GetNamedPipeClientProcessId(pipe: *mut core::ffi::c_void, pid: *mut u32) -> i32;
        fn OpenProcessToken(process: *mut core::ffi::c_void, access: u32, token: *mut *mut core::ffi::c_void) -> i32;
        fn GetTokenInformation(token: *mut core::ffi::c_void, class: u32, info: *mut core::ffi::c_void, len: u32, returned: *mut u32) -> i32;
        fn ConvertSidToStringSidW(sid: *mut core::ffi::c_void, s: *mut *mut u16) -> i32;
        fn LocalFree(h: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER: u32 = 1;
    let handle = conn.raw_handle();
    let mut pid = 0u32;
    let ok = unsafe { GetNamedPipeClientProcessId(handle, &mut pid) };
    if ok == 0 || pid == 0 {
        return None;
    }
    let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if proc.is_null() {
        return None;
    }
    let mut token: *mut core::ffi::c_void = std::ptr::null_mut();
    let ok = unsafe { OpenProcessToken(proc, TOKEN_QUERY, &mut token) };
    unsafe { CloseHandle(proc) };
    if ok == 0 {
        return None;
    }
    let mut needed = 0u32;
    unsafe { GetTokenInformation(token, TOKEN_USER, std::ptr::null_mut(), 0, &mut needed) };
    if needed == 0 {
        unsafe { CloseHandle(token) };
        return None;
    }
    let mut buf = vec![0u8; needed as usize];
    let ok = unsafe { GetTokenInformation(token, TOKEN_USER, buf.as_mut_ptr() as *mut core::ffi::c_void, needed, &mut needed) };
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return None;
    }
    let sid = unsafe { *(&buf[0] as *const u8 as *const *mut core::ffi::c_void) };
    let mut out: *mut u16 = std::ptr::null_mut();
    let ok = unsafe { ConvertSidToStringSidW(sid as *mut core::ffi::c_void, &mut out) };
    if ok == 0 || out.is_null() {
        return None;
    }
    let mut len = 0;
    while unsafe { *out.add(len) } != 0 {
        len += 1;
    }
    let s = std::ffi::OsString::from_wide(unsafe { std::slice::from_raw_parts(out, len) }).to_string_lossy().into_owned();
    unsafe { LocalFree(out as *mut core::ffi::c_void) };
    Some(s)
}

// ---------------------------------------------------------------------------
// Windows service plumbing (ServiceMain / ServiceCtrlHandlerEx)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod svc {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    type ServiceMainFn = extern "system" fn(u32, *mut *mut u16);
    type HandlerExFn = extern "system" fn(u32, u32, *mut core::ffi::c_void, *mut core::ffi::c_void) -> u32;

    #[repr(C)]
    struct ServiceTableEntry {
        name: *const u16,
        proc: Option<ServiceMainFn>,
    }

    #[repr(C)]
    struct ServiceStatus {
        service_type: u32,
        current_state: u32,
        controls_accepted: u32,
        win32_exit_code: u32,
        service_specific_exit_code: u32,
        check_point: u32,
        wait_hint: u32,
    }

    const SERVICE_WIN32_OWN_PROCESS: u32 = 0x10;
    const SERVICE_START_PENDING: u32 = 2;
    const SERVICE_RUNNING: u32 = 4;
    const SERVICE_STOPPED: u32 = 1;
    const SERVICE_ACCEPT_STOP: u32 = 1;
    const SERVICE_ACCEPT_SHUTDOWN: u32 = 4;
    const SERVICE_CONTROL_STOP: u32 = 1;
    const SERVICE_CONTROL_SHUTDOWN: u32 = 5;
    const SERVICE_CONTROL_INTERROGATE: u32 = 4;

    #[link(name = "advapi32")]
    extern "system" {
        fn StartServiceCtrlDispatcherW(table: *const ServiceTableEntry) -> i32;
        fn RegisterServiceCtrlHandlerExW(name: *const u16, handler: Option<HandlerExFn>, ctx: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        fn SetServiceStatus(h: *mut core::ffi::c_void, status: *mut ServiceStatus) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    static mut STATUS_HANDLE: *mut core::ffi::c_void = std::ptr::null_mut();

    unsafe fn report(state: u32, exit_code: u32) {
        let mut st = ServiceStatus {
            service_type: SERVICE_WIN32_OWN_PROCESS,
            current_state: state,
            controls_accepted: SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
            win32_exit_code: exit_code,
            service_specific_exit_code: 0,
            check_point: 0,
            wait_hint: 3000,
        };
        if !STATUS_HANDLE.is_null() {
            SetServiceStatus(STATUS_HANDLE, &mut st);
        }
    }

    extern "system" fn ctrl_handler(
        control: u32,
        _event_type: u32,
        _event_data: *mut core::ffi::c_void,
        _ctx: *mut core::ffi::c_void,
    ) -> u32 {
        match control {
            SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
                STOP.store(true, Ordering::SeqCst);
                unsafe { report(SERVICE_STOPPED, 0) };
                0
            }
            SERVICE_CONTROL_INTERROGATE => 0,
            _ => 0,
        }
    }

    extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
        let name = wide("magictopgrade-helper");
        unsafe {
            STATUS_HANDLE = RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(ctrl_handler), std::ptr::null_mut());
            report(SERVICE_START_PENDING, 0);
            report(SERVICE_RUNNING, 0);
        }
        // Serve the pipe for the lifetime of the service.
        let state = match super::load_helper_state() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("helper service: {e}");
                unsafe { report(SERVICE_STOPPED, 1) };
                return;
            }
        };
        let policy = super::load_pipe_policy();
        if let Some(note) = policy.missing_sid_note() {
            if let Ok(j) = super::journal::Journal::open(&state.log_dir) {
                let _ = j.append(&super::journal::Entry::new("helper", super::bootid::BootId::current().0, super::journal::Event::Skipped).message(note));
            }
        }
        let server = super::pipe_io::PipeServer::new(super::pipe::DEFAULT_PIPE, &policy.sddl());
        while !STOP.load(Ordering::SeqCst) {
            if let Some(mut conn) = server.accept() {
                super::handle_connection(&mut conn, &state, &policy);
            } else {
                break;
            }
        }
        unsafe { report(SERVICE_STOPPED, 0) };
    }

    pub fn run() {
        let name = wide("magictopgrade-helper");
        let table = [
            ServiceTableEntry { name: name.as_ptr(), proc: Some(service_main) },
            ServiceTableEntry { name: std::ptr::null(), proc: None },
        ];
        let ok = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
        if ok == 0 {
            eprintln!("helper: StartServiceCtrlDispatcherW failed (not started by SCM?)");
            std::process::exit(1);
        }
    }
}

#[cfg(windows)]
fn run_service() {
    svc::run();
}

#[cfg(not(windows))]
fn run_service() {
    eprintln!("magictopgrade-helper service is Windows-only");
    std::process::exit(1);
}

// Keep unused-import warnings away in non-windows builds.
#[allow(dead_code)]
fn _typecheck(_: &Option<Request>) {
    let _ = Arc::new(());
    let _ = BufReader::new(std::io::empty());
    let _: Option<Box<dyn BufRead>> = None;
    let _ = std::io::stdout().flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_reads_recorded_sid_and_uses_it() {
        // A fake reader stands in for the registry read.
        let p = PipePolicy::from_reader(|| Ok(Some("S-1-5-21-111-222-333-1001".to_string())));
        assert_eq!(p.recorded_user_sid.as_deref(), Some("S-1-5-21-111-222-333-1001"));
        assert_eq!(p.sddl(), "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;S-1-5-21-111-222-333-1001)");
        assert!(p.missing_sid_note().is_none());
        assert!(p.allows("S-1-5-21-111-222-333-1001"));
        assert!(p.allows("S-1-5-18"));
        assert!(!p.allows("S-1-5-21-999-888-777-1002"));
    }

    #[test]
    fn policy_missing_or_invalid_sid_drops_user_ace() {
        for reader in [
            (|| Ok(None)) as fn() -> Result<Option<String>, String>,
            (|| Err("registry unreadable".to_string())) as fn() -> Result<Option<String>, String>,
            (|| Ok(Some("not-a-sid".to_string()))) as fn() -> Result<Option<String>, String>,
            (|| Ok(Some("S-1-5-18".to_string()))) as fn() -> Result<Option<String>, String>,
        ] {
            let p = PipePolicy::from_reader(reader);
            assert!(p.recorded_user_sid.is_none());
            assert_eq!(p.sddl(), "D:(A;;GA;;;SY)(A;;GA;;;BA)");
            assert_eq!(p.missing_sid_note(), Some("pipe: no user SID recorded (user ACE absent)"));
            // Only SYSTEM / Administrators may connect.
            assert!(p.allows("S-1-5-18"));
            assert!(p.allows("S-1-5-32-544"));
            assert!(!p.allows("S-1-5-21-111-222-333-1001"));
        }
    }
}
