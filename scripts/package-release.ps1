#Requires -Version 5.1
<#
.SYNOPSIS
  Package magictopgrade for a GitHub release.

.DESCRIPTION
  Builds the release binaries (cargo build --release), zips them with LICENSE
  into dist/magictopgrade-<version>-<triple>.zip, writes the matching
  dist/sha256.txt, and optionally prints the gh release command.

  ZIP LAYOUT (what install.ps1 expects):
    magictopgrade.exe
    magictopgrade-helper.exe
    LICENSE

.PARAMETER Version
  Release version. Default: the Cargo.toml [package] version.

.PARAMETER Triple
  Target triple. Default: x86_64-pc-windows-msvc.

.PARAMETER NoBuild
  Package existing target\release binaries without running cargo.

.PARAMETER DoubleHash
  Also append a second copy of the zip's line (so local tests can try both
  "<hash>  <file>" and "<hash> *<file>" lookups in sha256.txt).

.EXAMPLE
  .\scripts\package-release.ps1
  .\scripts\package-release.ps1 -NoBuild -Version 0.1.0 -DoubleHash
#>
[CmdletBinding()]
param(
    [string]$Version,
    [string]$Triple = "x86_64-pc-windows-msvc",
    [switch]$NoBuild,
    [switch]$DoubleHash
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $Version) {
    $cargo = Get-Content -Raw (Join-Path $root "Cargo.toml")
    if ($cargo -match '(?ms)^\[package\].*?^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Cannot read the package version from Cargo.toml; pass -Version."
    }
}

$name = "magictopgrade-$Version-$Triple"
$zipName = "$name.zip"
$dist = Join-Path $root "dist"
$rel = Join-Path $root "target\release"

if (-not $NoBuild) {
    Write-Host "==> cargo build --release"
    & cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed ($LASTEXITCODE)" }
}

foreach ($exe in @("magictopgrade.exe", "magictopgrade-helper.exe")) {
    if (-not (Test-Path (Join-Path $rel $exe))) {
        throw "Missing $rel\$exe - run without -NoBuild or build first."
    }
}
$license = Join-Path $root "LICENSE"
if (-not (Test-Path $license)) {
    throw "Missing LICENSE at repo root (the zip must contain it)."
}

if (-not (Test-Path $dist)) { New-Item -ItemType Directory -Path $dist | Out-Null }
$zipPath = Join-Path $dist $zipName
if (Test-Path $zipPath) { Remove-Item -Force $zipPath }

Write-Host "==> zip $zipName"
$stage = Join-Path ([System.IO.Path]::GetTempPath()) ("magictopgrade-pkg-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $rel "magictopgrade.exe") -Destination $stage -Force
Copy-Item -LiteralPath (Join-Path $rel "magictopgrade-helper.exe") -Destination $stage -Force
Copy-Item -LiteralPath $license -Destination $stage -Force
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($stage, $zipPath)
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue

$hash = (Get-FileHash -Algorithm SHA256 -Path $zipPath).Hash.ToLowerInvariant()
$shaPath = Join-Path $dist "sha256.txt"

$lines = @()
if (Test-Path $shaPath) {
    # keep checksums for other versions, replace this asset's line if present
    $lines = @(Get-Content $shaPath | Where-Object { $_ -and ($_ -notmatch [regex]::Escape($zipName) + '$') })
}
$lines += "$hash  $zipName"
if ($DoubleHash) {
    # local-test convenience: a second copy so lookups with or without '*' match
    $lines += "$hash  $zipName"
}
Set-Content -Path $shaPath -Value $lines -Encoding ascii

Write-Host ""
Write-Host "Built:    $zipPath"
Write-Host "Checksum: $hash"
Write-Host "Wrote:    $shaPath"
Write-Host ""
Write-Host "Next: gh release create v$Version $zipPath $shaPath --title 'v$Version'"
