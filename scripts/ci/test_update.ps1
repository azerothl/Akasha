# Isolated Windows PowerShell 5.1 updater regression: never runs installed executables.
param([Parameter(Mandatory = $true)][string]$Fixture)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$updater = Join-Path $root 'scripts\update.ps1'
$install = Join-Path $Fixture 'installed'
$userData = Join-Path $Fixture 'user-data'
New-Item -ItemType Directory -Path $userData | Out-Null
[IO.File]::WriteAllText((Join-Path $userData 'model.gguf'), 'user model sentinel')
[IO.File]::WriteAllText((Join-Path $userData 'akasha.db'), 'initial database')
[IO.File]::WriteAllText((Join-Path $userData 'llm_router.yaml'), 'initial configuration')
. $updater -InstallDir $install -DataDir $userData
$script:Marker = Get-Content (Join-Path $install 'akasha-install.json') -Raw | ConvertFrom-Json
$script:Cache = Join-Path $install '.akasha-update'
New-Item -ItemType Directory -Force -Path $script:Cache | Out-Null
$requests = New-Object Collections.Generic.List[string]
$corruptDownload = $false
function Assert($Condition, [string]$Message) { if (-not $Condition) { throw $Message } }
function Assert-Throws([scriptblock]$Action, [string]$Message) {
    $threw = $false
    try { & $Action | Out-Null } catch { $threw = $true }
    Assert $threw $Message
}
function Save-UpdateDownload([string]$Url, [string]$Destination, [long]$ExpectedSize = -1) {
    $name = ([Uri]$Url).Segments[-1]
    $requests.Add($name)
    Copy-Item -LiteralPath (Join-Path $Fixture $name) -Destination $Destination -Force
    if ($corruptDownload -and $name -match '-akasha-daemon-') { [IO.File]::WriteAllText($Destination, 'invalid asset') }
}
function Get-AkashaProcesses { return @() }
function Get-DesktopProcesses { return @() }
function Start-UpdatedDaemon { throw 'No daemon should be launched by this isolated fixture' }
function Start-Sleep { param($Seconds, $Milliseconds) }

Assert ((Convert-UpdateNativePath '\\?\C:\Akasha') -eq 'C:\Akasha') 'Verbatim disk path not normalized for process matching'
Assert ((Convert-UpdateNativePath '\\?\UNC\server\share\Akasha') -eq '\\server\share\Akasha') 'Verbatim UNC path not normalized'
Assert ((Resolve-UpdateDataDir '~\akasha') -eq (Join-Path $env:USERPROFILE 'akasha')) 'Tilde data directory must resolve against the user profile'
$resolvedUserData=Resolve-UpdateDataDir $userData
$DataDir = $resolvedUserData
# Windows PowerShell/.NET may expand the hosted runner's RUNNER~1 alias.
# Compare canonical paths and actual contents, rather than the spelling of TEMP.
Assert ($resolvedUserData -eq [IO.Path]::GetFullPath($userData)) 'Absolute data directory changed'
Assert ([IO.File]::ReadAllText((Join-Path $resolvedUserData 'model.gguf')) -eq 'user model sentinel') 'Resolved data directory lost its original contents'
Assert-Throws { Resolve-UpdateDataDir 'relative-data' } 'Relative data directory must not use updater working directory'
Assert-Throws { Resolve-UpdateDataDir '' } 'Empty data directory accepted'

