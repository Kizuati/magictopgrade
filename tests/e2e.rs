//! End-to-end tests driving the real `magictopgrade` binary with a fake
//! `topgrade` shim (a Windows `.cmd` script that echoes and exits 0 or 1).
//!
//! Cover: phase gating, disable-list construction from `[steps]`, config
//! validation rejecting unknown step names, journal round-trip, recovery
//! resume at a phase boundary, crash loop -> poison marker, stale lock,
//! second instance.

use std::path::{Path, PathBuf};
use std::process::Command;

fn exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_magictopgrade"))
}

/// A scratch directory under the OS temp dir, removed on drop.
struct Scratch {
    path: PathBuf,
}
impl Scratch {
    fn new(tag: &str) -> Scratch {
        let mut p = std::env::temp_dir();
        p.push(format!("magictopgrade-e2e-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Scratch { path: p }
    }
    fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Write a fake topgrade `.cmd` shim that prints a marker and exits `code`.
fn fake_topgrade(dir: &Path, code: i32) -> PathBuf {
    let path = dir.join("topgrade.cmd");
    let body = format!(
        "@echo off\r\necho FakeTopgrade running\r\necho FakeTopgrade args=%*\r\nexit /b {code}\r\n"
    );
    std::fs::write(&path, body).unwrap();
    path
}

/// Write a config file into `dir` with an isolated log_dir and the given steps.
fn write_config(dir: &Path, steps: &[(&str, bool)], log_dir: &Path) -> PathBuf {
    let mut s = String::new();
    s.push_str(&format!("log_dir = {:?}\n", log_dir.display().to_string()));
    s.push_str("log_retention_days = 14\n");
    s.push_str("log_verbosity = \"normal\"\n");
    s.push_str("\n[phases]\nper_user = true\nprivileged = true\nhousekeeping = true\nsystem = true\n");
    s.push_str("\n[steps]\n");
    for (k, v) in steps {
        s.push_str(&format!("{:?} = {}\n", k, v));
    }
    s.push_str("\n[system_update]\nallow_reboot = false\n");
    s.push_str("\n[cleanup]\nenabled = true\ntopgrade_cleanup = true\nmax_log_files = 30\nmax_backups = 5\nremove_installers = true\n");
    s.push_str("\n[notifications]\ndigest = true\non_failure = true\n");
    let p = dir.join("config.toml");
    std::fs::write(&p, s).unwrap();
    p
}

/// Run magictopgrade with a given config and fake topgrade, in isolated temp.
fn run_bin(cfg: &Path, state: &Path, fake: &Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(exe());
    cmd.arg("--config").arg(cfg);
    cmd.arg("--state-dir").arg(state);
    cmd.args(extra);
    cmd.env("TOPGRADE_BIN", fake);
    cmd.env("XDG_CONFIG_HOME", state); // don't touch the real user config
    // Isolate the temp dir so housekeeping's %TEMP%\WinGet cleanup never
    // touches the real user's temp files.
    let tmp = state.with_extension("e2e-temp");
    let _ = std::fs::create_dir_all(&tmp);
    cmd.env("TEMP", &tmp);
    cmd.env("TMP", &tmp);
    cmd.output().unwrap()
}

const STEPS: &[(&str, bool)] = &[("winget", true), ("node", true), ("brew_formula", true), ("brew_cask", true)];

#[test]
fn json_run_completes_all_phases_with_fake_topgrade() {
    let sc = Scratch::new("json-run");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    let out = run_bin(&cfg, &state, &fake, &["--json", "run"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("stdout must be JSON");
    assert_eq!(parsed["status"], "complete", "json: {parsed}");
    // all four phases appear
    let phases = parsed["phases"].as_array().unwrap();
    assert_eq!(phases.len(), 4, "expected 4 phases, got {phases:?}");
    assert_eq!(parsed["run_id"].as_str().unwrap().starts_with("run-"), true);
}

#[test]
fn journal_has_run_start_phase_ends_and_terminal_run_end() {
    let sc = Scratch::new("journal-shape");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    let _ = run_bin(&cfg, &state, &fake, &["run"]);
    let text = std::fs::read_to_string(log_dir.join("journal.ndjson")).unwrap();
    let entries: Vec<serde_json::Value> =
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let events: Vec<&str> = entries.iter().map(|e| e["event"].as_str().unwrap()).collect();
    assert!(events.contains(&"run_start"));
    assert!(events.contains(&"phase_start"));
    assert!(events.contains(&"phase_end"));
    assert!(events.contains(&"run_end"));
    let run_end = entries.iter().find(|e| e["event"] == "run_end").unwrap();
    assert_eq!(run_end["status"], "complete");
    // every entry has the schema fields (ts, run_id, boot_id, event)
    for e in &entries {
        assert!(e["ts"].is_string());
        assert!(e["run_id"].is_string());
        assert!(e["boot_id"].is_number());
        assert!(e["event"].is_string());
    }
}

#[test]
fn disable_list_in_generated_topgrade_config_is_from_steps() {
    let sc = Scratch::new("disable-list");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    // winget enabled, node disabled
    let cfg = write_config(sc.path(), &[("winget", true), ("node", false)], &log_dir);

    let _ = run_bin(&cfg, &state, &fake, &["run"]);
    let gen = std::fs::read_to_string(state.join("topgrade-per_user.toml")).expect("generated config");
    let disable_line = gen.lines().find(|l| l.starts_with("disable")).unwrap();
    assert!(disable_line.contains("\"node\""), "disabled node missing: {disable_line}");
    // winget is enabled but its classification is Privileged, so per_user
    // must disable it. (The privileged phase now runs via the elevation
    // helper, not a parent-written config, so its config is not checked here.)
    assert!(disable_line.contains("\"winget\""), "privileged winget leaked into per_user: {disable_line}");
    for a in ["\"system\"", "\"restarts\"", "\"self_update\""] {
        assert!(disable_line.contains(a), "always-disabled {a} missing: {disable_line}");
    }
    for k in ["assume_yes = true", "ask_retry = false", "notify_end = \"never\""] {
        assert!(gen.contains(k), "missing {k} in generated config:\n{gen}");
    }
}

#[test]
fn config_check_rejects_unknown_step_name() {
    let sc = Scratch::new("unknown-step");
    let log_dir = sc.path().join("logs");
    let cfg = write_config(sc.path(), &[("npm", true)], &log_dir);

    let out = Command::new(exe()).arg("--config").arg(&cfg).arg("config").arg("check").output().unwrap();
    assert!(!out.status.success(), "config check must fail on unknown step");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("npm"), "error must name the offending key: {stderr}");
}

#[test]
fn config_check_accepts_valid_config() {
    let sc = Scratch::new("valid-config");
    let log_dir = sc.path().join("logs");
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    let out = Command::new(exe()).arg("--config").arg(&cfg).arg("config").arg("check").output().unwrap();
    assert!(out.status.success(), "valid config must pass: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn failed_topgrade_phase_stops_the_run_and_records_failure() {
    let sc = Scratch::new("phase-fail");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    // fake topgrade exits 1 -> per_user fails -> privileged must not start
    let fake = fake_topgrade(sc.path(), 1);
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    let out = run_bin(&cfg, &state, &fake, &["--json", "run"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("json stdout");
    assert_eq!(parsed["status"], "failed", "run should fail: {parsed}");
    // only per_user ran; privileged did not
    let phases = parsed["phases"].as_array().unwrap();
    assert!(phases.iter().any(|p| p["phase"] == "per_user" && p["status"] == "failed"));
    assert!(!phases.iter().any(|p| p["phase"] == "privileged"), "privileged must not run after failed per_user");

    let text = std::fs::read_to_string(log_dir.join("journal.ndjson")).unwrap();
    let entries: Vec<serde_json::Value> =
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let run_end = entries.iter().find(|e| e["event"] == "run_end").unwrap();
    assert_eq!(run_end["status"], "failed");
}

#[test]
fn recovery_resumes_at_phase_boundary_after_crash() {
    let sc = Scratch::new("recovery");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    // Seed an unterminated run: run_start, per_user start+complete, no run_end.
    std::fs::create_dir_all(&log_dir).unwrap();
    let boot = boot_id_now();
    let journal = log_dir.join("journal.ndjson");
    let seed = format!(
        "{{\"ts\":\"2026-01-01T00:00:00.000Z\",\"run_id\":\"run-seeded\",\"boot_id\":{boot},\"event\":\"run_start\"}}\n\
         {{\"ts\":\"2026-01-01T00:00:01.000Z\",\"run_id\":\"run-seeded\",\"boot_id\":{boot},\"event\":\"phase_start\",\"phase\":\"per_user\"}}\n\
         {{\"ts\":\"2026-01-01T00:00:02.000Z\",\"run_id\":\"run-seeded\",\"boot_id\":{boot},\"event\":\"phase_end\",\"phase\":\"per_user\",\"status\":\"complete\"}}\n"
    );
    std::fs::write(&journal, seed).unwrap();

    let out = run_bin(&cfg, &state, &fake, &["--json", "run"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("json stdout");
    assert_eq!(parsed["run_id"], "run-seeded");
    assert_eq!(parsed["resumed"], true);
    // per_user must NOT be in the phase outcomes (already terminal)
    let phases = parsed["phases"].as_array().unwrap();
    assert!(!phases.iter().any(|p| p["phase"] == "per_user"), "terminal per_user must not rerun");
    assert!(phases.iter().any(|p| p["phase"] == "privileged"), "privileged should resume");

    // resumed entries carry the same boot ID as the crashed run's entries
    let text = std::fs::read_to_string(&journal).unwrap();
    let entries: Vec<serde_json::Value> =
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let resumed = entries.iter().find(|e| e["event"] == "resumed").unwrap();
    assert_eq!(resumed["boot_id"].as_u64(), Some(boot), "resumed boot_id must match the crashed run's");
    let seeded: Vec<_> = entries.iter().filter(|e| e["run_id"] == "run-seeded").collect();
    assert!(seeded.iter().all(|e| e["boot_id"].as_u64() == Some(boot)), "seeded entries use {boot}");
    assert!(seeded.iter().any(|e| e["event"] == "resumed"), "resumed entry recorded under run-seeded");

    // resumed event recorded
    assert!(text.contains("\"event\":\"resumed\""), "journal must record resumed");
}

#[test]
fn second_instance_exits_zero_and_journals_nothing_new() {
    let sc = Scratch::new("second-instance");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    // Simulate a live holder: our own PID (alive) on the current boot.
    std::fs::create_dir_all(&log_dir).unwrap();
    let boot = boot_id_now();
    std::fs::write(
        log_dir.join("magictopgrade.lock"),
        format!("{{\"pid\":{},\"boot_id\":{boot}}}", std::process::id()),
    )
    .unwrap();

    let out = run_bin(&cfg, &state, &fake, &["--json", "run"]);
    assert!(out.status.success(), "second instance must exit 0");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["status"], "skipped");
    // no journal file was created by the second instance
    let jtext = std::fs::read_to_string(log_dir.join("journal.ndjson")).unwrap_or_default();
    assert!(!jtext.contains("run_start"), "second instance must not start a run:\n{jtext}");
}

#[test]
fn stale_lock_is_recovered() {
    let sc = Scratch::new("stale-lock");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    std::fs::create_dir_all(&log_dir).unwrap();
    // Dead PID, different boot.
    std::fs::write(
        log_dir.join("magictopgrade.lock"),
        "{\"pid\":4000000,\"boot_id\":1}".to_string(),
    )
    .unwrap();

    let out = run_bin(&cfg, &state, &fake, &["--json", "run"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("json");
    assert_eq!(parsed["status"], "complete", "stale lock must be recovered: {parsed}");
    // the lock is gone after a clean run
    assert!(!log_dir.join("magictopgrade.lock").exists(), "lock should be released");
}

#[test]
fn poison_marker_skips_step_that_failed_on_two_boots() {
    let sc = Scratch::new("poison");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    // Seed the journal with the same (phase, step) failing on two distinct
    // boots, and a fresh unterminated run for this boot.
    std::fs::create_dir_all(&log_dir).unwrap();
    let boot = boot_id_now();
    let journal = log_dir.join("journal.ndjson");
    let seed = format!(
        "{{\"ts\":\"2026-01-01T00:00:00.000Z\",\"run_id\":\"old1\",\"boot_id\":100,\"event\":\"run_start\"}}\n\
         {{\"ts\":\"2026-01-01T00:00:01.000Z\",\"run_id\":\"old1\",\"boot_id\":100,\"event\":\"step_result\",\"phase\":\"per_user\",\"step\":\"topgrade-per_user\",\"exit_code\":1}}\n\
         {{\"ts\":\"2026-01-01T00:00:02.000Z\",\"run_id\":\"old1\",\"boot_id\":100,\"event\":\"run_end\",\"status\":\"failed\"}}\n\
         {{\"ts\":\"2026-02-01T00:00:00.000Z\",\"run_id\":\"old2\",\"boot_id\":200,\"event\":\"run_start\"}}\n\
         {{\"ts\":\"2026-02-01T00:00:01.000Z\",\"run_id\":\"old2\",\"boot_id\":200,\"event\":\"step_result\",\"phase\":\"per_user\",\"step\":\"topgrade-per_user\",\"exit_code\":1}}\n\
         {{\"ts\":\"2026-02-01T00:00:02.000Z\",\"run_id\":\"old2\",\"boot_id\":200,\"event\":\"run_end\",\"status\":\"failed\"}}\n"
    );
    std::fs::write(&journal, seed).unwrap();

    let out = run_bin(&cfg, &state, &fake, &["--json", "run"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("json");
    // per_user must be skipped as poisoned and the run still complete.
    assert_eq!(parsed["status"], "complete", "run should complete with poisoned step skipped: {parsed}");
    let phases = parsed["phases"].as_array().unwrap();
    assert!(phases.iter().any(|p| p["phase"] == "per_user" && p["status"] == "skipped"), "per_user should be skipped: {phases:?}");

    let text = std::fs::read_to_string(&journal).unwrap();
    assert!(text.contains("skipped: repeated failure"), "journal must record the poison skip");
    // The poison-seed used other boots (100/200); the new run's entries use the
    // current boot.
    let current = format!("\"boot_id\":{boot}");
    let parsed_entries: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(parsed_entries.iter().any(|e| e["event"] == "run_end" && e["boot_id"].as_u64() == Some(boot)), "{current}");
}

#[test]
fn crash_loop_writes_recovery_abort_after_budget_exhausted() {
    let sc = Scratch::new("crash-loop");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    // Seed: unterminated run that was ALREADY resumed once this boot.
    std::fs::create_dir_all(&log_dir).unwrap();
    let boot = boot_id_now();
    let journal = log_dir.join("journal.ndjson");
    let seed = format!(
        "{{\"ts\":\"2026-01-01T00:00:00.000Z\",\"run_id\":\"run-loop\",\"boot_id\":{boot},\"event\":\"run_start\"}}\n\
         {{\"ts\":\"2026-01-01T00:00:01.000Z\",\"run_id\":\"run-loop\",\"boot_id\":{boot},\"event\":\"resumed\"}}\n\
         {{\"ts\":\"2026-01-01T00:00:02.000Z\",\"run_id\":\"run-loop\",\"boot_id\":{boot},\"event\":\"phase_start\",\"phase\":\"per_user\"}}\n"
    );
    std::fs::write(&journal, seed).unwrap();

    let out = run_bin(&cfg, &state, &fake, &["--json", "run"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("json");
    assert_eq!(parsed["status"], "recovery_abort", "budget exhausted -> recovery_abort: {parsed}");

    let text = std::fs::read_to_string(&journal).unwrap();
    assert!(text.contains("\"event\":\"recovery_abort\""), "journal must record recovery_abort");
}

#[test]
fn privileged_skipped_when_helper_unreachable() {
    let sc = Scratch::new("no-helper");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    let out = run_bin(
        &cfg,
        &state,
        &fake,
        &["--helper-pipe", r"\\.\pipe\magictopgrade-e2e-no-such-pipe", "--json", "run"],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("json");
    assert_eq!(parsed["status"], "complete", "run should complete without helper: {parsed}");
    let phases = parsed["phases"].as_array().unwrap();
    assert!(
        phases.iter().any(|p| p["phase"] == "privileged" && p["status"] == "skipped"),
        "privileged should be skipped when helper is unreachable: {phases:?}"
    );
    let text = std::fs::read_to_string(log_dir.join("journal.ndjson")).unwrap();
    assert!(text.contains("privileged: skipped (helper not installed)"), "journal must record the skip");
}

#[test]
fn dry_run_does_not_execute_topgrade() {
    let sc = Scratch::new("dry-run");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    // A fake that would fail loudly if executed would still exit 0; use a
    // marker file to detect execution instead.
    let marker = sc.path().join("executed.marker");
    let fake = sc.path().join("topgrade.cmd");
    std::fs::write(
        &fake,
        format!("@echo off\r\necho x > {:?}\r\nexit /b 0\r\n", marker.display().to_string()),
    )
    .unwrap();
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    let _ = run_bin(&cfg, &state, &fake, &["--dry-run", "run"]);
    assert!(!marker.exists(), "dry-run must not execute topgrade");
}

/// Current boot ID via the same Win32 call the binary uses: the constant
/// boot time from `NtQuerySystemInformation(SystemTimeOfDayInformation)`.
fn boot_id_now() -> u64 {
    #[cfg(windows)]
    unsafe {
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
        let mut info = SystemTimeOfDayInformation {
            boot_time: LargeInteger { low: 0, high: 0 },
            current_time: LargeInteger { low: 0, high: 0 },
            time_zone_bias: LargeInteger { low: 0, high: 0 },
            time_zone_id: 0,
            reserved: 0,
            boot_time_bias: 0,
        };
        let status = NtQuerySystemInformation(
            3,
            &mut info as *mut _ as *mut core::ffi::c_void,
            std::mem::size_of::<SystemTimeOfDayInformation>() as u32,
            std::ptr::null_mut(),
        );
        if status != 0 {
            return 0;
        }
        (info.boot_time.high as u32 as u64) << 32 | info.boot_time.low as u64
    }
    #[cfg(not(windows))]
    0
}

// ---------------------------------------------------------------------------
// Phase 4: housekeeping
// ---------------------------------------------------------------------------

/// Last `phase_end` message for `phase` in the journal.
fn journal_phase_end(log_dir: &Path, phase: &str) -> String {
    let text = std::fs::read_to_string(log_dir.join("journal.ndjson")).unwrap();
    let entries: Vec<serde_json::Value> =
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    entries
        .iter()
        .rev()
        .find(|e| e["event"] == "phase_end" && e["phase"] == phase)
        .and_then(|e| e["message"].as_str())
        .unwrap_or("")
        .to_string()
}

/// Copy the base config with a modified `[cleanup]` block.
fn cleanup_variant(cfg: &Path, enabled: bool, remove_installers: bool) -> PathBuf {
    let text = std::fs::read_to_string(cfg).unwrap();
    let old = "[cleanup]\nenabled = true\ntopgrade_cleanup = true\nmax_log_files = 30\nmax_backups = 5\nremove_installers = true\n";
    assert!(text.contains(old), "base config cleanup block changed");
    let new = format!(
        "[cleanup]\nenabled = {enabled}\ntopgrade_cleanup = true\nmax_log_files = 30\nmax_backups = 5\nremove_installers = {remove_installers}\n"
    );
    let p = cfg.with_file_name("config-cleanup.toml");
    std::fs::write(&p, text.replace(old, &new)).unwrap();
    p
}

#[test]
fn housekeeping_runs_after_privileged_and_journals_summary() {
    let sc = Scratch::new("hk-real");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let cfg = write_config(sc.path(), STEPS, &log_dir);

    let out = run_bin(&cfg, &state, &fake, &["--json", "run"]);
    let parsed: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    assert_eq!(parsed["status"], "complete", "{parsed}");
    let phases = parsed["phases"].as_array().unwrap();
    let order: Vec<&str> = phases.iter().map(|p| p["phase"].as_str().unwrap()).collect();
    assert_eq!(order, vec!["per_user", "privileged", "housekeeping", "system"], "{order:?}");
    let hk = phases.iter().find(|p| p["phase"] == "housekeeping").unwrap();
    assert_eq!(hk["status"], "complete", "{hk}");

    let text = std::fs::read_to_string(log_dir.join("journal.ndjson")).unwrap();
    let entries: Vec<serde_json::Value> =
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let hk_end = entries
        .iter()
        .find(|e| e["event"] == "phase_end" && e["phase"] == "housekeeping")
        .expect("housekeeping phase_end");
    let msg = hk_end["message"].as_str().unwrap_or("");
    assert!(msg.contains("logs_deleted="), "{msg}");
    assert!(msg.contains("logs_rotated="), "{msg}");
    assert!(msg.contains("installers_removed="), "{msg}");
    assert!(msg.contains("backups=none (not implemented)"), "{msg}");
    assert_eq!(hk_end["status"], "complete", "{hk_end}");
    // The topgrade cleanup line is captured as a step_result for `cleanup`.
    assert!(
        entries.iter().any(|e| e["event"] == "step_result"
            && e["phase"] == "housekeeping"
            && e["step"] == "cleanup"),
        "missing cleanup step_result"
    );
    // Backups no-op is journaled.
    assert!(entries.iter().any(|e| e["event"] == "skipped"
        && e["message"].as_str().unwrap_or("").contains("backups: none (not implemented)")));
    // Phase logs were rotated to numbered files (base name no longer present).
    assert!(!log_dir.join("per_user.out.log").exists(), "current log should be rotated");
    assert!(log_dir.join("per_user.out.1.log").exists(), "rotated log missing");
}

#[test]
fn housekeeping_enabled_false_short_circuits() {
    let sc = Scratch::new("hk-disabled");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let base = write_config(sc.path(), STEPS, &log_dir);
    let cfg = cleanup_variant(&base, false, true);

    let out = run_bin(&cfg, &state, &fake, &["--json", "run"]);
    let parsed: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    assert_eq!(parsed["status"], "complete", "{parsed}");
    let hk = parsed["phases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["phase"] == "housekeeping")
        .unwrap()
        .clone();
    assert_eq!(hk["status"], "complete", "{hk}");

    let text = std::fs::read_to_string(log_dir.join("journal.ndjson")).unwrap();
    assert!(text.contains("housekeeping: skipped (cleanup disabled)"));
    let entries: Vec<serde_json::Value> =
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let end = entries
        .iter()
        .find(|e| e["event"] == "phase_end" && e["phase"] == "housekeeping")
        .unwrap();
    assert!(
        end["message"].as_str().unwrap_or("").contains("cleanup disabled"),
        "{end}"
    );
    // No rotation happened.
    assert!(log_dir.join("per_user.out.log").exists());
    assert!(!log_dir.join("per_user.out.1.log").exists());
}

#[test]
fn housekeeping_remove_installers_false_does_not_delete_temp_winget() {
    let sc = Scratch::new("hk-noinstallers");
    let log_dir = sc.path().join("logs");
    let state = sc.path().join("state");
    let fake = fake_topgrade(sc.path(), 0);
    let base = write_config(sc.path(), STEPS, &log_dir);

    // Seed %TEMP%\WinGet in the isolated child temp dir.
    let tmp = state.with_extension("e2e-temp");
    let seed = |name: &str| {
        let wg = tmp.join("WinGet");
        std::fs::create_dir_all(&wg).unwrap();
        let f = wg.join(name);
        std::fs::write(&f, b"x").unwrap();
    };

    // remove_installers = false -> file survives, removed count is 0.
    let cfg_off = cleanup_variant(&base, true, false);
    seed("keep-off.msi");
    let out = run_bin(&cfg_off, &state, &fake, &["--json", "run"]);
    let parsed: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    assert_eq!(parsed["status"], "complete", "{parsed}");
    let hk_off_end = journal_phase_end(&log_dir, "housekeeping");
    assert!(hk_off_end.contains("installers_removed=0"), "{hk_off_end}");
    assert!(tmp.join("WinGet").join("keep-off.msi").exists(), "remove_installers=false must not delete");

    // remove_installers = true -> %TEMP%\WinGet is cleared.
    let cfg_on = cleanup_variant(&base, true, true);
    seed("go-on.msi");
    let out2 = run_bin(&cfg_on, &state, &fake, &["--json", "run"]);
    let parsed2: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&out2.stdout)).expect("json");
    let hk2 = parsed2["phases"].as_array().unwrap().iter().find(|p| p["phase"] == "housekeeping").unwrap();
    assert_eq!(hk2["status"], "complete", "{hk2}");
    let msg = journal_phase_end(&log_dir, "housekeeping");
    assert!(msg.contains("installers_removed=2"), "expected 2 removed, got: {msg}");
    assert!(!tmp.join("WinGet").join("keep-off.msi").exists());
    assert!(!tmp.join("WinGet").join("go-on.msi").exists());
    assert!(tmp.join("WinGet").exists(), "the WinGet dir itself stays");
}

#[test]
fn config_check_print_default_matches_generated_first_run_file() {
    let sc = Scratch::new("print-default");
    let state = sc.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    // `--print-default` prints the default config and touches nothing.
    let out = Command::new(exe())
        .args(["config", "check", "--print-default"])
        .env("XDG_CONFIG_HOME", &state)
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let printed = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(printed.contains("assume_yes = true"), "{printed}");
    assert!(printed.contains("[cleanup]"), "{printed}");
    assert!(printed.contains("max_log_files = 30"), "{printed}");
    assert!(!state.join("magictopgrade").exists(), "--print-default must not create a config");

    // `config check` on a missing config fails without creating it either.
    let out = Command::new(exe())
        .args(["config", "check"])
        .env("XDG_CONFIG_HOME", &state)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!state.join("magictopgrade").exists());

    // Writing the printed text as the config validates OK.
    let cfg_dir = state.join("magictopgrade");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let cfg = cfg_dir.join("config.toml");
    let tmp_logs = sc.path().join("logs");
    let text = printed.replace("~/.local/state/magictopgrade/logs", &tmp_logs.display().to_string().replace('\\', "/"));
    std::fs::write(&cfg, text).unwrap();
    let out = Command::new(exe())
        .args(["config", "check"])
        .env("XDG_CONFIG_HOME", &state)
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("config OK"));

    // Unknown key in the config is still a hard error.
    let mut bad = std::fs::read_to_string(&cfg).unwrap();
    bad.push_str("\n[stepz]\nnode = true\n");
    std::fs::write(&cfg, bad).unwrap();
    let out = Command::new(exe())
        .args(["config", "check"])
        .env("XDG_CONFIG_HOME", &state)
        .output()
        .unwrap();
    assert!(!out.status.success(), "unknown table must be rejected");
}

