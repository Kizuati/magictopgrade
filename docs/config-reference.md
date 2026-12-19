# Configuration reference

Single file: `~/.config/magictopgrade/config.toml` (on Windows `%USERPROFILE%\.config\magictopgrade\config.toml`).
If `XDG_CONFIG_HOME` is set, it is `$XDG_CONFIG_HOME/magictopgrade/config.toml` instead.
A default file is generated on first run when the file is absent. No config wizard.

`magictopgrade config check` validates the file (exit 0 / non-zero; never creates or modifies it).
`magictopgrade config check --print-default` prints the default generated config to stdout and
exits 0 without reading or writing any file. `--config <path>` on any command points at an
alternative config file.

**Unknown keys are a hard error** (`deny_unknown_fields` on every table: a typo such as
`retention_days` or `[stepz]` fails validation instead of being ignored). Values must have the
right TOML type (`assume_yes = "yes"` is an error).

## Top-level keys

| Key | Type | Default | Allowed values | What it does |
|---|---|---|---|---|
| `log_dir` | string (path) | `"~/.local/state/magictopgrade/logs"` | any writable directory | Where phase logs (`<phase>.out.log`, `<phase>.err.log`), the append-only journal `journal.ndjson`, rotated logs and the lock live. Expanded at startup: `~`, `$HOME`, `%USERPROFILE%`, `%LOCALAPPDATA%` (and `$LOCALAPPDATA`). Must be writable — a startup error is reported loudly if not. |
| `log_retention_days` | integer | `14` | `0` or positive | Housekeeping deletes log files in `log_dir` whose mtime is older than this many days. `0` = keep all (no age-based deletion). The active `journal.ndjson` and the lock file are never deleted. |
| `log_verbosity` | string | `"normal"` | `"quiet"`, `"normal"`, `"debug"` | How much magictopgrade logs to its own phase output. |
| `assume_yes` | bool | `true` | `true`, `false` | Written to the generated topgrade config as `[misc] assume_yes`. **Default `true`**: topgrade runs unattended and answers yes to its prompts. |
| `ignore_failures` | array of strings | `[]` | topgrade step names (same 188-name vocabulary as `[steps]`) | Steps whose failure does not fail the run. Validated against the vocabulary — an unknown name is a hard error. Written to the generated topgrade config as `[misc] ignore_failures`. |

## `[constraints]` — when a run is skipped

| Key | Type | Default | Allowed values | What it does |
|---|---|---|---|---|
| `ac_only` | bool | `true` | `true`, `false` | Only run on AC power (the logon task also carries an AC-power condition). |
| `skip_on_metered` | bool | `true` | `true`, `false` | Skip the run on a metered network connection. |
| `random_delay_s` | integer | `45` | `0` or positive | Random delay (seconds) before the run starts, to spread load. |

## `[phases]` — which phases are enabled

| Key | Type | Default | Allowed values | What it does |
|---|---|---|---|---|
| `per_user` | bool | `true` | `true`, `false` | Phase 1: topgrade steps that need no elevation. |
| `privileged` | bool | `true` | `true`, `false` | Phase 2: privileged steps, run by the helper service over the named pipe (skipped with a journal note if the helper is not installed). |
| `housekeeping` | bool | `true` | `true`, `false` | Phase 4: log retention + rotation, `%TEMP%\WinGet` clear, cleanup line capture. |
| `system` | bool | `true` | `true`, `false` | Phase 5: Windows Update via the Update Agent COM API (search `IsInstalled=0 and Type='Software'`, install if any, report `reboot_required`). Runs in the helper service; fails soft (any COM error is journaled, phase completes, no reboot — ever). |

Phases always run in the fixed order `per_user → privileged → housekeeping → system`.

## `[steps]` — topgrade steps

| Key | Type | Default | Allowed values | What it does |
|---|---|---|---|---|
| `<step>` | bool | — (absent = `false`; the generated default file lists `brew_formula`, `brew_cask`, `winget`, `node` as `true`) | any of the 188 topgrade 18.0.0 step names | `true` = enable the step in the phase it belongs to. Keys are topgrade's 188-name vocabulary (`docs/topgrade-steps.md` §1, `src/vocab.rs`); any other key (e.g. `npm` — the JS step is `node`) is a hard error. A step not listed is disabled. |

The default generated file:

```toml
[steps]
brew_cask = true
brew_formula = true
node = true
winget = true
```

