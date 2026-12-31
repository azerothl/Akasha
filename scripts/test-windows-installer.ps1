# Run on a Linux CI worker: pwsh -NoProfile -File scripts/test-windows-installer.ps1
# Exercise unmodified setup.ps1 -> install.ps1 with a native CLI stand-in.
# Windows-only cmdlets and installers are simulated. No network or user PATH writes.
$ErrorActionPreference = 'Stop'
if (-not $IsLinux) { throw 'Linux-only mock harness; use a clean VM for native Windows testing.' }
$root = Join-Path ([IO.Path]::GetTempPath()) "installer checks $([guid]::NewGuid())"
$env:SystemRoot = Join-Path $root 'system'
$env:AKASHA_SUPERVISOR = 'original'
$env:AKASHA_PORT = '4256'
$runtimeFile = Join-Path $env:SystemRoot 'System32/vcruntime140.dll'
function Read-Host { throw 'Unexpected prompt' }
function Get-AuthenticodeSignature($LiteralPath) {
    $signer = if ($env:CASE -eq 'foreign') { 'O=Other' } else { 'CN=Microsoft Corporation, O=Microsoft Corporation, C=US' }
    $status = if ($env:CASE -eq 'invalid') { 'NotTrusted' } else { 'Valid' }
    @{Status=$status;SignerCertificate=@{Subject=$signer}}
}
function Start-Process($FilePath, $ArgumentList, [switch]$Wait, [switch]$PassThru, $WindowStyle, $WorkingDirectory) {
    if ($WindowStyle -ne 'Hidden') { throw 'Unexpected visible process' }
    if (-not $PassThru) { throw 'Missing process handle' }
    if ($FilePath -eq $redistFile -and $Wait -and $ArgumentList -eq '/install /quiet /norestart') {
        if ($env:CASE -eq 'vcRestart') { return @{ExitCode=3010} }
        if ($env:CASE -eq 'vcFail') { return @{ExitCode=1603} }
        if ($env:CASE -ne 'vcMissing') { New-Item $runtimeFile -ItemType File | Out-Null }
        return @{ExitCode=0}
    }
    if ($FilePath -eq (Join-Path $env:SystemRoot 'System32/msiexec.exe') -and $Wait) {
        if ($env:CASE -eq 'portable') { throw 'A managed installation must not run a separate MSI' }
        if ($ArgumentList -notlike ('/i "' + $msiFile + '" /quiet /norestart /L*v "*"' )) { throw "Bad MSI arguments: $ArgumentList" }
        if ($env:CASE -eq 'msiFail') { return @{ExitCode=1603} }
        if ($env:CASE -eq 'msiRestart') { return @{ExitCode=3010} }
        return @{ExitCode=0}
    }
    if ($FilePath -eq (Join-Path $dest 'akasha.exe') -and $env:AKASHA_SUPERVISOR -eq '1' -and
        $ArgumentList -eq 'start' -and $WorkingDirectory -eq $dest -and -not $Wait) {
        $mock = [pscustomobject]@{Id=120;HasExited=($env:CASE -eq 'earlyExit'); ExitCode=12; Handle=1; StartTime=10}
        $mock | Add-Member ScriptMethod Kill { $env:AK_TEST_STOPPED='supervisor' }
        $mock | Add-Member ScriptMethod WaitForExit { return $true }
        return $mock
    }
    throw "Unexpected process: $FilePath"
}
function Get-Process($Id) {
    if ($Id -ne 123) { throw 'Unexpected process lookup' }
    $mock = [pscustomobject]@{Id=123;HasExited=$false;Handle=2;StartTime=12;Path=(Join-Path $dest 'akasha-daemon.exe')}
    $mock | Add-Member ScriptMethod Kill { $env:AK_TEST_STOPPED+=' child' }
    return $mock
}
function Get-CimInstance($ClassName, $Filter) {
    if ($Filter -eq "ParentProcessId = 120 AND Name = 'akasha-daemon.exe' AND ProcessId = 123") {
        if ($env:CASE -eq 'reused') { return }
        return @{ProcessId=123}
    }
    if ($ClassName -ne 'Win32_Process' -or $Filter -ne "ParentProcessId = 120 AND Name = 'akasha-daemon.exe'") { throw 'No parent verification' }
    if ($env:CASE -eq 'absent') { return }
    $exe = if ($env:CASE -eq 'wrongPath') { '/other/akasha-daemon.exe' } else { Join-Path $dest 'akasha-daemon.exe' }
    @{ExecutablePath=$exe;ProcessId=123}
}
function Get-NetTCPConnection($State, $OwningProcess) {
    if ($State -ne 'Listen' -or $OwningProcess -ne 123) { throw 'No listener verification' }
    $port = if ($env:CASE -eq 'wrongPort') { 3876 } else { 4256 }
    @{LocalAddress='127.0.0.1';LocalPort=$port}
}
function Invoke-WebRequest($Uri, [switch]$UseBasicParsing, $TimeoutSec, $MaximumRedirection) {
    if ($Uri -ne 'http://127.0.0.1:4256/api/status' -or $MaximumRedirection -ne 0) { throw "Unexpected request: $Uri" }
    $state = @{status='ok';pid=123;service='akasha-daemon';healthy=$true;degraded=$false;version='0.13.0'}
    switch ($env:CASE) {
        reused { $state.pid=144 }
        wrongPid { $state.pid=125 }
        wrongVersion { $state.version='0.12.1' }
        wrongService { $state.service='other' }
        unhealthy { $state.healthy=$false }
        degraded { $state.degraded=$true }
        unreachable { throw 'Not responding' }
        delayed { if (-not $script:retry) { throw 'Not ready' } }
    }
    @{StatusCode=200; Content=($state | ConvertTo-Json)}
}
function Start-Sleep {
    if ($env:CASE -eq 'delayed' -and -not $script:retry) { $script:retry=$true; return }
    throw 'No matching healthy daemon'
}
$cases = [ordered]@{
    missing='Missing vcruntime140.dll'; invalid='signature is not trusted'; foreign='signature is not trusted'
    vcFail='VC++ installation failed'; vcMissing='still missing'; vcRestart='exit 3010'; vcOk='success'
    versionFail='--version failed'; mismatch='does not match'; initFail='init --defaults failed'
    missingUi='Expected one'; msiFail='exit 1603'; msiRestart='exit 3010'; earlyExit='exited early'
    reused='No matching'; wrongPath='No matching'; absent='No matching'; wrongPid='No matching'; wrongVersion='No matching'
    wrongPort='No matching'; wrongService='No matching'; unhealthy='No matching'; degraded='No matching'
    unreachable='No matching'; delayed='success'; healthy='success'; noUi='success'
    portable='success'; incompletePortable='Missing akasha-ui.exe'; emptyPortable='Invalid portable'
}
try {
    New-Item (Split-Path $runtimeFile) -ItemType Directory -Force | Out-Null
    foreach ($case in $cases.Keys) {
        $env:CASE=$case
        $env:AK_TEST_STOPPED=''
        $script:retry=$false
        $src = Join-Path $root "$case package"
        $dest = Join-Path $root "$case target"
        $msiFile = Join-Path $src 'ui/msi/Akasha_0.13.0_x64_en-US.msi'
        $redistFile = Join-Path $src 'vc_redist.x64.exe'
        New-Item (Join-Path $src 'scripts'), (Split-Path $msiFile) -ItemType Directory -Force | Out-Null
        Copy-Item "$PSScriptRoot/setup.ps1","$PSScriptRoot/install.ps1" (Join-Path $src 'scripts')
        New-Item "$src/akasha-tui.exe", "$src/akasha-daemon.exe", $redistFile -ItemType File | Out-Null
        if ($case -ne 'missingUi') { New-Item $msiFile -ItemType File | Out-Null }
        '{"version":"0.13.0"}' | Set-Content "$src/akasha-install.json"
        if ($case -in 'portable', 'noUi', 'emptyPortable', 'incompletePortable') {
            '{"version":"0.13.0","desktop_manifest_url":"https://example.test/desktop.json"}' | Set-Content "$src/akasha-install.json"
            if ($case -eq 'emptyPortable') { New-Item "$src/akasha-ui.exe" -ItemType File | Out-Null }
            if ($case -in 'portable', 'noUi') { 'portable UI' | Set-Content "$src/akasha-ui.exe" }
        }
        @'
#!/bin/sh
if [ "$1" = "--version" ]; then
  [ "$CASE" = versionFail ] && exit 3
  if [ "$CASE" = mismatch ]; then echo "akasha 0.12.1"; else echo "akasha 0.13.0"; fi
  exit 0
fi
if [ "$*" = "init --defaults" ]; then
  [ "$CASE" = initFail ] && exit 4
  exit 0
fi
exit 9
'@ | Set-Content "$src/akasha.exe"
        chmod +x "$src/akasha.exe"
        $options = @{InstallDir=$dest; NonInteractive=$true; InstallUi=($case -ne 'noUi')}
        if ($case -ne 'missing') { $options.VCRedistPath = $redistFile }
        $log = [Collections.Generic.List[string]]::new()
        try {
            & "$src/scripts/setup.ps1" @options *>&1 | ForEach-Object { $log.Add([string]$_) }
            $result = if ($LASTEXITCODE) { "exit $LASTEXITCODE" } else { 'success' }
        } catch { $result=$_.Exception.Message }
        if (-not $result.Contains($cases[$case]) -or $env:AKASHA_SUPERVISOR -ne 'original') {
            throw "$case expected $($cases[$case]), got $result. $log"
        }
        if ($case -in 'missing','invalid','foreign','vcFail','vcMissing','vcRestart','mismatch','versionFail','missingUi','emptyPortable','incompletePortable' -and (Test-Path $dest)) {
            throw "Modified install path on preflight failure: $case"
        }
        if ($result -eq 'success') {
            if ($log -notcontains 'Setup complete.' -or $log -notcontains 'Daemon ready: 0.13.0 (PID 123, port 4256).') { throw "No positive proof: $case" }
            if (($case -ne 'noUi') -ne ($log -contains 'Desktop app installed.')) { throw "Desktop mismatch: $case" }
            if ($case -eq 'portable' -and (Get-Content "$dest/akasha-ui.exe") -ne 'portable UI') { throw 'Missing integrated UI' }
            if ($case -eq 'noUi' -and (Test-Path "$dest/akasha-ui.exe")) { throw 'Installed unwanted UI' }
        } elseif (($log -match 'Setup complete|Installation complete|Daemon ready') -or
                  ($case -like 'msi*' -and $log -contains 'Desktop app installed.')) {
            throw "False success: $case"
        }
        $expectedStops = if ($case -in 'wrongPath','absent','reused') { 'supervisor' }
            elseif ($cases[$case] -eq 'No matching') { 'supervisor child' }
            else { '' }
        if ([string]$env:AK_TEST_STOPPED -ne $expectedStops) { throw "$case cleanup mismatch: $env:AK_TEST_STOPPED" }
        Write-Host "PASS $case"
    }
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -Recurse -Force -LiteralPath $root }
}
