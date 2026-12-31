# Akasha installation script (Windows)
# Release archives include playwright-runner\ beside the binaries; Node.js is only needed for the managed browser feature.
# Usage: .\install.ps1 [-InstallDir <path>] [-NoAutoStart]
# -InstallDir: where to copy binaries (default: C:\Akasha)
# -NoAutoStart: do not register daemon to start at user logon
# -VCRedistPath: optionally install a trusted Microsoft VC++ x64 redistributable when missing.
# -InstallUi / -OfferWizard: steps requested by the full installer.

param(
    [string]$InstallDir = "C:\Akasha",
    [switch]$NoAutoStart,
    [switch]$DownloadEmbedded,
    [switch]$SkipEmbeddedDownload,
    [switch]$InstallUi,
    [switch]$OfferWizard,
    [string]$VCRedistPath
)

$ErrorActionPreference = "Stop"

if ($InstallDir -match '^-[a-zA-Z]' -and -not (Test-Path -LiteralPath $InstallDir -ErrorAction SilentlyContinue)) {
    Write-Error "Invalid installation directory '$InstallDir'. Use an absolute path with -InstallDir (e.g. -InstallDir C:\Akasha)."
    exit 1
}

# Script must be run from the directory containing the extracted release (akasha.exe, akasha-daemon.exe, etc.)
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$ParentDir = Split-Path -Parent $ScriptDir
# If run from scripts/ subfolder (e.g. in zip: akasha-windows-x86_64/scripts/install.ps1), binaries are in parent
$BinDir = if (Test-Path (Join-Path $ScriptDir "akasha.exe")) { $ScriptDir } elseif (Test-Path (Join-Path $ParentDir "akasha.exe")) { $ParentDir } else { $ScriptDir }

foreach ($exe in @("akasha.exe", "akasha-daemon.exe", "akasha-tui.exe")) {
    $src = Join-Path $BinDir $exe
    if (-not (Test-Path $src)) {
        Write-Warning "Binary not found: $src. Run this script from the folder where you extracted the release."
        exit 1
    }
}

if (-not [Environment]::Is64BitProcess) { throw 'Use 64-bit PowerShell with this x64 package.' }

# New full archives install the same executable that the desktop feed updates.
# Keep the MSI/NSIS path for older archives without a portable executable.
$portableUi = Join-Path $BinDir 'akasha-ui.exe'
$installPortableUi = $InstallUi -and (Test-Path -LiteralPath $portableUi -PathType Leaf)
if ($installPortableUi) {
    $item = Get-Item -LiteralPath $portableUi
    if (-not $item.Length -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Invalid portable desktop executable.'
    }
} elseif ($InstallUi) {
    $bundles = foreach ($dir in @('', 'msi', 'nsis', 'ui', 'ui\msi', 'ui\nsis')) {
        $base = if ($dir) { Join-Path $BinDir $dir } else { $BinDir }
        if (Test-Path -LiteralPath $base -PathType Container) {
            Get-ChildItem -LiteralPath $base -File | Where-Object { $_.Name -match '^Akasha.*(\.msi|-setup\.exe)$' }
        }
    }
    $desktop = @($bundles | Where-Object Extension -eq '.msi')
    if (-not $desktop.Count) { $desktop = @($bundles | Where-Object Name -like '*-setup.exe') }
    if ($desktop.Count -ne 1) { throw 'Expected one Akasha desktop installer. Extract a complete full package or use -NoInstallUi.' }
    $desktop = $desktop[0]
}

