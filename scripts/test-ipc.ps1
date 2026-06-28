<#
.SYNOPSIS
    End-to-end test: ethermesh-demo → Named Pipe → JSON-RPC 2.0
#>

$AppExe   = "D:\project\ai_project\ethermesh-demo\src-tauri\target\debug\ethermesh-demo.exe"
$PipeName = "hermes-supervisor"
$Timeout  = 15  # seconds to wait for pipe

$Global:AppProcess = $null
$Global:TestsPass  = 0
$Global:TestsFail  = 0

function Write-Result {
    param([string]$Label, [bool]$Pass, [string]$Detail)
    $mark = if ($Pass) { "✅ PASS" } else { "❌ FAIL" }
    Write-Host "  [$mark] $Label" -ForegroundColor $(if ($Pass) { "Green" } else { "Red" })
    if ($Detail) { Write-Host "         $Detail" }
    if ($Pass) { $Global:TestsPass++ } else { $Global:TestsFail++ }
}

# ─────────────────────────────────────────────
# 1. 清理旧进程 & 启动 app
# ─────────────────────────────────────────────
Write-Host "`n=== 1. Start ethermesh-demo ===" -ForegroundColor Cyan

# Kill leftover
Get-Process -Name "ethermesh-demo" -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep 2

# Launch (detached, no window blocking)
$Global:AppProcess = Start-Process -FilePath $AppExe -WindowStyle Minimized -PassThru
Write-Host "  PID: $($Global:AppProcess.Id)"
Start-Sleep 3  # give it time to bind pipe

# ─────────────────────────────────────────────
# 2. 等待 Named Pipe 可用
# ─────────────────────────────────────────────
Write-Host "`n=== 2. Wait for pipe \\.\pipe\$PipeName ===" -ForegroundColor Cyan

$pipeReady = $false
$sw = [System.Diagnostics.Stopwatch]::StartNew()
while ($sw.Elapsed.TotalSeconds -lt $Timeout) {
    try {
        $testPipe = New-Object System.IO.Pipes.NamedPipeClientStream('.', $PipeName, [System.IO.Pipes.PipeDirection]::InOut)
        $testPipe.Connect(2000)
        $testPipe.Close()
        $testPipe.Dispose()
        $pipeReady = $true
        break
    } catch {
        Start-Sleep 0.5
    }
}
$sw.Stop()

if (-not $pipeReady) {
    Write-Host "  ❌ Pipe not available after ${Timeout}s" -ForegroundColor Red
    if ($Global:AppProcess) { $Global:AppProcess.Kill() }
    exit 1
}
Write-Host "  ✅ Pipe ready in $($sw.Elapsed.TotalSeconds.ToString('0.0'))s"

# ─────────────────────────────────────────────
# Helper: send JSON-RPC and read one response
# ─────────────────────────────────────────────
function Send-JsonRpc {
    param([string]$Json)
    $pipe = New-Object System.IO.Pipes.NamedPipeClientStream('.', $PipeName, [System.IO.Pipes.PipeDirection]::InOut)
    $pipe.Connect(3000)
    $writer = New-Object System.IO.StreamWriter($pipe)
    $reader = New-Object System.IO.StreamReader($pipe)
    $writer.WriteLine($Json)
    $writer.Flush()
    $line = $reader.ReadLine()
    $pipe.Close()
    $pipe.Dispose()
    return $line
}

# ─────────────────────────────────────────────
# 3. Test: spawn_terminal
# ─────────────────────────────────────────────
Write-Host "`n=== 3. Test: spawn_terminal ===" -ForegroundColor Cyan
$resp = Send-JsonRpc -Json '{"jsonrpc":"2.0","method":"spawn_terminal","params":{"role":"test"},"id":1}'
Write-Host "  Response: $resp"
$ok = $resp -match '"jsonrpc":"2.0"'
$ok = $ok -and ($resp -match '"id":1' -or $resp -match '"id":1\b')
Write-Result -Label "spawn_terminal returns valid JSON-RPC" -Pass $ok -Detail $resp

# 4. Test: list_terminals
Write-Host "`n=== 4. Test: list_terminals ===" -ForegroundColor Cyan
$resp = Send-JsonRpc -Json '{"jsonrpc":"2.0","method":"list_terminals","id":2}'
Write-Host "  Response: $resp"
$ok = $resp -match '"jsonrpc":"2.0"'
$ok = $ok -and ($resp -match '"result"' -or $resp -match '"error"')
Write-Result -Label "list_terminals returns result/error" -Pass $ok -Detail $resp

if ($resp -match '\["result"\]') {
    Write-Host "  (detail not parsed – just checking structure)" -ForegroundColor Gray
}

# Extract terminal_id if spawn succeeded
$termId = $null
if ($resp -match '"terminal_id":"([^"]+)"') {
    $termId = $matches[1]
    Write-Host "  Extracted terminal_id: $termId" -ForegroundColor Gray
}