foreach ($path in @('../outside', 'docs/../../outside', 'C:/outside', 'docs/a:stream', 'docs/CON', 'docs/trailing.')) {
    Assert-Throws { Resolve-UpdatePath $install $path } "Accepted unsafe path $path"
}
Assert-Throws { Assert-UpdateUrl 'http://example.com/update.zip' } 'Accepted an HTTP update'
Assert-Throws { Assert-UpdateUrl 'https://github.com/other/project/releases/download/asset.zip' } 'Untrusted public repository accepted'
Assert-Throws { Assert-UpdateUrl 'http://127.0.0.1:8081/manifest.json' } 'Local test feed enabled implicitly'
$ApiBase = 'http://127.0.0.1:8081'
Assert-UpdateUrl 'http://127.0.0.1:8081/component.zip'
Assert-Throws { Assert-UpdateUrl 'http://127.0.0.1:8082/component.zip' } 'Test feed escaped its port'
Assert-Throws { Assert-UpdateUrl 'https://example.com/component.zip' $true } 'Test feed escaped its origin'
$ApiBase = 'https://updates.example.org'
Assert-UpdateUrl 'https://updates.example.org/asset.zip'
Assert-Throws { Assert-UpdateUrl 'https://example.com/asset.zip' } 'Arbitrary host accepted for custom feed'
$ApiBase = ''
Assert (Test-NewerVersion '1.0.1-beta.10' '1.0.1-beta.9') 'Numeric prerelease comparison'
Assert (Test-NewerVersion '1.0.1' '1.0.1-rc.1') 'Stable release does not supersede RC'
Assert (-not (Test-NewerVersion '1.0.1-beta.2' '1.0.1')) 'Downgrade to beta allowed'
Assert-Throws { Test-NewerVersion '1.0.1-beta.02' '1.0.0' } 'Malformed prerelease identifier accepted'
$Mode = 'Check'
Assert (Prepare-AkashaUpdate) 'Check-only failed to find available update'
$checkStatus = Get-Content (Join-Path $script:Cache 'status.json') -Raw | ConvertFrom-Json
Assert ($checkStatus.state -eq 'available' -and $checkStatus.channel -eq 'stable') 'Check status or channel missing'
Assert ($requests.Count -eq 1 -and -not (Test-Path -LiteralPath (Join-Path $script:Cache 'staging'))) 'Check-only downloaded components'
$Mode = 'Prepare'
$before = Get-UpdateHash (Join-Path $install 'akasha-daemon.exe')
$oldDaemonBytes = [IO.File]::ReadAllBytes((Join-Path $install 'akasha-daemon.exe'))
$oldMarkerBytes = [IO.File]::ReadAllBytes((Join-Path $install 'akasha-install.json'))
$corruptDownload = $true
Assert-Throws { Prepare-AkashaUpdate } 'Accepted an asset with the wrong SHA-256'
Assert ((Get-UpdateHash (Join-Path $install 'akasha-daemon.exe')) -eq $before) 'Corrupt asset modified installation'
$corruptDownload = $false
$requests.Clear()
Assert (Prepare-AkashaUpdate) 'No update prepared'
Assert ((Get-UpdateHash (Join-Path $install 'akasha-daemon.exe')) -eq $before) 'Preparation modified installed daemon'
Assert ($requests.Count -eq 3) ('Expected only manifest, daemon and resources requests: ' + ($requests -join ', '))
Assert (@($requests | Where-Object { $_ -match '-(cudart|akasha-tui)-' }).Count -eq 0) 'Downloaded unchanged CUDA/TUI'
$firstRequests = $requests.Count
Assert (Prepare-AkashaUpdate) 'Repeated prepare lost update'
Assert ($requests.Count -eq ($firstRequests + 1)) 'Repeated prepare downloaded staged assets again'

