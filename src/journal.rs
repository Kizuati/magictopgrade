//! Append-only NDJSON journal under `log_dir` — the source of truth for run
//! state (DESIGN.md §4.1).
//!
//! One JSON object per line:
//! `{ ts, run_id, boot_id, event, phase, step, exit_code, duration_ms, message }`
//!
//! `phase`, `step`, `exit_code`, `duration_ms` are optional (absent from events
//! where they do not apply). `run_end` carries `"status": "complete"` and is the
//! terminal record.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::phases::Phase;

/// The event vocabulary (Phase 2 brief).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    RunStart,
    PhaseStart,
    PhaseEnd,
    StepResult,
    RunEnd,
    Skipped,
    Resumed,
    RecoveryAbort,
}

/// Terminal status of a phase, and of the run (on `run_end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Complete,
    Failed,
    Skipped,
}

/// One journal line.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    /// RFC 3339 UTC timestamp, millisecond precision.
    pub ts: String,
    pub run_id: String,
    pub boot_id: u64,
    pub event: Event,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Only on `run_end` / `phase_end` / `skipped`: terminal status.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    /// Only on `phase_end` for the `system` phase: whether a reboot is now
    /// required (magictopgrade never reboots itself). Defaults to false so
    /// old journals still parse.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reboot_required: bool,
}

impl Entry {
    pub fn new(run_id: &str, boot_id: u64, event: Event) -> Entry {
        Entry {
            ts: now_rfc3339(),
            run_id: run_id.to_string(),
            boot_id,
            event,
            phase: None,
            step: None,
            exit_code: None,
            duration_ms: None,
            message: None,
            status: None,
            reboot_required: false,
        }
    }

    pub fn phase(mut self, p: Phase) -> Self {
        self.phase = Some(p.as_str().to_string());
        self
    }
    pub fn step(mut self, s: &str) -> Self {
        self.step = Some(s.to_string());
        self
    }
    pub fn exit_code(mut self, c: i32) -> Self {
        self.exit_code = Some(c);
        self
    }
    pub fn duration_ms(mut self, d: u64) -> Self {
        self.duration_ms = Some(d);
        self
    }
    pub fn message(mut self, m: impl Into<String>) -> Self {
        self.message = Some(m.into());
        self
    }
    pub fn status(mut self, s: Status) -> Self {
        self.status = Some(s);
        self
    }
    /// Set `reboot_required = true` (system phase only).
    pub fn reboot_required(mut self) -> Self {
        self.reboot_required = true;
        self
    }
}

/// RFC 3339 UTC with milliseconds, e.g. `2026-12-19T17:30:00.123Z`.
///
/// std-only (no chrono): the civil-date conversion is Howard Hinnant's
/// `days_from_civil` inverse.
pub fn now_rfc3339() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let millis = now.subsec_millis();
    let (y, mo, d, h, mi, s) = civil_from_unix(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{millis:03}Z")
}

/// Convert Unix seconds to (year, month, day, hour, minute, second) UTC.
fn civil_from_unix(secs: u64) -> (i32, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let h = (rem / 3600) as u32;
    let mi = ((rem % 3600) / 60) as u32;
    let s = (rem % 60) as u32;

    // Howard Hinnant: days from civil epoch 1970-01-01.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m, d, h, mi, s)
}

// ---------------------------------------------------------------------------
// Journal file
// ---------------------------------------------------------------------------

/// The append-only journal file under `log_dir`.
#[derive(Debug, Clone)]
pub struct Journal {
    path: PathBuf,
}

impl Journal {
    /// Open/create the journal at `<log_dir>/journal.ndjson`.
    pub fn open(log_dir: &Path) -> std::io::Result<Journal> {
        std::fs::create_dir_all(log_dir)?;
        let path = log_dir.join("journal.ndjson");
        // Touch the file so it exists even before the first append.
        OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Journal { path })
    }

    /// Append one entry as a single NDJSON line. Never rewrites the file.
    pub fn append(&self, entry: &Entry) -> std::io::Result<()> {
        let mut f = OpenOptions::new().create(true).append(true).open(&self.path)?;
        let line = serde_json::to_string(entry)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        writeln!(f, "{line}")?;
        f.flush()?;
        Ok(())
    }

    /// Read every entry, in order. A malformed line is skipped (and reported),
    /// because the journal is append-only and a torn final line must not make
    /// recovery impossible.
    pub fn read_all(&self) -> std::io::Result<(Vec<Entry>, Vec<String>)> {
        let text = std::fs::read_to_string(&self.path)?;
        let mut entries = Vec::new();
        let mut bad = Vec::new();
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Entry>(line) {
                Ok(e) => entries.push(e),
                Err(e) => bad.push(format!("line {}: {e}", i + 1)),
            }
        }
        Ok((entries, bad))
    }
}

