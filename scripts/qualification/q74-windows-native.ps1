$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:GITHUB_REPOSITORY -cne 'azerothl/Akasha' -or -not $IsWindows -or
    $env:GITHUB_REF -cne 'refs/heads/dots/akasha-q74-windows-qualification') {
    throw 'Only run on the dedicated GitHub-hosted Windows job'
}

$base = 'http://127.0.0.1:3876'
$work = Join-Path $env:RUNNER_TEMP 'akasha-q74-native'
$evidence = Join-Path $work 'evidence'
$archive = Join-Path $env:RUNNER_TEMP 'akasha-q74-release-archives.zip'
$outer = '52328c10323954a90b2f855e9cd50c4036e971d66406d41d95b169939f1915d2'
$inner = 'bc145db2c70489121a864856267124e0b635de79bc5932ef60f513eaafa14197'
if (Test-Path -LiteralPath $work) { throw 'Qualification directory already exists' }
if (Test-Path -LiteralPath 'C:\Akasha') { throw 'Default installation directory is not clean' }
if (@(Get-NetTCPConnection -LocalPort 3876 -State Listen -ErrorAction SilentlyContinue).Count) { throw 'Default port is occupied' }
if (@(Get-ChildItem Env: | Where-Object Name -Like 'WEBVIEW2*').Count) { throw 'Refusing a preselected WebView environment' }
if ((Get-FileHash -LiteralPath $archive).Hash -ine $outer) { throw 'Original archive authentication failed' }
New-Item -ItemType Directory -Path $evidence | Out-Null
$cpu = Join-Path $work 'akasha-full-windows-x86_64.zip'
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
    $items = @($zip.Entries | Where-Object FullName -CEQ 'akasha-full-windows-x86_64.zip')
    if ($items.Count -ne 1 -or $items[0].Length -ne 50921979) { throw 'Unexpected CPU inner archive' }
    [IO.Compression.ZipFileExtensions]::ExtractToFile($items[0], $cpu)
} finally { $zip.Dispose() }
if ((Get-FileHash -LiteralPath $cpu).Hash -ine $inner) { throw 'CPU archive authentication failed' }

