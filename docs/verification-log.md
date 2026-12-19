# Verification log

Manual checks that cannot be automated (require elevation, a real display, or
network reachability). One entry per check: date, what was done, result.

## System phase (Windows Update COM)

- **Check:** with the helper service installed and elevated
  (`magictopgrade service install` in an Administrator terminal), run
  `magictopgrade run` and inspect `%ProgramData%\MagicTopgrade\logs\journal.ndjson`.
- **Expect:** a `phase_start` for `system`, then a `phase_end` for `system`
  whose `message` carries the search/install counts (or a failed-COM HRESULT —
  fail-soft means even a WUA-disabled machine yields a complete phase with
  `reboot_required = false`), and a boolean `reboot_required` field (`true`
  only when the installer reports a reboot is pending; magictopgrade itself
  never reboots).
- **Status:** not yet run (the COM call itself is manual; everything around it
  is unit-tested, and the pipe transport is covered by the privileged-phase
  tests). TODO: run once with the service installed.
