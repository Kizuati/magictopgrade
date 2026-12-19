//! The orchestrator: phase gating, recovery, journal writes, and the
//! `run-phase` child entry point.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::bootid::BootId;
use crate::config::{Config, LogVerbosity};
use crate::journal::{
    build_runs, decide_recovery, Entry, Event, Journal, Recovery, RunView, Status,
};
use crate::lock;
use crate::phases::Phase;
use crate::poison;
use crate::topgrade;

// ---------------------------------------------------------------------------
// Run outcome (for --json)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize)]
pub struct PhaseOutcome {
    pub phase: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub message: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RunOutcome {
    pub run_id: String,
    pub boot_id: u64,
    pub status: String,
    pub phases: Vec<PhaseOutcome>,
    pub resumed: bool,
    pub messages: Vec<String>,
}

// ---------------------------------------------------------------------------
// Context
// ---------------------------------------------------------------------------

/// Everything a run needs: validated config + resolved paths.
pub struct Ctx {
    pub config: Config,
    pub config_path: PathBuf,
    pub log_dir: PathBuf,
    pub state_dir: PathBuf,
    pub topgrade_bin: Option<PathBuf>,
    pub timeout: Duration,
    pub dry_run: bool,
    /// Named pipe for the elevation helper (tests override).
    pub helper_pipe: String,
}

impl Ctx {
    pub fn new(
        config: Config,
        config_path: PathBuf,
        log_dir: PathBuf,
        state_dir: PathBuf,
        topgrade_bin: Option<PathBuf>,
        timeout: Duration,
        dry_run: bool,
    ) -> Ctx {
        Ctx { config, config_path, log_dir, state_dir, topgrade_bin, timeout, dry_run, helper_pipe: crate::pipe::DEFAULT_PIPE.to_string() }
    }
}

// ---------------------------------------------------------------------------
// Logging (verbosity-aware, never a prompt)
// ---------------------------------------------------------------------------

pub fn log(verbosity: LogVerbosity, level: LogVerbosity, msg: &str) {
    let level_rank = |v: LogVerbosity| match v {
        LogVerbosity::Quiet => 0,
        LogVerbosity::Normal => 1,
        LogVerbosity::Debug => 2,
    };
    if level_rank(verbosity) >= level_rank(level) {
        eprintln!("{msg}");
    }
}

// ---------------------------------------------------------------------------
// Phase gate
// ---------------------------------------------------------------------------

/// Whether `phase` may start, given the phases already terminal in this run.
///
/// A phase starts only if the previous one has terminal state in the journal
/// for the current run. If the previous phase is failed, stop and record why.
pub fn can_start_phase(run: &RunView, phase: Phase) -> Result<(), String> {
    let Some(prev) = phase.previous() else {
        return Ok(());
    };
    let state = run.phases.get(prev.as_str());
    match state.and_then(|s| s.ended) {
        Some(Status::Complete) => Ok(()),
        Some(Status::Skipped) => Ok(()),
        Some(Status::Failed) => {
            Err(format!("previous phase {prev} failed; not starting {phase}"))
        }
        None => Err(format!("previous phase {prev} has no terminal state; not starting {phase}")),
    }
}

// ---------------------------------------------------------------------------
// Recovery
// ---------------------------------------------------------------------------

/// Choose the run ID and whether to resume, from the journal.
pub struct RecoveryPlan {
    pub run_id: String,
    pub start_phase: Phase,
    pub resumed: bool,
    pub abort: Option<String>,
    pub messages: Vec<String>,
}

pub fn plan_recovery(journal: &Journal, boot_id: u64) -> std::io::Result<RecoveryPlan> {
    let (entries, bad) = journal.read_all()?;
    let mut messages = Vec::new();
    if !bad.is_empty() {
        messages.push(format!("journal had {} malformed line(s); skipped", bad.len()));
    }
    let current_boot = boot_id;
    match decide_recovery(&entries, current_boot) {
        Recovery::Fresh => Ok(RecoveryPlan {
            run_id: new_run_id(),
            start_phase: Phase::PerUser,
            resumed: false,
            abort: None,
            messages,
        }),
        Recovery::Resume { run_id, start_phase } => {
            // "died in system phase and boot ID advanced" -> mark system complete.
            // Stubbed: journal `resumed`; the OS-reports-no-updates-pending check
            // is Phase 3/4 and not implemented here.
            let run = build_runs(&entries).into_iter().find(|r| r.run_id == run_id);
            let start_phase = if let Some(run) = &run {
                if run.boot_id != current_boot {
                    if let Some(s) = run.phases.get(Phase::System.as_str()) {
                        if s.started && s.ended.is_none() && start_phase == Phase::System {
                            messages.push(
                                "died in system phase and boot ID advanced: marking system complete (stubbed)".to_string(),
                            );
                            Phase::System
                        } else {
                            start_phase
                        }
                    } else {
                        start_phase
                    }
                } else {
                    start_phase
                }
            } else {
                start_phase
            };
            Ok(RecoveryPlan { run_id, start_phase, resumed: true, abort: None, messages })
        }
        Recovery::Abort { run_id, reason } => {
            Ok(RecoveryPlan { run_id, start_phase: Phase::PerUser, resumed: false, abort: Some(reason), messages })
        }
    }
}

fn new_run_id() -> String {
    // Compact, sortable timestamp: replace RFC3339 punctuation.
    let ts: String = crate::journal::now_rfc3339()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    format!("run-{ts}-{}", std::process::id())
}

// ---------------------------------------------------------------------------
// The full run
// ---------------------------------------------------------------------------

pub fn run_all(ctx: &Ctx, json: bool) -> RunOutcome {
    let boot_id = BootId::current().0;

    // Single-instance lock, acquired before Phase 1 (per_user).
    let log_dir = &ctx.log_dir;
    match lock::acquire(log_dir, boot_id) {
        Ok(lock::Acquire::Held { pid }) => {
            // Second instance exits 0 with one log line.
            log(ctx.config.log_verbosity, LogVerbosity::Normal, &format!("another instance is running (pid {pid}); exiting"));
            return finish(
                json,
                RunOutcome {
                    run_id: String::new(),
                    boot_id,
                    status: "skipped".to_string(),
                    phases: vec![],
                    resumed: false,
                    messages: vec![format!("another instance is running (pid {pid}); exiting")],
                },
            );
        }
        Ok(lock::Acquire::Recovered { stale_pid, stale_boot }) => {
            log(
                ctx.config.log_verbosity,
                LogVerbosity::Normal,
                &format!("recovered stale lock (pid {stale_pid}, boot {stale_boot})"),
            );
        }
        Ok(lock::Acquire::Acquired) => {}
        Err(e) => {
            log(ctx.config.log_verbosity, LogVerbosity::Quiet, &format!("failed to acquire lock: {e}"));
            return finish(
                json,
                RunOutcome {
                    run_id: String::new(),
                    boot_id,
                    status: "failed".to_string(),
                    phases: vec![],
                    resumed: false,
                    messages: vec![format!("failed to acquire lock: {e}")],
                },
            );
        }
    }

    let journal = match Journal::open(log_dir) {
        Ok(j) => j,
        Err(e) => {
            lock::release(log_dir);
            return finish(
                json,
                RunOutcome {
                    run_id: String::new(),
                    boot_id,
                    status: "failed".to_string(),
                    phases: vec![],
                    resumed: false,
                    messages: vec![format!("failed to open journal: {e}")],
                },
            );
        }
    };

    let plan = match plan_recovery(&journal, boot_id) {
        Ok(p) => p,
        Err(e) => {
            lock::release(log_dir);
            return finish(
                json,
                RunOutcome {
                    run_id: String::new(),
                    boot_id,
                    status: "failed".to_string(),
                    phases: vec![],
                    resumed: false,
                    messages: vec![format!("failed to read journal: {e}")],
                },
            );
        }
    };

    let mut messages = plan.messages.clone();

    if let Some(reason) = &plan.abort {
        let _ = journal.append(&Entry::new(&plan.run_id, boot_id, Event::RecoveryAbort).message(reason));
        lock::release(log_dir);
        return finish(
            json,
            RunOutcome {
                run_id: plan.run_id,
                boot_id,
                status: "recovery_abort".to_string(),
                phases: vec![],
                resumed: false,
                messages: vec![reason.clone()],
            },
        );
    }

    // Facts of this boot: how many times this boot already resumed a run.
    let (entries, _) = journal.read_all().unwrap_or_default();
    let resumed_this_boot = entries
        .iter()
        .filter(|e| e.boot_id == boot_id && e.event == Event::Resumed)
        .count();
    if resumed_this_boot >= 1 && plan.resumed {
        let reason = "automatic resume budget exhausted for this boot".to_string();
        let _ = journal.append(&Entry::new(&plan.run_id, boot_id, Event::RecoveryAbort).message(&reason));
        lock::release(log_dir);
        return RunOutcome {
            run_id: plan.run_id,
            boot_id,
            status: "recovery_abort".to_string(),
            phases: vec![],
            resumed: false,
            messages: vec![reason],
        };
    }

    // Write run_start on a fresh run; journal `resumed` on a resume.
    if plan.resumed {
        let _ = journal.append(&Entry::new(&plan.run_id, boot_id, Event::Resumed).message("resuming run at phase boundary"));
    } else {
        let _ = journal.append(&Entry::new(&plan.run_id, boot_id, Event::RunStart));
    }

    // The run view: for a resume, re-fold the journal so the gate sees prior state.
    let mut run_view = build_runs(&journal.read_all().map(|x| x.0).unwrap_or_default())
        .into_iter()
        .find(|r| r.run_id == plan.run_id)
        .unwrap_or(RunView {
            run_id: plan.run_id.clone(),
            boot_id,
            phases: Default::default(),
            ended: None,
            resumed: false,
            recovery_aborts: 0,
        });

    // Walk the phases from the recovery start point.
    let mut outcomes: Vec<PhaseOutcome> = Vec::new();
    let start = plan.start_phase;
    let order: Vec<Phase> = Phase::all()
        .iter()
        .copied()
        .filter(|p| *p >= start)
        .collect();

    let mut run_failed = false;

    for phase in order {
        // Phase disabled in [phases] -> record skipped and continue.
        if !phase.enabled(&ctx.config.phases) {
            let _ = journal.append(
                &Entry::new(&plan.run_id, boot_id, Event::Skipped)
                    .phase(phase)
                    .status(Status::Skipped)
                    .message("phase disabled in [phases]"),
            );
            outcomes.push(PhaseOutcome {
                phase: phase.as_str().to_string(),
                status: "skipped".to_string(),
                exit_code: None,
                duration_ms: 0,
                message: Some("phase disabled in [phases]".to_string()),
            });
            continue;
        }

        // The gate: the previous phase must be terminal for this run.
        // (Dry run is print-only and does not journal phase state, so it is
        // not subject to the gate.)
        if !ctx.dry_run {
            if let Err(why) = can_start_phase(&run_view, phase) {
                let _ = journal.append(
                    &Entry::new(&plan.run_id, boot_id, Event::PhaseEnd)
                        .phase(phase)
                        .status(Status::Failed)
                        .message(&why),
                );
                outcomes.push(PhaseOutcome {
                    phase: phase.as_str().to_string(),
                    status: "failed".to_string(),
                    exit_code: None,
                    duration_ms: 0,
                    message: Some(why.clone()),
                });
                messages.push(why);
                run_failed = true;
                break;
            }
        }

        // The privileged and system phases go through the elevation helper
        // (named pipe), not a child `run-phase` process. If the helper is
        // unreachable (not installed), journal the skip and continue — never
        // fall back to runas.
        let outcome = if ctx.dry_run {
            dry_run_phase(ctx, phase)
        } else if phase == Phase::Privileged || phase == Phase::System {
            let step_name = poison::phase_step_name(phase.as_str());
            let (all, _) = journal.read_all().unwrap_or_default();
            if poison::is_poisoned(&all, phase.as_str(), &step_name) {
                let _ = journal.append(
                    &Entry::new(&plan.run_id, boot_id, Event::Skipped)
                        .phase(phase)
                        .step(&step_name)
                        .status(Status::Skipped)
                        .message("skipped: repeated failure"),
                );
                let _ = journal.append(
                    &Entry::new(&plan.run_id, boot_id, Event::PhaseEnd)
                        .phase(phase)
                        .status(Status::Complete)
                        .message("skipped: repeated failure"),
                );
                outcomes.push(PhaseOutcome {
                    phase: phase.as_str().to_string(),
                    status: "skipped".to_string(),
                    exit_code: None,
                    duration_ms: 0,
                    message: Some("skipped: repeated failure".to_string()),
                });
                let (entries2, _) = journal.read_all().unwrap_or_default();
                if let Some(rv) = build_runs(&entries2).into_iter().find(|r| r.run_id == plan.run_id) {
                    run_view = rv;
                }
                continue;
            }
            run_phase_via_helper(ctx, &journal, &plan.run_id, boot_id, phase)
        } else {
            // Poison marker: same phase failing at the same step on two boots ->
            // skip it this boot and journal `skipped: repeated failure`.
            let step_name = poison::phase_step_name(phase.as_str());
            let (all, _) = journal.read_all().unwrap_or_default();
            if poison::is_poisoned(&all, phase.as_str(), &step_name) {
                let _ = journal.append(
                    &Entry::new(&plan.run_id, boot_id, Event::Skipped)
                        .phase(phase)
                        .step(&step_name)
                        .status(Status::Skipped)
                        .message("skipped: repeated failure"),
                );
                let _ = journal.append(
                    &Entry::new(&plan.run_id, boot_id, Event::PhaseEnd)
                        .phase(phase)
                        .status(Status::Complete)
                        .message("skipped: repeated failure"),
                );
                outcomes.push(PhaseOutcome {
                    phase: phase.as_str().to_string(),
                    status: "skipped".to_string(),
                    exit_code: None,
                    duration_ms: 0,
                    message: Some("skipped: repeated failure".to_string()),
                });
                let (entries2, _) = journal.read_all().unwrap_or_default();
                if let Some(rv) = build_runs(&entries2).into_iter().find(|r| r.run_id == plan.run_id) {
                    run_view = rv;
                }
                continue;
            }
            run_phase_child(ctx, &plan.run_id, boot_id, phase)
        };

        // Fold the child's journal records back in so the next gate sees them.
        let (entries2, _) = journal.read_all().unwrap_or_default();
        if let Some(rv) = build_runs(&entries2).into_iter().find(|r| r.run_id == plan.run_id) {
            run_view = rv;
        }

        outcomes.push(outcome.clone());
        if outcome.status == "failed" {
            run_failed = true;
            break;
        }
    }

    // A clean finish writes the terminal record.
    let status = if run_failed { Status::Failed } else { Status::Complete };
    let _ = journal.append(&Entry::new(&plan.run_id, boot_id, Event::RunEnd).status(status));

    lock::release(log_dir);

    finish(
        json,
        RunOutcome {
            run_id: plan.run_id,
            boot_id,
            status: if run_failed { "failed".to_string() } else { "complete".to_string() },
            phases: outcomes,
            resumed: plan.resumed,
            messages,
        },
    )
}

/// Print the JSON outcome (if asked) and return it.
fn finish(json: bool, run: RunOutcome) -> RunOutcome {
    if json {
        println!("{}", serde_json::to_string_pretty(&run).unwrap_or_default());
    }
    run
}

/// Dry run: print what a phase would do; no topgrade execution, no waiting.
fn dry_run_phase(ctx: &Ctx, phase: Phase) -> PhaseOutcome {
    let msg = if phase.uses_topgrade() {
        format!("would generate topgrade config and run topgrade for {phase}")
    } else {
        format!("{phase}: stubbed in Phase 2 (no topgrade execution)")
    };
    log(ctx.config.log_verbosity, LogVerbosity::Normal, &format!("[dry-run] {msg}"));
    PhaseOutcome {
        phase: phase.as_str().to_string(),
        status: "dry_run".to_string(),
        exit_code: None,
        duration_ms: 0,
        message: Some(msg),
    }
}

/// Run the privileged or system phase through the elevation helper over the
/// named pipe.
///
/// Relays progress into the journal and reads the result. If the helper is
/// unreachable (service not installed), journals `<phase>: skipped (helper not
/// installed)` and returns a skipped outcome so the run continues. No runas
/// fallback. The system phase's Result message carries `reboot_required=…`;
/// it is parsed back into the journal's `reboot_required` field.
fn run_phase_via_helper(
    ctx: &Ctx,
    journal: &Journal,
    run_id: &str,
    boot_id: u64,
    phase: Phase,
) -> PhaseOutcome {
    let phase_name = phase.as_str().to_string();
    #[cfg(not(windows))]
    {
        let _ = (ctx, journal, run_id, boot_id);
        return PhaseOutcome {
            phase: phase_name,
            status: "skipped".to_string(),
            exit_code: None,
            duration_ms: 0,
            message: Some(format!("{phase_name}: skipped (helper not installed)")),
        };
    }
    #[cfg(windows)]
    {
        use crate::helper_client::{run_phase, HelperOutcome};
        let start = Instant::now();
        let _ = journal.append(&Entry::new(run_id, boot_id, Event::PhaseStart).phase(phase));
        let outcome = run_phase(&ctx.helper_pipe, phase_name.as_str(), run_id, |p| {
            let _ = journal.append(
                &Entry::new(run_id, boot_id, Event::StepResult)
                    .phase(phase)
                    .step(&format!("helper:{}", p.event))
                    .message(p.message),
            );
        });
        match outcome {
            HelperOutcome::Unreachable(why) => {
                let note = format!("{phase_name}: skipped (helper not installed)");
                let _ = journal.append(
                    &Entry::new(run_id, boot_id, Event::Skipped)
                        .phase(phase)
                        .status(Status::Skipped)
                        .message(format!("{note}; {why}")),
                );
                let _ = journal.append(
                    &Entry::new(run_id, boot_id, Event::PhaseEnd)
                        .phase(phase)
                        .status(Status::Complete)
                        .message(&note),
                );
                PhaseOutcome {
                    phase: phase_name,
                    status: "skipped".to_string(),
                    exit_code: None,
                    duration_ms: start.elapsed().as_millis() as u64,
                    message: Some(note),
                }
            }
            HelperOutcome::Result { exit_code, duration_ms, timed_out, message } => {
                let ok = !timed_out && exit_code == 0;
                let status = if ok { Status::Complete } else { Status::Failed };
                // For the system phase, pull `reboot_required=` out of the
                // helper's message.
                let reboot_required = phase == Phase::System
                    && message
                        .as_deref()
                        .map(|m| m.contains("reboot_required=true"))
                        .unwrap_or(false);
                let mut end = Entry::new(run_id, boot_id, Event::PhaseEnd)
                    .phase(phase)
                    .status(status)
                    .exit_code(exit_code)
                    .duration_ms(duration_ms)
                    .message(message.clone().unwrap_or_else(|| {
                        if ok { format!("helper {phase_name} phase complete") }
                        else if timed_out { "helper timed out".to_string() }
                        else { format!("helper exit {exit_code}") }
                    }));
                if reboot_required {
                    end = end.reboot_required();
                }
                let _ = journal.append(&end);
                PhaseOutcome {
                    phase: phase_name,
                    status: if ok { "complete".to_string() } else { "failed".to_string() },
                    exit_code: Some(exit_code),
                    duration_ms,
                    message,
                }
            }
        }
    }
}

/// Spawn `magictopgrade run-phase <phase>` as a child process, wait for it,
/// and journal the phase result from its exit code.
fn run_phase_child(ctx: &Ctx, run_id: &str, boot_id: u64, phase: Phase) -> PhaseOutcome {
    let mut msg = Vec::new();
    let start = Instant::now();

    // The child does the actual work (writes phase_start, calls topgrade,
    // writes phase_end). This parent-side step is just the spawn + wait.
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("magictopgrade"));
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("run-phase").arg(phase.as_str());
    cmd.arg("--config").arg(&ctx.config_path);
    cmd.arg("--state-dir").arg(&ctx.state_dir);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::inherit());
    cmd.stderr(std::process::Stdio::inherit());

    let exit_code = match cmd.status() {
        Ok(st) => st.code().unwrap_or(-1),
        Err(e) => {
            msg.push(format!("failed to spawn run-phase child: {e}"));
            -1
        }
    };

    let duration_ms = start.elapsed().as_millis() as u64;
    let status = if exit_code == 0 { "complete" } else { "failed" };

    // The child writes phase_start/phase_end/step_result; the parent's role is
    // the gate + the run-level record. If the child died before journaling a
    // phase_end (crash), record the failure here so the gate sees it.
    if let Ok(journal) = Journal::open(&ctx.log_dir) {
        let (entries, _) = journal.read_all().unwrap_or_default();
        let ended = entries.iter().any(|e| {
            e.run_id == run_id && e.event == Event::PhaseEnd && e.phase.as_deref() == Some(phase.as_str())
        });
        if !ended {
            let _ = journal.append(
                &Entry::new(run_id, boot_id, Event::PhaseEnd)
                    .phase(phase)
                    .status(if exit_code == 0 { Status::Complete } else { Status::Failed })
                    .exit_code(exit_code)
                    .duration_ms(duration_ms)
                    .message(if exit_code == 0 {
                        "phase completed".to_string()
                    } else {
                        format!("phase child exited {exit_code} without a terminal record")
                    }),
            );
        }
    }

    PhaseOutcome {
        phase: phase.as_str().to_string(),
        status: status.to_string(),
        exit_code: Some(exit_code),
        duration_ms,
        message: if msg.is_empty() { None } else { Some(msg.join("; ")) },
    }
}