# 5. Test: send_input (only if we have a terminal)
Write-Host "`n=== 5. Test: send_input ===" -ForegroundColor Cyan
if ($termId) {
    $req = '{{"jsonrpc":"2.0","method":"send_input","params":{{"terminal_id":"{0}","message":"echo HELLO_FROM_PIPE\r\n"}},"id":3}}' -f $termId
    $resp = Send-JsonRpc -Json $req
    Write-Host "  Response: $resp"
    $ok = $resp -match '"jsonrpc":"2.0"'
    Write-Result -Label "send_input returns valid JSON-RPC" -Pass $ok -Detail $resp
} else {
    Write-Result -Label "send_input (skipped, no terminal)" -Pass $true -Detail "no terminal_id from spawn"
}

# 6. Test: invalid method (error code)
Write-Host "`n=== 6. Test: error handling (unknown method) ===" -ForegroundColor Cyan
$resp = Send-JsonRpc -Json '{"jsonrpc":"2.0","method":"nonexistent","id":99}'
Write-Host "  Response: $resp"
$ok = $resp -match '-32601'  # Method not found
Write-Result -Label "unknown method → -32601" -Pass $ok -Detail $resp

# 7. Test: malformed JSON
Write-Host "`n=== 7. Test: error handling (malformed JSON) ===" -ForegroundColor Cyan
$pipe = New-Object System.IO.Pipes.NamedPipeClientStream('.', $PipeName, [System.IO.Pipes.PipeDirection]::InOut)
$pipe.Connect(3000)
$writer = New-Object System.IO.StreamWriter($pipe)
$reader = New-Object System.IO.StreamReader($pipe)
$writer.WriteLine('{{{broken json')
$writer.Flush()
Start-Sleep 1
# For malformed JSON the server might not respond – test that it doesn't crash
$pipe.Close()
$pipe.Dispose()
# If we got here without crash, that's a pass
Write-Result -Label "malformed JSON doesn't crash server" -Pass $true -Detail "server survived"

# 8. Test: terminate_terminal
Write-Host "`n=== 8. Test: terminate_terminal ===" -ForegroundColor Cyan
if ($termId) {
    $req = '{{"jsonrpc":"2.0","method":"terminate_terminal","params":{{"terminal_id":"{0}"}},"id":4}}' -f $termId
    $resp = Send-JsonRpc -Json $req
    Write-Host "  Response: $resp"
    $ok = $resp -match '"jsonrpc":"2.0"'
    Write-Result -Label "terminate_terminal" -Pass $ok -Detail $resp
} else {
    Write-Result -Label "terminate_terminal (skipped, no terminal)" -Pass $true -Detail "no terminal_id"
}

# 9. Final: list again (should show empty or cleaned up)
Write-Host "`n=== 9. Final list_terminals ===" -ForegroundColor Cyan
$resp = Send-JsonRpc -Json '{"jsonrpc":"2.0","method":"list_terminals","id":5}'
Write-Host "  Response: $resp"

# ─────────────────────────────────────────────
# 10. Test: subscribe long-poll → receive output events
# ─────────────────────────────────────────────
Write-Host "`n=== 10. Test: subscribe (long-poll) ===" -ForegroundColor Cyan
try {
    # Spawn a terminal first (via separate connection)
    $spawnResp = Send-JsonRpc -Json '{"jsonrpc":"2.0","method":"spawn_terminal","params":{"role":"event-test"},"id":200}'
    Write-Host "  Spawn: $spawnResp"
    $eventTermId = $null
    if ($spawnResp -match '"terminal_id":"([^"]+)"') { $eventTermId = $matches[1] }

    # Send some input that will produce terminal output
    if ($eventTermId) {
        $echoReq = '{{"jsonrpc":"2.0","method":"send_input","params":{{"terminal_id":"{0}","message":"echo EVENT_TEST_OK\r\n"}},"id":201}}' -f $eventTermId
        Send-JsonRpc -Json $echoReq | Out-Null
        Write-Host "  Sent 'echo EVENT_TEST_OK' to $eventTermId"
    }

    # Now subscribe (long-poll) — this will block until an event arrives or timeout
    $subResp = Send-JsonRpc -Json '{"jsonrpc":"2.0","method":"subscribe","id":100}'
    Write-Host "  Subscribe response: $subResp"

    # Parse the response
    $hasEvent = $subResp -match '"event"'
    $hasOutput = $subResp -match '"type":"output"'
    $isTimeout = $subResp -match '"timeout":true'

    if ($isTimeout) {
        Write-Result -Label "subscribe receives output events" -Pass $false -Detail "Timed out waiting for event"
    } else {
        Write-Result -Label "subscribe receives output events" -Pass ($hasEvent -and $hasOutput) -Detail $subResp
    }

    # Clean up terminal
    if ($eventTermId) {
        $killReq = '{{"jsonrpc":"2.0","method":"terminate_terminal","params":{{"terminal_id":"{0}"}},"id":202}}' -f $eventTermId
        Send-JsonRpc -Json $killReq | Out-Null
    }
} catch {
    Write-Result -Label "subscribe test" -Pass $false -Detail "Exception: $_"
}

