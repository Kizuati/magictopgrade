#Requires -Version 5.1
<#
.SYNOPSIS
  Install (or remove) magictopgrade for the current user on Windows.

.DESCRIPTION
  Installs per user, with NO self-elevation (no UAC prompt):
    1. downloads magictopgrade-<version>-x86_64-pc-windows-msvc.zip (+ sha256.txt)
       from the GitHub release, verifies the ZIP's SHA-256, and refuses to
       continue on mismatch;
    2. extracts magictopgrade.exe and magictopgrade-helper.exe to
       %LOCALAPPDATA%\Programs\magictopgrade;
    3. adds that directory to the user PATH (idempotent);
    4. registers a logon scheduled task "magictopgrade" that runs
       "<install dir>\magictopgrade.exe run" at logon, only on AC power.
  The only elevated command is `magictopgrade service install` (the helper
  service), printed at the end for you to run once in an Administrator
  PowerShell.

  Re-running updates in place (binaries are replaced; task is re-registered
  with -Force).

.PARAMETER Version
  Release version, e.g. 0.1.0. Default: latest. Environment override:
  MAGICTOPGRAde_VERSION (checked first).

.PARAMETER InstallDir
  Install directory. Default: "$env:LOCALAPPDATA\Programs\magictopgrade".

.PARAMETER ReleaseBase
  Base URL that hosts the release assets. Default:
  https://github.com/Kizuati/magictopgrade/releases/download
  The assets are fetched as "$ReleaseBase/v$Version/<asset>" (or
  "$ReleaseBase/latest/<asset>" when no version is given).
  For local testing use a file:// path, e.g. file:///C:/repo/dist - then the
  files are read as "$ReleaseBase/<asset>" with no version segment.

.PARAMETER NoTask
  Do not register the logon scheduled task.

.PARAMETER Uninstall
  Remove the logon task, the install directory and its PATH entry. Does not
  remove %ProgramData%\MagicTopgrade (owned by the helper service) or
  %USERPROFILE%\.config\magictopgrade (your config).

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\install.ps1
  powershell -ExecutionPolicy Bypass -File .\install.ps1 -Version 0.1.0 -NoTask
  powershell -ExecutionPolicy Bypass -File .\install.ps1 -Uninstall
