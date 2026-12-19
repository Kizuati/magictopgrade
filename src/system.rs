//! Phase 5 — the `system` phase: Windows Update via the Update Agent COM API.
//!
//! Runs elevated, inside the helper service (LOCAL SYSTEM), over the same
//! named pipe as the privileged phase (`run-phase system`). Fail-soft: any
//! error yields `reboot_required = false` and a message carrying the HRESULT;
//! the phase still completes so a broken update path cannot sink the run.
//! **Never reboots** — `allow_reboot` is not acted on anywhere.
//!
//! Raw `extern "system"` COM bindings only (no windows-sys / windows-rs
//! crates), following the bootid.rs / service.rs pattern. Windows Update
//! Agent: `CLSID_UpdateSession` -> `IUpdateSession::CreateUpdateSearcher` ->
//! `IUpdateSearcher::Search` -> `IUpdateSearchResult::Result` (an
//! `IUpdateCollection`), then `IUpdateInstaller` with
//! `Updates = collection` -> `Install` -> `IUpdateInstallationResult::
//! RebootRequired`.
//!
//! The COM call itself is exercised manually — see `docs/verification-log.md`.

/// What the system phase did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemOutcome {
    pub reboot_required: bool,
    pub message: String,
}

/// Search for and install pending Windows Updates. Never reboots.
///
/// `manual` injects the outcome for tests (`None` = do the real COM calls).
pub fn run_system_phase(manual: Option<SystemOutcome>) -> SystemOutcome {
    if let Some(o) = manual {
        return o;
    }
    #[cfg(windows)]
    {
        imp::run_system_phase()
    }
    #[cfg(not(windows))]
    {
        SystemOutcome { reboot_required: false, message: "system: unsupported platform".to_string() }
    }
}

/// The journal step name for the system phase result.
pub fn phase_step_name() -> &'static str {
    "system-update"
}

/// Map an outcome into a journal phase_end message.
pub fn phase_end_message(outcome: &SystemOutcome) -> String {
    format!(
        "system: {}, reboot_required={}",
        outcome.message,
        outcome.reboot_required
    )
}

#[cfg(windows)]
mod imp {
    use super::SystemOutcome;

    type HRESULT = i32;

    const CLSCTX_INPROC_SERVER: u32 = 0x1;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;

    /// GUID as its 16-byte in-memory representation (first three groups
    /// little-endian).
    pub(super) fn guid_parse(s: &str) -> [u8; 16] {
        let inner = &s[1..37];
        let hexbytes: Vec<u8> = inner
            .chars()
            .filter(|c| *c != '-')
            .collect::<Vec<char>>()
            .chunks(2)
            .map(|c| u8::from_str_radix(&c.iter().collect::<String>(), 16).unwrap())
            .collect();
        let mut g = [0u8; 16];
        g[0] = hexbytes[3];
        g[1] = hexbytes[2];
        g[2] = hexbytes[1];
        g[3] = hexbytes[0];
        g[4] = hexbytes[7];
        g[5] = hexbytes[6];
        g[6] = hexbytes[5];
        g[7] = hexbytes[4];
        g[8] = hexbytes[9];
        g[9] = hexbytes[8];
        for i in 0..6 {
            g[10 + i] = hexbytes[10 + i];
        }
        g
    }

    fn ws(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(non_snake_case)]
    struct VARIANT {
        vt: u16,
        r1: u16,
        r2: u16,
        r3: u16,
        data: u64,
    }

    impl VARIANT {
        const EMPTY: VARIANT = VARIANT { vt: 0, r1: 0, r2: 0, r3: 0, data: 0 };
    }

    const VT_EMPTY: u16 = 0;
    const VT_I4: u16 = 3;
    const VT_BSTR: u16 = 8;
    const VT_DISPATCH: u16 = 9;
    const VT_BOOL: u16 = 11;

    #[repr(C)]
    #[allow(non_snake_case)]
    struct DispParams {
        rgvarg: *mut VARIANT,
        rgdispidNamedArgs: *mut i32,
        cArgs: u32,
        cNamedArgs: u32,
    }

    /// COM EXCEPINFO (6 pointers + 2 u16s + padding = 64 bytes on x64).
    #[repr(C)]
    #[allow(non_snake_case)]
    struct ExcepInfo {
        wCode: u16,
        wReserved: u16,
        _pad: [u8; 48],
    }

    /// IDispatch::Invoke, via the vtable (index 6).
    type InvokeFn = unsafe extern "system" fn(
        this: *mut core::ffi::c_void,
        memid: i32,
        riid: *const u16,
        lcid: u32,
        flags: u16,
        params: *mut DispParams,
        result: *mut VARIANT,
        excepinfo: *mut ExcepInfo,
        argerr: *mut u32,
    ) -> HRESULT;