$env:AKASHA_DATA_DIR = Join-Path $work 'profile'
$env:AKASHA_AUTO_UPDATE = '0'
$env:AKASHA_PLAYWRIGHT_AUTO_INSTALL = '0'
$env:AKASHA_BIND = '127.0.0.1'
$env:AKASHA_PORT = '3876'
$env:AKASHA_LANG = 'en'
$env:AKASHA_DISCOVERY_NETWORK = '0'
$env:OLLAMA_HOST = 'http://127.0.0.1:1'
$env:Q74_EVIDENCE = $evidence
$extract = Join-Path $work 'extract'
Expand-Archive -LiteralPath $cpu -DestinationPath $extract
$entry = @(Get-ChildItem -LiteralPath $extract -Filter 'INSTALL.cmd' -File -Recurse)
if ($entry.Count -ne 1) { throw 'Expected one product installation entry point' }
$ui = $null
$daemon = $null
try {
    Push-Location $entry[0].DirectoryName
    try {
        & $entry[0].FullName -InstallUi -NoAutoStart -SkipEmbeddedDownload -NonInteractive *>&1 |
            Tee-Object -FilePath (Join-Path $evidence 'install.txt')
        if ($LASTEXITCODE -ne 0) { throw "Product installer exited $LASTEXITCODE" }
    } finally { Pop-Location }

    $status = Invoke-RestMethod -Uri "$base/api/status" -TimeoutSec 10
    if ($status.version -cne '0.13.0' -or !$status.healthy -or $status.degraded) { throw 'Installed daemon health failed' }
    $daemon = Get-Process -Id $status.pid -ErrorAction Stop
    if ($daemon.Path -ine 'C:\Akasha\akasha-daemon.exe') { throw 'Wrong daemon instance' }
    $privacy = Invoke-RestMethod -Uri "$base/api/privacy" -TimeoutSec 10
    if ($privacy.consumer_beta_build -ne $false) { throw 'Package no longer selects the expected Legacy wizard' }

    $links = @(foreach ($scope in @($env:APPDATA, $env:ProgramData)) {
        Get-ChildItem -LiteralPath (Join-Path $scope 'Microsoft\Windows\Start Menu\Programs') -Recurse -Filter 'Akasha.lnk' -File -ErrorAction SilentlyContinue
    })
    if ($links.Count -ne 1) { throw 'Expected one installed Start menu shortcut' }
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($links[0].FullName)
    $exe = $link.TargetPath
    if ((Split-Path -Leaf $exe) -ine 'akasha-ui.exe' -or (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion -ne '0.13.0') { throw 'Wrong installed UI identity' }

    $probeOut = Join-Path $evidence 'webview-stock.stdout.txt'
    $probeErr = Join-Path $evidence 'webview-stock.stderr.txt'
    $probe = Start-Process -FilePath $exe -ArgumentList '--check-webview2' -PassThru -WindowStyle Hidden -RedirectStandardOutput $probeOut -RedirectStandardError $probeErr
    if (!$probe.WaitForExit(20000)) { Stop-Process -InputObject $probe -ErrorAction SilentlyContinue; throw 'Stock WebView2 probe timed out' }
    if ($probe.ExitCode -ne 0 -or (Get-Content -LiteralPath $probeOut -Raw) -notmatch 'AKASHA_WEBVIEW2_VERSION=') { throw 'Stock WebView2 discovery did not pass' }

    $before = Invoke-RestMethod -Uri "$base/api/router/embedded-status" -TimeoutSec 10
    if ($before.embedded_available -ne $true -or $before.embedded_loaded -ne $false) { throw 'Expected an unloaded local model' }
    # Use the Windows accessibility tree in this hosted desktop. No browser
    # debugging flags, runtime/profile overrides, or registry changes.
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
    $ui = Start-Process -FilePath $exe -WorkingDirectory (Split-Path -Parent $exe) -PassThru -WindowStyle Normal
    $uiDeadline = [DateTime]::UtcNow.AddSeconds(35)
    do {
        $ui.Refresh()
        if ($ui.HasExited) { throw 'Installed UI exited before rendering' }
        $window = $ui.MainWindowHandle
        if ($window.ToInt64() -eq 0) { Start-Sleep -Milliseconds 250 }
    } until ($window.ToInt64() -ne 0 -or [DateTime]::UtcNow -gt $uiDeadline)
    if ($window.ToInt64() -eq 0) { throw 'Installed UI did not create its native window' }
    $root = [Windows.Automation.AutomationElement]::FromHandle($window)
    if ($root.Current.ProcessId -ne $ui.Id) { throw 'Unexpected UI automation root' }
    function Read-NativeElements {
        @($root.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition) |
            Where-Object { !$_.Current.IsOffscreen })
    }
    function Save-NativeShot([string]$name) {
        $r = $root.Current.BoundingRectangle
        if ([int]$r.Width -lt 100 -or [int]$r.Height -lt 100 -or $r.Width -gt 8192 -or $r.Height -gt 8192) {
            throw 'Unexpected native window bounds'
        }
        $bitmap = [Drawing.Bitmap]::new([int]$r.Width, [int]$r.Height)
        try {
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.CopyFromScreen([int]$r.X, [int]$r.Y, 0, 0, $bitmap.Size)
                $bitmap.Save((Join-Path $evidence $name), [Drawing.Imaging.ImageFormat]::Png)
            } finally { $graphics.Dispose() }
        } finally { $bitmap.Dispose() }
    }
    function Find-NativeButton([string]$name, [int]$seconds) {
        $d = [DateTime]::UtcNow.AddSeconds($seconds)
        do {
            $found = @(Read-NativeElements | Where-Object {
                $_.Current.ControlType -eq [Windows.Automation.ControlType]::Button -and
                $_.Current.IsEnabled -and $_.Current.Name -match $name
            })
            if ($found.Count -eq 1) { return $found[0] }
            if ($found.Count -gt 1) { throw 'Ambiguous native button' }
            Start-Sleep -Milliseconds 350
        } until ([DateTime]::UtcNow -gt $d)
    }
    $send = '^(send (the )?test message|envoyer le message test)$'
    try {
        $button = Find-NativeButton $send 1
        for ($count = 0; !$button -and $count -lt 4; $count++) {
            $next = Find-NativeButton '^(next|suivant)$' 30
            if (!$next) { throw 'Could not locate Next on the real installed wizard' }
            $next.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
            $button = Find-NativeButton $send 2
        }
        if (!$button) { throw 'Expected test-message button not found' }
        $beforeNames = @(Read-NativeElements | ForEach-Object { $_.Current.Name })
        Save-NativeShot 'wizard-first-message.png'
        $button.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
        $answerDeadline = [DateTime]::UtcNow.AddSeconds(330)
        do {
            $answer = Read-NativeElements | ForEach-Object { $_.Current.Name } |
                Where-Object { $_ -and $_.Length -le 500 -and $_ -match '^\s*(hello|hi|bonjour|salut)\b[\s!,.?]' -and $_ -cnotin $beforeNames } |
                Select-Object -First 1
            if (!$answer) { Start-Sleep -Milliseconds 400 }
        } until ($answer -or [DateTime]::UtcNow -gt $answerDeadline)
        if (!$answer) { throw 'No new greeting after the actual wizard button invocation' }
        Save-NativeShot 'wizard-first-reply.png'
        [pscustomobject]@{ answer = $answer; realWizardClick = $true; automation = 'Windows UI Automation' } |
            ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence 'rendered-reply.json')
    } finally {
        @(Read-NativeElements | ForEach-Object {
            [pscustomobject]@{ name = $_.Current.Name; type = $_.Current.ControlType.ProgrammaticName }
        } | Select-Object -First 250) |
            ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence 'native-tree.json')
    }
    $after = Invoke-RestMethod -Uri "$base/api/router/embedded-status" -TimeoutSec 10
    $statusAgain = Invoke-RestMethod -Uri "$base/api/status" -TimeoutSec 10
    if ($statusAgain.pid -ne $daemon.Id -or $after.embedded_loaded -ne $true -or
        $after.backend -cne 'candle' -or $after.device -cne 'cpu') { throw 'Rendered reply not backed by the same real local CPU daemon' }
    [pscustomobject]@{
        run = 50022247366; source = 'f14732d89d96f5447b2443539f9a34da44215e39'
        archive = $outer; cpu = $inner; installed = $true; renderedFirstReply = $true
        backend = $after.backend; device = $after.device; daemonPid = $daemon.Id
        webview = ([string](Get-Content -LiteralPath $probeOut -Raw)).Trim()
        daemonAuthenticode = (Get-AuthenticodeSignature -LiteralPath $daemon.Path).Status.ToString()
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence 'qualification.json')
} finally {
    foreach ($owned in @($ui, $daemon)) {
        if ($owned -and !$owned.HasExited) { Stop-Process -InputObject $owned -ErrorAction SilentlyContinue }
    }
}


