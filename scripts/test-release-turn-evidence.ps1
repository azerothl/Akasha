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
Write-Host "$checks checks passed"
