# Windows release smoke: the terminal task, not displayed progress, is authoritative.
# Return independent facts. A correct-looking answer alone does not prove execution.
function Get-ReleaseTurnEvidence {
    param(
        [object]$Task, [string]$TaskId, [object]$Before, [object]$After,
        [ValidateSet('candle','llama_cpp')][string]$Backend = 'candle',
        [string]$PinnedGguf = '', [string]$DaemonLog = ''
    )
    $completed = -not [string]::IsNullOrWhiteSpace($TaskId) -and
        $Task.task_id -ceq $TaskId -and $Task.status -cin @('done','completed')
    $route = $completed -and $Task.assigned_agent -ceq 'technical_writer' -and
        $Task.last_turn_model_used -ceq 'default'
    $reply = $Task.outcome.response
    $answer = $completed -and $reply -is [string] -and -not [string]::IsNullOrWhiteSpace($reply)
    $exact = $answer -and [string]::Equals($reply.Trim(), 'AKASHA_OK', [StringComparison]::Ordinal)
    $usage = $true
    foreach ($count in @($Task.last_turn_tokens_in, $Task.last_turn_tokens_out)) {
        if (($count -isnot [int] -and $count -isnot [long]) -or $count -le 0) { $usage = $false }
    }
    $cold = $Before.embedded_available -is [bool] -and $Before.embedded_available -and
        $Before.embedded_loaded -is [bool] -and -not $Before.embedded_loaded
    $loaded = $After.embedded_available -is [bool] -and $After.embedded_available -and
        $After.embedded_loaded -is [bool] -and $After.embedded_loaded -and
        $After.backend -ceq $Backend
    $engine = $cold -and $loaded -and $After.device -ceq 'cpu'
    $offload = $null
    if ($Backend -ceq 'llama_cpp') {
        # The device and engine_mode fields describe capabilities or policy, not actual offload.
        # This profile is for the pinned Qwen2.5 1.5B Q4_K_M release model (29 layers).
        $offload = -not [string]::IsNullOrWhiteSpace($PinnedGguf) -and
            -not $Before.model_path -and $After.model_path -eq $PinnedGguf -and
            $DaemonLog -cmatch '(?m)\boffloaded 29/29 layers to GPU\b' -and
            $DaemonLog -cmatch '(?m)\bCUDA\d+\s+compute buffer size\s*=\s*(?:[1-9]\d*(?:\.\d+)?|0\.\d*[1-9]\d*)\s+MiB\b'
        $engine = $cold -and $loaded -and $After.device -ceq 'cuda' -and $offload
    }
    [pscustomobject]@{
        completed = $completed
        route = $route
        answer_present = $answer
        exact_answer = $exact
        token_counts_positive = $usage
        backend_loaded = $loaded
        cuda_offload = $offload
        cuda_exact_turn = $route -and $exact -and $usage -and $cold -and $offload
        cold_engine = $engine
        generation_measured = $route -and $answer -and $usage -and $engine
        passed = $route -and $exact -and $usage -and $engine
    }
}

# Probe the shipped GUI executable, not the MSI's registry hints or a window handle.
function Get-ReleaseWebView2Version {
    param([string]$Executable, [string]$Stdout, [string]$Stderr)

    $process = Start-Process -FilePath $Executable -ArgumentList '--check-webview2' `
        -WorkingDirectory (Split-Path -Parent $Executable) -PassThru -WindowStyle Hidden `
        -RedirectStandardOutput $Stdout -RedirectStandardError $Stderr
    try {
        if (-not $process.WaitForExit(15000)) {
            throw 'Windows WebView2 discovery timed out'
        }
        if ($process.ExitCode -ne 0) {
            throw "Windows WebView2 discovery failed (exit $($process.ExitCode)); see webview2.stderr.log"
        }
        $receipt = [string](Get-Content -LiteralPath $Stdout -Raw)
        $match = [regex]::Match($receipt, '\AAKASHA_WEBVIEW2_VERSION=([1-9][0-9]*(?:\.[0-9]+){3})\r?\n\z')
        if (-not $match.Success) {
            throw 'Windows WebView2 discovery did not report an Evergreen runtime version'
        }
        return $match.Groups[1].Value
    }
    finally {
        if (-not $process.HasExited) { $process.Kill() }
        $process.Dispose()
    }
}