    const DISPATCH_METHOD: u16 = 1;
    const DISPATCH_PROPERTYGET: u16 = 2;
    const DISPATCH_PROPERTYPUT: u16 = 4;

    /// Late-bound call on an IDispatch*. Arguments are passed **reversed**
    /// (COM convention: cArgs counts, rgvarg[0] is the last parameter).
    unsafe fn disp_invoke(
        disp: *mut core::ffi::c_void,
        dispid: i32,
        propget: bool,
        args: &mut [VARIANT],
    ) -> Result<VARIANT, HRESULT> {
        if disp.is_null() {
            return Err(-2147467261); // E_POINTER
        }
        // Reverse the arguments in place (caller slice is logical order).
        args.reverse();
        let mut params = DispParams {
            rgvarg: args.as_mut_ptr(),
            rgdispidNamedArgs: std::ptr::null_mut(),
            cArgs: args.len() as u32,
            cNamedArgs: 0,
        };
        let mut result = VARIANT::EMPTY;
        let mut excep = ExcepInfo { wCode: 0, wReserved: 0, _pad: [0; 48] };
        let mut argerr = 0u32;
        let vtable = disp as *mut *mut core::ffi::c_void;
        let invoke: InvokeFn = std::mem::transmute(*vtable.offset(6));
        let flags = if propget { DISPATCH_PROPERTYGET } else { DISPATCH_METHOD };
        let hr = invoke(disp, dispid, std::ptr::null(), 0, flags, &mut params, &mut result, &mut excep, &mut argerr);
        args.reverse(); // restore logical order for the caller
        if hr < 0 {
            Err(hr)
        } else {
            Ok(result)
        }
    }

    #[link(name = "oleaut32")]
    extern "system" {
        fn SysAllocStringLen(s: *const u16, len: u32) -> *mut u16;
        fn SysFreeString(b: *mut u16);
        fn VariantClear(pv: *mut VARIANT) -> HRESULT;
    }

    fn bstr(s: &str) -> *mut u16 {
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe { SysAllocStringLen(wide.as_ptr(), wide.len() as u32) }
    }

    fn variant_i4(v: &VARIANT) -> i32 {
        if v.vt == VT_I4 {
            v.data as i32
        } else {
            0
        }
    }

    fn variant_bool(v: &VARIANT) -> bool {
        if v.vt == VT_BOOL {
            v.data as u16 != 0
        } else {
            false
        }
    }

    unsafe fn release(disp: *mut core::ffi::c_void) {
        if !disp.is_null() {
            let vtable = disp as *mut *mut core::ffi::c_void;
            let rel: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 =
                std::mem::transmute(*vtable.offset(2));
            rel(disp);
        }
    }

    fn clear_variant(v: &mut VARIANT) {
        if v.vt == VT_DISPATCH || v.vt == VT_BSTR {
            unsafe { VariantClear(v) };
            *v = VARIANT::EMPTY;
        }
    }

    fn fail(msg: String) -> SystemOutcome {
        SystemOutcome { reboot_required: false, message: msg }
    }

    // GUIDs.
    // CLSID_UpdateSession  {4CB43D7F-7EEE-4906-8698-60DA1C38F2B4}
    // IID_IDispatch        {00020400-0000-0000-C000-000000000046}
    const CLSID_UPDATE_SESSION: &str = "{4CB43D7F-7EEE-4906-8698-60DA1C38F2B4}";
    const IID_IDISPATCH: &str = "{00020400-0000-0000-C000-000000000046}";

