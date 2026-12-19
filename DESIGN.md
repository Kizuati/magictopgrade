# magictopgrade — Design Document

## 1. What this is

A cross-platform (Windows / macOS only) app that wraps the `topgrade` binary so that a machine
updates everything it can at login, with zero prompts, no reboot interruptions, one validated TOML
config, and a one-line install.

- **magictopgrade owns** *when*, *with what privilege*, and *in which process* updates run.
- **topgrade owns** *what* updates (the step list, per-ecosystem update commands).
- It is a **wrapper, not a fork**: topgrade is a pinned dependency, credited in the README.

Scope: Windows x64 and macOS (arm64 + x64). Linux is explicitly out of scope.

## 2. Goals and constraints

### Hard constraints (do not violate without a design decision recorded here)

- **Zero interactive prompts at runtime.** No UAC click, no password prompt, no confirmation
  dialog. A prompt is a product failure.
- **Never write** `EnableLUA`, `ConsentPromptBehaviorAdmin`, `PromptOnSecureDesktop`,
  `FilterAdministratorToken`, or run `spctl --global-disable`. These are rejected because they are
  unscoped and reboot-bound — not because elevation is bad.
- **Never reboot automatically.** The system phase reports `reboot_required`; it never acts on it.
- **Privileged surface is a fixed verb set plus an argument allowlist** over IPC, ACL'd to the
  user's SID. No arbitrary-command verb.
- **No Linux support.** Do not add platform logic for it.

### Accepted trade-off

magictopgrade trades security for convenience deliberately and without apology:

- Unattended elevation via a persistent privileged endpoint (service / daemon).
- De-quarantine of cask apps is **unconditional** — no allow/deny lists.
- Config defaults are the aggressive setting; the user opts *out*, not in.

