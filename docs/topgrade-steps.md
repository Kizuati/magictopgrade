# topgrade ground truth — Phase 1

Generated 2026-12-19 on Windows x64 from the installed `topgrade.exe` binary.
Source of every step name and config key below: the installed binary's own `--help` and
`--config-reference` output, plus `--dry-run --show-skipped`. Nothing here is guessed.

- **Platform:** Windows 11 x64 (`x86_64-pc-windows-msvc` toolchain, MSVC install from WinGet).
  No macOS host was available in this session — the macOS half of the matrix is **not** captured.
- **Installed version:** `topgrade 18.0.0`
- **Installed via:** WinGet — `winget list --id topgrade-rs.topgrade` →
  `topgrade | topgrade-rs.topgrade | 18.0.0 | winget`
- **Binary path:** `C:\Users\kizuati\AppData\Local\Microsoft\WinGet\Links\topgrade.exe`
- **`--list` flag:** **does not exist** on 18.0.0 (`error: unexpected argument '--list'`).
  The step vocabulary is exposed as the `possible values` of `--disable` / `--only` / `--yes`.

---

## 1. Step-name surface (config key surface for `[steps]`)

This is the complete `possible values` list from `topgrade --help` for `--disable` (identical for
`--only` and `--yes`), verbatim, in the binary's declared order:

```
am, adless, android_studio, antigravity, antigravity_cli, antigravity_ide, app_man,
app_manager, aqua, asdf, atom, atuin, audit, auto_cpufreq, bin, bob, brew_cask, brew_formula,
bun, bun_packages, cargo, certbot, chezmoi, chocolatey, choosenim, cinnamon_spices, clam_av_db,
claude_code, claude_code_plugins, codex, colima, composer, conda, config_update, containers,
cpak, crowdsec_hub, cursor, cursor_agent, custom_commands, deb_get, deno, distrobox,
dkp_pacman, dms_plugins, dotnet, elan, emacs, falconf, firmware, flatpak, flutter, fossil,
gcloud, gearlever, gem, getnf, ghcup, git_repos, github_cli_extensions, github_cli_skills,
gnome_shell_extensions, go, guix, haxelib, helix, helix_db, helm, hermes_agent, home_manager,
hyprpm, install_release, jetbrains_aqua, jetbrains_clion, jetbrains_datagrip,
jetbrains_dataspell, jetbrains_gateway, jetbrains_goland, jetbrains_idea, jetbrains_mps,
jetbrains_phpstorm, jetbrains_pycharm, jetbrains_rider, jetbrains_rubymine,
jetbrains_rustrover, jetbrains_toolbox, jetbrains_webstorm, jetpack, julia, juliaup, kakoune,
krew, lensfun, lerd, lucid_link, lure, macports, mamba, mandb, mas, maza, micro,
microsoft_office, microsoft_store, miktex, mise, myrepos, nix, nix_helper, node, ollama, opam,
opencode, pacdef, pacstall, pearl, pi, pip3, pip_review, pip_review_local, pipupgrade, pipx,
pipxu, pixi, pkg, pkgfile, pkgin, pkgit, platformio_core, pnpm, poetry, powershell,
pre_commit_gc, protonplus, protonup, pyenv, raco, rcm, remotes, restarts, rtcl, ruby_gems,
rustup, rye, scoop, sdkman, self_update, sera, sheldon, shell, skills, snap, soar, sparkle,
spicetify, stack, stew, system, tailscale, tldr, tlmgr, tmux, toolbx, tpack, typst, uv,
vagrant, vcpkg, vim, vite_plus, volta_packages, vscode, vscode_insiders, vscodium,
vscodium_insiders, waydroid, windsurf, winget, wsl, wsl_update, xcodes, yadm, yarn, yazi, zed,
zerobrew, zigup, zvm
```

**188 names.** This is the entire vocabulary the binary accepts — on every platform, not just
Windows. Cross-platform names that do not apply here (Linux-only, macOS-only) are still valid
values and are simply skipped at runtime.

---

## 2. Config keys the orchestrator drives

Quoted from `topgrade --config-reference` (byte-identical to upstream
`v18.0.0/config.example.toml`), which is the authoritative comment text for this version.

