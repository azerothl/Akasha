# Akasha unified setup (Windows)
# Run after extracting the "full" zip. Prompts for: install desktop app (Tauri), daemon at logon.
# The release zip also includes playwright-runner\ next to the binaries (managed browser). Node.js + npm are required only if you use that feature; the daemon can auto-install deps on first use unless AKASHA_PLAYWRIGHT_AUTO_INSTALL=0.
# Usage: .\setup.ps1 [-InstallDir <path>] [-InstallUi] [-NoInstallUi] [-AutoStart] [-NoAutoStart]
# Without flags, prompts interactively. -NonInteractive defaults to CLI only,
# no logon task, no model download and no configuration wizard.
# -VCRedistPath <file> opts in to a local, Microsoft-signed VC++ x64 installer.

param(
    [string]$InstallDir = "C:\Akasha",
    [switch]$InstallUi,
    [switch]$NoInstallUi,
    [switch]$AutoStart,
    [switch]$NoAutoStart,
    [switch]$DownloadEmbedded,
    [switch]$SkipEmbeddedDownload,
    [switch]$NonInteractive,
    [string]$VCRedistPath
)

$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$ParentDir = Split-Path -Parent $ScriptDir
# When run from full zip: binaries may be in same dir as scripts (ParentDir) or in ScriptDir
$RootDir = if (Test-Path (Join-Path $ParentDir "akasha.exe")) { $ParentDir } elseif (Test-Path (Join-Path $ScriptDir "akasha.exe")) { $ScriptDir } else { $ParentDir }

$InstallScript = Join-Path $ScriptDir "install.ps1"
if (-not (Test-Path $InstallScript)) {
    $InstallScript = Join-Path $RootDir "scripts\install.ps1"
}
if (-not (Test-Path $InstallScript)) {
    Write-Host "install.ps1 not found. Run this script from the extracted Akasha full package." -ForegroundColor Red
    exit 1
}

Write-Host "=== Akasha installation ===" -ForegroundColor Cyan
Write-Host "This will install: CLI, daemon, TUI. Optionally: desktop app (interface web) and daemon at Windows logon."
Write-Host ""

# Resolve InstallUi / NoInstallUi
$doInstallUi = $null
if ($InstallUi) { $doInstallUi = $true }
elseif ($NoInstallUi) { $doInstallUi = $false }
elseif ($NonInteractive) { $doInstallUi = $false }
if ($null -eq $doInstallUi) {
    $uiBundle = Test-Path -LiteralPath (Join-Path $RootDir 'akasha-ui.exe') -PathType Leaf
    foreach ($base in @($RootDir, (Join-Path $RootDir "ui"))) {
        if (Get-ChildItem -Path $base -Filter "*.msi" -ErrorAction SilentlyContinue | Select-Object -First 1) { $uiBundle = $true; break }
        if (Get-ChildItem -Path $base -Filter "*-setup.exe" -ErrorAction SilentlyContinue | Select-Object -First 1) { $uiBundle = $true; break }
        if (Get-ChildItem -Path (Join-Path $base "msi") -Filter "*.msi" -ErrorAction SilentlyContinue | Select-Object -First 1) { $uiBundle = $true; break }
        if (Get-ChildItem -Path (Join-Path $base "nsis") -Filter "*.exe" -ErrorAction SilentlyContinue | Select-Object -First 1) { $uiBundle = $true; break }
    }
    if ($uiBundle) {
        $r = Read-Host "Install desktop app (web interface)? [Y/n]"
        $doInstallUi = ($r -eq "" -or $r -match "^(y|yes)$")
    } else {
        $doInstallUi = $false
    }
}

# Resolve AutoStart / NoAutoStart
$doAutoStart = $null
if ($AutoStart) { $doAutoStart = $true }
elseif ($NoAutoStart) { $doAutoStart = $false }
elseif ($NonInteractive) { $doAutoStart = $false }
if ($null -eq $doAutoStart) {
    $r = Read-Host "Start Akasha daemon at every logon? [Y/n]"
    $doAutoStart = ($r -eq "" -or $r -match "^(y|yes)$")
}

# 1) Install CLI + daemon + TUI (init, PATH, optional task)
# Use hashtable splatting: array splat with a switch (e.g. @(...,"-NoAutoStart")) misparses and
# can set -InstallDir to the literal "-InstallDir" (PowerShell pairs array elements incorrectly).
$installSplat = @{ InstallDir = $InstallDir }
if (-not $doAutoStart) { $installSplat.NoAutoStart = $true }
if ($DownloadEmbedded) { $installSplat.DownloadEmbedded = $true }
if ($SkipEmbeddedDownload -or $NonInteractive) { $installSplat.SkipEmbeddedDownload = $true }
if ($VCRedistPath) { $installSplat.VCRedistPath = $VCRedistPath }
if ($doInstallUi) { $installSplat.InstallUi = $true }
if (-not $NonInteractive) { $installSplat.OfferWizard = $true }
& $InstallScript @installSplat
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host ""
Write-Host "Setup complete." -ForegroundColor Green
Write-Host "  CLI: $InstallDir\akasha.exe (restart the terminal for PATH changes)"
if ($doInstallUi) {
    if (Test-Path -LiteralPath (Join-Path $InstallDir 'akasha-ui.exe') -PathType Leaf) {
        Write-Host "  Desktop app: $InstallDir\akasha-ui.exe"
    } else {
        Write-Host "  Desktop app: use the Start menu."
    }
}
exit 0
