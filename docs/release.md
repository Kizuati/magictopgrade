# Release process (Windows MVP)

## Layout the installer expects

A GitHub release tagged `v<version>` (e.g. `v0.1.0`) carries two assets:

- `magictopgrade-<version>-x86_64-pc-windows-msvc.zip`, containing at the zip
  root:
  - `magictopgrade.exe`
  - `magictopgrade-helper.exe`
  - `LICENSE`
- `sha256.txt`, one line per asset: `<lowercase sha256>  <asset file name>`
  (two spaces). `install.ps1` finds the line whose file name matches the zip
  and verifies the downloaded zip against it; a mismatch or missing entry
  aborts.

`install.ps1` fetches:
- `$ReleaseBase/v<version>/<asset>` when `-Version` (or
  `MAGICTOPGRAde_VERSION`) is given, otherwise `$ReleaseBase/latest/<asset>`,
- `$ReleaseBase/sha256.txt` next to it.
`$ReleaseBase` defaults to
`https://github.com/Kizuati/magictopgrade/releases/download`.

## Steps

1. **Version bump.** Edit `version` in `Cargo.toml` (`[package]`), run
   `cargo build` once so `Cargo.lock` records it, and commit.
   `scripts/package-release.ps1` reads the version from `Cargo.toml` unless
   `-Version` is passed.
2. **Build + package** from the repo root:
   ```
   powershell -ExecutionPolicy Bypass -File scripts\package-release.ps1
   ```
   This runs `cargo build --release`, zips the two exes + `LICENSE` into
   `dist\magictopgrade-<version>-x86_64-pc-windows-msvc.zip`, and writes /
   updates `dist\sha256.txt` (keeping lines for other versions). `-NoBuild`
   reuses `target\release\`; `-DoubleHash` writes the line twice (local test
   convenience only).
3. **Run the tests** before tagging: `cargo test` (unit + helper + e2e).
4. **Local install dry run** (optional, recommended): follow
   `docs/installer.md` steps 2–7 against `file:///…/dist`.
5. **Tag + release** (needs the `gh` CLI or the web UI):
   ```
   git tag v<version>
   git push origin v<version>
   gh release create v<version> dist\magictopgrade-<version>-x86_64-pc-windows-msvc.zip dist\sha256.txt --title "v<version>" --notes "..."
   ```
   The tag must be `v<version>` (with the `v`): the installer builds
   `$ReleaseBase/v<version>/…` from `-Version <version>`.
6. **Verify the published release**: run `install.ps1` without `-Version`
   (uses `latest`), and with `-Version <version>`.

## Notes

- `dist/` is build output (ignored by git).
- **Signing** (DESIGN.md §7): the scripts do not sign. Once a Windows
  code-signing certificate exists, sign `magictopgrade.exe` and
  `magictopgrade-helper.exe` in `scripts/package-release.ps1` *before* zipping
  (e.g. `signtool sign /tr <timestamp-url> /td sha256 /fd sha256 target\release\*.exe`),
  then repackage so `sha256.txt` covers the signed binaries. Until then, the
  alternative is distribution via a package manager (Winget manifest) so
  package-manager reputation carries.
- The release does not need a `topgrade` binary: users install topgrade
  themselves (pinned `18.0.0`, see `docs/topgrade-steps.md`); magictopgrade
  warns at startup on a version mismatch.
- The elevated helper setup (`magictopgrade service install`) is a separate
  step done by the user after install; see `docs/service-setup.md`.
