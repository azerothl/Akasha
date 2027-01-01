# Windows PowerShell 5.1 compatible. Keep this file ASCII or UTF-8 with BOM.
param(
    [ValidateSet('Check', 'Prepare', 'Install', 'Apply')][string]$Mode = 'Prepare',
    [string]$InstallDir = (Split-Path -Parent $PSScriptRoot),
    [string]$DataDir = $(if ($env:AKASHA_DATA_DIR) { $env:AKASHA_DATA_DIR } else { Join-Path $env:USERPROFILE 'akasha' }),
    [string]$ApiBase = '',
    [int]$WaitForPid = 0,
    [switch]$RestartDesktop,
    [string]$ExpectedVersion = '',
    [switch]$ConfirmInstall
)
$ErrorActionPreference = 'Stop'
$script:Channel = 'stable'
$script:Notes = ''
$script:VersionPattern = '^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(?:0|[1-9]\d*|[A-Za-z0-9-]*[A-Za-z-][A-Za-z0-9-]*)(?:\.(?:0|[1-9]\d*|[A-Za-z0-9-]*[A-Za-z-][A-Za-z0-9-]*))*)?\z'
$script:Feed = 'https://github.com/azerothl/Akasha_app/releases/download'

function Test-NewerVersion([string]$Candidate, [string]$Installed) {
    if ($Candidate -notmatch $script:VersionPattern -or $Installed -notmatch $script:VersionPattern) { throw 'Invalid version' }
    $a = $Candidate -split '-', 2
    $b = $Installed -split '-', 2
    if ([version]$a[0] -ne [version]$b[0]) { return [version]$a[0] -gt [version]$b[0] }
    if ($a.Count -eq 1 -or $b.Count -eq 1) { return $a.Count -lt $b.Count }
    $left = $a[1].Split('.')
    $right = $b[1].Split('.')
    for ($i = 0; $i -lt [Math]::Min($left.Count, $right.Count); $i++) {
        if ($left[$i] -ceq $right[$i]) { continue }
        $numericLeft = $left[$i] -match '^\d+$'
        $numericRight = $right[$i] -match '^\d+$'
        if ($numericLeft -ne $numericRight) { return $numericRight }
        if ($numericLeft -and $left[$i].Length -ne $right[$i].Length) { return $left[$i].Length -gt $right[$i].Length }
        return [string]::CompareOrdinal($left[$i], $right[$i]) -gt 0
    }
    return $left.Count -gt $right.Count
}

function Get-UpdateChannel {
    $preferences = Resolve-UpdatePath $script:Cache 'preferences.json'
    if (Test-Path -LiteralPath $preferences) {
        $value = Get-Content -LiteralPath $preferences -Raw -Encoding UTF8 | ConvertFrom-Json
        if ($null -eq $value.channel) { return 'stable' }
        if ($value.channel -cnotin @('stable', 'preview')) { throw 'Unknown update channel' }
        return $value.channel
    }
    return 'stable'
}

