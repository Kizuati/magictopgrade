# Helper service setup (Windows, Phase 3)

`magictopgrade-helper` is a LOCAL SYSTEM Windows service that runs only the
privileged topgrade phase on request from the orchestrator over the named pipe
`\\.\pipe\magictopgrade-helper`.

## Build

```
cargo build --release
```

This produces two binaries in `target\release\`:

- `magictopgrade.exe` — the orchestrator (run as the interactive user)
- `magictopgrade-helper.exe` — the SYSTEM service

## Install (must be run elevated by a human)

Open **PowerShell as Administrator** (right-click → Run as administrator) and
run from the directory containing both binaries:

```powershell
.\magictopgrade.exe service install
```

That registers the service (name `magictopgrade-helper`) with the SCM as a
demand-start service pointing at `magictopgrade-helper.exe` next to the
orchestrator, and starts it. Use `--auto` for automatic (boot) start, or
`--helper-exe <path>` to point at a different helper binary.

If you are **not** elevated, install fails with:

```
error: installing the helper service requires an elevated (Administrator) prompt.
Nothing was changed. Open PowerShell as Administrator and run the same command again.
```

The binary does not self-elevate (no `runas` inside the code).

### What the helper reads

The helper reads its config from a fixed, service-owned location — never from
the client and never from the interactive user's profile:

```
%ProgramData%\MagicTopgrade\config.toml      (config; copied from the user config at install)
%ProgramData%\MagicTopgrade\state\           (generated topgrade configs)
```

That directory's ACL is set at install to SYSTEM and Administrators full
control, `Users` read-only (inherited by files): SDDL
`O:SYG:SYD:(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)`.

### What the helper trusts for the pipe

`service install` also records **the interactive (shell) user's SID** at:

```
HKLM\SOFTWARE\MagicTopgrade\UserSid   REG_SZ   S-1-5-21-...
```

It is resolved as the shell user that authenticated to the UAC prompt:
`GetShellWindow()` → `GetWindowThreadProcessId` → `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)`
→ `OpenProcessToken` → `GetTokenInformation(TokenUser)` → `ConvertSidToStringSidW`.

At pipe-create time the helper reads that value:

- valid → pipe ACL is `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;<recorded SID>)`
- missing/invalid → pipe ACL is `D:(A;;GA;;;SY)(A;;GA;;;BA)` and the helper
  journals `pipe: no user SID recorded (user ACE absent)`. It never substitutes
  another SID and never errors out.

After accept, the helper resolves the connecting client's SID
(`GetNamedPipeClientProcessId` → `OpenProcessToken` → `GetTokenInformation(TokenUser)`)
and checks it: with a recorded SID, the client must be that user, SYSTEM, or an
Administrator; with no recorded SID, only SYSTEM or an Administrator is
allowed. A mismatch gets `Error { code: "bad-client" }`, a journal line, and the
connection is closed. The request is never read or acted on.

The client cannot pass a config path, a command, or any other path over the
pipe. The only request that runs work is:

```json
{"verb":"run-phase","phase":"privileged","run_id":"run-20260101T000000.000Z-1234"}
```

The verb set is fixed: `ping`, `status`, `run-phase` (only `privileged`). Any
other verb, any extra field, a wrong `phase`, an unsafe `run_id`, or malformed
JSON is rejected with an `error` response and a journal line in the helper's
journal; no action is taken.

## Verify

```powershell
# SCM view
sc.exe query magictopgrade-helper

# Service view
Get-Service magictopgrade-helper

# Orchestrator's view of the service
.\magictopgrade.exe service status

# Recorded SID (REG_SZ)
Get-ItemProperty 'HKLM:\SOFTWARE\MagicTopgrade' -Name UserSid | Select-Object -ExpandProperty UserSid

# ProgramData config + ACL
Get-ChildItem "$env:ProgramData\MagicTopgrade"
Get-Acl "$env:ProgramData\MagicTopgrade" | Format-List

# Pipe exists only while the service is running
[System.IO.Directory]::GetFiles("\\.\pipe\") | Where-Object { $_ -like "*magictopgrade*" }
```

Expected: `sc.exe query` shows `STATE : 4 RUNNING`; `Get-Service` shows
`Status : Running`; `GetFiles("\\.\pipe\")` lists
`\\.\pipe\magictopgrade-helper`.

A normal `magictopgrade run` then sends the privileged phase to the helper. If
the service is not installed or the pipe is unreachable, the run journals
`privileged: skipped (helper not installed)` and continues (the MVP completes
without the helper; there is no `runas` fallback).

## Remove

From an elevated PowerShell:

```powershell
.\magictopgrade.exe service uninstall
sc.exe query magictopgrade-helper    # expect: The specified service does not exist
Test-Path 'HKLM:\SOFTWARE\MagicTopgrade'   # expect: False
```

Uninstall also removes the `HKLM\SOFTWARE\MagicTopgrade` registry key. Then
delete `%ProgramData%\MagicTopgrade` if you also want the helper's config and
state removed.

## Manual-only

Service lifecycle (install/start/stop/remove) is exercised manually with the
commands above; the automated tests cover only the pure parts (message
parsing/rejection, the SID validator, the SID-comparison / client-allowed
logic, the SDDL builder for recorded and missing SID, the ACL SDDL builder,
the recorded-SID reader path with a fake reader, and the client's unreachable →
skip path). Installing and running a real SYSTEM service, and a real
second-account connection being refused, require an elevated shell and another
account, which the test suite cannot do.