#>
[CmdletBinding()]
param(
    [string]$Version,
    [string]$InstallDir,
    [string]$ReleaseBase = "https://github.com/Kizuati/magictopgrade/releases/download",
    [switch]$NoTask,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"
$Triple = "x86_64-pc-windows-msvc"
$TaskName = "magictopgrade"
$Exes = @("magictopgrade.exe", "magictopgrade-helper.exe")

if (-not $InstallDir) {
    $InstallDir = Join-Path $env:LOCALAPPDATA "Programs\magictopgrade"
}
$InstallDir = [System.IO.Path]::GetFullPath($InstallDir)

function Write-Step([string]$msg) { Write-Host "==> $msg" }
function Fail([string]$msg) { Write-Host "error: $msg" -ForegroundColor Red; exit 1 }

# ---------------------------------------------------------------------------
# Uninstall
# ---------------------------------------------------------------------------
if ($Uninstall) {
    Write-Step "Removing logon task '$TaskName'"
    $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($task) {
        Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
        Write-Host "    task removed"
    } else {
        Write-Host "    task not present"
    }

    Write-Step "Removing $InstallDir from the user PATH"
    $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if ($userPath) {
        $parts = $userPath -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -ne $InstallDir.TrimEnd('\') }
        $newPath = ($parts -join ';')
        if ($newPath -ne $userPath) {
            [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
            Write-Host "    PATH updated"
        } else {
            Write-Host "    not on PATH"
        }
    } else {
        Write-Host "    user PATH is empty"
    }

    Write-Step "Deleting $InstallDir"
    if (Test-Path $InstallDir) {
        Remove-Item -Recurse -Force $InstallDir
        Write-Host "    deleted"
    } else {
        Write-Host "    not present"
    }

    Write-Host ""
    Write-Host "Still to do (elevated, one time):"
    Write-Host "  Open PowerShell as Administrator and run:  magictopgrade service uninstall"
    Write-Host "  (that removes the SYSTEM helper service and HKLM\SOFTWARE\MagicTopgrade)."
    Write-Host "  Then, if you want a clean slate, delete %ProgramData%\MagicTopgrade"
    Write-Host "  (service config + state) and %USERPROFILE%\.config\magictopgrade (your config)."
    exit 0
}

# ---------------------------------------------------------------------------
# Resolve version
# ---------------------------------------------------------------------------
if (-not $Version -and $env:MAGICTOPGRAde_VERSION) { $Version = $env:MAGICTOPGRAde_VERSION }
$isFileBase = $ReleaseBase -match '^(?i)file://'
$isDefaultBase = $ReleaseBase.TrimEnd('/') -eq "https://github.com/Kizuati/magictopgrade/releases/download"

if ($isFileBase) {
    $base = $ReleaseBase.TrimEnd('/')
} elseif ($Version) {
    if ($Version -match '^v') { $Version = $Version.Substring(1) }
    $base = "$($ReleaseBase.TrimEnd('/'))/v$Version"
} else {
    if (-not $isDefaultBase) {
        Fail "-Version is required when -ReleaseBase is not the default release URL."
    }
    $Version = "latest"
    $base = "$($ReleaseBase.TrimEnd('/'))/latest"
}
$assetVersion = $Version

$asset = "magictopgrade-$assetVersion-$Triple.zip"
$zipUrl = "$base/$asset"
$shaUrl = "$base/sha256.txt"

# ---------------------------------------------------------------------------
# Download + verify
# ---------------------------------------------------------------------------
$stage = Join-Path ([System.IO.Path]::GetTempPath()) ("magictopgrade-install-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $stage -Force | Out-Null
try {
    Write-Step "Downloading $zipUrl"
    $zipPath = Join-Path $stage $asset
    try {
        if ($isFileBase) {
            Copy-Item -LiteralPath ([uri]$zipUrl).LocalPath -Destination $zipPath -Force
        } else {
            [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
            Invoke-WebRequest -Uri $zipUrl -OutFile $zipPath -UseBasicParsing
        }
    } catch {
        Fail "download failed: $zipUrl ($($_.Exception.Message)). Is the version tag published?"
    }

    Write-Step "Downloading $shaUrl"
    $shaPath = Join-Path $stage "sha256.txt"
    try {
        if ($isFileBase) {
            Copy-Item -LiteralPath ([uri]$shaUrl).LocalPath -Destination $shaPath -Force
        } else {
            Invoke-WebRequest -Uri $shaUrl -OutFile $shaPath -UseBasicParsing
        }
    } catch {
        Fail "download failed: $shaUrl ($($_.Exception.Message)). No checksum file -> refusing to install."
    }

    # sha256.txt format: "<64 hex>  <file name>" (or "*<file name>" / a path to it).
    $expected = $null
    foreach ($line in (Get-Content -Path $shaPath | Where-Object { $_.Trim() })) {
        if ($line -match '^([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
            $fname = Split-Path -Leaf $Matches[2].Trim()
            if ($fname -ieq $asset) { $expected = $Matches[1].ToLowerInvariant(); break }
        }
    }
    if (-not $expected) {
        Fail "sha256.txt has no entry for $asset."
    }
    $actual = (Get-FileHash -Algorithm SHA256 -Path $zipPath).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
        Write-Host "  expected: $expected" -ForegroundColor Red
        Write-Host "  actual:   $actual" -ForegroundColor Red
        Fail "SHA-256 mismatch for $asset - refusing to install."
    }
    Write-Host "    sha256 OK: $actual"

    Write-Step "Extracting to $InstallDir"
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $extract = Join-Path $stage "extract"
    New-Item -ItemType Directory -Path $extract -Force | Out-Null
    [System.IO.Compression.ZipFile]::ExtractToDirectory($zipPath, $extract)

    # A running magictopgrade.exe would block the replace.
    foreach ($name in $Exes) {
        $p = Join-Path $InstallDir $name
        $proc = Get-Process -Name ([System.IO.Path]::GetFileNameWithoutExtension($name)) -ErrorAction SilentlyContinue
        if ($proc -and (Test-Path $p)) {
            try { $procPath = $proc[0].Path } catch { $procPath = $p }
            if ($procPath -and ($procPath.TrimEnd('\') -ieq $p.TrimEnd('\'))) {
                Write-Host "    stopping running $name (pid $($proc[0].Id))"
                $proc | Stop-Process -Force
                Start-Sleep -Milliseconds 400
            }
        }
    }

    if (-not (Test-Path $InstallDir)) { New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null }
    foreach ($name in $Exes) {
        $src = Join-Path $extract $name
        if (-not (Test-Path $src)) { Fail "the release zip does not contain $name" }
        Copy-Item -LiteralPath $src -Destination (Join-Path $InstallDir $name) -Force
        Write-Host "    $name"
    }
    $lic = Join-Path $extract "LICENSE"
    if (Test-Path $lic) { Copy-Item -LiteralPath $lic -Destination (Join-Path $InstallDir "LICENSE") -Force }
} finally {
    Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
}

# ---------------------------------------------------------------------------
# User PATH (idempotent)
# ---------------------------------------------------------------------------
Write-Step "Adding $InstallDir to the user PATH"
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
$parts = @()
if ($userPath) { $parts = @($userPath -split ';' | Where-Object { $_ }) }
$already = $false
foreach ($p in $parts) {
    if ($p.TrimEnd('\') -ieq $InstallDir.TrimEnd('\')) { $already = $true; break }
}
if (-not $already) {
    $parts += $InstallDir
    [Environment]::SetEnvironmentVariable("Path", ($parts -join ';'), "User")
    Write-Host "    added"
} else {
    Write-Host "    already present"
}
# Make it usable in this session too.
if (-not (($env:Path -split ';') | Where-Object { $_ -and ($_.TrimEnd('\') -ieq $InstallDir.TrimEnd('\')) })) {
    $env:Path = $InstallDir + ';' + $env:Path
}

# ---------------------------------------------------------------------------
# Logon task
# ---------------------------------------------------------------------------
$exe = Join-Path $InstallDir "magictopgrade.exe"
if (-not $NoTask) {
    Write-Step "Registering logon task '$TaskName'"
    $registered = $false
    if (Get-Command Register-ScheduledTask -ErrorAction SilentlyContinue) {
        try {
            $action = New-ScheduledTaskAction -Execute $exe -Argument "run" -WorkingDirectory $InstallDir
            $trigger = New-ScheduledTaskTrigger -AtLogOn -User ([System.Security.Principal.WindowsIdentity]::GetCurrent().Name)
            # On battery: don't start; AC power required.
            $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries:$false -DontStopIfGoingOnBatteries:$false -StartWhenAvailable
            $principal = New-ScheduledTaskPrincipal -UserId ([System.Security.Principal.WindowsIdentity]::GetCurrent().Name) -LogonType Interactive -RunLevel Limited
            Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger -Settings $settings -Principal $principal -Description "magictopgrade: updates at login" -Force | Out-Null
            $registered = $true
            Write-Host '    registered (Register-ScheduledTask, at logon, AC power only)'
        } catch {
            Write-Host '    Register-ScheduledTask failed; falling back to schtasks'
        }
    }
    if (-not $registered) {
    & schtasks.exe /Create /F /TN $TaskName /SC ONLOGON /RL LIMITED /TR ('"{0}" run' -f $exe)
        if ($LASTEXITCODE -ne 0) {
            Fail "schtasks /Create failed ($LASTEXITCODE). Re-run with -NoTask to skip the logon task."
        }
        Write-Host "    registered (schtasks, at logon)"
    }
    Write-Host "    note: schtasks has no AC-power condition; the cmdlet path does."
} else {
    Write-Host "==> Skipping the logon task (-NoTask)"
}

# ----
$output = Join-Path $InstallDir "magictopgrade.exe"
Write-Host ""
Write-Host "magictopgrade is installed in $InstallDir"
Write-Host ""
Write-Host "One elevated command is still needed (the SYSTEM helper service):"
Write-Host "  Open PowerShell as Administrator and run:"
Write-Host ('    "{0}" service install' -f $exe)
Write-Host "  That is the only elevation prompt; the scheduled task never needs one."
Write-Host ""
Write-Host "Then:"
Write-Host "  * config:  $env:USERPROFILE\.config\magictopgrade\config.toml (validated by: magictopgrade config check)"
Write-Host "  * logs:    $env:USERPROFILE\.local\state\magictopgrade\logs"
Write-Host "  * preview: magictopgrade run --dry-run"
Write-Host "  * remove:  powershell -ExecutionPolicy Bypass -File install.ps1 -Uninstall"
Write-Host "  Open a new terminal so PATH picks up $InstallDir."
exit 0