### `[steps]` phase membership

Every step name is classified into exactly one of three buckets (`src/vocab.rs`, `vocab::phase`).
A phase's generated `disable` list is **every step not enabled in `[steps]` plus every step
classified into a different phase** — so `per_user` disables privileged steps and `privileged`
disables per-user steps.

| Bucket | Steps | Phase it runs in |
|---|---|---|
| Always disabled | `system`, `restarts`, `self_update` — `src/vocab.rs` `ALWAYS_DISABLED` | Never (disabled in every generated config). `system` is driven by the orchestrator, `restarts` is kept out so "reboot pending" never fires before housekeeping, `self_update` keeps the pinned topgrade version pinned. |
| Privileged | `chocolatey`, `winget`, `microsoft_store` — `src/vocab.rs` `PRIVILEGED_STEPS` | `privileged` (via the helper service) |
| Per-user | every other name in the 188-name vocabulary (185 names) | `per_user` |

Setting a bucket's step to `false`, or omitting it, disables it everywhere.

## `[system_update]`

| Key | Type | Default | Allowed values | What it does |
|---|---|---|---|---|
| `allow_reboot` | bool | `false` | `true`, `false` | Reserved: whether the system phase may request a reboot. `false` always in the MVP: the phase never reboots, it only reports `reboot_required` on the journal's `phase_end` event. |

## `[cleanup]` — housekeeping (Windows MVP)

| Key | Type | Default | Allowed values | What it does |
|---|---|---|---|---|
| `enabled` | bool | `true` | `true`, `false` | Master switch for the housekeeping phase. `false` → housekeeping journals `housekeeping: skipped (cleanup disabled)` and completes immediately (nothing rotated or deleted, topgrade cleanup off). |
| `topgrade_cleanup` | bool | `true` | `true`, `false` | Written to topgrade's generated config as `[misc] cleanup = cleanup.enabled && cleanup.topgrade_cleanup`. The housekeeping phase captures topgrade's own cleanup line from the phase logs into the journal as a `step_result` for `cleanup`. |
| `max_log_files` | integer | `30` | `0` or positive | Cap on the number of numbered/rotated phase logs in `log_dir`. Current phase logs (`per_user.out.log`, …) are rotated to the next numbered file (`per_user.out.1.log`, …) and the oldest files are deleted until at most this many remain. `0` = keep all. **Never caps or rotates `journal.ndjson`** (the active journal and the lock are excluded). |
| `max_backups` | integer | `5` | any | **No-op in the MVP** — no backup system exists yet; housekeeping journals `backups: none (not implemented)`. |
| `remove_installers` | bool | `true` | `true`, `false` | Clear `%TEMP%\WinGet` (and only that — never `%LOCALAPPDATA%\Package Cache`) and log what was removed. `false` → journaled as skipped. |

Housekeeping on Windows is: log retention (`log_retention_days`) + rotation + cap
(`max_log_files`) + `%TEMP%\WinGet` clear (`remove_installers`) + the topgrade cleanup flag
(`topgrade_cleanup`). See DESIGN.md §5.2. The `phase_end` message is the summary:
`housekeeping: logs_deleted=N logs_rotated=R installers_removed=M backups=none (not implemented) cleanup=<line>`.

## `[notifications]`

| Key | Type | Default | Allowed values | What it does |
|---|---|---|---|---|
| `digest` | bool | `true` | `true`, `false` | Reserved: end-of-run digest notification. |
| `on_failure` | bool | `true` | `true`, `false` | Reserved: notification when a run fails. |

topgrade's own notifications are always turned off in the generated config (`notify_end = "never"`,
`notify_each_step = false`); "updates at login, not before".

## Example — the full default config

Output of `magictopgrade config check --print-default` (also what is generated on first run):

```toml
log_dir = "~/.local/state/magictopgrade/logs"
log_retention_days = 14
log_verbosity = "normal"
assume_yes = true
ignore_failures = []

[constraints]
ac_only = true
skip_on_metered = true
random_delay_s = 45

[phases]
per_user = true
privileged = true
housekeeping = true
system = true

[steps]
brew_cask = true
brew_formula = true
node = true
winget = true

[system_update]
allow_reboot = false

[cleanup]
enabled = true
topgrade_cleanup = true
max_log_files = 30
max_backups = 5
remove_installers = true

[notifications]
digest = true
on_failure = true
```
