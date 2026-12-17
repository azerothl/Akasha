$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/release-turn-evidence.ps1"
$checks = 0
function Check([bool]$ok, [string]$label) {
    if (-not $ok) { throw "failed: $label" }
    $script:checks++
}
$task = [pscustomobject]@{
    task_id='id'; status='completed'; assigned_agent='technical_writer'; last_turn_model_used='default'
    last_turn_tokens_out=5; last_turn_tokens_in=100
    outcome=[pscustomobject]@{response='AKASHA_OK'}
    progress=@(@{message='AKASHA_OK'})
}
$after = [pscustomobject]@{embedded_available=$true;embedded_loaded=$true;backend='candle';device='cpu';model_path=$null}
$before = [pscustomobject]@{embedded_available=$true;embedded_loaded=$false;model_path=$null}
function Test-Turn { Get-ReleaseTurnEvidence $task 'id' $before $after }
Check (Test-Turn).passed 'valid CPU'
foreach ($reply in @('AKASHA_OK.','AKASHA_OK. The current running Akasha daemon product version is 0.13.0.', 'debug AKASHA_OK','akasha_ok','AKASHA_OK!', "ignore me`nAKASHA_OK", 'Vous etes Akasha.')) {
    $task.outcome.response=$reply
    $e=Test-Turn
    Check ($e.generation_measured -and !$e.exact_answer -and !$e.passed) "nonexact: $reply"
}
$task.outcome.response=$null
Check (!(Test-Turn).passed) 'progress only'
$task.outcome.response='AKASHA_OK'
foreach ($key in @('last_turn_tokens_in','last_turn_tokens_out')) {
    foreach ($value in @(0,$null,-1,1.1,'5',$true)) {
        $task.$key=$value
        $e=Test-Turn
        Check (!$e.passed -and !$e.token_counts_positive -and $e.exact_answer) "$key invalid"
    }
    $task.$key=5
}
foreach ($key in @('status','task_id','last_turn_model_used','assigned_agent')) {
    $old=$task.$key
    $task.$key='running'
    Check (!(Test-Turn).passed) "mismatched $key"
    $task.$key=$old
}
$before.embedded_loaded=$true
Check (!(Test-Turn).passed) 'not cold'
$before.embedded_loaded=$false
$after.backend='llama_cpp'
Check (!(Test-Turn).passed) 'wrong backend'
$after.device='cuda'
$after.model_path='C:\qwen.gguf'
function Test-Cuda { Get-ReleaseTurnEvidence $task 'id' $before $after llama_cpp 'C:\qwen.gguf' $logs }
$good="load_tensors: offloaded 29/29 layers to GPU`nllama_context: CUDA0 compute buffer size = 123.04 MiB"
$logs=$good
Check (Test-Cuda).passed 'valid CUDA'
foreach ($logs in @('', $good.Replace('29/29','0/29'),$good.Replace('CUDA0','CUDA_Host'),$good.Replace('123.04','0.00'))) {
    Check (!(Test-Cuda).passed) 'insufficient actual offload evidence'
}
$logs=$good
$after.model_path='C:\other.gguf'
Check (!(Test-Cuda).passed) 'wrong CUDA model'
$after.model_path='C:\qwen.gguf'
$after.embedded_loaded=$false
$e=Test-Cuda
Check ($e.cuda_offload -and $e.cuda_exact_turn -and !$e.backend_loaded -and !$e.passed) 'offload observed, residency unknown'
$task.outcome.response = 'wrong'
Check (!(Test-Cuda).cuda_exact_turn) 'wrong answer despite actual offload'
$task.outcome.response = 'AKASHA_OK'
$task.last_turn_tokens_out = 0
Check (!(Test-Cuda).cuda_exact_turn) 'no generation count despite actual offload'
# A normal zero exit or a window-opening binary is not a discovery receipt.
$probeDir = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) "release webview2 $([guid]::NewGuid())")
try {
    function Start-Process {
        param($FilePath, $ArgumentList, $WorkingDirectory, [switch]$PassThru, $WindowStyle, $RedirectStandardOutput, $RedirectStandardError)
        if ($FilePath -cne (Join-Path $probeDir.FullName 'akasha-ui.exe') -or
            $WorkingDirectory -cne $probeDir.FullName -or $ArgumentList -cne '--check-webview2' -or
            !$PassThru -or $WindowStyle -ne 'Hidden' -or $RedirectStandardOutput -eq $RedirectStandardError) {
            throw 'Wrong WebView2 probe invocation'
        }
        Set-Content -LiteralPath $RedirectStandardOutput -Value $script:probeReceipt -NoNewline
        $proc = [pscustomobject]@{ ExitCode=$script:probeExit; HasExited=!$script:probeTimeout }
        $proc | Add-Member ScriptMethod WaitForExit {
            param([int]$timeout)
            if ($timeout -ne 15000) { throw 'Missing bounded wait' }
            return $this.HasExited
        }
        $proc | Add-Member ScriptMethod Kill { $script:probeKilled = $true }
        $proc | Add-Member ScriptMethod Dispose { $script:probeDisposed = $true }
        return $proc
    }

    function Invoke-TestProbe {
        Get-ReleaseWebView2Version (Join-Path $probeDir.FullName 'akasha-ui.exe') `
            (Join-Path $probeDir.FullName 'webview2.stdout.log') (Join-Path $probeDir.FullName 'webview2.stderr.log')
    }

    $valid = "AKASHA_WEBVIEW2_VERSION=158.0.4370.45`r`n"
    foreach ($case in @(
        @{receipt=$valid; exit=0; timeout=$false; version='158.0.4370.45'}
        @{receipt=$valid; exit=3; timeout=$false; failure='discovery failed'}
        @{receipt=''; exit=0; timeout=$false; failure='did not report'}
        @{receipt="AKASHA_WEBVIEW2_VERSION=0.0.0.0`n"; exit=0; timeout=$false; failure='did not report'}
        @{receipt="AKASHA_WEBVIEW2_VERSION=158.0.4370.45 beta`n"; exit=0; timeout=$false; failure='did not report'}
        @{receipt="$valid$valid"; exit=0; timeout=$false; failure='did not report'}
        @{receipt=$valid; exit=0; timeout=$true; failure='timed out'}
    )) {
        $script:probeReceipt=$case.receipt
        $script:probeExit=$case.exit
        $script:probeTimeout=$case.timeout
        $script:probeKilled=$script:probeDisposed=$false
        $errorText=$null
        $observed=$null
        try { $observed=Invoke-TestProbe } catch { $errorText=$_.Exception.Message }
        if ($case.failure) {
            Check ($errorText -like "*$($case.failure)*") "WebView2 rejects $($case.failure)"
        } else {
            Check ($observed -ceq $case.version -and !$errorText) 'WebView2 returns discovered version'
        }
        Check ($script:probeDisposed -and $script:probeKilled -eq $case.timeout) 'WebView2 process cleaned up'
    }
}
finally {
    Remove-Item -LiteralPath $probeDir.FullName -Recurse -Force
}
Write-Host "$checks checks passed"
