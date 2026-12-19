# Windows installer (`install.ps1`) — verification

`install.ps1` (repo root) is the per-user installer. It does **not** elevate;
the only elevated command is `magictopgrade service install`, printed at the
end for a human to run once in an Administrator PowerShell.

## What it does

1. Resolves the release URL: `$ReleaseBase/v<Version>/` (default
   `https://github.com/Kizuati/magictopgrade/releases/download`, `latest` when
   no version). `MAGICTOPGRAde_VERSION` env var overrides the default version.
   With a `file://` `-ReleaseBase` the assets are read flat from that directory
   and no version segment is added.
2. Downloads `magictopgrade-<ver>-x86_64-pc-windows-msvc.zip` and
   `sha256.txt`, verifies the ZIP's SHA-256 (case-insensitive, first 64-hex
   token of the line naming that file). Mismatch or missing entry → error,
   nothing installed.
3. Extracts to `-InstallDir` (default `%LOCALAPPDATA%\Programs\magictopgrade`)
   and copies `magictopgrade.exe`, `magictopgrade-helper.exe`, `LICENSE`.
   A running magictopgrade.exe from that install dir is stopped first.
4. Adds the install dir to the **user** PATH if not already there (compared
   with/without trailing backslash, case-insensitive) — idempotent.
5. Registers the logon task `magictopgrade` running `"<dir>\magictopgrade.exe"
   run`: `Register-ScheduledTask -AtLogOn` for the current user, AC power only
   (`-AllowStartIfOnBatteries:$false -DontStopIfGoingOnBatteries:$false`),
   `-Force`; falls back to `schtasks /Create /F /SC ONLOGON /RL LIMITED` when
   the cmdlet is unavailable (the schtasks path has no AC-power condition —
   the config's `[constraints] ac_only` still applies at runtime).
6. Prints the one elevated command:
   `"<dir>\magictopgrade.exe" service install`.

`-NoTask` skips step 5. `-Version`, `-InstallDir`, `-ReleaseBase` override
their defaults. Re-running updates in place.

`-Uninstall`: unregisters the task, removes the install dir from the user
PATH, deletes the install dir, then prints
`magictopgrade service uninstall` (elevated) and mentions deleting
`%ProgramData%\MagicTopgrade` (service config + state) and
`%USERPROFILE%\.config\magictopgrade` (user config) for a clean slate. It does
not touch `%ProgramData%\MagicTopgrade` itself (owned by the helper service).

## Manual verification (no release needed)

There is no Pester test suite; CI here has no Pester module. Verify by hand:

1. Build and package a local release (zip + `sha256.txt` in `dist\`):
   ```
   powershell -ExecutionPolicy Bypass -File scripts\package-release.ps1
   ```
   (or `-NoBuild` to reuse existing `target\release\*.exe`). Output:
   `dist\magictopgrade-<ver>-x86_64-pc-windows-msvc.zip` containing
   `magictopgrade.exe`, `magictopgrade-helper.exe`, `LICENSE`, and
   `dist\sha256.txt` (`<hash>  <zip name>`).
2. Install from a temp dir using a `file://` base, without touching the task:
   ```powershell
   $base = "file:///" + ((Resolve-Path dist).Path -replace '\\','/')
   powershell -ExecutionPolicy Bypass -File .\install.ps1 `
       -ReleaseBase $base -Version 0.1.0 -InstallDir "$env:TEMP\mtg-test" -NoTask
   ```
   Expect `sha256 OK`, both exes + LICENSE in the temp dir, the dir added to
   the user PATH, and the elevated `service install` command printed.
3. Re-run the same command: PATH says `already present` (no duplicate entry),
   files replaced.
4. `"$env:TEMP\mtg-test\magictopgrade.exe" --version` → `magictopgrade 0.1.0`;
   `magictopgrade-helper.exe --version` → `magictopgrade-helper 0.1.0`.
5. Tamper test: copy `dist\` to a temp dir, change the first two hex chars of
   `sha256.txt`, install with `-ReleaseBase file:///<copy>` → `SHA-256 mismatch
   ... refusing to install`, exit 1, target dir not created.
6. Task test (no `-NoTask`): install to a temp dir, then
   `Get-ScheduledTask -TaskName magictopgrade` shows Action
   `<dir>\magictopgrade.exe` with arguments `run`, an AtLogOn trigger for the
   current user, and `DisallowStartIfOnBatteries = True`. Remove with
   `Unregister-ScheduledTask -TaskName magictopgrade -Confirm:$false` (or
   `-Uninstall`).
   **Caution:** without `-NoTask` on a throwaway dir, a real logon would run a
   magictopgrade pointed at that dir — unregister after checking.
7. Uninstall: `powershell -ExecutionPolicy Bypass -File .\install.ps1
   -InstallDir "$env:TEMP\mtg-test" -Uninstall` → task removed (or "not
   present"), PATH entry removed (back to the previous value), dir deleted,
   `service uninstall` + `%ProgramData%\MagicTopgrade` instructions printed.
8. The elevated path (`magictopgrade service install`, `service uninstall`)
   is covered by `docs/service-setup.md` and must be run by a human in an
   Administrator terminal; it is not exercised by the installer script.

## Things not tested/automatable here

- Real GitHub download (`Invoke-WebRequest` against the release URL) — needs a
  published release; the `file://` path covers the verify/extract logic.
- The `schtasks` fallback path — `Register-ScheduledTask` exists on Win10+, so
  the fallback only runs on systems without the ScheduledTasks module.
- Code signing — the scripts do not sign anything; see DESIGN.md §7 and
  `docs/release.md`.