Security-relevant narrowness (fixed verbs, ACL'd pipe) is justified by *reliability* — the service
has to work — not by policy. It costs zero prompts.

### Non-goals

- Not a rollback system (surface version logs and a pinned topgrade version instead).
- Not a UI-first product; terminal + config file is primary.
- Not an elevation-free world: the goal is *no prompts*, not *no privileges*.

## 3. Architecture

### 3.1 Phase model

Fixed order, serialized, each phase its own OS process. A phase refuses to start until the
previous phase records terminal state in the journal.

| # | Phase | Runs as | Contents |
|---|-------|---------|----------|
| 1 | `per_user` | logged-in user, unelevated | WinGet user-scope, brew formulas/casks, language toolchains |
| 2 | `privileged` | elevated (service / daemon) | machine-scope packages, non-system |
| 3 | `housekeeping` | elevated or user as required | de-quarantine cask apps, log rotation, cleanup |
| 4 | `system` | elevated, separate process | Windows Update COM API / `USOClient`; macOS `softwareupdate -ia` |

Rationale for the ordering:

- per-user things must run unelevated; they break under admin.
- System updates run **last** so a required reboot cannot interrupt anything else.
- Housekeeping (notably de-quarantine) runs **before** the system phase so it lands while the
  filesystem is known-good and before a restart can interleave.

`system` is **excluded from topgrade's own step list** and driven directly by the orchestrator.

### 3.2 Orchestrator

Rust CLI binary `magictopgrade`.

- Reads the user config, validates it.
- For each phase, generates a partial topgrade config (`disable = [...everything not in this
  phase...]`) from the user's `[steps]` toggles.
- Spawns `topgrade`, captures stdout/stderr, journals results.
- Drives the system phase directly.
- Owns the recovery entry point, the single-instance lock, and the journal.

### 3.3 Elevation

The only elevation paths:

- **Windows:** `magictopgrade-helper` service running as SYSTEM. Named-pipe IPC, ACL restricted to
  the user's SID, allowlisted verbs. Registered at install. No `runas` fallback mode.
- **macOS:** privileged LaunchDaemon via `SMAppService` / `SMJobBless`, pre-authorized right.
  PAM `pam_tid` (Touch ID for sudo) enabled by the installer; credentials cached for the run. No
  password typed at runtime.

### 3.4 Startup trigger

- **Windows:** Task Scheduler task "At log on" (AC-power condition).
- **macOS:** LaunchAgent (per-user) + LaunchDaemon (privileged).

Documented honestly as **"at login, not pre-login."** The per-user phase needs the user's
environment (WinGet user-scope, brew, toolchains); a boot-time system phase would race the rest
and reintroduce the reboot interruption.

An optional boot-time system trigger is noted and **not built**.

### 3.5 Single instance

A lock (PID + boot ID) is acquired before Phase 1. A second instance exits quietly with one log
line. Stale-lock recovery is tied to PID + boot-ID liveness, not file presence.

## 4. Crash recovery

### 4.1 Journal

- Append-only **NDJSON journal** under `log_dir` is the source of truth.
- Entries: run ID, boot ID, phase start/end, per-step result (exit code, duration, timestamp).
- A clean finish writes a terminal record.
- The state file is a **derived snapshot** for the UI, not authoritative.

**Boot ID:** Windows `LastBootUpTime`; macOS `kern.boottime`.

### 4.2 Recovery rules

- On launch, find an unterminated run.
- **Resume at a phase boundary, never mid-phase.** An in-flight step is re-run (topgrade steps are
  idempotent up to `assume_yes` consequences, which is acceptable for updates); a phase that
  reached terminal state is not repeated.
- **Budget:** at most one automatic resume per boot, then stop and surface why.
- **Poison marker:** if the same phase fails at the same step twice across boots, skip that step
  for this boot and journal `skipped: repeated failure` — no boot loops.
- **Previous run died in the system phase and the boot ID advanced** = the update rebooted the
  machine. Mark the system phase complete if the OS reports no updates pending.
- **Stale lock:** recover by PID + boot-ID liveness.

## 5. Housekeeping phase

### 5.1 De-quarantine (macOS)

- After each cask install/upgrade: resolve the cask's app artifacts and run
  `xattr -dr com.apple.quarantine <App>.app` — targeted attribute only, **never `xattr -cr`**.
- Fallback: sweep `/Applications` by mtime newer than run start.
- **Unconditional** — no allow/deny/scope config.
- Gatekeeper stays enabled for everything outside magictopgrade.

### 5.2 Cleanup and rotation

- Log rotation per `log_retention_days` / `max_log_files`.
- topgrade's own `cleanup` flag driven from config.
- Installer caches (brew download cache, WinGet installer cache) and backup generations per
  `[cleanup]`.

## 6. Configuration

Single file: `~/.config/magictopgrade/config.toml` (respect `XDG_CONFIG_HOME`).
`deny_unknown_fields` — an unknown key is a hard error, not ignored.

```toml
log_dir = "~/.local/state/magictopgrade/logs"
log_retention_days = 14
log_verbosity = "normal"          # quiet | normal | debug
constraints = { ac_only = true, skip_on_metered = true, random_delay_s = 45 }

[phases]
per_user = true
privileged = true
housekeeping = true
system = true

[steps]                           # topgrade step names, 1:1 to its disable list
"brew_formula" = true
"brew_cask"    = true
"winget"       = true
"npm"          = true

[system_update]
allow_reboot = false

[cleanup]
enabled = true
topgrade_cleanup = true           # topgrade's own cleanup flag
max_log_files = 30                # 0 = keep all
max_backups = 5
remove_installers = true          # brew cache, WinGet installer cache

[notifications]
digest = true
on_failure = true
```

Design notes:

- `[steps]` maps 1:1 to topgrade's step names. The orchestrator translates it into topgrade's
  `disable` list; the mapping layer is the only place topgrade internals leak.
- No config wizard. A default file is generated on first run when absent.
- `magictopgrade config check` validates.
- No `elevation` field (always helper), no `[dequarantine]` table, no Linux tables.
- `log_dir` is expanded (tilde / `%LOCALAPPDATA%`) and validated writable at startup — error loudly
  if not, never log silently nowhere.

## 7. Installers

- **macOS `install.sh`:** arch/OS detect; binary to `~/.local/bin` or `/usr/local/bin`;
  LaunchAgent + LaunchDaemon registration **during install** (the one prompt tolerated); PAM
  touchid enablement; no config wizard.
- **Windows `install.ps1`:** download release; `%LOCALAPPDATA%\Programs\magictopgrade`; user PATH;
  register SYSTEM service + logon scheduled task. Idempotent; re-run updates in place.
- Both: `--uninstall` removes binary, tasks/agents/service, and config (opt-in).
- **Signing:** macOS Developer ID + notarization; Windows code-signing certificate. Alternative if
  no cert: ship via a Homebrew tap + Winget manifest so package-manager reputation carries.

## 8. Build order (for an implementing agent)

1. **Ground truth.** Spike topgrade on both machines; capture the exact step-name list (this is
   the config key surface), the config keys used by the runner (`disable`, `only`, `first`, `last`,
   `pre_sudo`, `sudo_loop`, `assume_yes`, `cleanup`), and pin a version. Verify the named-pipe ACL
   API on the target Windows build and the `SMAppService` flow against current docs.
2. **Core.** Phase model + gated runner; journal / run-ID / boot-ID; single-instance lock;
   recovery entry point; dry-run; `--json` output.
3. **Elevation helpers.** Windows SYSTEM service + pipe ACL + allowlist; macOS LaunchDaemon +
   PAM touchid. Build the orchestrator earlier against a no-op privileged phase so it is testable
   before the helpers exist.
4. **Housekeeping.** Cask artifact resolution + `xattr -dr`, mtime sweep, cleanup/rotation.
5. **Config.** Schema, validator, defaults, topgrade translation layer.
6. **Installers + uninstall.**
7. **Verification** (see below).
8. **Docs.** README with upstream credit (wrapper, not fork), config reference, note on
   de-quarantine as a deliberate Gatekeeper reduction, "updates at login, not before."

## 9. Verification matrix

- Kill mid-phase → resume at phase boundary.
- Kill across reboot → resume via boot ID.
- Crash in system phase + reboot → mark complete.
- Crash loop → poison marker prevents boot loop.
- Stale lock → recovered by PID + boot ID.
- "Reboot pending" never fires before housekeeping completes.
- Named-pipe ACL allows only the user SID.
- Allowlist covers every verb emitted by the phases.
- Second instance exits quietly.
- `xattr` targets quarantine attribute only (no `-c`).

## 10. References

- topgrade config example:
  `https://github.com/topgrade-rs/topgrade/blob/main/config.example.toml`
- Homebrew removed `--no-quarantine` in Homebrew 5.0 (Nov 2025); use
  `xattr -dr com.apple.quarantine <path>`. Homebrew PR #20929, brew.sh 5.0 announcement.