$manifest = Get-Content (Join-Path $Fixture 'akasha-update-windows-x86_64-cuda.json') -Raw | ConvertFrom-Json
$partial = $manifest | ConvertTo-Json -Depth 20 | ConvertFrom-Json
$partial.components = @($partial.components | Where-Object name -ne 'cublasLt64_12')
Assert-Throws { Assert-UpdateManifest $partial $script:Marker.target $install } 'Missing cuBLAS Lt accepted'
$script:Channel = 'preview'
Assert-Throws { Assert-UpdateManifest $manifest $script:Marker.target $install } 'Stable manifest accepted on preview channel'
$script:Channel = 'stable'
$ExpectedVersion = '1.1.1'
Assert-Throws { Assert-UpdateManifest $manifest $script:Marker.target $install } 'Different version accepted after confirmation'
$ExpectedVersion = ''
$desktopPath = Join-Path $install 'akasha-ui.exe'
[IO.File]::WriteAllText($desktopPath, 'old desktop')
Assert-Throws { Assert-UpdateManifest $manifest $script:Marker.target $install } 'Partial runtime update accepted for Desktop'
Remove-Item -LiteralPath $desktopPath
function Get-DesktopProcesses { return @([pscustomobject]@{ ProcessId = 99 }) }
Assert-Throws { Assert-InstallationIdle } 'CLI update would replace a running desktop'
Assert-Throws { Assert-InstallationIdle 100 } 'A foreign client requested a restart'
Assert-InstallationIdle 99
function Get-DesktopProcesses { return @() }
$guard = Join-Path $script:Cache 'failed-install.json'
Write-UpdateJson $guard @{ channel = 'stable'; version = '1.1.0'; error = 'Simulated failure' }
Assert (Prepare-AkashaUpdate) 'Preparation failed after simulated rollback'
$retry = Get-Content (Join-Path $script:Cache 'status.json') -Raw | ConvertFrom-Json
Assert ($retry.state -eq 'ready' -and $retry.error -match 'Simulated failure') 'Rollback allowed repeating automatic installation'
Remove-Item -LiteralPath $guard
Assert (Prepare-AkashaUpdate) 'Manual retry preparation failed'
$duplicate = $manifest | ConvertTo-Json -Depth 20 | ConvertFrom-Json
$duplicate.components[0].files += $duplicate.components[0].files[0]
Assert-Throws { Assert-UpdateManifest $duplicate 'windows-x86_64-cuda' $install } 'Accepted duplicate manifest file'
Assert-Throws { Assert-UpdateManifest $manifest 'windows-x86_64' $install } 'Accepted wrong CUDA variant'
Assert-Throws { Expand-UpdateComponent (Join-Path $Fixture 'evil.zip') $manifest.components[0] (Join-Path $script:Cache 'evil') } 'Accepted ZIP traversal'

# An automatic check from the newly restarted daemon cannot claim the live transaction.
$identity = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes([IO.Path]::GetFullPath($install).ToLowerInvariant()))).Replace('-', '')
$mutex = New-Object Threading.Mutex($true, ('Local\AkashaUpdate-' + $identity))
try {
    Set-UpdateStatus 'applying' '1.1.0'
    $snapshot = Get-Content -LiteralPath (Join-Path $script:Cache 'status.json') -Raw
    $checker = New-Object Diagnostics.ProcessStartInfo
    $checker.FileName = 'powershell.exe'
    $checker.Arguments = '-NoProfile -ExecutionPolicy Bypass -File "' + $updater + '" -Mode Check -InstallDir "' + $install + '" -DataDir "' + $userData + '" -ApiBase http://127.0.0.1:1'
    $checker.UseShellExecute = $false
    $checker.RedirectStandardError = $true
    $checker.CreateNoWindow = $true
    $process = [Diagnostics.Process]::Start($checker)
    $errorOutput = $process.StandardError.ReadToEnd()
    $process.WaitForExit()
    Assert ($process.ExitCode -ne 0 -and $errorOutput -match 'Another update operation') ('Concurrent check did not yield: ' + $errorOutput)
    Assert ((Get-Content -LiteralPath (Join-Path $script:Cache 'status.json') -Raw) -ceq $snapshot) 'Live status modified by background check'
} finally { $mutex.ReleaseMutex(); $mutex.Dispose() }
Set-UpdateStatus 'ready' '1.1.0'

# Run the actual entry point with a declined confirmation. A ready update works offline.
$startInfo = New-Object Diagnostics.ProcessStartInfo
$startInfo.FileName = 'powershell.exe'
$startInfo.Arguments = '-NoProfile -ExecutionPolicy Bypass -File "' + $updater + '" -Mode Install -InstallDir "' + $install + '" -DataDir "' + $userData + '"'
$startInfo.UseShellExecute = $false
$startInfo.CreateNoWindow = $true
$startInfo.RedirectStandardInput = $true
$startInfo.RedirectStandardOutput = $true
$startInfo.RedirectStandardError = $true
$process = [Diagnostics.Process]::Start($startInfo)
$process.StandardInput.WriteLine('n')
$process.StandardInput.Close()
$output = $process.StandardOutput.ReadToEnd()
$errorOutput = $process.StandardError.ReadToEnd()
$process.WaitForExit()
Assert ($process.ExitCode -eq 0 -and $output.Contains('kept ready')) ('Declined update failed: ' + $output + $errorOutput)
Assert ((Get-UpdateHash (Join-Path $install 'akasha-daemon.exe')) -eq $before) 'Declining installed the update'

