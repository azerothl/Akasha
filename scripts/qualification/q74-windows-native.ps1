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
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $listener.Start()
    try { $port = $listener.LocalEndpoint.Port } finally { $listener.Stop() }
    $env:Q74_CDP_PORT = "$port"
    # Use a unique synthetic browser-data folder so a prior WebView process cannot
    # retain a different set of options. Runtime executable and channel stay stock.
    $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $work 'isolated-webview'
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-address=127.0.0.1 --remote-debugging-port=$port"
    try {
        $ui = Start-Process -FilePath $exe -WorkingDirectory (Split-Path -Parent $exe) -PassThru -WindowStyle Normal
    } finally {
        Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
        Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(55)
    $cdpReady = $false
    do {
        if ($ui.HasExited) { throw 'Installed UI exited before rendering' }
        $webview = Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue
        if ($webview) {
            if (@($webview | Where-Object LocalAddress -NotIn @('127.0.0.1', '::1')).Count) { throw 'Unexpected CDP address' }
            $probeJson = $null
            try { $probeJson = Invoke-RestMethod -Uri "http://127.0.0.1:$port/json/version" -TimeoutSec 3 } catch { }
            $cdpReady = ($null -ne $probeJson.webSocketDebuggerUrl)
        }
        if (!$cdpReady) { Start-Sleep -Milliseconds 250 }
    } until ($cdpReady -or [DateTime]::UtcNow -gt $deadline)
    $ui.Refresh()
    $proc = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue)
    [pscustomobject]@{
        uiPid = $ui.Id; uiSession = $ui.SessionId; uiWindow = $ui.MainWindowHandle.ToInt64()
        browserSession = @($proc | Where-Object { $_.SessionId -eq $ui.SessionId }).Count
        syntheticBrowser = @($proc | Where-Object { $_.CommandLine -like '*isolated-webview*' }).Count
        browserWithPort = @($proc | Where-Object { $_.CommandLine -like "*--remote-debugging-port=$port*" }).Count
        browserDataCreated = (Test-Path -LiteralPath (Join-Path $work 'isolated-webview'))
        cdpReady = $cdpReady
    } | ConvertTo-Json | Tee-Object -FilePath (Join-Path $evidence 'launch-diagnostic.json')
    if (!$cdpReady) { throw 'No local installed WebView DevTools connection' }

    $driver = Join-Path $PSScriptRoot 'q74-webview.mjs'
    Push-Location (Join-Path $env:GITHUB_WORKSPACE 'apps\akasha-ui')
    try {
        & node $driver
        if ($LASTEXITCODE -ne 0) { throw "Native WebView qualification failed: $LASTEXITCODE" }
    } finally { Pop-Location }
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
