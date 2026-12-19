//! Boot identity.
//!
//! DESIGN.md §4.1 says "Windows `LastBootUpTime`; macOS `kern.boottime`", and the
//! Phase 2 brief allows "GetTickCount64 is a cheaper alternative; pick one and
//! document it."
//!
//! **Choice: `NtQuerySystemInformation(SystemTimeOfDayInformation).BootTime`
//! on Windows.** It returns the boot time as a `LARGE_INTEGER` (100-ns ticks
//! since 1601) that is a *constant for the boot*: every process, before and
//! after a reboot, reads the same value. That is exactly what the lock and the
//! journal need — two reads during one boot must compare equal, and a read
//! after a reboot must differ.
//!
//! `GetTickCount64` was rejected: it returns *uptime* in milliseconds, which
//! changes on every call. Two processes on the same boot would never compare
//! equal (`boot_id == previous`) — the lock would always look stale and the
//! recovery "same boot" test would always fail. It is cheap, but it is not a
//! boot *identity*. The same applies to `LastBootUpTime` read through the
//! wall clock, which jitters by the time between calls.
//!
//! On macOS this is a `#[cfg(target_os = "macos")]` stub (`kern.boottime` via
//! `sysctl` in a later session).

/// A boot identity: the OS boot time, constant for the life of a boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BootId(pub u64);

impl BootId {
    /// Read the current boot ID from the OS.
    pub fn current() -> BootId {
        imp::current()
    }
}

impl std::fmt::Display for BootId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(windows)]
mod imp {
    use super::BootId;

    #[repr(C)]
    struct LargeInteger {
        low: u32,
        high: i32,
    }

    #[repr(C)]
    struct SystemTimeOfDayInformation {
        boot_time: LargeInteger,
        current_time: LargeInteger,
        time_zone_bias: LargeInteger,
        time_zone_id: u32,
        reserved: u32,
        boot_time_bias: u64,
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQuerySystemInformation(
            class: u32,
            info: *mut core::ffi::c_void,
            len: u32,
            returned: *mut u32,
        ) -> i32;
    }

    const SYSTEM_TIME_OF_DAY_INFORMATION: u32 = 3;

    pub fn current() -> BootId {
        let mut info = SystemTimeOfDayInformation {
            boot_time: LargeInteger { low: 0, high: 0 },
            current_time: LargeInteger { low: 0, high: 0 },
            time_zone_bias: LargeInteger { low: 0, high: 0 },
            time_zone_id: 0,
            reserved: 0,
            boot_time_bias: 0,
        };
        // SAFETY: `info` is a correctly sized, zeroed struct for class 3; the
        // call only writes into it. The return status is checked and a failed
        // call yields 0 (a boot ID that never matches, forcing a refresh).
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_TIME_OF_DAY_INFORMATION,
                &mut info as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<SystemTimeOfDayInformation>() as u32,
                std::ptr::null_mut(),
            )
        };
        if status != 0 {
            return BootId(0);
        }
        let v = (info.boot_time.high as u32 as u64) << 32 | info.boot_time.low as u64;
        BootId(v)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::BootId;

    pub fn current() -> BootId {
        // Phase 2 macOS stub: kern.boottime via sysctl. Not compiled on Windows.
        todo!("macOS boot id via sysctl kern.boottime (Phase 2+ macOS session)")
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use super::BootId;

    pub fn current() -> BootId {
        // Linux is explicitly out of scope (DESIGN.md §2). This exists only so
        // the crate can type-check on a non-Windows dev host; it is not a
        // supported platform.
        BootId(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn boot_id_is_readable_and_stable_across_reads() {
        let a = BootId::current();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let b = BootId::current();
        assert_ne!(a.0, 0, "boot time should be non-zero");
        assert_eq!(a, b, "boot id must be constant for one boot");
    }
}