# Check the DLL first: a missing import can otherwise bring up a blocking
# Windows loader dialog even for --version. Never download or run an unsigned EXE.
$runtime = Join-Path $env:SystemRoot 'System32\vcruntime140.dll'
$runtimeHelp = 'Install Microsoft Visual C++ x64 (https://aka.ms/vc14/vc_redist.x64.exe) and retry, or pass -VCRedistPath <local file>.'
if (-not (Test-Path -LiteralPath $runtime -PathType Leaf)) {
    if (-not $VCRedistPath) { throw "Missing vcruntime140.dll. $runtimeHelp" }
    $redist = Get-Item -LiteralPath $VCRedistPath
    if ($redist.Extension -ne '.exe') { throw 'VC++ redistributable must be a local executable.' }
    $signature = Get-AuthenticodeSignature -LiteralPath $redist.FullName
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '(?:^|,\s*)O=Microsoft Corporation(?:,|$)') {
        throw 'VC++ redistributable signature is not trusted or not from Microsoft.'
    }
    $vc = Start-Process -FilePath $redist.FullName -ArgumentList '/install /quiet /norestart' -WindowStyle Hidden -Wait -PassThru
    if ($vc.ExitCode -in 1641,3010) {
        Write-Warning 'VC++ installation requires a restart. Restart Windows and run setup again.'
        exit $vc.ExitCode
    }
    if ($vc.ExitCode -ne 0 -or -not (Test-Path -LiteralPath $runtime -PathType Leaf)) {
        throw "VC++ installation failed (exit $($vc.ExitCode)) or vcruntime140.dll is still missing. $runtimeHelp"
    }
}