# Separate test of persisted data from the actual prior daemon, in this job only.
$migrationPort = 39274
$base = "http://127.0.0.1:$migrationPort"
$env:AKASHA_PORT = "$migrationPort"
$legacyZip = Join-Path $work 'akasha-0121-official.zip'
$legacyHash = '8efc0866449d57ea21df8e382da563c5c52f6734a90bb9a12a29a0e597dc087e'
& curl.exe --fail --location --silent --show-error --retry 2 --max-time 120 'https://github.com/azerothl/Akasha/releases/download/v0.12.1/akasha-full-windows-x86_64.zip' -o $legacyZip
if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $legacyZip).Hash -ine $legacyHash) { throw 'The previously published package did not verify' }
$legacyExtract = Join-Path $work 'legacy-release'
Expand-Archive -LiteralPath $legacyZip -DestinationPath $legacyExtract
$legacy = @(Get-ChildItem -LiteralPath $legacyExtract -Filter akasha-daemon.exe -Recurse -File)
if ($legacy.Count -ne 1) { throw 'Expected one historical daemon' }
$legacyCli = Join-Path $legacy[0].Directory.FullName 'akasha.exe'
$sourceProfile = Join-Path $work 'legacy-profile-source'
$targetProfile = Join-Path $work 'legacy-profile-copy'
$env:AKASHA_DATA_DIR = $sourceProfile
Push-Location $legacy[0].Directory.FullName
try {
    & $legacyCli init --defaults
    if ($LASTEXITCODE -ne 0) { throw 'Legacy profile initialization failed' }
} finally { Pop-Location }