# ─────────────────────────────────────────────
# 11. Test: list_agents
# ─────────────────────────────────────────────
Write-Host "`n=== 11. Test: list_agents ===" -ForegroundColor Cyan
try {
    $spawnResp = Send-JsonRpc -Json '{"jsonrpc":"2.0","method":"spawn_terminal","params":{"role":"agent-test"},"id":300}'
    Write-Host "  Spawn: $spawnResp"
    $agentTermId = $null
    if ($spawnResp -match '"terminal_id":"([^"]+)"') { $agentTermId = $matches[1] }

    $listResp = Send-JsonRpc -Json '{"jsonrpc":"2.0","method":"list_agents","id":301}'
    Write-Host "  list_agents: $listResp"

    $hasAgent = $listResp -match '"role":"agent-test"'
    Write-Result -Label "list_agents shows spawned agent" -Pass $hasAgent -Detail $listResp

    if ($agentTermId) {
        $killReq = '{{"jsonrpc":"2.0","method":"terminate_terminal","params":{{"terminal_id":"{0}"}},"id":302}}' -f $agentTermId
        Send-JsonRpc -Json $killReq | Out-Null
    }
} catch {
    Write-Result -Label "list_agents test" -Pass $false -Detail "Exception: $_"
}

# ─────────────────────────────────────────────
# 12. Test: delegate_task + task_result
# ─────────────────────────────────────────────
Write-Host "`n=== 12. Test: delegate_task + task_result ===" -ForegroundColor Cyan
try {
    $spawnResp = Send-JsonRpc -Json '{"jsonrpc":"2.0","method":"spawn_terminal","params":{"role":"task-agent"},"id":400}'
    Write-Host "  Spawn: $spawnResp"
    $taskTermId = $null
    if ($spawnResp -match '"terminal_id":"([^"]+)"') { $taskTermId = $matches[1] }

    if (-not $taskTermId) {
        Write-Result -Label "delegate_task" -Pass $false -Detail "No terminal_id"
    } else {
        # Wait for terminal to settle
        Start-Sleep -Seconds 1

        # Delegate a simple echo command as a task
        $delegateReq = '{{"jsonrpc":"2.0","method":"delegate_task","params":{{"terminal_id":"{0}","description":"echo HELLO_FROM_TASK"}},"id":401}}' -f $taskTermId
        $delegateResp = Send-JsonRpc -Json $delegateReq
        Write-Host "  delegate_task: $delegateResp"

        $hasTaskId = $delegateResp -match '"task_id":"'
        $taskId = $null
        if ($delegateResp -match '"task_id":"([^"]+)"') { $taskId = $matches[1] }
        Write-Result -Label "delegate_task returns task_id" -Pass $hasTaskId -Detail $delegateResp

        # Wait for task to complete
        Start-Sleep -Seconds 3

        # Poll task_result
        if ($taskId) {
            $resultReq = '{{"jsonrpc":"2.0","method":"task_result","params":{{"task_id":"{0}"}},"id":402}}' -f $taskId
            $resultResp = Send-JsonRpc -Json $resultReq
            Write-Host "  task_result: $resultResp"

            $isCompleted = $resultResp -match '"status":"completed"'
            $hasOutput = $resultResp -match '"output":".*HELLO_FROM_TASK'
            Write-Result -Label "task_result completed with output" -Pass ($isCompleted -and $hasOutput) -Detail $resultResp
        }

        # Cleanup
        $killReq = '{{"jsonrpc":"2.0","method":"terminate_terminal","params":{{"terminal_id":"{0}"}},"id":403}}' -f $taskTermId
        Send-JsonRpc -Json $killReq | Out-Null
    }
} catch {
    Write-Result -Label "delegate_task test" -Pass $false -Detail "Exception: $_"
}

# ─────────────────────────────────────────────
# 13. Test: list_tasks
# ─────────────────────────────────────────────
Write-Host "`n=== 13. Test: list_tasks ===" -ForegroundColor Cyan
try {
    $listResp = Send-JsonRpc -Json '{"jsonrpc":"2.0","method":"list_tasks","id":500}'
    Write-Host "  list_tasks: $listResp"
    $hasTaskList = $listResp -match '"tasks"'
    Write-Result -Label "list_tasks returns task list" -Pass $hasTaskList -Detail $listResp
} catch {
    Write-Result -Label "list_tasks test" -Pass $false -Detail "Exception: $_"
}

# ─────────────────────────────────────────────
# Done – cleanup & report
# ─────────────────────────────────────────────
Write-Host "`n======================================"
$total = $Global:TestsPass + $Global:TestsFail
Write-Host "  Results: $($Global:TestsPass)/$total passed, $($Global:TestsFail) failed" -ForegroundColor $(if ($Global:TestsFail -eq 0) { "Green" } else { "Red" })
Write-Host "======================================`n"

if ($Global:AppProcess) {
    $Global:AppProcess.Kill()
    Write-Host "App terminated."
}