$versionLine = & (Join-Path $BinDir 'akasha.exe') --version
if ($LASTEXITCODE -ne 0 -or $versionLine -isnot [string] -or $versionLine -cnotmatch '^akasha (\d+\.\d+\.\d+\S*)$') {
    throw "akasha.exe --version failed (exit $LASTEXITCODE). Check package dependencies. $runtimeHelp"
}
$expectedVersion = $Matches[1]
$marker = Join-Path $BinDir 'akasha-install.json'
if (Test-Path -LiteralPath $marker) {
    $metadata = Get-Content -LiteralPath $marker -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($metadata.version -cne $expectedVersion) { throw 'CLI version does not match akasha-install.json.' }
    if ($InstallUi -and $metadata.desktop_manifest_url -and -not $installPortableUi) {
        throw 'Missing akasha-ui.exe. Extract the complete Windows desktop archive.'
    }
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$InstallDir = (Get-Item -LiteralPath $InstallDir).FullName
Copy-Item (Join-Path $BinDir "akasha.exe") $InstallDir -Force
Copy-Item (Join-Path $BinDir "akasha-daemon.exe") $InstallDir -Force
Copy-Item (Join-Path $BinDir "akasha-tui.exe") $InstallDir -Force
if ($installPortableUi) {
    Copy-Item -LiteralPath $portableUi -Destination $InstallDir -Force
}
# CUDA release zips ship cudart/cuBLAS next to the exes; keep them beside the install target.
foreach ($pat in @("cudart64_*.dll", "cublas64_*.dll", "cublasLt64_*.dll")) {
    Get-ChildItem -Path $BinDir -Filter $pat -ErrorAction SilentlyContinue | ForEach-Object {
        Copy-Item $_.FullName $InstallDir -Force
    }
}
# Full docs/ and playwright-runner/ beside the binaries (daemon resolves Playwright next to the exe)
foreach ($folder in @("docs", "playwright-runner", "spec")) {
    $src = Join-Path $BinDir $folder
    if (Test-Path $src) {
        Copy-Item -Path $src -Destination $InstallDir -Recurse -Force
    }
}
Write-Host "Binaries installed to $InstallDir"

# Keep the updater and variant metadata with the installed binaries.
if ((Test-Path (Join-Path $BinDir 'scripts\update.ps1')) -and (Test-Path (Join-Path $BinDir 'akasha-install.json'))) {
    New-Item -ItemType Directory -Force -Path (Join-Path $InstallDir 'scripts') | Out-Null
    Copy-Item -LiteralPath (Join-Path $BinDir 'scripts\update.ps1') -Destination (Join-Path $InstallDir 'scripts\update.ps1') -Force
    Copy-Item -LiteralPath (Join-Path $BinDir 'akasha-install.json') -Destination (Join-Path $InstallDir 'akasha-install.json') -Force
}

# Initial setup (idempotent: safe to run again)
$akashaExe = Join-Path $InstallDir "akasha.exe"
& $akashaExe init --defaults
if ($LASTEXITCODE -ne 0) {
    throw "akasha init --defaults failed (exit $LASTEXITCODE)."
}

$isCudaBuild = @(Get-ChildItem -Path $InstallDir -Filter "cudart64_*.dll" -ErrorAction SilentlyContinue).Count -gt 0
if ($isCudaBuild) {
    Write-Host ""
    Write-Host "Build NVIDIA CUDA detecte : telechargez le modele GGUF (~1 Go) avant le premier chat GPU." -ForegroundColor Cyan
    Write-Host "  Commande : & '$akashaExe' config models embedded-download" -ForegroundColor Cyan
} else {
    Write-Host ""
    Write-Host "CPU (Candle) : le premier message necessite Internet pour telecharger Qwen3 et ses fichiers (~400 Mo), sauf si le cache Hugging Face est deja complet." -ForegroundColor Cyan
}

$doDownload = $false
if ($DownloadEmbedded) { $doDownload = $true }
elseif (-not $SkipEmbeddedDownload -and $isCudaBuild) {
    $r = Read-Host "Telecharger le modele embarque maintenant (~1 Go) ? [Y/n]"
    $doDownload = ($r -eq "" -or $r -match "^(y|yes)$")
}
if ($doDownload) {
    Write-Host "Telechargement du modele embarque..."
    & $akashaExe config models embedded-download
    if ($LASTEXITCODE -ne 0) {
        throw "Embedded model download failed (exit $LASTEXITCODE)."
    }
}

if ($installPortableUi) {
    $installedUi = Join-Path $InstallDir 'akasha-ui.exe'
    try {
        $shell = New-Object -ComObject WScript.Shell
        $link = $shell.CreateShortcut((Join-Path $shell.SpecialFolders.Item('Programs') 'Akasha Desktop.lnk'))
        $link.TargetPath = $installedUi
        $link.WorkingDirectory = $InstallDir
        $link.Save()
    } catch {
        Write-Warning "Unable to create the Start menu shortcut. Launch $installedUi directly."
    }
    Write-Host 'Desktop app installed.'
} elseif ($InstallUi) {
    Write-Host "Installing desktop app: $($desktop.Name)..."
    if ($desktop.Extension -eq '.msi') {
        $msiexec = Join-Path (Join-Path $env:SystemRoot 'System32') 'msiexec.exe'
        $log = Join-Path ([IO.Path]::GetTempPath()) "Akasha-MSI-$([guid]::NewGuid()).log"
        Write-Host "Windows Installer log: $log"
        $arguments = '/i "{0}" /quiet /norestart /L*v "{1}"' -f $desktop.FullName, $log
        $result = Start-Process -FilePath $msiexec -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
    } else {
        $result = Start-Process -FilePath $desktop.FullName -ArgumentList '/S' -WindowStyle Hidden -Wait -PassThru
    }
    if ($result.ExitCode -in 1641,3010) {
        Write-Warning 'Desktop setup requires a restart. Restart Windows and run setup again.'
        exit $result.ExitCode
    }
    if ($null -eq $result.ExitCode) { throw 'Desktop installer did not return an exit code.' }
    if ($result.ExitCode -ne 0) {
        Write-Warning "Desktop installation failed (exit $($result.ExitCode))."
        exit $result.ExitCode
    }
    Write-Host 'Desktop app installed.'
}

if ($OfferWizard) {
    $r = Read-Host "Lancer l'assistant de configuration maintenant ? [Y/n]"
    if ($r -eq "" -or $r -match "^(y|yes)$") {
        & $akashaExe init
        if ($LASTEXITCODE -ne 0) { throw "Configuration wizard failed (exit $LASTEXITCODE)." }
    }
}

# Optional: add to user PATH
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($userPath -notlike "*$InstallDir*") {
    [Environment]::SetEnvironmentVariable("Path", "$userPath;$InstallDir", "User")
    Write-Host "Added $InstallDir to user PATH. Restart the terminal for it to take effect."
}

# Daemon at logon (Task Scheduler, no admin required)
if (-not $NoAutoStart) {
    $taskName = "AkashaDaemon"
    $action = New-ScheduledTaskAction -Execute $akashaExe -Argument "start" -WorkingDirectory $InstallDir
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Settings $settings -Force | Out-Null
    Write-Host "Scheduled task '$taskName' created: daemon will start at your next logon. To start now: & '$akashaExe' start"
} else {
    Write-Host "Skipped auto-start. To start the daemon manually: & '$akashaExe' start"
}

# Start the same supervisor used by 'akasha start', keeping its process handle.
# A successful launcher exit (or an unrelated daemon on port 3876) is not proof.
function Wait-AkashaReady($Supervisor, $DaemonPath, $Version) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ($timer.Elapsed.TotalSeconds -lt 60) {
        if ($Supervisor.HasExited) { throw "Akasha supervisor exited early (exit $($Supervisor.ExitCode))." }
        $filter = "ParentProcessId = $($Supervisor.Id) AND Name = 'akasha-daemon.exe'"
        foreach ($child in (Get-CimInstance -ClassName Win32_Process -Filter $filter)) {
            if ($child.ExecutablePath -ne $DaemonPath) { continue }
            # Discover the actual profile port. Only poll a loopback listener owned by this child.
            $listeners = Get-NetTCPConnection -State Listen -OwningProcess $child.ProcessId -ErrorAction SilentlyContinue
            foreach ($listener in $listeners) {
                if ($listener.LocalAddress -notin '127.0.0.1','0.0.0.0') { continue }
                if ($env:AKASHA_PORT -and $listener.LocalPort -ne [int]$env:AKASHA_PORT) { continue }
                $url = "http://127.0.0.1:$($listener.LocalPort)/api/status"
                try {
                    $response = Invoke-WebRequest -UseBasicParsing -Uri $url -TimeoutSec 2 -MaximumRedirection 0
                    $state = $response.Content | ConvertFrom-Json
                } catch { continue }
                if ($response.StatusCode -eq 200 -and $state.status -ceq 'ok' -and
                    $state.service -ceq 'akasha-daemon' -and $state.pid -eq $child.ProcessId -and
                    $state.version -ceq $Version -and $true.Equals($state.healthy) -and
                    $false.Equals($state.degraded) -and -not $Supervisor.HasExited) {
                    Write-Host "Daemon ready: $Version (PID $($child.ProcessId), port $($listener.LocalPort))."
                    return
                }
            }
        }
        Start-Sleep -Seconds 1
    }
    throw "No healthy akasha-daemon $Version from $DaemonPath after 60s. Check daemon logs, runtime dependencies and port conflicts."
}

