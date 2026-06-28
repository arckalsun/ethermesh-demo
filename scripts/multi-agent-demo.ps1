<#
.SYNOPSIS
    Multi-agent demo: spawn 2 agents, delegate tasks, collect results
#>
$AppExe   = "D:\project\ai_project\ethermesh-demo\src-tauri\target\debug\ethermesh-demo.exe"
$PipeName = "hermes-supervisor"

function Rpc {
    param($Method, $ParamsJson)
    $pipe = New-Object System.IO.Pipes.NamedPipeClientStream('.', $PipeName, [System.IO.Pipes.PipeDirection]::InOut)
    $pipe.Connect(3000)
    $writer = New-Object System.IO.StreamWriter($pipe)
    $reader = New-Object System.IO.StreamReader($pipe)
    $req = ('{"jsonrpc":"2.0","method":' + $Method + ',"params":' + $ParamsJson + ',"id":1}')
    $writer.WriteLine($req); $writer.Flush()
    $resp = $reader.ReadLine()
    $pipe.Close(); $pipe.Dispose()
    return $resp
}

function Extract-JsonValue {
    param($Json, $Key)
    if ($Json -match ('"' + $Key + '":"([^"]+)"')) { return $matches[1] }
    return $null
}

function Clean-Output {
    param($Raw)
    $s = $Raw -replace '\\r\\n', "`n"
    $s = $s -replace '\\u001b\[[0-9;]*[a-zA-Z]', ''
    return $s
}

Write-Host "=== Multi-Agent Demo ===" -ForegroundColor Cyan
Write-Host "Starting EtherMesh..." -ForegroundColor Yellow
$proc = Start-Process -FilePath $AppExe -WindowStyle Minimized -PassThru
Start-Sleep 5

$sw = [System.Diagnostics.Stopwatch]::StartNew()
$ready = $false
while ($sw.Elapsed.TotalSeconds -lt 15) {
    try {
        $t = New-Object System.IO.Pipes.NamedPipeClientStream('.', $PipeName, [System.IO.Pipes.PipeDirection]::InOut)
        $t.Connect(1000); $t.Close(); $t.Dispose()
        $ready = $true; break
    } catch { Start-Sleep 0.5 }
}
if (-not $ready) { Write-Host "FAIL: pipe"; $proc.Kill(); exit 1 }

Write-Host "--- Spawning 2 agents ---" -ForegroundColor Green
$r1 = Rpc -Method '"spawn_terminal"' -ParamsJson '{"role":"explorer","shell":"cmd.exe"}'
$t1 = Extract-JsonValue $r1 "terminal_id"
Write-Host "  [explorer] $t1"

$r2 = Rpc -Method '"spawn_terminal"' -ParamsJson '{"role":"coder","shell":"cmd.exe"}'
$t2 = Extract-JsonValue $r2 "terminal_id"
Write-Host "  [coder]    $t2"

$r3 = Rpc -Method '"list_agents"' -ParamsJson '{}'
Write-Host "  agents -> $r3"

Write-Host "--- Delegating tasks ---" -ForegroundColor Green
$req1 = '{"terminal_id":"' + $t1 + '","description":"echo [explorer] running"}'
$rd1 = Rpc -Method '"delegate_task"' -ParamsJson $req1
$task1 = Extract-JsonValue $rd1 "task_id"
Write-Host "  explorer task: $task1"

$req2 = '{"terminal_id":"' + $t2 + '","description":"echo [coder] running"}'
$rd2 = Rpc -Method '"delegate_task"' -ParamsJson $req2
$task2 = Extract-JsonValue $rd2 "task_id"
Write-Host "  coder task:    $task2"

Write-Host "--- Waiting for completion ---" -ForegroundColor Green
for ($i = 0; $i -lt 15; $i++) {
    Start-Sleep -Seconds 1
    $s1 = Rpc -Method '"task_result"' -ParamsJson ('{"task_id":"' + $task1 + '"}')
    $s2 = Rpc -Method '"task_result"' -ParamsJson ('{"task_id":"' + $task2 + '"}')
    $d1 = $s1 -match '"status":"completed"'
    $d2 = $s2 -match '"status":"completed"'
    $c1 = if ($d1) { "DONE" } else { "... " }
    $c2 = if ($d2) { "DONE" } else { "... " }
    Write-Host "  explorer: $c1    coder: $c2"
    if ($d1 -and $d2) { break }
}

Write-Host "=== TASK RESULTS ===" -ForegroundColor Cyan
$res1 = Rpc -Method '"task_result"' -ParamsJson ('{"task_id":"' + $task1 + '"}')
$res2 = Rpc -Method '"task_result"' -ParamsJson ('{"task_id":"' + $task2 + '"}')

Write-Host "`n[explorer] $task1"
$o1 = if ($res1 -match '"output":"([^"]+)"') { Clean-Output $matches[1] } else { "N/A" }
$o1 | Write-Host

Write-Host "`n[coder] $task2"
$o2 = if ($res2 -match '"output":"([^"]+)"') { Clean-Output $matches[2] } else { "N/A" }
$o2 | Write-Host

$af = Rpc -Method '"list_agents"' -ParamsJson '{}'
$tf = Rpc -Method '"list_tasks"' -ParamsJson '{}'
Write-Host "=== SUMMARY ===" -ForegroundColor Cyan
Write-Host "agents: $af"
Write-Host "tasks:  $tf"

Rpc -Method '"terminate_terminal"' -ParamsJson ('{"terminal_id":"' + $t1 + '"}') | Out-Null
Rpc -Method '"terminate_terminal"' -ParamsJson ('{"terminal_id":"' + $t2 + '"}') | Out-Null
Start-Sleep 1
$proc.Kill() 2>$null
Write-Host "Demo complete!" -ForegroundColor Green