// ---------------------------------------------------------------------------
// The `run-phase` child entry point (internal, hidden)
// ---------------------------------------------------------------------------

/// Run exactly one phase in this process and journal its start/end.
/// Returns the process exit code.
pub fn run_single_phase(ctx: &Ctx, phase: Phase) -> i32 {
    let boot_id = BootId::current().0;
    let journal = match Journal::open(&ctx.log_dir) {
        Ok(j) => j,
        Err(e) => {
            eprintln!("cannot open journal: {e}");
            return 2;
        }
    };
    // Find the current (unterminated) run id, or start a new one.
    let (entries, _) = journal.read_all().unwrap_or_default();
    let run_id = build_runs(&entries)
        .into_iter()
        .rev()
        .find(|r| r.ended.is_none())
        .map(|r| r.run_id)
        .unwrap_or_else(new_run_id);

    let _ = journal.append(&Entry::new(&run_id, boot_id, Event::PhaseStart).phase(phase));
    let start = Instant::now();

    let exit_code: i32 = if phase.uses_topgrade() {
        match &ctx.topgrade_bin {
            Some(bin) => {
                match topgrade::write_phase_config(&ctx.state_dir, phase, &ctx.config) {
                    Ok(cfg_path) => match topgrade::run_topgrade(bin, &cfg_path, phase, &ctx.log_dir, ctx.timeout) {
                        Ok(res) => {
                            let step = format!("topgrade-{phase}");
                            let _ = journal.append(
                                &Entry::new(&run_id, boot_id, Event::StepResult)
                                    .phase(phase)
                                    .step(&step)
                                    .exit_code(res.exit_code)
                                    .duration_ms(res.duration_ms)
                                    .message(if res.timed_out { "timed out" } else { "topgrade" }),
                            );
                            let status = if res.success() { Status::Complete } else { Status::Failed };
                            let _ = journal.append(
                                &Entry::new(&run_id, boot_id, Event::PhaseEnd)
                                    .phase(phase)
                                    .status(status)
                                    .exit_code(res.exit_code)
                                    .duration_ms(start.elapsed().as_millis() as u64),
                            );
                            if res.success() { 0 } else { res.exit_code.max(1) }
                        }
                        Err(e) => {
                            let _ = journal.append(
                                &Entry::new(&run_id, boot_id, Event::PhaseEnd)
                                    .phase(phase)
                                    .status(Status::Failed)
                                    .exit_code(1)
                                    .message(format!("topgrade spawn error: {e}")),
                            );
                            1
                        }
                    },
                    Err(e) => {
                        let _ = journal.append(
                            &Entry::new(&run_id, boot_id, Event::PhaseEnd)
                                .phase(phase)
                                .status(Status::Failed)
                                .exit_code(1)
                                .message(format!("cannot write topgrade config: {e}")),
                        );
                        1
                    }
                }
            }
            None => {
                let _ = journal.append(
                    &Entry::new(&run_id, boot_id, Event::PhaseEnd)
                        .phase(phase)
                        .status(Status::Failed)
                        .exit_code(1)
                        .message("no topgrade binary resolved"),
                );
                1
            }
        }
    } else if phase == Phase::Housekeeping {
        // Phase 4: real housekeeping (log retention/rotation, topgrade cleanup
        // line capture, %TEMP%\WinGet installers, max_backups no-op).
        crate::housekeeping::run(ctx, &journal, &run_id, boot_id)
    } else {
        // Phase::System now runs in the helper process (the parent routes it
        // through the pipe); a direct `run-phase system` child has nothing to
        // do here.
        0
    };

    exit_code
}