Write-Host 'Starting daemon once...'
$previousSupervisor = $env:AKASHA_SUPERVISOR
try {
    $env:AKASHA_SUPERVISOR = '1'
    $supervisor = Start-Process -FilePath $akashaExe -ArgumentList 'start' -WorkingDirectory $InstallDir -WindowStyle Hidden -PassThru
} finally {
    $env:AKASHA_SUPERVISOR = $previousSupervisor
}
# Do not call 'akasha stop': it can stop unrelated installations. Keep the
# supervisor handle alive until the exact direct child has been identified.
function Stop-FailedStart($Supervisor, $DaemonPath) {
    if ($Supervisor.HasExited) { return }
    $null = $Supervisor.Handle
    $started = $Supervisor.StartTime
    $Supervisor.Kill()
    if (-not $Supervisor.WaitForExit(5000)) { throw 'Supervisor did not stop in time.' }
    $filter = "ParentProcessId = $($Supervisor.Id) AND Name = 'akasha-daemon.exe'"
    foreach ($child in (Get-CimInstance -ClassName Win32_Process -Filter $filter)) {
        if ($child.ExecutablePath -ne $DaemonPath) { continue }
        $proc = Get-Process -Id $child.ProcessId -ErrorAction SilentlyContinue
        if (-not $proc -or $proc.HasExited) { continue }
        # Pin the handle and re-check the parent after lookup to avoid PID reuse.
        $null = $proc.Handle
        if ($proc.StartTime -ge $started -and $proc.Path -eq $DaemonPath -and
            (Get-CimInstance -ClassName Win32_Process -Filter "$filter AND ProcessId = $($proc.Id)")) {
            $proc.Kill()
        }
    }
}

$daemonPath = Join-Path $InstallDir 'akasha-daemon.exe'
try {
    Wait-AkashaReady $supervisor $daemonPath $expectedVersion
} catch {
    $failure = $_
    try { Stop-FailedStart $supervisor $daemonPath }
    catch { Write-Warning "Could not fully clean up the failed launch: $($_.Exception.Message)" }
    throw $failure
}

Write-Host "Installation complete."
exit 0