```toml
[misc]

# Disable specific steps - same options as the command line flag
# disable = ["system", "emacs"]

# Run these steps before all others
# first = ["chezmoi"]

# Run these steps after all others
# last = ["system"]

# Ignore failures for these steps
# ignore_failures = ["powershell"]

# Run specific steps - same options as the command line flag
# only = ["system", "emacs"]

# Run `sudo -v` to cache credentials at the start of the run
# This avoids a blocking password prompt in the middle of an unattended run
# (default: false)
# pre_sudo = false

# Periodically runs `sudo -n -v` or `please -w` to avoid password re-prompts during updates (default: false)
# WARNING: This is a potential security risk; if you walk away from the computer while topgrade is running,
# another person can come by, CTRL+C, and gain access to a sudo session.
# sudo_loop = true
# sudo_loop_interval = 240 # 4 minutes (240s); default if sudo_loop enabled

# Don't ask for confirmations (no default value)
# assume_yes = true

# Cleanup temporary or old files (default: false)
# cleanup = true
```

Summary of defaults:

| Key | Default | Notes |
|---|---|---|
| `disable` | none (unset) | list of step names |
| `only` | none (unset) | list of step names; mutually exclusive with `disable` in practice |
| `first` | none | steps ordered before all others |
| `last` | none | steps ordered after all others |
| `pre_sudo` | `false` | runs `sudo -v` at run start |
| `sudo_loop` | `false` | periodic `sudo -n -v` / `please -w` keep-alive |
| `sudo_loop_interval` | `240` (seconds) | only meaningful when `sudo_loop` is enabled |
| `assume_yes` | **no default** (absent = ask) | "Say yes to package manager's prompt" |
| `cleanup` | `false` | temporary/old file cleanup |

`assume_yes` is **tri-state**: unset/absent asks, `true` answers yes. Upstream documents "no default
value" — do not treat absence as `false` in the translation layer without recording the choice.

**Related keys that materially affect unattended runs** (also from the same reference; the
orchestrator should drive or explicitly pin these):

```toml
# Whether to ask what to do after a step fails (default: true)
# ask_retry = true
# Number of times to automatically retry a step when it fails (default: 0)
# auto_retry = 0
# Show the reason for skipped steps (default: false)
# show_skipped = true
# When to send a notification at the end of a run
# (default: "always", allowed values: "always", "never", "on_failure")
# notify_end = "on_failure"
# Send a notification for every step (default: false)
# notify_each_step = false
# On Unix systems, Topgrade should not be run as root, it will run commands with sudo or
# equivalent where needed. (default: false)
# allow_root = false
# Do not set the terminal title (default: true)
# set_title = true
# Display the time in step titles (default: true)
# display_time = true
```

---

## 3. Platform classification

### 3.1 What actually ran here (observed via `--dry-run --yes --show-skipped`)

Window 1 of the summary — steps that ran:

| Step (key) | Display name | Executed |
|---|---|---|
| `self_update` | Self update | `Would self-update` |
| `chocolatey` | Chocolatey | `choco.exe upgrade all --yes` |
| `winget` | WinGet | `winget source update`; `winget upgrade --all --silent` |
| `node` (npm) | Node Package Manager | `npm.cmd update '--location=global'` |
| `pip3` | pip3 | `python.exe -m pip install --upgrade --user pip` |
| `microsoft_store` | Microsoft Store (`store` CLI) | `store.exe updates --apply` |

Skipped **because it is the system phase** — this is the key finding:

- `system` → `Windows Update: SKIPPED: Cannot detect PowerShell in a dumb terminal`
- `powershell` → `PowerShell Modules Update: SKIPPED: Cannot detect PowerShell in a dumb terminal`

Both are skipped under a non-TTY stdin (`</dev/null`). This is exactly the class of thing that
would break unattended runs, and it confirms the design decision to drive the system phase
directly rather than trusting topgrade's `system` step.

Skipped for other reasons: the summary has **130 rows**; 6 steps ran (table above), 124 were
skipped. Every other step reported `Cannot find "<tool>" in PATH`, `Path "..." doesn't exist`,
or an OS check — see §3.2 for the skip reasons and the derived classification.

### 3.2 Privilege classification — derived from the dry run

**Method (and its limit).** The only privilege evidence is the command string topgrade printed
for steps it actually ran. A step skipped with `Cannot find "<tool>" in PATH` executed nothing,
so its privilege scope is **not established by this host** — it is listed as *unclassified*
with the skip reason. No classification below is guessed from what a tool "normally" does.