    // WUA DISPIDs (Wuapi.idl, Windows SDK).
    const DISPID_CREATE_UPDATE_SEARCHER: i32 = 3; // IUpdateSession
    const DISPID_CREATE_UPDATE_INSTALLER: i32 = 4; // IUpdateSession
    const DISPID_SEARCH: i32 = 5; // IUpdateSearcher
    // IUpdateSearchResult: get_ResultCode (2), get_Result (3, the collection).
    const DISPID_SEARCHRESULT_RESULT: i32 = 3;
    // IUpdateCollection: get_Count (1).
    const DISPID_COLLECTION_COUNT: i32 = 1;
    // IUpdateInstaller: put_Updates (15), Install (26).
    const DISPID_INSTALLER_UPDATES_PUT: i32 = 15;
    const DISPID_INSTALLER_INSTALL: i32 = 26;
    // IUpdateInstallationResult: get_ResultCode (2), get_RebootRequired (5).
    const DISPID_INSTALLRES_RESULTCODE: i32 = 2;
    const DISPID_INSTALLRES_REBOOTREQUIRED: i32 = 5;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pvReserved: *mut core::ffi::c_void, coInit: u32) -> HRESULT;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const u8,
            outer: *mut core::ffi::c_void,
            clsContext: u32,
            riid: *const u8,
            out: *mut *mut core::ffi::c_void,
        ) -> HRESULT;
    }

    /// Run the search-and-install with a fresh apartment-threaded COM.
    pub fn run_system_phase() -> SystemOutcome {
        let hr_init = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) };
        // S_OK(0), S_FALSE(1), RPC_E_CHANGED_MODE(-2147417850): the last one
        // means a different apartment type is already active — still usable.
        if !(hr_init == 0 || hr_init == 1 || hr_init == -2147417850) {
            return SystemOutcome {
                reboot_required: false,
                message: format!("CoInitializeEx failed: {hr_init:#010x}"),
            };
        }
        let outcome = com_work();
        unsafe { CoUninitialize() };
        outcome
    }

    fn com_work() -> SystemOutcome {
        // Session.
        let clsid = guid_parse(CLSID_UPDATE_SESSION);
        let iid = guid_parse(IID_IDISPATCH);
        let mut session: *mut core::ffi::c_void = std::ptr::null_mut();
        let hr = unsafe {
            CoCreateInstance(clsid.as_ptr(), std::ptr::null_mut(), CLSCTX_INPROC_SERVER, iid.as_ptr(), &mut session)
        };
        if hr < 0 || session.is_null() {
            return fail(format!("CoCreateInstance(UpdateSession) failed: {hr:#010x}"));
        }

        // Searcher.
        let searcher = match unsafe { disp_invoke(session, DISPID_CREATE_UPDATE_SEARCHER, false, &mut []) } {
            Ok(v) if v.vt == VT_DISPATCH => v.data as *mut core::ffi::c_void,
            _ => {
                unsafe { release(session) };
                return fail("CreateUpdateSearcher failed".to_string());
            }
        };

        // Search.
        let crit = bstr("IsInstalled=0 and Type='Software'");
        let mut crit_arg = VARIANT { vt: VT_BSTR, r1: 0, r2: 0, r3: 0, data: crit as u64 };
        let search = unsafe { disp_invoke(searcher, DISPID_SEARCH, false, std::slice::from_mut(&mut crit_arg)) };
        clear_variant(&mut crit_arg);
        let search_result = match search {
            Ok(v) if v.vt == VT_DISPATCH => v.data as *mut core::ffi::c_void,
            Err(hr) => {
                unsafe {
                    release(searcher);
                    release(session);
                }
                return fail(format!("Search failed: {hr:#010x}"));
            }
            _ => {
                unsafe {
                    release(searcher);
                    release(session);
                }
                return fail("Search returned no result object".to_string());
            }
        };

        // Result collection + count.
        let collection = match unsafe { disp_invoke(search_result, DISPID_SEARCHRESULT_RESULT, true, &mut []) } {
            Ok(v) if v.vt == VT_DISPATCH => v.data as *mut core::ffi::c_void,
            _ => {
                unsafe {
                    release(search_result);
                    release(searcher);
                    release(session);
                }
                return fail("cannot read search result collection".to_string());
            }
        };
        let count = match unsafe { disp_invoke(collection, DISPID_COLLECTION_COUNT, true, &mut []) } {
            Ok(v) => variant_i4(&v),
            Err(hr) => {
                unsafe {
                    release(collection);
                    release(search_result);
                    release(searcher);
                    release(session);
                }
                return fail(format!("cannot read update count: {hr:#010x}"));
            }
        };

        if count <= 0 {
            unsafe {
                release(collection);
                release(search_result);
                release(searcher);
                release(session);
            }
            return SystemOutcome {
                reboot_required: false,
                message: format!("no updates pending ({count})"),
            };
        }

        // Installer: Updates = collection; Install().
        let installer = match unsafe { disp_invoke(session, DISPID_CREATE_UPDATE_INSTALLER, false, &mut []) } {
            Ok(v) if v.vt == VT_DISPATCH => v.data as *mut core::ffi::c_void,
            _ => {
                unsafe {
                    release(collection);
                    release(search_result);
                    release(searcher);
                    release(session);
                }
                return fail("CreateUpdateInstaller failed".to_string());
            }
        };
        // put_Updates: DISPATCH_PROPERTYPUT (4); rgdispidNamedArgs carries
        // DISPID_PROPERTYPUT (0).
        const DISPID_PROPERTYPUT: i32 = 0;
        let mut coll_arg = VARIANT { vt: VT_DISPATCH, r1: 0, r2: 0, r3: 0, data: collection as u64 };
        let put_updates = unsafe {
            let mut args = [coll_arg];
            args.reverse();
            let mut named = [DISPID_PROPERTYPUT];
            let mut params = DispParams {
                rgvarg: args.as_mut_ptr(),
                rgdispidNamedArgs: named.as_mut_ptr(),
                cArgs: 1,
                cNamedArgs: 1,
            };
            let mut result = VARIANT::EMPTY;
            let mut excep = ExcepInfo { wCode: 0, wReserved: 0, _pad: [0; 48] };
            let mut argerr = 0u32;
            let vtable = installer as *mut *mut core::ffi::c_void;
            let invoke: InvokeFn = std::mem::transmute(*vtable.offset(6));
            invoke(
                installer,
                DISPID_INSTALLER_UPDATES_PUT,
                std::ptr::null(),
                0,
                DISPATCH_PROPERTYPUT,
                &mut params,
                &mut result,
                &mut excep,
                &mut argerr,
            )
        };
        if put_updates < 0 {
            clear_variant(&mut coll_arg);
            unsafe {
                release(installer);
                release(collection);
                release(search_result);
                release(searcher);
                release(session);
            }
            return fail(format!("put_Updates failed: {put_updates:#010x}"));
        }
        // put_Updates succeeded: ownership of `collection` moved into
        // installer.Updates; keep our own ref for the final release.
        let _ = coll_arg;

        let install_result = match unsafe { disp_invoke(installer, DISPID_INSTALLER_INSTALL, false, &mut []) } {
            Ok(v) if v.vt == VT_DISPATCH => v.data as *mut core::ffi::c_void,
            Err(hr) => {
                unsafe {
                    release(installer);
                    release(collection);
                    release(search_result);
                    release(searcher);
                    release(session);
                }
                return fail(format!("Install failed: {hr:#010x}"));
            }
            _ => {
                unsafe {
                    release(installer);
                    release(collection);
                    release(search_result);
                    release(searcher);
                    release(session);
                }
                return fail("Install returned no result object".to_string());
            }
        };

        let reboot = match unsafe { disp_invoke(install_result, DISPID_INSTALLRES_REBOOTREQUIRED, true, &mut []) } {
            Ok(v) => variant_bool(&v),
            Err(_) => false,
        };
        let installed = match unsafe { disp_invoke(install_result, DISPID_INSTALLRES_RESULTCODE, true, &mut []) } {
            Ok(v) => variant_i4(&v),
            Err(_) => -1,
        };

        unsafe {
            release(install_result);
            release(installer);
            release(collection);
            release(search_result);
            release(searcher);
            release(session);
        }
        SystemOutcome {
            reboot_required: reboot,
            message: format!("{count} pending update(s), installer result code {installed}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_end_message_carries_counts_and_reboot() {
        let o = SystemOutcome { reboot_required: true, message: "3 pending update(s), installer result code 2".to_string() };
        let m = phase_end_message(&o);
        assert!(m.contains("3 pending update(s)"), "{m}");
        assert!(m.contains("reboot_required=true"), "{m}");
        assert!(m.starts_with("system:"), "{m}");

        let o2 = SystemOutcome { reboot_required: false, message: "no updates pending (0)".to_string() };
        let m2 = phase_end_message(&o2);
        assert!(m2.contains("reboot_required=false"), "{m2}");
    }

    #[test]
    fn injected_outcome_is_passed_through() {
        let o = SystemOutcome { reboot_required: false, message: "CoInitializeEx failed: 0x80010106".to_string() };
        assert_eq!(run_system_phase(Some(o.clone())), o);
    }

    #[test]
    fn step_name_is_system_update() {
        assert_eq!(phase_step_name(), "system-update");
    }

    #[cfg(windows)]
    #[test]
    fn guid_parse_round_trip() {
        let g = imp::guid_parse("{4CB43D7F-7EEE-4906-8698-60DA1C38F2B4}");
        assert_eq!(g[0], 0x7F);
        assert_eq!(g[1], 0x3D);
        assert_eq!(g[2], 0xB4);
        assert_eq!(g[3], 0x4C);
        // Bytes 10..16 come from the last group verbatim: 60DA1C38F2B4.
        assert_eq!(g[8], 0x98);
        assert_eq!(g[9], 0x86);
        assert_eq!(g[10], 0x60);
        assert_eq!(g[11], 0xDA);
        assert_eq!(g[12], 0x1C);
        assert_eq!(g[13], 0x38);
        assert_eq!(g[14], 0xF2);
        assert_eq!(g[15], 0xB4);
    }
}
