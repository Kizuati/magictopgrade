//! Windows Service Control Manager bindings and the elevation check, via raw
//! `extern "system"` bindings (no new crates).
//!
//! macOS is a compile-time stub (`#[cfg(target_os = "macos")]`).

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[allow(non_camel_case_types)]
    pub type SC_HANDLE = *mut core::ffi::c_void;
    const SC_MANAGER_ALL_ACCESS: u32 = 0xF003F;
    const SERVICE_ALL_ACCESS: u32 = 0xF01FF;
    const SERVICE_WIN32_OWN_PROCESS: u32 = 0x00000010;
    const SERVICE_DEMAND_START: u32 = 0x00000003;
    const SERVICE_AUTO_START: u32 = 0x00000002;
    const SERVICE_ERROR_NORMAL: u32 = 0x00000001;
    const SC_STATUS_PROCESS_INFO: u32 = 0;
    const SERVICE_STOPPED: u32 = 1;
    const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;
    const ERROR_SERVICE_ALREADY_EXISTS: u32 = 1073;
    const ERROR_ACCESS_DENIED: u32 = 5;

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

    #[repr(C)]
    struct ServiceStatusProcess {
        status: ServiceStatus,
        process_id: u32,
        service_flags: u32,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenSCManagerW(machine: *const u16, db: *const u16, access: u32) -> SC_HANDLE;
        fn OpenServiceW(scm: SC_HANDLE, name: *const u16, access: u32) -> SC_HANDLE;
        fn CreateServiceW(
            scm: SC_HANDLE,
            name: *const u16,
            display: *const u16,
            access: u32,
            service_type: u32,
            start_type: u32,
            error_control: u32,
            bin_path: *const u16,
            load_order: *const u16,
            tag: *mut u32,
            dependencies: *const u16,
            service_start_name: *const u16,
            password: *const u16,
        ) -> SC_HANDLE;
        fn DeleteService(service: SC_HANDLE) -> u32;
        fn StartServiceW(service: SC_HANDLE, argc: u32, argv: *const *const u16) -> u32;
        fn ControlService(service: SC_HANDLE, control: u32, status: *mut ServiceStatus) -> u32;
        fn QueryServiceStatusEx(
            service: SC_HANDLE,
            info_level: u32,
            buf: *mut u8,
            buf_size: u32,
            bytes_needed: *mut u32,
        ) -> u32;
        fn CloseServiceHandle(h: SC_HANDLE) -> u32;
        fn GetLastError() -> u32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetTickCount64() -> u64;
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn last_error() -> u32 {
        unsafe { GetLastError() }
    }

    /// Map a Win32 error to a clear message.
    fn describe_err(op: &str, code: u32) -> String {
        match code {
            ERROR_ACCESS_DENIED => format!(
                "{op}: access denied (error 5). Run this from an elevated (Administrator) prompt."
            ),
            ERROR_SERVICE_DOES_NOT_EXIST => format!("{op}: the service is not installed (error 1060)"),
            ERROR_SERVICE_ALREADY_EXISTS => format!("{op}: the service is already installed (error 1073)"),
            other => format!("{op}: Win32 error {other}"),
        }
    }

    /// Whether this process is running with elevated (Administrator) rights.
    pub fn is_elevated() -> bool {
        // TokenElevation = 20. OpenProcessToken on own handle, query it.
        const TOKEN_QUERY: u32 = 0x0008;
        const TOKEN_ELEVATION: u32 = 20;
        let handle = unsafe { GetCurrentProcess() };
        let mut token: *mut core::ffi::c_void = std::ptr::null_mut();
        let ok = unsafe { OpenProcessToken(handle, TOKEN_QUERY, &mut token) };
        if ok == 0 {
            return false;
        }
        let mut elevation: u32 = 0;
        let mut returned: u32 = 0;
        let ok2 = unsafe {
            GetTokenInformation(
                token,
                TOKEN_ELEVATION,
                &mut elevation as *mut u32 as *mut core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
                &mut returned,
            )
        };
        unsafe { CloseHandle(token) };
        let _ = handle;
        ok2 != 0 && elevation != 0
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn OpenProcessToken(process: *mut core::ffi::c_void, access: u32, token: *mut *mut core::ffi::c_void) -> i32;
        fn GetTokenInformation(
            token: *mut core::ffi::c_void,
            class: u32,
            info: *mut core::ffi::c_void,
            len: u32,
            returned: *mut u32,
        ) -> i32;
        fn CloseHandle(h: *mut core::ffi::c_void) -> i32;
    }

    pub fn install(service_name: &str, helper_exe: &str, start_auto: bool) -> Result<(), String> {
        let scm = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS) };
        if scm.is_null() {
            return Err(describe_err("OpenSCManager", last_error()));
        }
        let name = wide(service_name);
        let display = wide("MagicTopgrade helper");
        let bin = wide(&format!("\"{helper_exe}\""));
        let start = if start_auto { SERVICE_AUTO_START } else { SERVICE_DEMAND_START };
        let svc = unsafe {
            CreateServiceW(
                scm,
                name.as_ptr(),
                display.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                start,
                SERVICE_ERROR_NORMAL,
                bin.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if svc.is_null() {
            let code = last_error();
            unsafe { CloseServiceHandle(scm) };
            return Err(describe_err("CreateService", code));
        }
        let started = unsafe { StartServiceW(svc, 0, std::ptr::null()) };
        let start_code = if started == 0 { Some(last_error()) } else { None };
        unsafe {
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
        }
        match start_code {
            None => Ok(()),
            // Already running is fine.
            Some(1056) => Ok(()),
            Some(code) => Err(describe_err("StartService (service was created)", code)),
        }
    }

    pub fn uninstall(service_name: &str) -> Result<(), String> {
        let scm = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS) };
        if scm.is_null() {
            return Err(describe_err("OpenSCManager", last_error()));
        }
        let name = wide(service_name);
        let svc = unsafe { OpenServiceW(scm, name.as_ptr(), SERVICE_ALL_ACCESS) };
        if svc.is_null() {
            let code = last_error();
            unsafe { CloseServiceHandle(scm) };
            return Err(describe_err("OpenService", code));
        }
        // Stop if running (ignore failure), then delete.
        let mut st = zero_status();
        unsafe { ControlService(svc, 1 /* SERVICE_CONTROL_STOP */, &mut st) };
        let ok = unsafe { DeleteService(svc) };
        let code = if ok == 0 { Some(last_error()) } else { None };
        unsafe {
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
        }
        match code {
            None => Ok(()),
            Some(c) => Err(describe_err("DeleteService", c)),
        }
    }

    fn zero_status() -> ServiceStatus {
        ServiceStatus {
            service_type: 0,
            current_state: 0,
            controls_accepted: 0,
            win32_exit_code: 0,
            service_specific_exit_code: 0,
            check_point: 0,
            wait_hint: 0,
        }
    }

    /// Query a service: `Ok(None)` if not installed, else the state string.
    pub fn status(service_name: &str) -> Result<Option<String>, String> {
        let scm = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), 0x0001 /* SC_MANAGER_CONNECT */) };
        if scm.is_null() {
            return Err(describe_err("OpenSCManager", last_error()));
        }
        let name = wide(service_name);
        let svc = unsafe { OpenServiceW(scm, name.as_ptr(), 0x0004 /* SERVICE_QUERY_STATUS */) };
        if svc.is_null() {
            let code = last_error();
            unsafe { CloseServiceHandle(scm) };
            if code == ERROR_SERVICE_DOES_NOT_EXIST {
                return Ok(None);
            }
            return Err(describe_err("OpenService", code));
        }
        let mut info: ServiceStatusProcess = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            QueryServiceStatusEx(
                svc,
                SC_STATUS_PROCESS_INFO,
                &mut info as *mut _ as *mut u8,
                std::mem::size_of::<ServiceStatusProcess>() as u32,
                std::ptr::null_mut(),
            )
        };
        unsafe {
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
        }
        if ok == 0 {
            return Err(describe_err("QueryServiceStatusEx", last_error()));
        }
        let state = match info.status.current_state {
            1 => "stopped",
            2 => "start_pending",
            3 => "stop_pending",
            4 => "running",
            5 => "continue_pending",
            6 => "pause_pending",
            7 => "paused",
            _ => "unknown",
        };
        Ok(Some(format!("{state} (pid {})", info.process_id)))
    }

    pub fn uptime_ms() -> u64 {
        unsafe { GetTickCount64() }
    }

    // -----------------------------------------------------------------------
    // SID resolution and registry / ProgramData setup for `service install`
    // -----------------------------------------------------------------------

    /// A SID in binary form (the bytes of `TOKEN_USER.Token.User.Sid` or
    /// `TokenOwner`, or `ConvertStringSidToSidW` output).
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Sid { pub bytes: Vec<u8> }

    impl Sid {
        /// Compare two binary SIDs on their real length (the header's
        /// SubAuthorityCount determines it; the trailing heap bytes are ignored).
        pub fn eq_sid(&self, other: &Sid) -> bool {
            let n = sid_len(self.bytes.as_ptr());
            n > 0 && n == sid_len(other.bytes.as_ptr()) && self.bytes[..n] == other.bytes[..n]
        }

        /// Whether this SID is one of the well-known `S-1-5-18` / `S-1-5-32-544`.
        pub fn is_system_or_admin(&self) -> bool {
            matches!(self.as_string().as_deref(), Some("S-1-5-18") | Some("S-1-5-32-544"))
        }

        pub fn as_string(&self) -> Option<String> {
            #[link(name = "advapi32")]
            extern "system" {
                fn ConvertSidToStringSidW(sid: *mut core::ffi::c_void, s: *mut *mut u16) -> i32;
                fn LocalFree(h: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
            }
            let mut out: *mut u16 = std::ptr::null_mut();
            let ok = unsafe { ConvertSidToStringSidW(self.bytes.as_ptr() as *mut core::ffi::c_void, &mut out) };
            if ok == 0 || out.is_null() {
                return None;
            }
            let mut len = 0usize;
            while unsafe { *out.add(len) } != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(out, len) });
            unsafe { LocalFree(out as *mut core::ffi::c_void) };
            Some(s)
        }

        /// Parse an `S-1-...` string into binary form via advapi32.
        pub fn from_string(sid: &str) -> Option<Sid> {
            #[link(name = "advapi32")]
            extern "system" {
                fn ConvertStringSidToSidW(s: *const u16, sid: *mut *mut core::ffi::c_void) -> i32;
                fn LocalFree(h: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
            }
            let w = wide(sid);
            let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
            let ok = unsafe { ConvertStringSidToSidW(w.as_ptr(), &mut p) };
            if ok == 0 || p.is_null() {
                return None;
            }
            let n = sid_len(p as *const u8);
            let bytes = if n > 0 { unsafe { std::slice::from_raw_parts(p as *const u8, n) }.to_vec() } else { Vec::new() };
            unsafe { LocalFree(p) };
            if bytes.is_empty() {
                None
            } else {
                Some(Sid { bytes })
            }
        }
    }

    /// Length of a binary SID at `ptr`: 8-byte header (Rev, SubAuthorityCount,
    /// IdentifierAuthority[6]) + 4 * SubAuthorityCount.
    fn sid_len(ptr: *const u8) -> usize {
        if ptr.is_null() {
            return 0;
        }
        let sub_count = unsafe { *ptr.add(1) } as usize;
        let n = 8 + 4 * sub_count;
        if n > 256 {
            return 0;
        }
        n
    }

    const TOKEN_USER: u32 = 1;

    /// SID of the process `process`'s primary token user.
    fn process_user_sid(process: *mut core::ffi::c_void) -> Option<Sid> {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut core::ffi::c_void;
            fn CloseHandle(h: *mut core::ffi::c_void) -> i32;
        }
        #[link(name = "advapi32")]
        extern "system" {
            fn OpenProcessToken(process: *mut core::ffi::c_void, access: u32, token: *mut *mut core::ffi::c_void) -> i32;
            fn GetTokenInformation(token: *mut core::ffi::c_void, class: u32, info: *mut core::ffi::c_void, len: u32, returned: *mut u32) -> i32;
        }
        const TOKEN_QUERY: u32 = 0x0008;
        let mut token: *mut core::ffi::c_void = std::ptr::null_mut();
        let ok = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) };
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
        // TOKEN_USER { SID_AND_ATTRIBUTES { PSID Sid; DWORD Attributes } }
        let sid_ptr = unsafe { *(buf.as_ptr() as *const *const u8) };
        let n = sid_len(sid_ptr);
        if n == 0 {
            return None;
        }
        // Copy the SID into a fresh buffer: TOKEN_USER.Sid points into `buf`.
        let bytes = unsafe { std::slice::from_raw_parts(sid_ptr, n) }.to_vec();
        let _ = GetCurrentProcess;
        Some(Sid { bytes })
    }

    /// `interactive_user_sid()`: the SID of the user that authenticated to the
    /// UAC prompt, i.e. the shell user running the elevated process.
    ///
    /// Resolution: `GetShellWindow()` -> `GetWindowThreadProcessId` -> open that
    /// process with `PROCESS_QUERY_LIMITED_INFORMATION` -> its token user SID
    /// (`OpenProcessToken` + `GetTokenInformation(TokenUser)`).
    ///
    /// Note: `GetShellWindow()` belongs to the process's window station/desktop
    /// session. An elevated console launched from the same desktop session where
    /// the Explorer shell runs gets that shell window. For an elevated process
    /// started over UAC on another desktop (over-the-shoulder prompt), the shell
    /// window may be null or in another session; callers must treat a `None`
    /// return as a hard failure and report it.
    pub fn interactive_user_sid() -> Option<Sid> {
        #[link(name = "user32")]
        extern "system" {
            fn GetShellWindow() -> *mut core::ffi::c_void;
            fn GetWindowThreadProcessId(hwnd: *mut core::ffi::c_void, pid: *mut u32) -> u32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
            fn CloseHandle(h: *mut core::ffi::c_void) -> i32;
        }
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        let hwnd = unsafe { GetShellWindow() };
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == 0 {
            return None;
        }
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            return None;
        }
        let sid = process_user_sid(h);
        unsafe { CloseHandle(h) };
        sid
    }

    // --- Registry: HKLM\SOFTWARE\MagicTopgrade\UserSid (REG_SZ) -------------

    const HKEY_LOCAL_MACHINE: *mut core::ffi::c_void = 0x8000_0002 as *mut core::ffi::c_void;
    const REG_SZ: u32 = 1;
    const KEY_SET_VALUE: u32 = 0x0002;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const ERROR_FILE_NOT_FOUND: u32 = 2;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            hkey: *mut core::ffi::c_void,
            sub: *const u16,
            reserved: u32,
            class: *mut u16,
            options: u32,
            sam: u32,
            sa: *mut core::ffi::c_void,
            out: *mut *mut core::ffi::c_void,
            disp: *mut u32,
        ) -> u32;
        fn RegSetValueExW(hkey: *mut core::ffi::c_void, name: *const u16, reserved: u32, ty: u32, data: *const u8, len: u32) -> u32;
        fn RegQueryValueExW(hkey: *mut core::ffi::c_void, name: *const u16, reserved: *mut u32, ty: *mut u32, data: *mut u8, len: *mut u32) -> u32;
        fn RegOpenKeyExW(hkey: *mut core::ffi::c_void, sub: *const u16, options: u32, sam: u32, out: *mut *mut core::ffi::c_void) -> u32;
        fn RegDeleteTreeW(hkey: *mut core::ffi::c_void, sub: *const u16) -> u32;
        fn RegCloseKey(hkey: *mut core::ffi::c_void) -> u32;
    }

    pub const REG_SUBKEY: &str = "SOFTWARE\\MagicTopgrade";
    pub const REG_VALUE: &str = "UserSid";

    /// Record the interactive user's SID at
    /// `HKLM\SOFTWARE\MagicTopgrade\UserSid` (REG_SZ).
    pub fn write_recorded_sid(sid: &str) -> Result<(), String> {
        let sub = wide(REG_SUBKEY);
        let val = wide(REG_VALUE);
        let mut key: *mut core::ffi::c_void = std::ptr::null_mut();
        let rc = unsafe {
            RegCreateKeyExW(HKEY_LOCAL_MACHINE, sub.as_ptr(), 0, std::ptr::null_mut(), 0, KEY_SET_VALUE, std::ptr::null_mut(), &mut key, std::ptr::null_mut())
        };
        if rc != 0 {
            return Err(format!("RegCreateKeyEx HKLM\\{REG_SUBKEY} failed (Win32 error {rc})"));
        }
        let data: Vec<u16> = OsStr::new(sid).encode_wide().chain(std::iter::once(0)).collect();
        let rc = unsafe {
            RegSetValueExW(key, val.as_ptr(), 0, REG_SZ, data.as_ptr() as *const u8, (data.len() * 2) as u32)
        };
        unsafe { RegCloseKey(key) };
        if rc != 0 {
            return Err(format!("RegSetValueEx HKLM\\{REG_SUBKEY}\\{REG_VALUE} failed (Win32 error {rc})"));
        }
        Ok(())
    }

    /// Read the recorded SID. `Ok(None)` when the key/value does not exist.
    pub fn read_recorded_sid() -> Result<Option<String>, String> {
        let sub = wide(REG_SUBKEY);
        let val = wide(REG_VALUE);
        let mut key: *mut core::ffi::c_void = std::ptr::null_mut();
        let rc = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, sub.as_ptr(), 0, KEY_QUERY_VALUE, &mut key) };
        if rc != 0 {
            if rc == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            return Err(format!("RegOpenKeyEx HKLM\\{REG_SUBKEY} failed (Win32 error {rc})"));
        }
        let mut ty = 0u32;
        let mut len = 0u32;
        let rc = unsafe { RegQueryValueExW(key, val.as_ptr(), std::ptr::null_mut(), &mut ty, std::ptr::null_mut(), &mut len) };
        if rc != 0 {
            unsafe { RegCloseKey(key) };
            if rc == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            return Err(format!("RegQueryValueEx HKLM\\{REG_SUBKEY}\\{REG_VALUE} failed (Win32 error {rc})"));
        }
        if ty != REG_SZ {
            unsafe { RegCloseKey(key) };
            return Ok(None);
        }
        let mut buf = vec![0u16; (len as usize + 1) / 2];
        let mut got = len;
        let rc = unsafe {
            RegQueryValueExW(key, val.as_ptr(), std::ptr::null_mut(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut got)
        };
        unsafe { RegCloseKey(key) };
        if rc != 0 {
            return Err(format!("RegQueryValueEx (read) HKLM\\{REG_SUBKEY}\\{REG_VALUE} failed (Win32 error {rc})"));
        }
        let n = (got as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        let s = s.trim_end_matches('\0').to_string();
        if s.is_empty() {
            Ok(None)
        } else {
            Ok(Some(s))
        }
    }

    /// Delete the `HKLM\SOFTWARE\MagicTopgrade` key tree (best effort; used by
    /// `service uninstall`). Missing key is not an error.
    pub fn delete_recorded_sid() -> Result<(), String> {
        let sub = wide(REG_SUBKEY);
        let rc = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, sub.as_ptr()) };
        if rc != 0 && rc != ERROR_FILE_NOT_FOUND {
            return Err(format!("RegDeleteTree HKLM\\{REG_SUBKEY} failed (Win32 error {rc})"));
        }
        Ok(())
    }

    // --- %ProgramData%\MagicTopgrade directory + ACL ------------------------

    /// Default ProgramData path for the service-owned directory.
    pub fn program_data_dir() -> std::path::PathBuf {
        let base = std::env::var_os("ProgramData")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"));
        base.join("MagicTopgrade")
    }

    /// Create `dir` (if needed) and set its DACL to SYSTEM + Administrators
    /// full, Users read-only, inherited by files (SDDL from
    /// `pipe::program_data_acl_sddl()`).
    pub fn ensure_program_data_dir(dir: &Path) -> Result<(), String> {
        #[link(name = "advapi32")]
        extern "system" {
            fn ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl: *const u16, rev: u32, sd: *mut *mut core::ffi::c_void, size: *mut u32) -> i32;
            fn SetNamedSecurityInfoW(
                name: *const u16,
                obj_type: u32,
                info: u32,
                owner: *mut core::ffi::c_void,
                group: *mut core::ffi::c_void,
                dacl: *mut core::ffi::c_void,
                sacl: *mut core::ffi::c_void,
            ) -> u32;
            fn GetNamedSecurityInfoW(
                name: *const u16,
                obj_type: u32,
                info: u32,
                owner: *mut *mut core::ffi::c_void,
                group: *mut *mut core::ffi::c_void,
                dacl: *mut *mut core::ffi::c_void,
                sacl: *mut *mut core::ffi::c_void,
                sd: *mut *mut core::ffi::c_void,
            ) -> u32;
            fn LocalFree(h: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        }
        const SE_FILE_OBJECT: u32 = 1;
        const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
        const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;

        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let sddl = crate::pipe::program_data_acl_sddl();
        let sddl_w = wide(&sddl);
        let mut sd: *mut core::ffi::c_void = std::ptr::null_mut();
        let ok = unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl_w.as_ptr(), 1, &mut sd, std::ptr::null_mut()) };
        if ok == 0 {
            return Err(format!("build ProgramData ACL SDDL (Win32 error {})", last_error()));
        }
        // Replace the DACL (protected, so no inherited ACEs leak in from C:\ProgramData).
        let path_w: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // Extract the DACL from the SD: the security descriptor's DACL is at
        // PSD (owner, group, sacl, dacl) — easier to let SetNamedSecurityInfo accept
        // the SD's DACL pointer via GetSecurityDescriptorDacl.
        #[link(name = "advapi32")]
        extern "system" {
            fn GetSecurityDescriptorDacl(sd: *mut core::ffi::c_void, present: *mut i32, dacl: *mut *mut core::ffi::c_void, defaulted: *mut i32) -> i32;
        }
        let mut present = 0i32;
        let mut dacl: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut defaulted = 0i32;
        let ok = unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) };
        if ok == 0 || present == 0 {
            unsafe { LocalFree(sd) };
            return Err("ProgramData ACL SDDL has no DACL".to_string());
        }
        let rc = unsafe {
            SetNamedSecurityInfoW(
                path_w.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                dacl,
                std::ptr::null_mut(),
            )
        };
        unsafe { LocalFree(sd) };
        if rc != 0 {
            return Err(format!("SetNamedSecurityInfo {} failed (Win32 error {rc})", dir.display()));
        }
        let _ = GetNamedSecurityInfoW;
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn _unused() {}
}

#[cfg(windows)]
pub use imp::{
    delete_recorded_sid, ensure_program_data_dir, install, interactive_user_sid, is_elevated, program_data_dir,
    status, uninstall, write_recorded_sid, Sid,
};

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

#[cfg(target_os = "macos")]
pub fn install(_service_name: &str, _helper_exe: &str, _start_auto: bool) -> Result<(), String> {
    Err("macOS service installation is not implemented".to_string())
}

#[cfg(target_os = "macos")]
pub fn uninstall(_service_name: &str) -> Result<(), String> {
    Err("macOS service uninstallation is not implemented".to_string())
}

#[cfg(target_os = "macos")]
pub fn status(_service_name: &str) -> Result<Option<String>, String> {
    Ok(None)
}