// ---------------------------------------------------------------------------
// `status` command
// ---------------------------------------------------------------------------

/// Print the last run's journal summary.
pub fn print_status(log_dir: &Path) -> i32 {
    let journal = match Journal::open(log_dir) {
        Ok(j) => j,
        Err(e) => {
            eprintln!("cannot open journal: {e}");
            return 1;
        }
    };
    let (entries, bad) = journal.read_all().unwrap_or_default();
    let runs = build_runs(&entries);
    let Some(last) = runs.last() else {
        println!("no runs recorded");
        return 0;
    };
    println!("run_id:  {}", last.run_id);
    println!("boot_id: {}", last.boot_id);
    println!(
        "status:  {}",
        last.ended.map(|s| format!("{s:?}")).unwrap_or_else(|| "unterminated".to_string())
    );
    for p in Phase::all() {
        let st = last.phases.get(p.as_str()).and_then(|s| s.ended);
        println!("  {:<12} {}", p.as_str(), st.map(|s| format!("{s:?}")).unwrap_or_else(|| "-".to_string()));
    }
    if !bad.is_empty() {
        println!("malformed journal lines skipped: {}", bad.len());
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_blocks_without_previous_terminal() {
        let run = RunView {
            run_id: "r".into(),
            boot_id: 1,
            phases: Default::default(),
            ended: None,
            resumed: false,
            recovery_aborts: 0,
        };
        assert!(can_start_phase(&run, Phase::PerUser).is_ok());
        assert!(can_start_phase(&run, Phase::Privileged).is_err());
    }

    #[test]
    fn gate_stops_after_failed_phase() {
        let mut run = RunView {
            run_id: "r".into(),
            boot_id: 1,
            phases: Default::default(),
            ended: None,
            resumed: false,
            recovery_aborts: 0,
        };
        run.phases.insert(
            "per_user".into(),
            crate::journal::PhaseState { started: true, ended: Some(Status::Failed), failed_step: Some("x".into()) },
        );
        let err = can_start_phase(&run, Phase::Privileged).unwrap_err();
        assert!(err.contains("failed"));
    }

    #[test]
    fn gate_allows_after_complete_phase() {
        let mut run = RunView {
            run_id: "r".into(),
            boot_id: 1,
            phases: Default::default(),
            ended: None,
            resumed: false,
            recovery_aborts: 0,
        };
        run.phases.insert(
            "per_user".into(),
            crate::journal::PhaseState { started: true, ended: Some(Status::Complete), failed_step: None },
        );
        assert!(can_start_phase(&run, Phase::Privileged).is_ok());
    }
}