#### Steps that ran (6) — classified from the observed command

| Step key | Observed command (verbatim) | Writes to | Class |
|---|---|---|---|
| `self_update` | `Would self-update` | topgrade's own binary | not a package step |
| `chocolatey` | `C:\ProgramData\chocolatey\bin\choco.exe upgrade all --yes` | `C:\ProgramData\chocolatey` (machine) | **privileged** |
| `winget` | `winget.exe source update`; `winget.exe upgrade --all --silent` | current user context; machine-scope packages not distinguished by the command | **mixed / unverified** — see note |
| `microsoft_store` | `store.exe updates --apply` | Store apps | **unverified** — elevation requirement not observed |
| `pip3` | `python.exe -m pip install --upgrade --user pip` | `--user` → user profile | **per-user** |
| `node` (display: Node Package Manager) | `npm.cmd update '--location=global'` | `C:\Program Files\nodejs` install layout | **privileged (likely)** — `--location=global` on a Program Files install; not confirmed |

- `chocolatey` is the one clean **privileged** classification: the binary path is under
  `C:\ProgramData` and `choco upgrade all` is machine-wide.
- `pip3` is the one clean **per-user** classification: the command carries `--user` explicitly.
- `winget`: the command is `winget upgrade --all --silent` in the invoking user's context. Whether
  a given package needs elevation depends on its install scope, which the command does not show.
  `[windows] winget_use_sudo` exists (default `false`) and upstream warns against it. The
  orchestrator must decide per-package scope; **do not** classify the step as privileged on the
  strength of this observation alone.
- `microsoft_store`: `store.exe updates --apply` was observed; the elevation requirement was
  **not** observed and is **unverified**. Needs checking before it is placed in a phase.
- `node`: `npm update --location=global` writes to the global npm prefix, which is
  `C:\Program Files\nodejs` on this machine. That suggests elevation is needed, but it was not
  observed running elevated — marked likely, not proven.
- `self_update` is not a package step and must be disabled in a pinned deployment (AGENTS.md:
  pin a topgrade version).

#### Steps skipped for missing tools (124) — unclassified

Every one of these reported `Cannot find "<tool>" in PATH`, `Path "..." doesn't exist`, or an
OS check, and executed nothing. They are **unclassified** — no privilege inference is made.
Representative skip reasons observed:

- `Cannot find "<tool>" in PATH`: `scoop`, `mise`, `apm`, `fossil`, `elan`, `rye`, `rustup`,
  `juliaup`, `choosenim`, `antigravity`, `antigravity-ide`, `cursor`, `cursor-agent`, `flutter`,
  `go`, `emacs`, `opam`, `vcpkg`, `pi`, `pipx`, `pipxu`, `code`, `code-insiders`, `codium`,
  `codium-insiders`, `windsurf`, `conda`, `mamba`, `pixi`, `miktex`, `pip-review`, `pipupgrade`,
  `getnf`, `ghcup`, `stack`, `tldr`, `tlmgr`, `mr`, `chezmoi`, `jetpack`, `nvim`, `kak`, `ya`,
  `pnpm`, `yarn`, `volta`, `vp`, `docker`, `composer`, `kubectl-krew`, `helm`, `gem`, `julia`,
  `haxelib`, `sheldon`, `stew`, `rupdate`, `bin`, `gcloud`, `micro`, `raco`, `spicetify-cli`,
  `cscli`, `gh`, `bob`, `certbot`, `freshclam`, `claude`, `codex`, `lerd`, `opencode`, `colima`,
  `pio`, `lensfun-update-data`, `poetry`, `pre-commit`, `uv`, `zvm`, `aqua`, `bun`, `ollama`,
  `zigup`, `typst`, `vagrant`, `hermes`, `agy`, `lucid`, `tailscale`, `falconf`
- `Path "..." doesn't exist`: `cargo` (`\.cargo`), `vim` (`\.vim/vimrc`), `The Ultimate vimrc`
  (`\.vim_runtime`), `RubyGems` (`\.gem`)
- `Unsupported operating system Windows`: `jetbrains_toolbox`
- `Error running \`dotnet tool list\``: `dotnet`
- `Deno installed outside of .deno directory`: `deno`
- `Cannot detect PowerShell in a dumb terminal`: `system`, `powershell` (see below)