// ---------------------------------------------------------------------------
// Derived run view
// ---------------------------------------------------------------------------

/// Per-phase terminal state derived from the journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseState {
    pub started: bool,
    pub ended: Option<Status>,
    pub failed_step: Option<String>,
}

impl PhaseState {
    pub fn is_terminal(&self) -> bool {
        self.ended.is_some()
    }
}

/// A run as reconstructed from the journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunView {
    pub run_id: String,
    pub boot_id: u64,
    pub phases: std::collections::BTreeMap<String, PhaseState>,
    pub ended: Option<Status>,
    pub resumed: bool,
    pub recovery_aborts: u32,
}

impl RunView {
    /// Apply one entry to the view (in journal order).
    pub fn apply(&mut self, e: &Entry) {
        match e.event {
            Event::Resumed => self.resumed = true,
            Event::RecoveryAbort => self.recovery_aborts += 1,
            Event::RunEnd => self.ended = e.status,
            Event::PhaseStart => {
                if let Some(p) = &e.phase {
                    let s = self.phases.entry(p.clone()).or_insert(PhaseState {
                        started: false,
                        ended: None,
                        failed_step: None,
                    });
                    s.started = true;
                }
            }
            Event::PhaseEnd => {
                if let Some(p) = &e.phase {
                    let s = self.phases.entry(p.clone()).or_insert(PhaseState {
                        started: false,
                        ended: None,
                        failed_step: None,
                    });
                    s.ended = e.status;
                }
            }
            Event::StepResult => {
                if let Some(p) = &e.phase {
                    if e.exit_code != Some(0) {
                        let s = self.phases.entry(p.clone()).or_insert(PhaseState {
                            started: false,
                            ended: None,
                            failed_step: None,
                        });
                        s.failed_step = e.step.clone();
                    }
                }
            }
            Event::RunStart | Event::Skipped => {}
        }
    }
}

/// Fold the journal into per-run views, newest last (journal order).
pub fn build_runs(entries: &[Entry]) -> Vec<RunView> {
    let mut runs: Vec<RunView> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for e in entries {
        if e.event == Event::RunStart {
            let idx = runs.len();
            index.insert(e.run_id.clone(), idx);
            runs.push(RunView {
                run_id: e.run_id.clone(),
                boot_id: e.boot_id,
                phases: Default::default(),
                ended: None,
                resumed: false,
                recovery_aborts: 0,
            });
        }
    }
    for e in entries {
        if let Some(&idx) = index.get(&e.run_id) {
            runs[idx].apply(e);
        }
    }
    runs
}

/// Fold the journal into views, newest last, with the run id as key.
pub fn latest_unterminated(entries: &[Entry]) -> Option<RunView> {
    build_runs(entries).into_iter().rev().find(|r| r.ended.is_none())
}

// ---------------------------------------------------------------------------
// Recovery decisions (pure functions over the journal)
// ---------------------------------------------------------------------------

/// What the recovery entry point should do, from the journal + current boot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovery {
    /// No unterminated run: start a fresh run.
    Fresh,
    /// Resume the given run at the first phase without terminal state.
    Resume { run_id: String, start_phase: Phase },
    /// Resume budget exhausted (more than one automatic resume this boot).
    Abort { run_id: String, reason: String },
}

/// Decide what to do on launch (DESIGN.md §4.2).
///
/// - No unterminated run -> `Fresh`.
/// - Unterminated run, same boot, already resumed this boot -> `Abort`.
/// - Unterminated run, same boot -> `Resume` at the first non-terminal phase.
/// - Unterminated run, previous boot -> `Resume` at the first non-terminal phase
///   (the "died in system phase, boot advanced" rule is stubbed in the caller).
pub fn decide_recovery(entries: &[Entry], current_boot: u64) -> Recovery {
    let Some(run) = latest_unterminated(entries) else {
        return Recovery::Fresh;
    };

    if run.boot_id == current_boot && run.resumed {
        return Recovery::Abort {
            run_id: run.run_id.clone(),
            reason: "already resumed once this boot".to_string(),
        };
    }

    let start_phase = first_non_terminal_phase(&run);
    Recovery::Resume { run_id: run.run_id.clone(), start_phase }
}