function Start-QualificationService([string]$binary, [string]$profile, [string]$name) {
    if (@(Get-NetTCPConnection -LocalPort $migrationPort -State Listen -ErrorAction SilentlyContinue).Count) { throw 'Another daemon owns the isolated migration port' }
    $env:AKASHA_DATA_DIR = $profile
    $args = @{
        FilePath = $binary; WorkingDirectory = (Split-Path -Parent $binary); PassThru = $true
        RedirectStandardOutput = (Join-Path $evidence "$name.stdout.txt")
        RedirectStandardError = (Join-Path $evidence "$name.stderr.txt")
    }
    Start-Process @args
}
function Assert-QualificationService([Diagnostics.Process]$process,[string]$version) {
    $deadline = [DateTime]::UtcNow.AddSeconds(35)
    do {
        if ($process.HasExited) { throw "Daemon $version exited before it became ready" }
        $listeners = @(Get-NetTCPConnection -LocalPort $migrationPort -State Listen -ErrorAction SilentlyContinue)
        if ($listeners.Count) {
            if ($listeners.Count -ne 1 -or $listeners[0].LocalAddress -cne '127.0.0.1' -or
                $listeners[0].OwningProcess -ne $process.Id) { throw 'Wrong or non-loopback migration listener' }
            $status = $null
            try { $status = Invoke-RestMethod -Uri "$base/api/status" -TimeoutSec 2 } catch {}
            if ($status) {
                if ($version -ceq '0.12.1') {
                    # This pinned historical release exposes only {"status":"ok"}.
                    if ($status.status -ceq 'ok') { return }
                } else {
                    if ($status.pid -ne $process.Id -or $status.version -cne $version) { throw 'Wrong migration service instance' }
                    if ($status.healthy -and !$status.degraded) { return }
                }
            }
        }
        Start-Sleep -Milliseconds 250
    } until ([DateTime]::UtcNow -gt $deadline)
    throw "Daemon $version did not become ready"
}
function Stop-QualificationService([Diagnostics.Process]$process) {
    if ($process -and !$process.HasExited) {
        Stop-Process -InputObject $process
        if (!$process.WaitForExit(10000)) { throw 'Test daemon did not exit' }
        $deadline = [DateTime]::UtcNow.AddSeconds(5)
        while (@(Get-NetTCPConnection -LocalPort $migrationPort -State Listen -ErrorAction SilentlyContinue).Count) {
            if ([DateTime]::UtcNow -gt $deadline) { throw 'Test listener did not exit' }
            Start-Sleep -Milliseconds 250
        }
    }
}
function Hash-Profile([string]$profile) {
    @(Get-ChildItem -LiteralPath $profile -File -Force -Recurse | ForEach-Object {
        if ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected link in the synthetic profile' }
        [pscustomobject]@{
            path = [IO.Path]::GetRelativePath($profile, $_.FullName)
            sha256 = (Get-FileHash -LiteralPath $_.FullName).Hash.ToLowerInvariant()
        }
    } | Sort-Object path)
}
$title = 'Q74 migration fixture'
$original = 'Synthetic note created by Akasha 0.12.1.'
$edited = 'Synthetic note edited by Akasha 0.13.0.'
$old = Start-QualificationService $legacy[0].FullName $sourceProfile 'migration-old'
try {
    Assert-QualificationService $old '0.12.1'
    $created = Invoke-RestMethod -Uri "$base/api/notes" -Method Post -ContentType 'application/json' -TimeoutSec 10 -Body (
        @{title=$title;content=$original} | ConvertTo-Json -Compress )
    if ($created.id -notmatch '^[A-Za-z0-9_-]+$' -or $created.content -cne $original -or $created.title -cne $title) { throw 'Prior version did not create the expected note' }
} finally { Stop-QualificationService $old }

$baseline = @(Hash-Profile $sourceProfile)
if ($baseline.Count -lt 2) { throw 'Expected persisted files for the legacy fixture' }
Copy-Item -LiteralPath $sourceProfile -Destination $targetProfile -Recurse
if (@(Compare-Object $baseline @(Hash-Profile $targetProfile) -Property path,sha256).Count) { throw 'Migrated profile did not start as an exact copy' }
$installedBinary = 'C:\Akasha\akasha-daemon.exe'
$releaseBinary = @(Get-ChildItem -LiteralPath $extract -Filter akasha-daemon.exe -Recurse -File)
if ($releaseBinary.Count -ne 1 -or (Get-FileHash -LiteralPath $installedBinary).Hash -cne
    (Get-FileHash -LiteralPath $releaseBinary[0].FullName).Hash) { throw 'Expected the unchanged candidate daemon' }

$new = Start-QualificationService $installedBinary $targetProfile 'migration-new'
try {
    Assert-QualificationService $new '0.13.0'
    $noteUrl = "$base/api/notes/$($created.id)"
    $first = Invoke-RestMethod -Uri $noteUrl -TimeoutSec 10
    if ($first.id -cne $created.id -or $first.title -cne $title -or $first.content -cne $original) { throw 'Candidate did not read historical data' }
    $update = Invoke-RestMethod -Uri $noteUrl -Method Put -ContentType 'application/json' -TimeoutSec 10 -Body (
        @{content=$edited} | ConvertTo-Json -Compress )
    if ($update.content -cne $edited) { throw 'Candidate did not edit the migrated note' }
} finally { Stop-QualificationService $new }

$reopen = Start-QualificationService $installedBinary $targetProfile 'migration-reopen'
try {
    Assert-QualificationService $reopen '0.13.0'
    $saved = Invoke-RestMethod -Uri $noteUrl -TimeoutSec 10
    if ($saved.id -cne $created.id -or $saved.title -cne $title -or $saved.content -cne $edited) { throw 'Migrated change did not survive a fresh process' }
} finally { Stop-QualificationService $reopen }

if (@(Compare-Object $baseline @(Hash-Profile $sourceProfile) -Property path,sha256).Count) { throw 'Historical source profile was modified' }
[pscustomobject]@{
    previous = '0.12.1'; candidate = '0.13.0'; candidateRun = 50022247366
    previousReleaseSha256 = $legacyHash; candidateCpuSha256 = $inner
    noteRead = $true; noteEditedAndReopened = $true; sourceUnchanged = $true
    scope = 'profile on real packaged daemons; not MSI over MSI or an in-app update'
} | ConvertTo-Json | Tee-Object -FilePath (Join-Path $evidence 'migration.json')