$staged = Join-Path $script:Cache 'staging\1.1.0\akasha-daemon.exe'
$valid = [IO.File]::ReadAllBytes($staged)
[IO.File]::WriteAllText($staged, 'corrupt')
Assert-Throws { Apply-AkashaUpdate } 'Accepted damaged staging payload'
Assert ((Get-UpdateHash (Join-Path $install 'akasha-daemon.exe')) -eq $before) 'Damaged staging modified installation'
[IO.File]::WriteAllBytes($staged, $valid)

# Simulate refusal after the daemon has been replaced, and verify rollback.
function Move-Item {
    [CmdletBinding()]param([string]$LiteralPath, [string]$Destination, [switch]$Force)
    if ([IO.Path]::GetFileName($Destination) -ieq 'akasha-install.json' -and [IO.Path]::GetFileName($LiteralPath) -ieq 'akasha-install.json.update-new') {
        $script:attempts++
        if ($script:refusal -eq 'cancelled') { throw [System.ComponentModel.Win32Exception]::new(1223) }
        if ($script:refusal -eq 'denied') { throw [System.UnauthorizedAccessException]::new() }
        throw [System.IO.IOException]::new('Simulated sharing violation')
    }
    Microsoft.PowerShell.Management\Move-Item @PSBoundParameters
}
foreach ($script:refusal in @('cancelled','denied','File still in use')) {
    $script:attempts = 0
    $failure = ''
    try { Apply-AkashaUpdate } catch { $failure = $_.Exception.Message; $stack = $_.ScriptStackTrace }
    Assert ($failure -match $script:refusal) "Expected $script:refusal, got $failure after $script:attempts attempts at $stack"
    $expectedAttempts = if ($script:refusal -eq 'File still in use') { 20 } else { 1 }
    Assert ($script:attempts -eq $expectedAttempts) "Unexpected retry count for $script:refusal"
    Assert ((Get-UpdateHash (Join-Path $install 'akasha-daemon.exe')) -eq $before) 'Rollback did not restore the daemon'
    Assert ((Get-Content (Join-Path $install 'akasha-install.json') -Raw | ConvertFrom-Json).version -eq '1.0.0') 'Rollback changed installed version'
    Assert (-not (Test-Path -LiteralPath (Join-Path $script:Cache 'transaction.json'))) 'Incomplete rollback after refusal'
}
Remove-Item Function:\Move-Item

# A failed new-daemon health check must restore the files and restart the old daemon.
$script:restartAttempts = 0
function Get-AkashaProcesses { return @([pscustomobject]@{ Name = 'akasha-daemon.exe'; ProcessId = 2147483647 }) }
$script:active = 'waiting_user_input'
function Invoke-RestMethod {
    param([string]$Uri,[switch]$UseBasicParsing,[int]$TimeoutSec,[int]$MaximumRedirection)
    if ($Uri.EndsWith('/status')) { return @{ service='akasha-daemon'; pid=2147483647; data_dir=$userData } }
    if ($script:active -and $Uri.EndsWith('=' + $script:active)) { return @{ tasks=@(@{status=$script:active}) } }
    return @{ tasks=@() }
}
foreach ($script:active in @('pending','running','queued','waiting_user_input')) {
    Assert-Throws { Assert-InstallationIdle } ('Did not defer for ' + $script:active)
}
$script:active = ''
Assert-InstallationIdle
function Stop-Process { [CmdletBinding()]param([int]$Id) }
function Start-UpdatedDaemon {
    $script:restartAttempts++
    if ($script:restartAttempts -eq 1) {
        [IO.File]::WriteAllText((Join-Path $userData 'akasha.db'), 'invalid migration')
        [IO.File]::WriteAllText((Join-Path $userData 'akasha.db-wal'), 'stale WAL')
        [IO.File]::WriteAllText((Join-Path $userData 'llm_router.yaml'), 'invalid configuration')
        throw 'Injected health failure'
    }
}
Assert-Throws { Apply-AkashaUpdate } 'Failed health check was ignored'
Assert ($script:restartAttempts -eq 2) 'Old daemon was not restarted after health failure'
Assert ((Get-UpdateHash (Join-Path $install 'akasha-daemon.exe')) -eq $before) 'Health failure did not restore old daemon'
Assert ((Get-Content (Join-Path $userData 'akasha.db') -Raw) -eq 'initial database') 'Database migration not rolled back'
Assert ((Get-Content (Join-Path $userData 'llm_router.yaml') -Raw) -eq 'initial configuration') 'Configuration not restored'
Assert (-not (Test-Path -LiteralPath (Join-Path $userData 'akasha.db-wal'))) 'Stale WAL would replay over restored data'
Remove-Item Function:\Invoke-RestMethod
Remove-Item Function:\Stop-Process
function Get-AkashaProcesses { return @() }
function Start-UpdatedDaemon { throw 'No daemon should be launched by this isolated fixture' }