/// First phase (in fixed order) without terminal state.
pub fn first_non_terminal_phase(run: &RunView) -> Phase {
    for p in Phase::all() {
        let s = run.phases.get(p.as_str());
        let terminal = s.map(|s| s.is_terminal()).unwrap_or(false);
        if !terminal {
            return *p;
        }
    }
    // All four ended but the run did not: resume at the last phase.
    Phase::System
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_journal() -> (crate::testutil::TempDir, Journal) {
        let d = crate::testutil::TempDir::new().unwrap();
        let j = Journal::open(d.path()).unwrap();
        (d, j)
    }

    #[test]
    fn append_and_read_roundtrip() {
        let (_d, j) = tmp_journal();
        let e = Entry::new("run-1", 12345, Event::RunStart).message("hello");
        j.append(&e).unwrap();
        let (entries, bad) = j.read_all().unwrap();
        assert!(bad.is_empty());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0], e);
    }

    #[test]
    fn full_run_roundtrip_and_terminal_record() {
        let (_d, j) = tmp_journal();
        let id = "run-42";
        let boot = 999;
        j.append(&Entry::new(id, boot, Event::RunStart)).unwrap();
        for p in Phase::all() {
            j.append(&Entry::new(id, boot, Event::PhaseStart).phase(*p)).unwrap();
            j.append(&Entry::new(id, boot, Event::PhaseEnd).phase(*p).status(Status::Complete))
                .unwrap();
        }
        j.append(&Entry::new(id, boot, Event::RunEnd).status(Status::Complete)).unwrap();

        let (entries, bad) = j.read_all().unwrap();
        assert!(bad.is_empty());
        let runs = build_runs(&entries);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].ended, Some(Status::Complete));
        assert!(runs[0].phases.values().all(|p| p.ended == Some(Status::Complete)));
        assert!(latest_unterminated(&entries).is_none());
    }

    #[test]
    fn unterminated_run_is_found() {
        let (_d, j) = tmp_journal();
        j.append(&Entry::new("r1", 1, Event::RunStart)).unwrap();
        j.append(&Entry::new("r1", 1, Event::PhaseStart).phase(Phase::PerUser)).unwrap();
        j.append(&Entry::new("r1", 1, Event::PhaseEnd).phase(Phase::PerUser).status(Status::Complete))
            .unwrap();
        let (entries, _) = j.read_all().unwrap();
        let u = latest_unterminated(&entries).unwrap();
        assert_eq!(u.run_id, "r1");
        assert_eq!(first_non_terminal_phase(&u), Phase::Privileged);
    }

    #[test]
    fn recovery_fresh_when_no_unterminated_run() {
        let (_d, j) = tmp_journal();
        j.append(&Entry::new("r1", 1, Event::RunStart)).unwrap();
        j.append(&Entry::new("r1", 1, Event::RunEnd).status(Status::Complete)).unwrap();
        let (entries, _) = j.read_all().unwrap();
        assert_eq!(decide_recovery(&entries, 1), Recovery::Fresh);
    }

    #[test]
    fn recovery_resumes_at_phase_boundary() {
        let (_d, j) = tmp_journal();
        j.append(&Entry::new("r1", 1, Event::RunStart)).unwrap();
        j.append(&Entry::new("r1", 1, Event::PhaseStart).phase(Phase::PerUser)).unwrap();
        j.append(&Entry::new("r1", 1, Event::PhaseEnd).phase(Phase::PerUser).status(Status::Complete))
            .unwrap();
        let (entries, _) = j.read_all().unwrap();
        match decide_recovery(&entries, 1) {
            Recovery::Resume { run_id, start_phase } => {
                assert_eq!(run_id, "r1");
                assert_eq!(start_phase, Phase::Privileged);
            }
            other => panic!("expected Resume, got {other:?}"),
        }
    }

    #[test]
    fn recovery_aborts_after_one_resume_same_boot() {
        let (_d, j) = tmp_journal();
        j.append(&Entry::new("r1", 1, Event::RunStart)).unwrap();
        j.append(&Entry::new("r1", 1, Event::Resumed)).unwrap();
        let (entries, _) = j.read_all().unwrap();
        match decide_recovery(&entries, 1) {
            Recovery::Abort { .. } => {}
            other => panic!("expected Abort, got {other:?}"),
        }
    }

    #[test]
    fn malformed_line_is_skipped_not_fatal() {
        let d = crate::testutil::TempDir::new().unwrap();
        let path = d.path().join("journal.ndjson");
        std::fs::write(
            &path,
            "{\"ts\":\"x\",\"run_id\":\"r\",\"boot_id\":1,\"event\":\"run_start\"}\nNOT JSON\n",
        )
        .unwrap();
        let j = Journal::open(d.path()).unwrap();
        let (entries, bad) = j.read_all().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(bad.len(), 1);
    }
}