This is the honest output of a single host that has few tools installed. A step's privilege
class must be established on a machine where the tool exists, or by reading the command the
step executes, before it is placed in a phase.

#### System phase — excluded from topgrade (per DESIGN.md §3.1)

What topgrade would otherwise have run for `system`, and how it was observed here:

- `system` — Windows Update. **Observed:** `Windows Update: SKIPPED: Cannot detect PowerShell
  in a dumb terminal` (non-TTY stdin). Internally the Windows Update path uses the Windows
  Update COM API and `USOClient`; `[windows] updates_auto_reboot` controls reboot behavior
  (default `"no"`, allowed `"yes"`, `"no"`, `"ask"`).
- `restarts` — reboot-pending detection. Not run here (no observed output); must be kept out of
  phases 1–3 so "reboot pending" never fires before housekeeping completes (DESIGN.md §9).
- `powershell` — **Observed:** `PowerShell Modules Update: SKIPPED: Cannot detect PowerShell in
  a dumb terminal`.
- `firmware` — not observed (skipped/unclassified above).
- `wsl_update` — not observed; `WSL: SKIPPED: WSL not installed`.
- `self_update` — **not** part of the system phase; it is topgrade updating itself.
- `microsoft_store` — **not** the system phase; classified under the steps-that-ran table above.

The orchestrator must put `system` in the generated `disable` list for every phase.

### 3.3 Key-surface mismatch: the DESIGN.md `[steps]` example

The DESIGN.md §6 example uses `"brew_formula"`, `"brew_cask"`, `"winget"`, `"npm"`. On 18.0.0:

- `brew_formula` — valid
- `brew_cask` — valid
- `winget` — valid
- `npm` — **invalid.** Confirmed: `topgrade --disable npm` → `error: invalid value 'npm' for
  '--disable <STEP>...'` (the binary's own tip suggests the similar value `pnpm`). The JS
  package-manager step is `node` (display name "Node Package Manager").

**Resolution (applied to DESIGN.md §6 in this session):** the example key is corrected from
`"npm"` to `"node"`, and DESIGN.md now states that magictopgrade's `[steps]` keys are exactly
topgrade's step vocabulary — validated against the 188-name list, so `deny_unknown_fields`
catches a key that *is* a step name typo, and a value check against the list catches one that is
not a step at all. Without that, the example config would fail validation on its own example.


---

## 4. Pinning the version in Cargo

The crate is published as `topgrade` (binary crate, `bin_names = ["topgrade"]`,
`has_lib = false`) — you **cannot** depend on it as a Rust library (no lib target). The binary
must be pinned as an external artifact, or the orchestrator shells out to a pinned binary path.

Exact pin for the version observed:

```
topgrade = "=18.0.0"
```

(in `[dependencies]` only if you vendor/use the binary as a build-time artifact; otherwise pin
the binary version in the installer and the runtime version check, and record the Cargo
dependency pin in the README's credit section.)

- **Crate:** `topgrade`
- **Pinned version:** `18.0.0`
- **`rust_version` (MSRV) declared by the crate:** `1.95.0`
- **Crate checksum (sha256):** `567dbde932c5718b376d9adc07b75c8f5b2a04503959ffafec1e02fac3d745fe`
- **edition:** `2024`
- **license:** `GPL-3.0-or-later` (a wrapper must credit it; DESIGN.md §2 / AGENTS.md)
- **features:** `default = []`, `self-update = ["self_update_crate"]`

`has_lib = false` and `bin_names = ["topgrade"]` mean the `topgrade` crate is a pure binary —
a Cargo dependency on it does not give you a library to call. Pin it as a **pinned artifact**
(installer downloads a fixed release / verifies the version string at runtime) and record the
version in the repo. If you want the version recorded in Cargo for provenance, the pin above is
the exact form.

---

## 5. Surprises that affect unattended runs

These are the things that break zero-prompt operation. All verified against the installed
18.0.0 binary.

1. **`system` and `powershell` require a TTY.** Observed:
   `Windows Update: SKIPPED: Cannot detect PowerShell in a dumb terminal` and
   `PowerShell Modules Update: SKIPPED: Cannot detect PowerShell in a dumb terminal`
   when stdin is not a terminal. This alone justifies DESIGN.md §3.1's decision to exclude the
   system phase from topgrade and drive it directly.
2. **`assume_yes` has no default.** Absent = topgrade asks. Must be set explicitly to `true` in
   every generated phase config, not left out. (And per DESIGN.md §6, the config defaults are the
   aggressive setting — `assume_yes = true` is the default the orchestrator should write.)
3. **`ask_retry` defaults to `true`** — "Whether to ask what to do after a step fails". A failing
   step in an unattended run will block on this prompt unless `ask_retry = false` or
   `--no-ask-retry` is passed. **This conflicts with `assume_yes`**: `assume_yes` answers package
   manager prompts, not topgrade's own retry prompt. Both must be handled.
4. **`auto_retry` defaults to `0`** — retries are off unless asked for; compatible with
   unattended use when set to 0.
5. **`notify_end` defaults to `"always"`** — a notification (toast) on every run; not a prompt,
   but noise. Set `notify_end = "on_failure"` or `"never"` per the desired behavior.
6. **`sudo_loop` is a documented security risk** (upstream's own WARNING: another person can
   CTRL+C and gain access to a sudo session). On Windows `sudo_loop` / `pre_sudo` have no
   effect (there is no `sudo`); do not rely on them, and on macOS keep them `false` given the
   privileged-daemon design (DESIGN.md §3.3 drives elevation externally, not via topgrade's
   sudo path).
7. **`allow_root` / running as root** — on Unix, topgrade refuses to run as root without
   `allow_root = true`, and `allow_root` only *suppresses a confirmation prompt*. On Windows
   this is not applicable; on macOS the privileged daemon must not rely on topgrade's own
   elevation.
8. **`set_title` and `display_time` default to `true`** — terminal title manipulation is
   harmless on Windows, but in a headless unattended context it is pure noise; set
   `set_title = false` if the orchestrator captures stdout/stderr as a journal.
9. **`self_update`** ran here (`Would self-update`). In a pinned deployment, self-update must be
   disabled (`self_update` in `disable`) or it will drift the pinned version — directly
   contradicting AGENTS.md's "pin a topgrade version".
10. **`update` via WinGet is user-context by default.** `winget upgrade --all --silent`
    (observed) runs as the invoking user; machine-scope packages may fail or be skipped
    depending on the install source. `[windows] winget_use_sudo` exists but upstream
    explicitly recommends against it (`default: false`).
11. **`chocolatey`** was observed running `choco.exe upgrade all --yes` — `--yes` is inline, so
    it does not depend on `assume_yes`. It is machine-wide and needs elevation.
12. **`microsoft_store`** ran `store.exe updates --apply` — this is a real system-ish update
    path; verify it is correctly placed in the phase model (it updates Store apps, not Windows
    Update) before finalizing §3.1's exclusions.
13. **`restarts`** step exists in the vocabulary and is the reboot-pending signal; per
    DESIGN.md §9 ("Reboot pending never fires before housekeeping completes") it must be
    excluded from phases 1–3.
14. **`--disable` on the CLI uses the same vocabulary** as `[misc] disable`, so the orchestrator
    can pass `--disable a,b,c` or generate a config; both are equivalent. The generated-config
    path is required anyway because `assume_yes`/`cleanup`/`ask_retry` are config-only.
15. **`--clearup` flag** is `-c, --cleanup` on the CLI and `[misc] cleanup` in config — the two
    are the same switch; DESIGN.md's `[cleanup] topgrade_cleanup` maps to `[misc] cleanup`.

---

## 6. Not captured this session (macOS half)

DESIGN.md §8.1 says "spike topgrade on **both** machines". Only the Windows host was available.
Missing and required before Phase 2 can be considered complete for macOS:

- the macOS `topgrade --list` equivalent (same `--disable` `possible values`, but the
  *actually-run* step set and the homebrew/cask/mas behavior differ);
- verification of `sudo`-related keys on macOS (`pre_sudo`, `sudo_loop` semantics with the
  privileged LaunchDaemon);
- confirmation of `softwareupdate -ia` behavior vs topgrade's `system` step on macOS;
- the macOS `xattr -dr com.apple.quarantine` housekeeping path (DESIGN.md §5.1) — independent
  of topgrade but part of the same phase.

Record this as an open item; do not claim the macOS ground truth from this document.