# Simulate a process/power interruption after files and marker were replaced.
$interruptedId = [Guid]::NewGuid().ToString('N')
$entries = @()
foreach ($name in @('akasha-daemon.exe', 'akasha-install.json')) {
    $destination = Join-Path $install $name
    $backup = Resolve-UpdatePath $script:Cache ('backup/' + $interruptedId + '/' + $name)
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $backup) | Out-Null
    Copy-Item -LiteralPath $destination -Destination $backup
    $entries += @{ path = $name; existed = $true; old_hash = (Get-UpdateHash $backup); old_size = (Get-Item $backup).Length }
    Copy-Item -LiteralPath (Join-Path $script:Cache ('staging/1.1.0/' + $name)) -Destination $destination -Force
}
Write-UpdateJson (Join-Path $script:Cache 'transaction.json') @{ manifest = $manifest; base_version = '1.0.0'; backup_id = $interruptedId; entries = $entries; was_running = $false; data_dir = $userData; port = 3876 }
$script:Marker = Get-Content (Join-Path $install 'akasha-install.json') -Raw | ConvertFrom-Json
$beforeRecoveryRequests = $requests.Count
Assert (Prepare-AkashaUpdate) 'Interrupted installation was not offered for recovery'
Assert ($requests.Count -eq $beforeRecoveryRequests) 'Interrupted installation downloaded before recovery'
Assert ((Get-Content (Join-Path $script:Cache 'status.json') -Raw | ConvertFrom-Json).recovery_required) 'Recovery status missing'
Apply-AkashaUpdate
Assert ((Get-Content (Join-Path $install 'akasha-install.json') -Raw | ConvertFrom-Json).version -eq '1.1.0') 'Update did not install target version'
Assert ((Get-Content (Join-Path $script:Cache 'status.json') -Raw | ConvertFrom-Json).state -eq 'installed') 'Update result not persisted'
Assert ((Get-Content (Join-Path $userData 'model.gguf') -Raw) -eq 'user model sentinel') 'Update modified user models'
Assert (-not (Test-Path -LiteralPath (Join-Path $script:Cache 'transaction.json'))) 'Completed transaction journal retained'
Assert (-not (Prepare-AkashaUpdate)) 'Same version is offered again'

# Exercise the real detached helper, parent wait and mutex using only fixture files.
[IO.File]::WriteAllBytes((Join-Path $install 'akasha-daemon.exe'), $oldDaemonBytes)
[IO.File]::WriteAllBytes((Join-Path $install 'akasha-install.json'), $oldMarkerBytes)
$script:Marker = Get-Content (Join-Path $install 'akasha-install.json') -Raw | ConvertFrom-Json
Assert (Prepare-AkashaUpdate) 'Could not prepare helper fixture'
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $updater -Mode Install -InstallDir $install -DataDir $userData -ConfirmInstall
Assert ($LASTEXITCODE -eq 0) 'Could not launch update helper'
$completed = $false
for ($i = 0; $i -lt 60; $i++) {
    Microsoft.PowerShell.Utility\Start-Sleep -Milliseconds 250
    $status = Get-Content (Join-Path $script:Cache 'status.json') -Raw | ConvertFrom-Json
    if ($status.state -eq 'installed') { $completed = $true; break }
    if ($status.state -eq 'failed') { throw ('Detached helper failed: ' + $status.error) }
}
Assert $completed ('Detached helper did not finish: ' + ($status | ConvertTo-Json))
Assert ((Get-Content (Join-Path $install 'akasha-install.json') -Raw | ConvertFrom-Json).version -eq '1.1.0') 'Detached helper did not install target files'
Write-Output 'Windows updater regression checks passed'