function Convert-UpdateNativePath([string]$Path) {
    if ($Path.StartsWith('\\?\UNC\', [StringComparison]::OrdinalIgnoreCase)) { return '\\' + $Path.Substring(8) }
    if ($Path.StartsWith('\\?\')) { return $Path.Substring(4) }
    return $Path
}

function Resolve-UpdateDataDir([string]$Path) {
    if ([string]::IsNullOrWhiteSpace($Path)) { throw 'Data directory must not be empty' }
    $Path = Convert-UpdateNativePath $Path
    if ($Path -eq '~' -or $Path -match '^~[\\/]') {
        if (-not $env:USERPROFILE) { throw 'USERPROFILE is required to expand the data directory' }
        $tail = $Path.Substring(1).TrimStart('\', '/')
        $Path = if ($tail) { Join-Path $env:USERPROFILE $tail } else { $env:USERPROFILE }
    }
    if ($Path -notmatch '^([a-zA-Z]:[\\/]|\\\\[^\\]+\\[^\\]+)') { throw 'Data directory must be an absolute path or start with ~/' }
    return [IO.Path]::GetFullPath($Path)
}

function Resolve-UpdatePath([string]$Root, [string]$Relative) {
    if (-not $Relative -or $Relative.Contains('\') -or $Relative.Contains(':') -or $Relative.StartsWith('/')) { throw "Invalid update path: $Relative" }
    foreach ($part in $Relative.Split('/')) {
        if (-not $part -or $part -in @('.', '..') -or $part -match '[<>"|?*\x00-\x1f]' -or $part -match '[. ]$' -or $part -match '^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])(\.|$)') { throw "Invalid update path: $Relative" }
    }
    $target = [IO.Path]::GetFullPath((Join-Path $Root $Relative))
    $prefix = [IO.Path]::GetFullPath($Root).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
    if (-not $target.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { throw 'Update path escapes installation' }
    $inspect = $target
    while ($inspect) {
        if (Test-Path -LiteralPath $inspect) {
            if ((Get-Item -LiteralPath $inspect -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Update path contains a link: $inspect" }
        }
        $inspect = Split-Path -Parent $inspect
    }
    return $target
}

function Assert-UpdateUrl([string]$Url, [bool]$Redirect = $false) {
    $uri = [Uri]$Url
    if (-not $uri.IsAbsoluteUri -or $uri.UserInfo -or $uri.Fragment) { throw 'Invalid update URL' }
    # A test feed is opt-in and every URL, including redirects, stays on that loopback port.
    if ($ApiBase -cmatch '^http://127\.0\.0\.1:\d{1,5}/?\z') {
        if ($uri.GetLeftPart([UriPartial]::Authority) -cne ([Uri]$ApiBase).GetLeftPart([UriPartial]::Authority)) { throw 'Update outside local test origin' }
        return
    }
    if ($uri.Scheme -ne 'https') { throw 'Update URLs must use HTTPS without credentials' }
    if ($ApiBase -and $uri.GetLeftPart([UriPartial]::Authority) -ceq ([Uri]$ApiBase).GetLeftPart([UriPartial]::Authority)) { return }
    if ($Redirect -and $uri.IsDefaultPort -and $uri.Host -in @('release-assets.githubusercontent.com', 'objects.githubusercontent.com')) { return }
    if (-not $uri.AbsoluteUri.StartsWith(($script:Feed + '/'), [StringComparison]::Ordinal)) { throw 'Untrusted Akasha release location' }
}

function Save-UpdateDownload([string]$Url, [string]$Destination, [long]$ExpectedSize = -1) {
    Add-Type -AssemblyName System.Net.Http
    $handler = New-Object Net.Http.HttpClientHandler
    $handler.AllowAutoRedirect = $false
    if ($ApiBase -cmatch '^http://127\.0\.0\.1:') { $handler.UseProxy = $false }
    $client = New-Object Net.Http.HttpClient($handler)
    $client.Timeout = [TimeSpan]::FromMinutes(30)
    $client.DefaultRequestHeaders.UserAgent.ParseAdd('Akasha-Updater/1')
    $response = $null
    $stream = $null
    $output = $null
    try {
        for ($redirect = 0; $redirect -le 5; $redirect++) {
            Assert-UpdateUrl $Url ($redirect -gt 0)
            $response = $client.GetAsync($Url, [Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
            if ([int]$response.StatusCode -in @(301, 302, 303, 307, 308)) {
                if (-not $response.Headers.Location -or $redirect -eq 5) { throw 'Invalid update redirect' }
                $Url = ([Uri]::new([Uri]$Url, $response.Headers.Location)).AbsoluteUri
                $response.Dispose()
                continue
            }
            $response.EnsureSuccessStatusCode() | Out-Null
            break
        }
        $limit = if ($ExpectedSize -ge 0) { $ExpectedSize } else { 8MB }
        $stream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
        Resolve-UpdatePath (Split-Path -Parent $Destination) (Split-Path -Leaf $Destination) | Out-Null
        $output = [IO.File]::Create($Destination)
        $buffer = New-Object byte[] 65536
        [long]$total = 0
        while (($count = $stream.Read($buffer, 0, $buffer.Length)) -gt 0) {
            $total += $count
            if ($total -gt $limit) { throw 'Update download exceeds declared size' }
            $output.Write($buffer, 0, $count)
        }
        if ($ExpectedSize -ge 0 -and $total -ne $ExpectedSize) { throw 'Incomplete update download' }
    } finally {
        if ($output) { $output.Dispose() }
        if ($stream) { $stream.Dispose() }
        if ($response) { $response.Dispose() }
        $client.Dispose()
        $handler.Dispose()
    }
}

function Get-UpdateHash([string]$Path) {
    $algorithm = [Security.Cryptography.SHA256]::Create()
    $stream = [IO.File]::OpenRead($Path)
    try { return [BitConverter]::ToString($algorithm.ComputeHash($stream)).Replace('-', '').ToLowerInvariant() }
    finally { $stream.Dispose(); $algorithm.Dispose() }
}

function Test-UpdateHash([string]$Path, [string]$Hash, [long]$Size) {
    return (Test-Path -LiteralPath $Path -PathType Leaf) -and (Get-Item -LiteralPath $Path).Length -eq $Size -and (Get-UpdateHash $Path) -eq $Hash
}

function Assert-UpdateManifest($Manifest, [string]$Target, [string]$Root) {
    if ($Manifest.schema_version -ne 1 -or $Manifest.target -cne $Target -or $Manifest.version -notmatch $script:VersionPattern) { throw 'Incompatible update manifest' }
    if ($Target -notin @('windows-x86_64', 'windows-x86_64-cuda')) { throw 'Unsupported update target' }
    $channel = if ($null -ne $Manifest.channel) { $Manifest.channel } else { 'stable' }
    if ($channel -cne $script:Channel -or ($channel -eq 'stable' -and $Manifest.version.Contains('-'))) { throw 'Incompatible update channel' }
    if ($ExpectedVersion -and $Manifest.version -cne $ExpectedVersion) { throw 'The offered version has changed. Check for updates again.' }
    $seen = @{}
    if (@($Manifest.components).Count -lt 1 -or @($Manifest.components).Count -gt 100) { throw 'Invalid update components' }
    foreach ($component in $Manifest.components) {
        Assert-UpdateUrl $component.url
        if ($component.sha256 -notmatch '^[a-fA-F0-9]{64}$' -or $component.size -le 0 -or $component.size -gt 4GB -or @($component.files).Count -lt 1) { throw 'Invalid update component' }
        foreach ($file in $component.files) {
            $name = [string]$file.path
            Resolve-UpdatePath $Root $name | Out-Null
            if ($name -notmatch '^(akasha(-daemon|-tui|-ui)?\.exe|akasha-install\.json|cudart64_[^/]+\.dll|cublas(Lt)?64_[^/]+\.dll|scripts/(update|install|setup)\.ps1|(docs|spec|playwright-runner)/.+)$') { throw "Unmanaged update file: $name" }
            if ($name -eq 'akasha-ui.exe' -and ($component.name -cne 'akasha-ui' -or @($component.files).Count -ne 1)) { throw 'Invalid desktop component' }
            if ($Target -eq 'windows-x86_64' -and $name -match '\.dll$' -and -not $name.Contains('/')) { throw 'CUDA library in CPU update' }
            if ($seen.ContainsKey($name) -or $file.sha256 -notmatch '^[a-fA-F0-9]{64}$' -or $null -eq $file.size -or $file.size -lt 0 -or $file.size -gt 4GB) { throw 'Invalid or duplicate update file' }
            $seen[$name] = $true
            if ($seen.Count -gt 20000) { throw 'Too many update files' }
        }
    }
    foreach ($required in @('akasha.exe', 'akasha-daemon.exe', 'akasha-tui.exe', 'akasha-install.json', 'scripts/update.ps1')) {
        if (-not $seen.ContainsKey($required)) { throw "Incomplete manifest: $required" }
    }
    if ((Test-Path -LiteralPath (Join-Path $Root 'akasha-ui.exe') -PathType Leaf) -and -not $seen.ContainsKey('akasha-ui.exe')) { throw 'Incomplete desktop update' }
    if ($Target -eq 'windows-x86_64-cuda') {
        $complete = $false
        foreach ($dll in ($seen.Keys -match '^cudart64_')) {
            $suffix = $dll.Substring(9)
            if ($seen.ContainsKey("cublas64_$suffix") -and $seen.ContainsKey("cublasLt64_$suffix")) { $complete = $true }
        }
        if (-not $complete) { throw 'Missing CUDA runtime or matching cuBLAS libraries' }
    }
}

function Expand-UpdateComponent([string]$Zip, $Component, [string]$Stage) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($Zip)
    $expected = @{}
    foreach ($file in $Component.files) { $expected[[string]$file.path] = $file }
    $seen = @{}
    try {
        foreach ($entry in $archive.Entries) {
            $name = $entry.FullName
            if (-not $expected.ContainsKey($name) -or $seen.ContainsKey($name)) { throw "Unexpected ZIP entry: $name" }
            $seen[$name] = $true
            $file = $expected[$name]
            if ($entry.Length -ne $file.size -or (($entry.ExternalAttributes -shr 16) -band 0xF000) -eq 0xA000) { throw 'Invalid ZIP file size or link' }
            $destination = Resolve-UpdatePath $Stage $name
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $destination, $true)
            if (-not (Test-UpdateHash $destination $file.sha256 $file.size)) { throw "SHA-256 mismatch: $name" }
        }
        if ($seen.Count -ne $expected.Count) { throw 'ZIP is missing update files' }
    } finally { $archive.Dispose() }
}

function Write-UpdateJson([string]$Path, $Value) {
    $temporary = $Path + '.tmp'
    Resolve-UpdatePath (Split-Path -Parent $Path) (Split-Path -Leaf $Path) | Out-Null
    Resolve-UpdatePath (Split-Path -Parent $temporary) (Split-Path -Leaf $temporary) | Out-Null
    [IO.File]::WriteAllText($temporary, ($Value | ConvertTo-Json -Depth 20), [Text.UTF8Encoding]::new($false))
    Move-Item -LiteralPath $temporary -Destination $Path -Force
}

function Set-UpdateStatus([string]$State, [string]$Version, [string]$ErrorText = '', [long]$Bytes = 0, [bool]$Recovery = $false, [int]$Progress = 0) {
    # Keep automatic retries disabled for the same failed version, even if a
    # background preparation succeeds after rollback. Manual retry remains available.
    if ($State -eq 'ready' -and -not $ErrorText) {
        $blocked = Resolve-UpdatePath $script:Cache 'failed-install.json'
        if (Test-Path -LiteralPath $blocked) {
            $failed = Get-Content -LiteralPath $blocked -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($failed.version -ceq $Version -and $failed.channel -ceq $script:Channel) {
                $ErrorText = 'Previous installation failed. Retry manually. ' + $failed.error
            }
        }
    }
    Write-UpdateJson (Join-Path $script:Cache 'status.json') @{
        state = $State; remote_version = $Version; error = $ErrorText; download_bytes = $Bytes
        channel = $script:Channel; notes = $script:Notes; progress = $Progress
        recovery_required = $Recovery
        updated_at = [DateTime]::UtcNow.ToString('o'); installed_version = $script:Marker.version
    }
}

function Prepare-AkashaUpdate {
    if (Test-Path -LiteralPath (Join-Path $script:Cache 'transaction.json')) {
        $plan = Get-Content -LiteralPath (Join-Path $script:Cache 'plan.json') -Raw -Encoding UTF8 | ConvertFrom-Json
        Assert-UpdateManifest $plan.manifest $script:Marker.target $InstallDir
        Set-UpdateStatus 'ready' $plan.manifest.version 'The previous installation was interrupted. Confirm installation to restore and retry.' 0 $true
        return $true
    }
    $target = $script:Marker.target
    if ($target -cnotin @('windows-x86_64', 'windows-x86_64-cuda')) { throw 'Unsupported installation target' }
    $desktop = Test-Path -LiteralPath (Resolve-UpdatePath $InstallDir 'akasha-ui.exe') -PathType Leaf
    $fileName = if ($desktop) { "akasha-update-desktop-$target.json" } else { "akasha-update-$target.json" }
    if ($script:Marker.manifest_url -cne "$script:Feed/updates-stable/akasha-update-$target.json" -or
        ($script:Marker.desktop_manifest_url -and $script:Marker.desktop_manifest_url -cne "$script:Feed/updates-stable/akasha-update-desktop-$target.json")) { throw 'Invalid installation update feed' }
    $manifestUrl = "$script:Feed/updates-$script:Channel/$fileName"
    Set-UpdateStatus 'checking' ''
    if ($ApiBase) {
        $index = Resolve-UpdatePath $script:Cache 'latest.partial'
        Save-UpdateDownload ($ApiBase.TrimEnd('/') + '/api/latest.json') $index
        $latest = Get-Content -LiteralPath $index -Raw -Encoding UTF8 | ConvertFrom-Json
        if ($latest.channels.$script:Channel) { $latest = $latest.channels.$script:Channel }
        $manifestUrl = if ($desktop -and $latest.desktop_update_manifests.$target) { $latest.desktop_update_manifests.$target } else { $latest.update_manifests.$target }
        if (-not $manifestUrl) { throw 'This update server does not publish component manifests' }
    }
    $manifestFile = Resolve-UpdatePath $script:Cache 'manifest.partial'
    Save-UpdateDownload $manifestUrl $manifestFile
    $manifest = Get-Content -LiteralPath $manifestFile -Raw -Encoding UTF8 | ConvertFrom-Json
    Assert-UpdateManifest $manifest $script:Marker.target $InstallDir
    if ($ApiBase -and $latest.version -and $latest.version.TrimStart('v') -cne $manifest.version) { throw 'Inconsistent update index' }
    $script:Notes = [string]$manifest.notes
    if (-not (Test-NewerVersion $manifest.version $script:Marker.version)) {
        Set-UpdateStatus 'up_to_date' $script:Marker.version
        return $false
    }
    if ($Mode -eq 'Check') {
        Set-UpdateStatus 'available' $manifest.version
        return $true
    }
    Set-UpdateStatus 'downloading' $manifest.version
    $stage = Resolve-UpdatePath $script:Cache ('staging/' + $manifest.version)
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    $changed = @()
    [long]$bytes = 0
    $index = 0
    foreach ($component in $manifest.components) {
        Set-UpdateStatus 'downloading' $manifest.version '' $bytes $false ([Math]::Floor(100 * $index / $manifest.components.Count))
        $index++
        if (-not $desktop -and $component.files[0].path -eq 'akasha-ui.exe') { continue }
        $different = @($component.files | Where-Object { -not (Test-UpdateHash (Resolve-UpdatePath $InstallDir $_.path) $_.sha256 $_.size) })
        if (-not $different.Count) { continue }
        $missing = @($different | Where-Object { -not (Test-UpdateHash (Resolve-UpdatePath $stage $_.path) $_.sha256 $_.size) })
        if ($missing.Count) {
            $zip = Resolve-UpdatePath $script:Cache ($component.sha256.ToLowerInvariant() + '.zip')
            if (-not (Test-UpdateHash $zip $component.sha256 $component.size)) {
                Save-UpdateDownload $component.url ($zip + '.partial') $component.size
                if (-not (Test-UpdateHash ($zip + '.partial') $component.sha256 $component.size)) { throw 'Update asset SHA-256 mismatch' }
                Move-Item -LiteralPath ($zip + '.partial') -Destination $zip -Force
                $bytes += $component.size
            }
            Expand-UpdateComponent $zip $component $stage
        }
        $changed += $different
    }
    $newMarker = Get-Content -LiteralPath (Resolve-UpdatePath $stage 'akasha-install.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($newMarker.schema_version -ne 1 -or $newMarker.version -cne $manifest.version -or $newMarker.target -cne $script:Marker.target -or $newMarker.manifest_url -cne $script:Marker.manifest_url -or
        ($newMarker.channel -and $newMarker.channel -cne $script:Channel) -or
        ($newMarker.desktop_manifest_url -and $newMarker.desktop_manifest_url -cne "$script:Feed/updates-stable/akasha-update-desktop-$target.json")) { throw 'Invalid target installation metadata' }
    $port = if ($env:AKASHA_PORT) { [int]$env:AKASHA_PORT } else { 3876 }
    Write-UpdateJson (Join-Path $script:Cache 'plan.json') @{ manifest = $manifest; base_version = $script:Marker.version; files = $changed; data_dir = $DataDir; port = $port; api_base = $ApiBase }
    Set-UpdateStatus 'ready' $manifest.version '' $bytes $false 100
    return $true
}

function Get-AkashaProcesses {
    return @(Get-CimInstance Win32_Process -Filter "Name='akasha-daemon.exe' OR Name='akasha.exe'" | Where-Object {
        $_.ExecutablePath -and ((Split-Path -Parent $_.ExecutablePath) -eq $InstallDir) -and
        ($_.Name -eq 'akasha-daemon.exe' -or ($_.Name -eq 'akasha.exe' -and $_.CommandLine -match '(?:^"[^"]+"|^\S+)\s+"?start"?(?:\s|$)'))
    })
}

function Get-DesktopProcesses {
    return @(Get-CimInstance Win32_Process -Filter "Name='akasha-ui.exe'" | Where-Object {
        $_.ExecutablePath -and (Split-Path -Parent $_.ExecutablePath) -eq $InstallDir
    })
}

function Assert-InstallationIdle([int]$ExitingDesktopPid = 0) {
    $desktops = @(Get-DesktopProcesses)
    if (@(Get-CimInstance Win32_Process -Filter "Name='akasha-tui.exe'" | Where-Object {
        $_.ExecutablePath -and (Split-Path -Parent $_.ExecutablePath) -eq $InstallDir
    }).Count) { throw 'Close the Akasha terminal before updating.' }
    if (@($desktops | Where-Object ProcessId -ne $ExitingDesktopPid).Count) { throw 'Close other Akasha windows before updating.' }
    if ($ExitingDesktopPid -and $ExitingDesktopPid -notin $desktops.ProcessId) { throw 'Desktop does not belong to this installation' }
    $running = @(Get-AkashaProcesses)
    if (-not $running.Count) { return }
    $daemons = @($running | Where-Object Name -eq 'akasha-daemon.exe')
    if ($daemons.Count -ne 1) { throw 'Daemon is restarting or multiple daemons are running. Retry later.' }
    $port = if ($env:AKASHA_PORT) { [int]$env:AKASHA_PORT } else { 3876 }
    $base = "http://127.0.0.1:$port/api"
    $health = Invoke-RestMethod -UseBasicParsing -Uri "$base/status" -TimeoutSec 5 -MaximumRedirection 0
    if ($health.service -ne 'akasha-daemon' -or $health.pid -ne $daemons[0].ProcessId -or
        (Resolve-UpdateDataDir $health.data_dir) -ne $DataDir) { throw 'The running daemon does not belong to this profile' }
    # The unfiltered API returns only the latest 50 tasks. Filter before pagination.
    foreach ($state in @('pending', 'queued', 'waiting_user_input', 'running')) {
        $response = Invoke-RestMethod -UseBasicParsing -Uri "$base/tasks?status=$state" -TimeoutSec 5 -MaximumRedirection 0
        if ($response.tasks -isnot [array] -or $response.tasks.Count) { throw 'A task is active or waiting. Retry after it finishes.' }
    }
}

function Start-UpdatedDesktop([string]$Version = '') {
    $ready = Resolve-UpdatePath $script:Cache 'client-ready.json'
    if (Test-Path -LiteralPath $ready) { Remove-Item -LiteralPath $ready -Force }
    $client = Start-Process -FilePath (Join-Path $InstallDir 'akasha-ui.exe') -WorkingDirectory $InstallDir -PassThru
    if (-not $Version) { return }
    for ($attempt = 0; $attempt -lt 120; $attempt++) {
        Start-Sleep -Milliseconds 500
        if ($client.HasExited) { throw 'The updated desktop exited before becoming ready' }
        if (-not (Test-Path -LiteralPath $ready)) { continue }
        try { $signal = Get-Content -LiteralPath $ready -Raw -Encoding UTF8 | ConvertFrom-Json } catch { continue }
        if ($signal.pid -eq $client.Id -and $signal.version -ceq $Version) { return }
        if ($signal.pid -eq $client.Id) { break }
    }
    # Request a graceful close only from our new, unverified client. Never terminate user windows.
    if (-not $client.HasExited) {
        $null = $client.CloseMainWindow()
        $null = $client.WaitForExit(5000)
    }
    throw 'The updated desktop did not confirm the expected version'
}

function Start-UpdatedDaemon([string]$Version) {
    Start-Process -FilePath (Join-Path $InstallDir 'akasha.exe') -ArgumentList 'start' -WorkingDirectory $InstallDir -WindowStyle Hidden
    $port = if ($env:AKASHA_PORT) { [int]$env:AKASHA_PORT } else { 3876 }
    for ($attempt = 0; $attempt -lt 60; $attempt++) {
        Start-Sleep -Seconds 1
        try {
            $health = Invoke-RestMethod -UseBasicParsing -Uri "http://127.0.0.1:$port/api/status" -TimeoutSec 1 -MaximumRedirection 0
            if ($health.status -eq 'ok' -and $health.service -eq 'akasha-daemon' -and
                $health.version -ceq $Version -and $health.healthy -ne $false -and
                (Resolve-UpdateDataDir $health.data_dir) -eq $DataDir -and
                @(Get-AkashaProcesses | Where-Object { $_.Name -eq 'akasha-daemon.exe' -and $_.ProcessId -eq $health.pid }).Count) { return }
        } catch { }
    }
    throw 'The updated daemon did not become ready'
}

function Stop-InstallationProcesses {
    $running = @(Get-AkashaProcesses)
    foreach ($name in @('akasha.exe','akasha-daemon.exe')) {
        foreach ($process in @($running | Where-Object Name -eq $name)) {
            # Keep the original process handle. Looking the PID up after exit
            # can still find a terminating process, or an unrelated new owner.
            $live = Get-Process -Id $process.ProcessId -ErrorAction SilentlyContinue
            if (-not $live) { continue }
            try {
                if ($live.HasExited) { continue }
                if ($live.Path -ne $process.ExecutablePath) { throw 'The running application changed. Retry later.' }
                Stop-Process -InputObject $live -ErrorAction Stop
                if (-not $live.WaitForExit(15000)) { throw "Please close $name before updating" }
            } finally { $live.Dispose() }
        }
    }
}

# Store the migration snapshot inside the private profile, never under a shared
# installation. Models, plugins and documents stay entirely out of the update.
function Save-UpdateProfile($Transaction) {
    if (-not (Test-Path -LiteralPath $DataDir -PathType Container)) { return }
    $root = Resolve-UpdatePath $DataDir ('.akasha-update-backups/' + $Transaction.backup_id)
    $files = @(Get-ChildItem -LiteralPath $DataDir -File -Force | Where-Object Name -match '\.(db(?:-wal|-journal|-shm)?|sqlite(?:3)?(?:-wal|-journal|-shm)?|env|ya?ml|json|toml)$')
    foreach ($file in $files) {
        $source = Resolve-UpdatePath $DataDir $file.Name
        $backup = Resolve-UpdatePath $root $file.Name
        New-Item -ItemType Directory -Force -Path $root | Out-Null
        Copy-Item -LiteralPath $source -Destination $backup
        $hash = Get-UpdateHash $source
        if (-not (Test-UpdateHash $backup $hash $file.Length)) { throw 'Profile changed during backup' }
        $Transaction.profile += @{ path = $file.Name; sha256 = $hash; size = $file.Length }
    }
}

function Restore-UpdateProfile($Transaction) {
    if (-not $Transaction.profile) { return }
    if ((Resolve-UpdateDataDir $Transaction.data_dir) -ne $DataDir) { throw 'Profile changed since backup' }
    $root = Resolve-UpdatePath $DataDir ('.akasha-update-backups/' + $Transaction.backup_id)
    foreach ($file in $Transaction.profile) {
        if ($file.path.Contains('/')) { throw 'Invalid profile backup path' }
        $backup = Resolve-UpdatePath $root $file.path
        if (-not (Test-UpdateHash $backup $file.sha256 $file.size)) { throw 'Damaged profile backup' }
        $destination = Resolve-UpdatePath $DataDir $file.path
        if (-not (Test-UpdateHash $destination $file.sha256 $file.size)) { Copy-Item -LiteralPath $backup -Destination $destination -Force }
        if ($file.path -match '\.(db|sqlite3?)$') {
            # Never replay a WAL from an unsuccessful migration over the old database.
            foreach ($suffix in @('-wal','-shm','-journal')) {
                $name = $file.path + $suffix
                $sidecar = Resolve-UpdatePath $DataDir $name
                if ($name -notin $Transaction.profile.path -and (Test-Path -LiteralPath $sidecar -PathType Leaf)) { Remove-Item -LiteralPath $sidecar -Force }
            }
        }
    }
}

function Remove-UpdateProfileBackup($Transaction) {
    if ($Transaction.backup_id -notmatch '^[a-f0-9]{32}$') { throw 'Invalid profile backup ID' }
    $root = Resolve-UpdatePath $DataDir ('.akasha-update-backups/' + $Transaction.backup_id)
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}

function Restore-UpdateTransaction($Transaction) {
    Assert-UpdateManifest $Transaction.manifest $script:Marker.target $InstallDir
    if ($Transaction.base_version -notmatch $script:VersionPattern -or $script:Marker.version -notin @($Transaction.base_version, $Transaction.manifest.version)) { throw 'Installation changed since the interrupted update; preserve backups for manual recovery' }
    if ($Transaction.backup_id -notmatch '^[a-f0-9]{32}$') { throw 'Invalid rollback directory' }
    $allowed = @{}
    foreach ($component in $Transaction.manifest.components) { foreach ($file in $component.files) { $allowed[$file.path] = $true } }
    $entries = @($Transaction.entries)
    for ($i = $entries.Count - 1; $i -ge 0; $i--) {
        $entry = $entries[$i]
        if (-not $allowed.ContainsKey($entry.path)) { throw 'Invalid rollback file' }
        $destination = Resolve-UpdatePath $InstallDir $entry.path
        if ($entry.existed) {
            $backup = Resolve-UpdatePath $script:Cache ('backup/' + $Transaction.backup_id + '/' + $entry.path)
            if (-not (Test-UpdateHash $backup $entry.old_hash $entry.old_size)) { throw 'Rollback backup is damaged; keep the updater cache for recovery' }
            if (-not (Test-UpdateHash $destination $entry.old_hash $entry.old_size)) { Copy-Item -LiteralPath $backup -Destination $destination -Force }
        } elseif (Test-Path -LiteralPath $destination) { Remove-Item -LiteralPath $destination -Force }
        if (Test-Path -LiteralPath ($destination + '.update-new')) { Remove-Item -LiteralPath ($destination + '.update-new') -Force }
    }
    Restore-UpdateProfile $Transaction
    Remove-Item -LiteralPath (Join-Path $script:Cache 'transaction.json') -Force
    Remove-UpdateProfileBackup $Transaction
    $script:Marker = Get-Content -LiteralPath (Join-Path $InstallDir 'akasha-install.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    $safeBackup = Resolve-UpdatePath $script:Cache ('backup/' + $Transaction.backup_id)
    if (Test-Path -LiteralPath $safeBackup) { Remove-Item -LiteralPath $safeBackup -Recurse -Force }
}

function Apply-AkashaUpdate {
    $journal = Join-Path $script:Cache 'transaction.json'
    if (Test-Path -LiteralPath $journal) {
        $interrupted = Get-Content -LiteralPath $journal -Raw -Encoding UTF8 | ConvertFrom-Json
        Assert-UpdateManifest $interrupted.manifest $script:Marker.target $InstallDir
        if ((Resolve-UpdateDataDir $interrupted.data_dir) -ne $DataDir) { throw 'Profile changed since interrupted update' }
        Assert-InstallationIdle
        Stop-InstallationProcesses
        Restore-UpdateTransaction $interrupted
        if ($interrupted.was_running) {
            $env:AKASHA_DATA_DIR = $interrupted.data_dir
            $env:AKASHA_PORT = [string]$interrupted.port
            Start-UpdatedDaemon $interrupted.base_version
        }
    }
    $plan = Get-Content -LiteralPath (Join-Path $script:Cache 'plan.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    Assert-UpdateManifest $plan.manifest $script:Marker.target $InstallDir
    $script:Notes = [string]$plan.manifest.notes
    if ($plan.base_version -cne $script:Marker.version -or -not (Test-NewerVersion $plan.manifest.version $plan.base_version)) { throw 'Installation changed since update preparation; prepare again' }
    if ([string]$plan.api_base -cne $ApiBase -or (Resolve-UpdateDataDir $plan.data_dir) -ne $DataDir -or $plan.port -lt 1 -or $plan.port -gt 65535) { throw 'Invalid daemon restart context' }
    $env:AKASHA_DATA_DIR = $plan.data_dir
    $env:AKASHA_PORT = [string]$plan.port
    $stage = Resolve-UpdatePath $script:Cache ('staging/' + $plan.manifest.version)
    $allowed = @{}
    foreach ($component in $plan.manifest.components) { foreach ($file in $component.files) { $allowed[$file.path] = $file } }
    $seen = @{}
    foreach ($file in $plan.files) {
        if (-not $allowed.ContainsKey($file.path) -or $seen.ContainsKey($file.path) -or $allowed[$file.path].sha256 -cne $file.sha256 -or $allowed[$file.path].size -ne $file.size) { throw 'Invalid update plan' }
        $seen[$file.path] = $true
        if (-not (Test-UpdateHash (Resolve-UpdatePath $stage $file.path) $file.sha256 $file.size)) { throw 'Staged update is damaged; prepare again' }
    }
    if (-not $seen.ContainsKey('akasha-install.json')) { throw 'Update plan is missing installation metadata' }
    foreach ($file in $allowed.Values) {
        if ($seen.ContainsKey($file.path)) { continue }
        $local = Resolve-UpdatePath $InstallDir $file.path
        if ($file.path -eq 'akasha-ui.exe' -and -not (Test-Path -LiteralPath $local)) { continue }
        if (-not (Test-UpdateHash $local $file.sha256 $file.size)) { throw "Installed file changed since preparation: $($file.path)" }
    }
    $backupId = [Guid]::NewGuid().ToString('N')
    $backup = Resolve-UpdatePath $script:Cache ('backup/' + $backupId)
    $transaction = @{ manifest = $plan.manifest; base_version = $plan.base_version; backup_id = $backupId; entries = @(); profile = @(); data_dir = $plan.data_dir; port = $plan.port }
    Assert-InstallationIdle
    $running = @(Get-AkashaProcesses)
    $wasRunning = $running.Count -gt 0
    $transaction.was_running = $wasRunning
    Write-UpdateJson $journal $transaction
    Set-UpdateStatus 'applying' $plan.manifest.version
    try {
        # Only stop this installation, never every process named akasha-daemon.exe.
        Stop-InstallationProcesses
        Save-UpdateProfile $transaction
        Write-UpdateJson $journal $transaction
        foreach ($file in $plan.files) {
            $destination = Resolve-UpdatePath $InstallDir $file.path
            Resolve-UpdatePath $InstallDir ($file.path + '.update-new') | Out-Null
            $old = Resolve-UpdatePath $backup $file.path
            $existed = Test-Path -LiteralPath $destination
            if ($existed) {
                New-Item -ItemType Directory -Force -Path (Split-Path -Parent $old) | Out-Null
                Copy-Item -LiteralPath $destination -Destination $old
            }
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
            $oldHash = if ($existed) { Get-UpdateHash $old } else { '' }
            $oldSize = if ($existed) { (Get-Item -LiteralPath $old).Length } else { 0 }
            $transaction.entries += @{ path = $file.path; existed = [bool]$existed; old_hash = $oldHash; old_size = $oldSize }
            # Persist the backup before replacing each file, including the version marker.
            Write-UpdateJson $journal $transaction
            $copied = $false
            for ($retry = 0; $retry -lt 20; $retry++) {
                try {
                    Copy-Item -LiteralPath (Resolve-UpdatePath $stage $file.path) -Destination ($destination + '.update-new') -Force
                    if (-not (Test-UpdateHash ($destination + '.update-new') $file.sha256 $file.size)) { throw 'Copied update file failed SHA-256 verification' }
                    Move-Item -LiteralPath ($destination + '.update-new') -Destination $destination -Force
                    $copied = $true
                    break
                } catch {
                    $cause = $_.Exception.GetBaseException()
                    if ($cause -is [System.UnauthorizedAccessException]) {
                        throw "Windows denied write access to $($file.path). Check installation permissions and retry."
                    }
                    if ($cause -is [System.ComponentModel.Win32Exception] -and $cause.NativeErrorCode -eq 1223) {
                        throw 'Windows authorization was cancelled. Retry manually.'
                    }
                    Start-Sleep -Milliseconds 500
                }
            }
            if (-not $copied) { throw "File still in use: $($file.path). Close Akasha terminals and retry." }
        }
        if ($wasRunning) { Start-UpdatedDaemon $plan.manifest.version }
        if ($RestartDesktop) { Start-UpdatedDesktop $plan.manifest.version }
        $script:Marker.version = $plan.manifest.version
        Set-UpdateStatus 'installed' $plan.manifest.version '' 0 $false 100
        Remove-Item -LiteralPath $journal -Force
    } catch {
        $failure = $_.Exception.Message
        if (@(Get-DesktopProcesses).Count) { throw "$failure. Close Akasha and retry to restore the previous installation." }
        Stop-InstallationProcesses
        Restore-UpdateTransaction $transaction
        if ($wasRunning) { Start-UpdatedDaemon $plan.base_version }
        throw $failure
    }
    $blocked = Resolve-UpdatePath $script:Cache 'failed-install.json'
    if (Test-Path -LiteralPath $blocked) { Remove-Item -LiteralPath $blocked -Force }
    Remove-UpdateProfileBackup $transaction
    $safeBackup = Resolve-UpdatePath $script:Cache ('backup/' + (Split-Path -Leaf $backup))
    if (Test-Path -LiteralPath $safeBackup) { Remove-Item -LiteralPath $safeBackup -Recurse -Force }
    $safeStage = Resolve-UpdatePath $script:Cache ('staging/' + $plan.manifest.version)
    Remove-Item -LiteralPath $safeStage -Recurse -Force
    Get-ChildItem -LiteralPath $script:Cache -File | Where-Object Name -match '^[a-f0-9]{64}\.zip$' | Remove-Item -Force
}

# Dot sourcing exposes the parser/validation/download functions for isolated regression checks.
if ($MyInvocation.InvocationName -eq '.') { return }
$mutex = $null
$locked = $false
try {
    $InstallDir = [IO.Path]::GetFullPath((Convert-UpdateNativePath $InstallDir)).TrimEnd('\')
    $DataDir = Resolve-UpdateDataDir $DataDir
    $env:AKASHA_DATA_DIR = $DataDir
    $script:Marker = Get-Content -LiteralPath (Resolve-UpdatePath $InstallDir 'akasha-install.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($script:Marker.schema_version -ne 1 -or $script:Marker.version -notmatch $script:VersionPattern) { throw 'Invalid installation metadata' }
    if ($ApiBase) {
        if ($ApiBase -match '["\\\s?#]') { throw 'Invalid update API base' }
        Assert-UpdateUrl $ApiBase
    }
    if ($ExpectedVersion -and $ExpectedVersion -notmatch $script:VersionPattern) { throw 'Invalid requested update version' }
    if ($RestartDesktop -and ($WaitForPid -lt 1 -or -not $ExpectedVersion -or -not (Test-Path -LiteralPath (Resolve-UpdatePath $InstallDir 'akasha-ui.exe') -PathType Leaf))) { throw 'Missing desktop restart context' }
    $script:Cache = Resolve-UpdatePath $InstallDir '.akasha-update'
    New-Item -ItemType Directory -Force -Path $script:Cache | Out-Null
    $hash = [Security.Cryptography.SHA256]::Create()
    $identity = [BitConverter]::ToString($hash.ComputeHash([Text.Encoding]::UTF8.GetBytes($InstallDir.ToLowerInvariant()))).Replace('-', '')
    $hash.Dispose()
    $mutex = New-Object Threading.Mutex($false, ('Local\AkashaUpdate-' + $identity))
    # Apply may start before its Install parent releases the mutex. A check
    # started by the new daemon must yield instead of mistaking a live journal
    # for an interrupted installation.
    $timeout = if ($Mode -eq 'Apply') { 60000 } else { 0 }
    try { $locked = $mutex.WaitOne($timeout) } catch [Threading.AbandonedMutexException] { $locked = $true }
    if (-not $locked) { throw 'Another update operation is already running' }
    $script:Channel = Get-UpdateChannel
    if ($Mode -eq 'Apply' -and $WaitForPid -gt 0) {
        Wait-Process -Id $WaitForPid -Timeout 60 -ErrorAction SilentlyContinue
        if (Get-Process -Id $WaitForPid -ErrorAction SilentlyContinue) { throw 'The updating client has not exited' }
    }
    if ($Mode -eq 'Apply') { Apply-AkashaUpdate }
    else {
        $ready = $false
        $statusPath = Join-Path $script:Cache 'status.json'
        $planPath = Join-Path $script:Cache 'plan.json'
        if ($Mode -eq 'Install' -and (Test-Path -LiteralPath $statusPath) -and (Test-Path -LiteralPath $planPath)) {
            $previous = Get-Content -LiteralPath $statusPath -Raw -Encoding UTF8 | ConvertFrom-Json
            $plan = Get-Content -LiteralPath $planPath -Raw -Encoding UTF8 | ConvertFrom-Json
            $ready = $previous.state -eq 'ready' -and $previous.channel -ceq $script:Channel -and
                $plan.base_version -ceq $script:Marker.version -and [string]$plan.api_base -ceq $ApiBase -and
                (Resolve-UpdateDataDir $plan.data_dir) -eq $DataDir
        }
        if (-not $ready) { $ready = Prepare-AkashaUpdate }
        if ($Mode -eq 'Install' -and $ready) {
            $plan = Get-Content -LiteralPath $planPath -Raw -Encoding UTF8 | ConvertFrom-Json
            Assert-UpdateManifest $plan.manifest $script:Marker.target $InstallDir
            $script:Notes = [string]$plan.manifest.notes
            if (-not $ConfirmInstall) {
                $answer = Read-Host 'Install the prepared update and restart the daemon if running? [y/N]'
                if ($answer -notmatch '^(y|yes|o|oui)$') { Write-Output 'Update kept ready for later.'; exit 0 }
            }
            if ($RestartDesktop) { Assert-InstallationIdle $WaitForPid } else { Assert-InstallationIdle }
            $helper = Join-Path $script:Cache ('helper-' + [Guid]::NewGuid().ToString('N') + '.ps1')
            Copy-Item -LiteralPath $PSCommandPath -Destination $helper
            $parentPid = if ($WaitForPid -gt 0) { $WaitForPid } else { $PID }
            $arguments = @('-NoLogo', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', ('"' + $helper + '"'), '-Mode', 'Apply', '-InstallDir', ('"' + $InstallDir + '"'), '-DataDir', ('"' + $DataDir + '"'), '-WaitForPid', $parentPid)
            $arguments += @('-ExpectedVersion', $plan.manifest.version)
            if ($ApiBase) { $arguments += @('-ApiBase', ('"' + $ApiBase + '"')) }
            if ($RestartDesktop) { $arguments += '-RestartDesktop' }
            Start-Process -FilePath 'powershell.exe' -ArgumentList $arguments -WindowStyle Hidden
            Write-Output 'Update scheduled.'
        } elseif ($Mode -eq 'Check' -and $ready) {
            Write-Output 'An update is available.'
        } elseif (-not $ready) { Write-Output 'Akasha is up to date.' }
    }
} catch {
    $failureText = $_.Exception.Message
    if ($locked -and $script:Cache) {
        try {
            if ($Mode -eq 'Apply' -and $ExpectedVersion) {
                Write-UpdateJson (Join-Path $script:Cache 'failed-install.json') @{ channel = $script:Channel; version = $ExpectedVersion; error = $failureText }
            }
            $lastStatus = Join-Path $script:Cache 'status.json'
            $previous = if (Test-Path -LiteralPath $lastStatus) { Get-Content -LiteralPath $lastStatus -Raw -Encoding UTF8 | ConvertFrom-Json } else { $null }
            if ($previous -and $previous.state -eq 'ready' -and $Mode -eq 'Install') {
                $previous.error = $failureText
                Write-UpdateJson $lastStatus $previous
            } else { Set-UpdateStatus 'failed' ([string]$previous.remote_version) $failureText 0 (Test-Path -LiteralPath (Join-Path $script:Cache 'transaction.json')) }
        } catch { }
        if ($Mode -eq 'Apply' -and $RestartDesktop -and -not (Test-Path -LiteralPath (Join-Path $script:Cache 'transaction.json')) -and -not @(Get-DesktopProcesses).Count) {
            Start-UpdatedDesktop
        }
    }
    Write-Error $_ -ErrorAction Continue
    exit 1
} finally {
    if ($locked) { $mutex.ReleaseMutex() }
    if ($mutex) { $mutex.Dispose() }
}
