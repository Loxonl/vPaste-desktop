[CmdletBinding()]
param(
    [string]$BinaryPath,
    [string]$TargetDir = (Join-Path $env:TEMP 'vpaste-m0-pr4-target'),
    [string]$ProfileDir,
    [string]$OutputDir,
    [ValidateSet('destroy', 'idle-30s')]
    [string]$ReclaimMode = 'destroy',
    [int]$IdleReclaimSeconds = 30,
    [switch]$LowMemArgs,
    [switch]$SkipWinUi,
    [switch]$SkipBuild,
    [ValidateRange(5, 120)]
    [int]$BaselineSeconds = 30,
    [ValidateRange(5, 120)]
    [int]$ActiveSeconds = 20,
    [ValidateRange(10, 120)]
    [int]$PostCloseWaitSeconds = 60,
    [ValidateRange(10, 100)]
    [int]$CycleRounds = 50
)

<#
.SYNOPSIS
    vPaste 3.0.0 Milestone 0 (PR4) — Windows Release 受限插件 WebView 内存与安全门禁实测脚本。
.DESCRIPTION
    严格遵循 Master RFC v1 D8 与 RFC 专章 C 门禁协议：
    - 使用独立隔离 CARGO_TARGET_DIR 与带标记的临时 Profile 目录，绝不触碰运行中的桌面 vPaste.exe 或真实剪贴板历史；
    - 依次实测 C0 (纯原生空闲) / C1 (无窗逻辑) / C2 (单窗 16 组件) / C2-3W (3 窗并发) /
      C3 (32 MiB/40MP 离线画布) / 关窗 0/5/15/30/60s 残差曲线 / C4 (50 轮开闭回归与 95% CI + Handle/GDI/USER) /
      零外联对抗测试 (本机 TCP 哨兵 0 字节外发断言) / 无障碍与中文 IME 校验；
    - 自动对照 D8 全部预注册红线输出 JSON + Markdown 报告及 Level 1–4 客观缓解建议。
#>

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# 导入 Win32 GetGuiResources 以精确采集 GDI / USER 对象计数（用于 C4 抗泄漏监控）
if (-not ('VpasteGateNative' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class VpasteGateNative {
    public const uint GR_GDIOBJECTS = 0;
    public const uint GR_USEROBJECTS = 1;

    [DllImport("user32.dll", SetLastError = true)]
    public static extern uint GetGuiResources(IntPtr hProcess, uint uiFlags);
}
"@
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$runStamp = Get-Date -Format 'yyyyMMdd-HHmmss'

if (-not $ProfileDir) {
    $ProfileDir = Join-Path $env:TEMP "vpaste-plugin-gate-$ReclaimMode-$runStamp"
}
if (-not $OutputDir) {
    $OutputDir = Join-Path $env:TEMP "vpaste-m0-pr4-report-$ReclaimMode-$runStamp"
}

$profileLeaf = Split-Path -Leaf $ProfileDir
if (-not $profileLeaf.StartsWith('vpaste-plugin-gate-')) {
    throw "ProfileDir 目录名必须以 'vpaste-plugin-gate-' 开头以防误碰生产目录: $ProfileDir"
}

$null = New-Item -ItemType Directory -Path $ProfileDir -Force
$null = New-Item -ItemType Directory -Path $OutputDir -Force
[System.IO.File]::WriteAllText((Join-Path $ProfileDir '.vpaste-plugin-gate-profile'), "vpaste-plugin-gate-v1`n", [System.Text.Encoding]::ASCII)

$controlDir = Join-Path $ProfileDir 'control'
$null = New-Item -ItemType Directory -Path $controlDir -Force

function Resolve-OrBuildBinary {
    if ($BinaryPath) {
        if (-not (Test-Path -LiteralPath $BinaryPath)) {
            throw "指定的 BinaryPath 不存在: $BinaryPath"
        }
        return (Resolve-Path -LiteralPath $BinaryPath).Path
    }
    $exePath = Join-Path $TargetDir 'release\vPaste.exe'
    if (-not $SkipBuild) {
        Write-Host "[Build] 使用隔离 CARGO_TARGET_DIR=$TargetDir 编译 Windows Release (--features winui)..."
        Push-Location $repoRoot
        try {
            if (-not (Test-Path -LiteralPath (Join-Path $repoRoot 'dist\index.html'))) {
                Write-Host "[Build] 未检测到 dist/，先执行 npm run build 生成前端静态资源..."
                & npm.cmd run build
                if ($LASTEXITCODE -ne 0) { throw "npm run build 失败 (exit=$LASTEXITCODE)" }
            }
            $prevTarget = $env:CARGO_TARGET_DIR
            $prevWrapper = $env:RUSTC_WRAPPER
            try {
                $env:CARGO_TARGET_DIR = $TargetDir
                $env:RUSTC_WRAPPER = ''
                & cargo build --release --locked --features winui --bin vPaste --manifest-path (Join-Path $repoRoot 'src-tauri\Cargo.toml')
                if ($LASTEXITCODE -ne 0) { throw "cargo build --release --features winui 失败 (exit=$LASTEXITCODE)" }
            } finally {
                if ($null -eq $prevTarget) {
                    Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
                } else {
                    $env:CARGO_TARGET_DIR = $prevTarget
                }
                if ($null -eq $prevWrapper) {
                    Remove-Item Env:RUSTC_WRAPPER -ErrorAction SilentlyContinue
                } else {
                    $env:RUSTC_WRAPPER = $prevWrapper
                }
            }
        } finally {
            Pop-Location
        }
    }
    if (-not (Test-Path -LiteralPath $exePath)) {
        throw "未找到编译产物: $exePath"
    }
    return (Resolve-Path -LiteralPath $exePath).Path
}

function Classify-WebViewRole {
    param([string]$ProcessName, [string]$CommandLine)
    $lowerName = $ProcessName.ToLowerInvariant()
    if ($lowerName -eq 'vpaste') { return 'host' }
    if ($lowerName -notlike '*msedgewebview2*') { return "other:$lowerName" }
    if (-not $CommandLine) { return 'webview2:browser' }
    if ($CommandLine -match '--type=renderer') { return 'webview2:renderer' }
    if ($CommandLine -match '--type=gpu-process') { return 'webview2:gpu-process' }
    if ($CommandLine -match '--type=crashpad-handler') { return 'webview2:crashpad' }
    if ($CommandLine -match '--type=utility') {
        if ($CommandLine -match 'NetworkService') { return 'webview2:utility-network' }
        if ($CommandLine -match 'StorageService') { return 'webview2:utility-storage' }
        return 'webview2:utility'
    }
    return 'webview2:browser'
}

function Get-ProcessTreeSnapshot {
    param(
        [int]$RootPid,
        [DateTime]$RootCreationDate,
        [string]$PluginWebViewDataDir
    )
    $all = @(Get-CimInstance Win32_Process)
    $root = $all | Where-Object { $_.ProcessId -eq $RootPid } | Select-Object -First 1
    if (-not $root -or $root.CreationDate -ne $RootCreationDate) {
        throw "受测进程 (PID=$RootPid) 已意外退出。"
    }
    $ids = [System.Collections.Generic.HashSet[int]]::new()
    [void]$ids.Add($RootPid)

    # 1. 按父子进程树归集
    do {
        $added = $false
        foreach ($p in $all) {
            if ($ids.Contains([int]$p.ParentProcessId)) {
                if ($ids.Add([int]$p.ProcessId)) { $added = $true }
            }
        }
    } while ($added)

    # 2. 补充归集命中本会话独立 UserDataFolder 的孤立 msedgewebview2 进程（防止父子重挂漏算）
    $escapedUdf = [Regex]::Escape($PluginWebViewDataDir)
    foreach ($p in $all) {
        if ($p.Name -ieq 'msedgewebview2.exe' -and $p.CommandLine -and ($p.CommandLine -match $escapedUdf)) {
            [void]$ids.Add([int]$p.ProcessId)
        }
    }

    $procMap = @{}
    foreach ($p in $all) { $procMap[[int]$p.ProcessId] = $p }

    $rows = [System.Collections.Generic.List[object]]::new()
    $roleTotals = @{}
    $hostCommit = 0L
    $webviewCommit = 0L
    $webviewCount = 0
    $totalHandles = 0L
    $totalGdi = 0L
    $totalUser = 0L

    foreach ($pidKey in $ids) {
        try {
            $proc = Get-Process -Id $pidKey -ErrorAction Stop
            $cmdLine = if ($procMap.ContainsKey($pidKey)) { [string]$procMap[$pidKey].CommandLine } else { '' }
            $role = Classify-WebViewRole -ProcessName $proc.ProcessName -CommandLine $cmdLine
            $gdi = 0
            $userObj = 0
            try {
                if ($proc.Handle -ne [IntPtr]::Zero) {
                    $gdi = [int][VpasteGateNative]::GetGuiResources($proc.Handle, [VpasteGateNative]::GR_GDIOBJECTS)
                    $userObj = [int][VpasteGateNative]::GetGuiResources($proc.Handle, [VpasteGateNative]::GR_USEROBJECTS)
                }
            } catch {}

            $commit = [int64]$proc.PrivateMemorySize64
            $ws = [int64]$proc.WorkingSet64
            $handles = [int64]$proc.HandleCount
            $proc.Dispose()

            if ($pidKey -eq $RootPid) {
                $hostCommit += $commit
            } elseif ($role.StartsWith('webview2:')) {
                $webviewCommit += $commit
                $webviewCount++
            }
            if (-not $roleTotals.ContainsKey($role)) { $roleTotals[$role] = 0L }
            $roleTotals[$role] += $commit

            $totalHandles += $handles
            $totalGdi += $gdi
            $totalUser += $userObj

            $rows.Add([pscustomobject]@{
                pid = $pidKey
                name = if ($procMap.ContainsKey($pidKey)) { $procMap[$pidKey].Name } else { '' }
                role = $role
                privateCommitBytes = $commit
                workingSetBytes = $ws
                handles = $handles
                gdiObjects = $gdi
                userObjects = $userObj
            })
        } catch {
            if ($pidKey -eq $RootPid) {
                throw "无法读取主进程 $RootPid 内存计数器: $($_.Exception.Message)"
            }
            # 子进程正在瞬时退出（churn），整帧丢弃以避免残缺统计
            return $null
        }
    }

    $totalCommit = ($rows | Measure-Object privateCommitBytes -Sum).Sum
    $totalWs = ($rows | Measure-Object workingSetBytes -Sum).Sum
    return [pscustomobject]@{
        timestampUtc = [DateTime]::UtcNow.ToString('o')
        totalPrivateCommitBytes = [int64]$totalCommit
        hostPrivateCommitBytes = [int64]$hostCommit
        webviewPrivateCommitBytes = [int64]$webviewCommit
        totalWorkingSetBytes = [int64]$totalWs
        webviewProcessCount = $webviewCount
        processCount = $rows.Count
        handles = [int64]$totalHandles
        gdiObjects = [int64]$totalGdi
        userObjects = [int64]$totalUser
        byRoleBytes = $roleTotals
        processes = $rows
    }
}

function Sample-ProcessTreeWindow {
    param(
        [int]$RootPid,
        [DateTime]$RootCreationDate,
        [string]$PluginWebViewDataDir,
        [int]$DurationSeconds,
        [int]$IntervalMs = 1000
    )
    $samples = [System.Collections.Generic.List[object]]::new()
    $skipped = 0
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt $DurationSeconds) {
        $snap = Get-ProcessTreeSnapshot -RootPid $RootPid -RootCreationDate $RootCreationDate -PluginWebViewDataDir $PluginWebViewDataDir
        if ($null -eq $snap) {
            $skipped++
        } else {
            $samples.Add($snap)
        }
        $rem = [int](($DurationSeconds * 1000) - $sw.Elapsed.TotalMilliseconds)
        if ($rem -gt 0) {
            Start-Sleep -Milliseconds ([math]::Min($IntervalMs, $rem))
        }
    }
    return [pscustomobject]@{
        samples = $samples
        skippedChurn = $skipped
    }
}

function Get-Percentile {
    param([double[]]$Values, [double]$Percentile)
    if (-not $Values -or $Values.Count -eq 0) { return 0.0 }
    $sorted = @($Values | Sort-Object)
    if ($Percentile -le 0) { return [double]$sorted[0] }
    if ($Percentile -ge 100) { return [double]$sorted[$sorted.Count - 1] }
    $idx = [math]::Ceiling(($sorted.Count * $Percentile) / 100.0) - 1
    $idx = [math]::Max(0, [math]::Min($sorted.Count - 1, [int]$idx))
    return [double]$sorted[$idx]
}

function Get-Median {
    param([double[]]$Values)
    if (-not $Values -or $Values.Count -eq 0) { return 0.0 }
    $sorted = @($Values | Sort-Object)
    $mid = [math]::Floor(($sorted.Count - 1) / 2)
    return [double]$sorted[$mid]
}

function To-MiB {
    param([double]$Bytes)
    return [math]::Round($Bytes / 1048576.0, 3)
}

function Compute-OlsSlopeCi95 {
    param([double[]]$YValues)
    # 针对末 10 轮 (n=10, df=8, t_{0.975,8}=2.306004) 计算 OLS 斜率与 95% 置信区间
    $n = $YValues.Count
    if ($n -lt 3) {
        return [pscustomobject]@{ n = $n; slope = 0.0; se = 0.0; ci95Low = 0.0; ci95High = 0.0 }
    }
    $meanX = ($n - 1) / 2.0
    $meanY = ($YValues | Measure-Object -Average).Average
    $sxx = 0.0
    $sxy = 0.0
    for ($i = 0; $i -lt $n; $i++) {
        $dx = $i - $meanX
        $dy = $YValues[$i] - $meanY
        $sxx += $dx * $dx
        $sxy += $dx * $dy
    }
    $slope = if ($sxx -gt 0) { $sxy / $sxx } else { 0.0 }
    $intercept = $meanY - $slope * $meanX
    $sse = 0.0
    for ($i = 0; $i -lt $n; $i++) {
        $pred = $intercept + $slope * $i
        $err = $YValues[$i] - $pred
        $sse += $err * $err
    }
    $df = $n - 2
    $se = if ($df -gt 0 -and $sxx -gt 0) { [math]::Sqrt(($sse / $df) / $sxx) } else { 0.0 }
    # t 分布临界值表 (双侧 alpha=0.05)
    $tTable = @{
        1 = 12.706205; 2 = 4.302653; 3 = 3.182446; 4 = 2.776445; 5 = 2.570582
        6 = 2.446912; 7 = 2.364624; 8 = 2.306004; 9 = 2.262157; 10 = 2.228139
    }
    $tCrit = if ($tTable.ContainsKey($df)) { $tTable[$df] } else { 1.96 }
    return [pscustomobject]@{
        n = $n
        df = $df
        tCritical = $tCrit
        slope = [math]::Round($slope, 5)
        se = [math]::Round($se, 5)
        ci95Low = [math]::Round($slope - $tCrit * $se, 5)
        ci95High = [math]::Round($slope + $tCrit * $se, 5)
    }
}

$script:CommandSeq = 0
function Send-HarnessCommand {
    param(
        [hashtable]$Payload,
        [int]$TimeoutSeconds = 30
    )
    $script:CommandSeq++
    $seq = $script:CommandSeq
    $Payload['seq'] = $seq
    $json = $Payload | ConvertTo-Json -Depth 6
    $tmpPath = Join-Path $controlDir "command-$seq.tmp"
    $cmdPath = Join-Path $controlDir 'command.json'
    $ackPath = Join-Path $controlDir "ack-$seq.json"
    [System.IO.File]::WriteAllText($tmpPath, $json, [System.Text.UTF8Encoding]::new($false))
    Move-Item -LiteralPath $tmpPath -Destination $cmdPath -Force

    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        if (Test-Path -LiteralPath $ackPath) {
            Start-Sleep -Milliseconds 30
            $ackText = Get-Content -LiteralPath $ackPath -Raw -Encoding UTF8
            $ack = $ackText | ConvertFrom-Json
            if (-not $ack.ok) {
                throw "探针指令 seq=$seq action=$($Payload['action']) 失败: $($ack.error)"
            }
            return $ack
        }
        Start-Sleep -Milliseconds 50
    }
    throw "等待探针指令回执超时 (${TimeoutSeconds}s): seq=$seq action=$($Payload['action'])"
}

$exePath = Resolve-OrBuildBinary
$binarySha256 = (Get-FileHash -LiteralPath $exePath -Algorithm SHA256).Hash
$gitSha = (& git -C $repoRoot rev-parse HEAD).Trim()
$osInfo = Get-CimInstance Win32_OperatingSystem
$wv2Udf = Join-Path $ProfileDir 'plugin-webview2'

Write-Host "================================================================="
Write-Host "vPaste 3.0.0 M0-PR4 Windows 受限 WebView 门禁实测"
Write-Host "Binary      : $exePath"
Write-Host "SHA256      : $binarySha256"
Write-Host "Git SHA     : $gitSha"
Write-Host "ProfileDir  : $ProfileDir"
Write-Host "OutputDir   : $OutputDir"
Write-Host "ReclaimMode : $ReclaimMode (idle=${IdleReclaimSeconds}s, lowMemArgs=$($LowMemArgs.IsPresent))"
Write-Host "================================================================="

# 启动隔离探针进程（完全不触碰任何桌面运行中的 vPaste.exe）
$psi = [System.Diagnostics.ProcessStartInfo]::new()
$psi.FileName = $exePath
$psi.WorkingDirectory = Split-Path -Parent $exePath
$psi.UseShellExecute = $false
$psi.EnvironmentVariables['VPASTE_PLUGIN_GATE_HARNESS'] = '1'
$psi.EnvironmentVariables['VPASTE_PLUGIN_GATE_PROFILE_DIR'] = $ProfileDir
$psi.EnvironmentVariables['VPASTE_PLUGIN_GATE_RECLAIM_MODE'] = $ReclaimMode
$psi.EnvironmentVariables['VPASTE_PLUGIN_GATE_IDLE_RECLAIM_SECS'] = [string]$IdleReclaimSeconds
if ($LowMemArgs) { $psi.EnvironmentVariables['VPASTE_PLUGIN_GATE_LOW_MEM_ARGS'] = '1' }
if ($SkipWinUi) { $psi.EnvironmentVariables['VPASTE_PLUGIN_GATE_SKIP_WINUI'] = '1' }

$childProc = [System.Diagnostics.Process]::Start($psi)
if (-not $childProc) {
    throw "启动隔离探针进程失败: $exePath"
}

$rootPid = $childProc.Id
$rootCim = $null
$readyPath = Join-Path $controlDir 'ready.json'

try {
    $readyDeadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $readyDeadline) {
        if ($childProc.HasExited) {
            throw "探针进程提前退出 (ExitCode=$($childProc.ExitCode))"
        }
        if (Test-Path -LiteralPath $readyPath) { break }
        Start-Sleep -Milliseconds 100
    }
    if (-not (Test-Path -LiteralPath $readyPath)) {
        throw "等待探针进程 ready.json 超时 (30s)"
    }
    $readyInfo = Get-Content -LiteralPath $readyPath -Raw -Encoding UTF8 | ConvertFrom-Json
    $rootCim = Get-CimInstance Win32_Process -Filter "ProcessId=$rootPid"
    $rootCreation = $rootCim.CreationDate
    Write-Host "[Ready] PID=$rootPid WinUIInitialized=$($readyInfo.winuiInitialized) ReclaimMode=$($readyInfo.reclaimMode)"

    # ---------------- C0: 纯原生空闲基线 (30s, 1Hz 取中位数) ----------------
    Write-Host "[C0] 采样纯原生空闲基线 (${BaselineSeconds}s @ 1Hz)..."
    $null = Send-HarnessCommand -Payload @{ action = 'ping' }
    $c0Sample = Sample-ProcessTreeWindow -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf -DurationSeconds $BaselineSeconds
    $c0Commits = @($c0Sample.samples | ForEach-Object { [double]$_.totalPrivateCommitBytes })
    $c0HostCommits = @($c0Sample.samples | ForEach-Object { [double]$_.hostPrivateCommitBytes })
    $c0MaxWv = ($c0Sample.samples | Measure-Object webviewProcessCount -Maximum).Maximum
    $baseCommitBytes = Get-Median -Values $c0Commits
    $baseHostBytes = Get-Median -Values $c0HostCommits
    Write-Host ("[C0] Base PrivateCommit Median = {0:N3} MiB (MaxWebViewProcs={1})" -f (To-MiB $baseCommitBytes), $c0MaxWv)

    # ---------------- C1: 无窗逻辑执行 (20 轮 x 64 KiB, 0 WebView) ----------------
    Write-Host "[C1] 执行无窗文本逻辑基准 (20 轮 x 64 KiB)..."
    $c1Ack = Send-HarnessCommand -Payload @{ action = 'run_c1_headless'; rounds = 20; payloadBytes = 65536 }
    $c1Snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
    $c1MaxWv = if ($c1Snap) { $c1Snap.webviewProcessCount } else { 0 }
    Write-Host ("[C1] Done totalMs=$($c1Ack.data.totalMs) p95Us=$($c1Ack.data.p95Us) WebViewProcs=$c1MaxWv")

    # ---------------- C2: 单窗声明式 16 组件 + 零外联对抗 + A11y/IME + 冷/热启计时 ----------------
    Write-Host "[C2] 打开单窗声明式 16 组件并采样活跃内存 (${ActiveSeconds}s)..."
    $c2ColdAck = Send-HarnessCommand -Payload @{ action = 'open_declarative'; slot = 0; cardCount = 50; textBytes = 20480 }
    $null = Send-HarnessCommand -Payload @{ action = 'interact_declarative'; slot = 0; steps = 12 }
    $c2Active = Sample-ProcessTreeWindow -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf -DurationSeconds $ActiveSeconds
    $c2Deltas = @($c2Active.samples | ForEach-Object { [double]($_.totalPrivateCommitBytes - $baseCommitBytes) })
    $c2DeltaP95Bytes = Get-Percentile -Values $c2Deltas -Percentile 95
    $c2DeltaMedianBytes = Get-Median -Values $c2Deltas
    $c2LastRoleBreakdown = ($c2Active.samples | Select-Object -Last 1).byRoleBytes
    Write-Host ("[C2] ColdReadyMs=$($c2ColdAck.data.createToReadyMs) Components=$($c2ColdAck.data.page.componentCount) ActiveDeltaP95={0:N3} MiB" -f (To-MiB $c2DeltaP95Bytes))

    # 零外联对抗测试：在 127.0.0.1:0 启动真实 TCP 哨兵监听并验证收到 0 连接 / 0 字节
    Write-Host "[Security] 执行零外联对抗测试 (含本机 TCP 哨兵 0 字节断言)..."
    $canaryListener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $canaryListener.Start()
    $canaryPort = ([System.Net.IPEndPoint]$canaryListener.LocalEndpoint).Port
    $canaryUrl = "http://127.0.0.1:$canaryPort/vpaste-gate-canary"
    $canaryWs = "ws://127.0.0.1:$canaryPort/vpaste-gate-ws"
    $canaryConnections = 0
    $canaryBytes = 0
    try {
        $secAck = Send-HarnessCommand -Payload @{
            action = 'run_security_adversarial'
            slot = 0
            canaryHttpUrl = $canaryUrl
            canaryWsUrl = $canaryWs
        } -TimeoutSeconds 30
        Start-Sleep -Milliseconds 400
        while ($canaryListener.Pending()) {
            $client = $canaryListener.AcceptTcpClient()
            $canaryConnections++
            try {
                $stream = $client.GetStream()
                $stream.ReadTimeout = 200
                $buf = New-Object byte[] 4096
                if ($stream.DataAvailable) {
                    $canaryBytes += $stream.Read($buf, 0, $buf.Length)
                }
            } catch {} finally { $client.Close() }
        }
    } finally {
        $canaryListener.Stop()
    }
    Write-Host ("[Security] CanaryConnections=$canaryConnections CanaryBytes=$canaryBytes BlockedRes=$($secAck.data.hostCountersDelta.blockedWebResources) BlockedNav=$($secAck.data.hostCountersDelta.blockedNavigations) BlockedNewWin=$($secAck.data.hostCountersDelta.blockedNewWindows) RejectedBridge=$($secAck.data.hostCountersDelta.rejectedBridgeMessages)")

    # 无障碍焦点环与中文 IME 组合态防误提交校验
    Write-Host "[A11y/IME] 执行键盘焦点环、Escape 与中文 IME 组合态校验..."
    $a11yAck = Send-HarnessCommand -Payload @{ action = 'run_a11y_ime_check'; slot = 0 }
    Write-Host ("[A11y/IME] FocusLoop=$($a11yAck.data.focusLoopComplete) ($($a11yAck.data.focusVisitedCount)/$($a11yAck.data.focusableCount)) ImeBlocked=$($a11yAck.data.imePrematureSubmitBlocked) ImeCommitted=$($a11yAck.data.imeCommittedSubmits) Esc=$($a11yAck.data.escCaptured)")

    # ---------------- C2-3W: 3 窗声明式并发总增量与边际增量 ----------------
    Write-Host "[C2-3W] 打开第 2、第 3 声明式窗实测 3 窗并发总增量与边际增量..."
    $c2W2Ack = Send-HarnessCommand -Payload @{ action = 'open_declarative'; slot = 1; cardCount = 50; textBytes = 20480 }
    $null = Send-HarnessCommand -Payload @{ action = 'interact_declarative'; slot = 1; steps = 6 }
    Start-Sleep -Seconds 3
    $snap2W = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
    $delta2WBytes = if ($snap2W) { [double]($snap2W.totalPrivateCommitBytes - $baseCommitBytes) } else { 0.0 }

    $c2W3Ack = Send-HarnessCommand -Payload @{ action = 'open_declarative'; slot = 2; cardCount = 50; textBytes = 20480 }
    $null = Send-HarnessCommand -Payload @{ action = 'interact_declarative'; slot = 2; steps = 6 }
    $c23wActive = Sample-ProcessTreeWindow -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf -DurationSeconds 12
    $c23wDeltas = @($c23wActive.samples | ForEach-Object { [double]($_.totalPrivateCommitBytes - $baseCommitBytes) })
    $c23wDeltaP95Bytes = Get-Percentile -Values $c23wDeltas -Percentile 95
    $marginalW2Bytes = $delta2WBytes - $c2DeltaP95Bytes
    $marginalW3Bytes = $c23wDeltaP95Bytes - $delta2WBytes
    $marginalAvgBytes = ($c23wDeltaP95Bytes - $c2DeltaP95Bytes) / 2.0
    Write-Host ("[C2-3W] 3W TotalDeltaP95={0:N3} MiB (W2 marginal={1:N3} MiB, W3 marginal={2:N3} MiB, avg marginal={3:N3} MiB/窗)" -f (To-MiB $c23wDeltaP95Bytes), (To-MiB $marginalW2Bytes), (To-MiB $marginalW3Bytes), (To-MiB $marginalAvgBytes))

    # 关闭全部 3 窗并采样 0 / 5 / 15 / 30 / 60s 残差曲线
    Write-Host "[C2-Close] 关闭全部声明式窗并采样 0/5/15/30/60s 残差曲线..."
    $c2CloseAck = Send-HarnessCommand -Payload @{ action = 'close_window'; all = $true }
    $c2ResidualCurve = [ordered]@{}
    $checkpoints = @(0, 5, 15, 30, $PostCloseWaitSeconds) | Select-Object -Unique | Sort-Object
    $closeWatch = [System.Diagnostics.Stopwatch]::StartNew()
    foreach ($cp in $checkpoints) {
        $waitMs = [int]($cp * 1000 - $closeWatch.Elapsed.TotalMilliseconds)
        if ($waitMs -gt 0) { Start-Sleep -Milliseconds $waitMs }
        $snap = $null
        for ($retry = 0; $retry -lt 5 -and $null -eq $snap; $retry++) {
            $snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
            if ($null -eq $snap) { Start-Sleep -Milliseconds 150 }
        }
        $deltaBytes = if ($snap) { [double]($snap.totalPrivateCommitBytes - $baseCommitBytes) } else { [double]::NaN }
        $c2ResidualCurve["t${cp}s"] = [pscustomobject]@{
            seconds = $cp
            deltaMiB = if ([double]::IsNaN($deltaBytes)) { $null } else { To-MiB $deltaBytes }
            totalCommitMiB = if ($snap) { To-MiB $snap.totalPrivateCommitBytes } else { $null }
            hostCommitMiB = if ($snap) { To-MiB $snap.hostPrivateCommitBytes } else { $null }
            webviewCommitMiB = if ($snap) { To-MiB $snap.webviewPrivateCommitBytes } else { $null }
            webviewProcessCount = if ($snap) { $snap.webviewProcessCount } else { $null }
            byRoleBytes = if ($snap) { $snap.byRoleBytes } else { $null }
        }
        Write-Host ("  [C2 Residual t={0}s] delta={1} MiB, webviewProcs={2}" -f $cp, $c2ResidualCurve["t${cp}s"].deltaMiB, $c2ResidualCurve["t${cp}s"].webviewProcessCount)
    }

    # ---------------- C3: 32 MiB/40MP 离线画布预览 + 导出 + 5s 宿主回落 + 60s 残差 ----------------
    Write-Host "[C3] 打开 32 MiB/40MP 离线画布 (2048px 预览 + 4 瓦片 + 20 涂鸦 + 5 马赛克)..."
    $c3OpenAck = Send-HarnessCommand -Payload @{ action = 'open_canvas_c3'; width = 8000; height = 5000; previewMaxEdge = 2048 } -TimeoutSeconds 35
    $c3Active = Sample-ProcessTreeWindow -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf -DurationSeconds 12
    $c3WvDeltas = @($c3Active.samples | ForEach-Object { [double]$_.webviewPrivateCommitBytes })
    $c3TotalDeltas = @($c3Active.samples | ForEach-Object { [double]($_.totalPrivateCommitBytes - $baseCommitBytes) })
    $c3WvP95Bytes = Get-Percentile -Values $c3WvDeltas -Percentile 95
    $c3TotalP95Bytes = Get-Percentile -Values $c3TotalDeltas -Percentile 95
    Write-Host ("[C3] CanvasReadyMs=$($c3OpenAck.data.createToReadyMs) Tiles=$($c3OpenAck.data.page.tilesLoaded)/4 WebViewP95={0:N3} MiB TotalDeltaP95={1:N3} MiB" -f (To-MiB $c3WvP95Bytes), (To-MiB $c3TotalP95Bytes))

    Write-Host "[C3] 执行全分辨率合成导出并监测导出后 5s 宿主内存回落..."
    $c3ExportAck = Send-HarnessCommand -Payload @{ action = 'export_canvas_c3'; width = 8000; height = 5000 } -TimeoutSeconds 40
    Start-Sleep -Seconds 5
    $c3PostExportSnap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
    $c3HostPostExportDeltaBytes = if ($c3PostExportSnap) { [double]($c3PostExportSnap.hostPrivateCommitBytes - $baseHostBytes) } else { 0.0 }
    Write-Host ("[C3] Exported=$($c3ExportAck.data.exportedWidth)x$($c3ExportAck.data.exportedHeight) ({0} B, {1} ms) HostDeltaAfter5s={2:N3} MiB" -f $c3ExportAck.data.encodedBytes, $c3ExportAck.data.elapsedMs, (To-MiB $c3HostPostExportDeltaBytes))

    Write-Host "[C3-Close] 关闭画布窗并采样 0/5/15/30/60s 残差曲线..."
    $c3CloseAck = Send-HarnessCommand -Payload @{ action = 'close_window' }
    $c3ResidualCurve = [ordered]@{}
    $c3Watch = [System.Diagnostics.Stopwatch]::StartNew()
    foreach ($cp in $checkpoints) {
        $waitMs = [int]($cp * 1000 - $c3Watch.Elapsed.TotalMilliseconds)
        if ($waitMs -gt 0) { Start-Sleep -Milliseconds $waitMs }
        $snap = $null
        for ($retry = 0; $retry -lt 5 -and $null -eq $snap; $retry++) {
            $snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
            if ($null -eq $snap) { Start-Sleep -Milliseconds 150 }
        }
        $deltaBytes = if ($snap) { [double]($snap.totalPrivateCommitBytes - $baseCommitBytes) } else { [double]::NaN }
        $c3ResidualCurve["t${cp}s"] = [pscustomobject]@{
            seconds = $cp
            deltaMiB = if ([double]::IsNaN($deltaBytes)) { $null } else { To-MiB $deltaBytes }
            totalCommitMiB = if ($snap) { To-MiB $snap.totalPrivateCommitBytes } else { $null }
            hostCommitMiB = if ($snap) { To-MiB $snap.hostPrivateCommitBytes } else { $null }
            webviewCommitMiB = if ($snap) { To-MiB $snap.webviewPrivateCommitBytes } else { $null }
            webviewProcessCount = if ($snap) { $snap.webviewProcessCount } else { $null }
        }
        Write-Host ("  [C3 Residual t={0}s] delta={1} MiB, webviewProcs={2}" -f $cp, $c3ResidualCurve["t${cp}s"].deltaMiB, $c3ResidualCurve["t${cp}s"].webviewProcessCount)
    }

    # ---------------- C4: 连续 50 轮开闭循环 + 末 10 轮线性拟合与 95% CI ----------------
    Write-Host "[C4] 执行连续 ${CycleRounds} 轮开闭循环（记录热启耗时、每轮末 Commit/Handles/GDI/USER）..."
    $c4Rounds = [System.Collections.Generic.List[object]]::new()
    $warmReadyList = [System.Collections.Generic.List[double]]::new()
    for ($r = 1; $r -le $CycleRounds; $r++) {
        $openAck = Send-HarnessCommand -Payload @{ action = 'open_declarative'; slot = 0; cardCount = 50; textBytes = 20480 }
        $null = Send-HarnessCommand -Payload @{ action = 'interact_declarative'; slot = 0; steps = 4 }
        $null = Send-HarnessCommand -Payload @{ action = 'close_window'; slot = 0 }
        # 给予短稳定间隔，让正常窗口关闭事件完成
        Start-Sleep -Milliseconds 600
        $snap = $null
        for ($retry = 0; $retry -lt 5 -and $null -eq $snap; $retry++) {
            $snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
            if ($null -eq $snap) { Start-Sleep -Milliseconds 150 }
        }
        $readyMs = [double]$openAck.data.createToReadyMs
        if ($r -ge 2) { $warmReadyList.Add($readyMs) }
        $commitMiB = if ($snap) { To-MiB $snap.totalPrivateCommitBytes } else { 0.0 }
        $deltaMiB = if ($snap) { To-MiB ($snap.totalPrivateCommitBytes - $baseCommitBytes) } else { 0.0 }
        $c4Rounds.Add([pscustomobject]@{
            round = $r
            reused = [bool]$openAck.data.reused
            createToReadyMs = $readyMs
            totalCommitMiB = $commitMiB
            deltaMiB = $deltaMiB
            webviewProcessCount = if ($snap) { $snap.webviewProcessCount } else { 0 }
            handles = if ($snap) { $snap.handles } else { 0 }
            gdiObjects = if ($snap) { $snap.gdiObjects } else { 0 }
            userObjects = if ($snap) { $snap.userObjects } else { 0 }
        })
        if ($r % 10 -eq 0 -or $r -eq 1) {
            Write-Host ("  [C4 Round {0}/{1}] readyMs={2} delta={3:N3} MiB handles={4} gdi={5} user={6} wvProcs={7}" -f $r, $CycleRounds, $readyMs, $deltaMiB, $c4Rounds[$r-1].handles, $c4Rounds[$r-1].gdiObjects, $c4Rounds[$r-1].userObjects, $c4Rounds[$r-1].webviewProcessCount)
        }
    }

    # C4 末 10 轮回归统计与资源单调性检查
    $tailCount = [math]::Min(10, $c4Rounds.Count)
    $tailRounds = @($c4Rounds | Select-Object -Last $tailCount)
    $tailDeltas = @($tailRounds | ForEach-Object { [double]$_.deltaMiB })
    $c4Regression = Compute-OlsSlopeCi95 -YValues $tailDeltas

    $tailHandles = @($tailRounds | ForEach-Object { [double]$_.handles })
    $tailGdi = @($tailRounds | ForEach-Object { [double]$_.gdiObjects })
    $tailUser = @($tailRounds | ForEach-Object { [double]$_.userObjects })
    $handlesSlope = (Compute-OlsSlopeCi95 -YValues $tailHandles).slope
    $gdiSlope = (Compute-OlsSlopeCi95 -YValues $tailGdi).slope
    $userSlope = (Compute-OlsSlopeCi95 -YValues $tailUser).slope

    $warmReadyP50 = Get-Median -Values $warmReadyList.ToArray()
    $warmReadyP95 = Get-Percentile -Values $warmReadyList.ToArray() -Percentile 95

    $finalStateAck = Send-HarnessCommand -Payload @{ action = 'get_state' }
    $null = Send-HarnessCommand -Payload @{ action = 'shutdown' }
    $null = $childProc.WaitForExit(10000)
} finally {
    if ($childProc -and -not $childProc.HasExited) {
        try { $childProc.Kill() } catch {}
    }
}

# 复制结构化遥测 JSONL 到报告目录
$telemetrySrc = Join-Path $ProfileDir 'telemetry.jsonl'
$telemetryDst = Join-Path $OutputDir 'telemetry.jsonl'
if (Test-Path -LiteralPath $telemetrySrc) {
    Copy-Item -LiteralPath $telemetrySrc -Destination $telemetryDst -Force
}

# ---------------- 对照 Master RFC v1 D8 全部预注册红线判定 ----------------
$c2Residual60MiB = $c2ResidualCurve["t${PostCloseWaitSeconds}s"].deltaMiB
$c3Residual60MiB = $c3ResidualCurve["t${PostCloseWaitSeconds}s"].deltaMiB

$secPage = $secAck.data.page
$zeroOutboundPass = (
    $canaryConnections -eq 0 -and
    $canaryBytes -eq 0 -and
    $secPage.fetchBlocked -eq $true -and
    $secPage.xhrBlocked -eq $true -and
    $secPage.wsBlocked -eq $true -and
    $secPage.imgBlocked -eq $true -and
    $secPage.windowOpenBlocked -eq $true -and
    $secPage.tauriInvokeBlocked -eq $true -and
    $secAck.data.hostCountersDelta.blockedTauriInvokes -ge 1 -and
    $secAck.data.hostCountersDelta.rejectedBridgeMessages -ge 1
)

$a11yPass = (
    $a11yAck.data.focusLoopComplete -eq $true -and
    $a11yAck.data.imePrematureSubmitBlocked -ge 1 -and
    $a11yAck.data.imeCommittedSubmits -ge 1 -and
    $a11yAck.data.escCaptured -ge 1
)

$gates = [ordered]@{
    c0_zero_webview = [pscustomobject]@{
        threshold = '0 WebView processes'
        observed = "$c0MaxWv"
        pass = ($c0MaxWv -eq 0)
    }
    c1_headless_zero_webview = [pscustomobject]@{
        threshold = '0 WebView processes'
        observed = "$c1MaxWv"
        pass = ($c1MaxWv -eq 0)
    }
    c2_single_window_active_delta_p95 = [pscustomobject]@{
        threshold = '<= 40 MiB'
        observed = "$(To-MiB $c2DeltaP95Bytes) MiB"
        pass = ((To-MiB $c2DeltaP95Bytes) -le 40.0)
    }
    c2_warm_ready_p95 = [pscustomobject]@{
        threshold = '<= 150 ms'
        observed = "$warmReadyP95 ms (P50=$warmReadyP50 ms, Cold=$($c2ColdAck.data.createToReadyMs) ms)"
        pass = ($warmReadyP95 -le 150.0)
    }
    c2_3w_total_delta_p95 = [pscustomobject]@{
        threshold = '<= 90 MiB'
        observed = "$(To-MiB $c23wDeltaP95Bytes) MiB"
        pass = ((To-MiB $c23wDeltaP95Bytes) -le 90.0)
    }
    c2_3w_marginal_per_window = [pscustomobject]@{
        threshold = '<= 25 MiB/窗'
        observed = "$(To-MiB $marginalAvgBytes) MiB/窗 (W2=$(To-MiB $marginalW2Bytes), W3=$(To-MiB $marginalW3Bytes))"
        pass = ((To-MiB $marginalAvgBytes) -le 25.0)
    }
    c3_canvas_webview_p95 = [pscustomobject]@{
        threshold = '<= 80 MiB'
        observed = "$(To-MiB $c3WvP95Bytes) MiB (TotalDeltaP95=$(To-MiB $c3TotalP95Bytes) MiB)"
        pass = ((To-MiB $c3WvP95Bytes) -le 80.0)
    }
    c3_host_reclaim_after_export_5s = [pscustomobject]@{
        threshold = '<= +5 MiB'
        observed = "$(To-MiB $c3HostPostExportDeltaBytes) MiB"
        pass = ((To-MiB $c3HostPostExportDeltaBytes) -le 5.0)
    }
    c2_post_close_60s_residual = [pscustomobject]@{
        threshold = '<= 10 MiB'
        observed = "$c2Residual60MiB MiB"
        pass = ($null -ne $c2Residual60MiB -and [double]$c2Residual60MiB -le 10.0)
    }
    c3_post_close_60s_residual = [pscustomobject]@{
        threshold = '<= 10 MiB'
        observed = "$c3Residual60MiB MiB"
        pass = ($null -ne $c3Residual60MiB -and [double]$c3Residual60MiB -le 10.0)
    }
    c4_50round_slope_and_ci95 = [pscustomobject]@{
        threshold = 'slope <= +0.1 MiB/轮 AND 95% CI low <= 0'
        observed = "slope=$($c4Regression.slope) MiB/轮, CI95=[$($c4Regression.ci95Low), $($c4Regression.ci95High)]"
        pass = ($c4Regression.slope -le 0.1 -and $c4Regression.ci95Low -le 0.0)
    }
    c4_handle_gdi_user_non_monotonic = [pscustomobject]@{
        threshold = 'tail slope <= +2 handles/round, <= +1 gdi/user/round'
        observed = "handlesSlope=$handlesSlope, gdiSlope=$gdiSlope, userSlope=$userSlope"
        pass = ($handlesSlope -le 2.0 -and $gdiSlope -le 1.0 -and $userSlope -le 1.0)
    }
    security_zero_outbound_and_isolation = [pscustomobject]@{
        threshold = '0 connections, 0 bytes outbound, 100% blocked'
        observed = "conn=$canaryConnections, bytes=$canaryBytes, blockedRes=$($secAck.data.hostCountersDelta.blockedWebResources), blockedNav=$($secAck.data.hostCountersDelta.blockedNavigations), blockedNewWin=$($secAck.data.hostCountersDelta.blockedNewWindows), blockedInvoke=$($secAck.data.hostCountersDelta.blockedTauriInvokes), rejBridge=$($secAck.data.hostCountersDelta.rejectedBridgeMessages)"
        pass = $zeroOutboundPass
    }
    a11y_keyboard_and_ime = [pscustomobject]@{
        threshold = 'Focus loop 100%, IME Enter blocked during composition, Esc captured'
        observed = "focus=$($a11yAck.data.focusVisitedCount)/$($a11yAck.data.focusableCount), imeBlocked=$($a11yAck.data.imePrematureSubmitBlocked), imeCommit=$($a11yAck.data.imeCommittedSubmits), esc=$($a11yAck.data.escCaptured)"
        pass = $a11yPass
    }
}

$failedGates = @($gates.Keys | Where-Object { -not $gates[$_].pass })
$overallPass = ($failedGates.Count -eq 0)

# 自动给出 D8 Level 1–4 客观缓解预案建议
$mitigationAdvice = if ($overallPass) {
    "当前策略 ($ReclaimMode) 全部 14 项预注册红线 PASS，可直接作为 Windows M2 正式基线（Level 1 已达标）。"
} elseif (-not $gates.security_zero_outbound_and_isolation.pass -or -not $gates.c0_zero_webview.pass -or -not $gates.c1_headless_zero_webview.pass) {
    "触发一票否决安全/零感红线，禁止进入 M2，须先修复隔离边界后再复测。"
} elseif (-not $gates.c2_post_close_60s_residual.pass -or -not $gates.c3_post_close_60s_residual.pass -or -not $gates.c4_50round_slope_and_ci95.pass) {
    if ($ReclaimMode -eq 'destroy' -and -not $LowMemArgs) {
        "60s 残差或 50 轮斜率超标：按 D8 预案先对比 Level 2 (-ReclaimMode idle-30s) 与 Level 3 (-LowMemArgs)；若仍 >10 MiB 则升级 Level 4（独立无特权外置子进程 + Job Object 硬回收）。"
    } else {
        "启用 Level 2/3 后 60s 残差或 50 轮斜率仍超标：按 D8 预案正式升级至 Level 4（独立无特权外置插件视图子进程 + Windows Job Object 强杀回收，保证 OS 级 100% 物理内存归零）。"
    }
} elseif (-not $gates.c2_warm_ready_p95.pass) {
    "热启 P95 超过 150 ms：按 D8 预案评估 Level 2（单共享受限空壳复用 + 30s 闲置硬销毁）以换取热启秒开同时保住 60s 残差红线。"
} elseif (-not $gates.c2_single_window_active_delta_p95.pass -or -not $gates.c2_3w_total_delta_p95.pass -or -not $gates.c3_canvas_webview_p95.pass) {
    "活跃期私有提交超出预算：按 D8 预案启用 Level 3（--js-flags=--max-old-space-size=64 及渲染/GPU 降档参数）复测；若多窗仍超限，需进一步收紧并发窗或启用 Level 4 进程外托管。"
} else {
    "存在未通过门禁项 ($($failedGates -join ', '))，请按详细指标排查后复测。"
}

$reportObj = [ordered]@{
    schemaVersion = 'm0-pr4-webview-gate-v1'
    generatedAtUtc = [DateTime]::UtcNow.ToString('o')
    platform = 'windows'
    os = "$($osInfo.Caption) ($($osInfo.Version) Build $($osInfo.BuildNumber))"
    arch = $env:PROCESSOR_ARCHITECTURE
    gitSha = $gitSha
    binaryPath = $exePath
    binarySha256 = $binarySha256
    profileDir = $ProfileDir
    reclaimMode = $ReclaimMode
    idleReclaimSeconds = $IdleReclaimSeconds
    lowMemArgs = $LowMemArgs.IsPresent
    winuiInitialized = [bool]$readyInfo.winuiInitialized
    overallPass = $overallPass
    failedGates = $failedGates
    mitigationRecommendation = $mitigationAdvice
    gates = $gates
    metrics = [ordered]@{
        c0 = [ordered]@{
            durationSeconds = $BaselineSeconds
            sampleCount = $c0Sample.samples.Count
            skippedChurn = $c0Sample.skippedChurn
            basePrivateCommitMiB = To-MiB $baseCommitBytes
            baseHostCommitMiB = To-MiB $baseHostBytes
            maxWebviewProcessCount = $c0MaxWv
        }
        c1 = [ordered]@{
            workload = $c1Ack.data
            webviewProcessCount = $c1MaxWv
        }
        c2 = [ordered]@{
            coldReadyMs = $c2ColdAck.data.createToReadyMs
            warmReadyP50Ms = $warmReadyP50
            warmReadyP95Ms = $warmReadyP95
            componentCount = $c2ColdAck.data.page.componentCount
            activeDeltaMedianMiB = To-MiB $c2DeltaMedianBytes
            activeDeltaP95MiB = To-MiB $c2DeltaP95Bytes
            activeRoleBreakdownBytes = $c2LastRoleBreakdown
            closeAck = $c2CloseAck.data
            residualCurve = $c2ResidualCurve
        }
        c2_3w = [ordered]@{
            w2ReadyMs = $c2W2Ack.data.createToReadyMs
            w3ReadyMs = $c2W3Ack.data.createToReadyMs
            twoWindowDeltaMiB = To-MiB $delta2WBytes
            threeWindowDeltaP95MiB = To-MiB $c23wDeltaP95Bytes
            marginalW2MiB = To-MiB $marginalW2Bytes
            marginalW3MiB = To-MiB $marginalW3Bytes
            marginalAvgMiB = To-MiB $marginalAvgBytes
        }
        c3 = [ordered]@{
            open = $c3OpenAck.data
            webviewActiveP95MiB = To-MiB $c3WvP95Bytes
            totalActiveDeltaP95MiB = To-MiB $c3TotalP95Bytes
            export = $c3ExportAck.data
            hostDeltaAfterExport5sMiB = To-MiB $c3HostPostExportDeltaBytes
            closeAck = $c3CloseAck.data
            residualCurve = $c3ResidualCurve
        }
        c4 = [ordered]@{
            totalRounds = $CycleRounds
            tailRegression = $c4Regression
            handlesSlope = $handlesSlope
            gdiSlope = $gdiSlope
            userSlope = $userSlope
            rounds = $c4Rounds
        }
        security = [ordered]@{
            canaryConnections = $canaryConnections
            canaryBytes = $canaryBytes
            adversarial = $secAck.data
        }
        a11yIme = $a11yAck.data
        finalHostState = $finalStateAck.data
    }
}

$jsonPath = Join-Path $OutputDir 'report.json'
$mdPath = Join-Path $OutputDir 'report.md'
$reportObj | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $jsonPath -Encoding UTF8

# 生成结构化 Markdown 报告
$mdLines = [System.Collections.Generic.List[string]]::new()
$mdLines.Add("# vPaste 3.0.0 M0-PR4 Windows Release 受限 WebView 门禁实测报告")
$mdLines.Add("")
$mdLines.Add("- **生成时间 (UTC)**：$($reportObj.generatedAtUtc)")
$mdLines.Add("- **操作系统**：$($reportObj.os) ($($reportObj.arch))")
$mdLines.Add("- **Git SHA**：``$gitSha``")
$mdLines.Add("- **受测二进制**：``$exePath``")
$mdLines.Add("- **SHA-256**：``$binarySha256``")
$mdLines.Add("- **回收策略**：``$ReclaimMode``（idle=${IdleReclaimSeconds}s, lowMemArgs=$($LowMemArgs.IsPresent), winuiInitialized=$($readyInfo.winuiInitialized)）")
$mdLines.Add("- **总判定**：**$(if ($overallPass) { 'PASS' } else { 'FAIL' })**")
$mdLines.Add("- **D8 缓解建议**：$mitigationAdvice")
$mdLines.Add("")
$mdLines.Add("## 预注册门禁判定矩阵（Master RFC v1 D8）")
$mdLines.Add("")
$mdLines.Add("| 门禁项 | 预注册红线 | 实测观测值 | 判定 |")
$mdLines.Add("| :--- | :--- | :--- | :---: |")
foreach ($k in $gates.Keys) {
    $g = $gates[$k]
    $status = if ($g.pass) { 'PASS' } else { 'FAIL' }
    $mdLines.Add("| ``$k`` | $($g.threshold) | $($g.observed) | **$status** |")
}
$mdLines.Add("")
$mdLines.Add("## 关窗残差衰减曲线（0 / 5 / 15 / 30 / ${PostCloseWaitSeconds}s）")
$mdLines.Add("")
$mdLines.Add("| 场景 | t=0s | t=5s | t=15s | t=30s | t=${PostCloseWaitSeconds}s |")
$mdLines.Add("| :--- | ---: | ---: | ---: | ---: | ---: |")
$mdLines.Add("| C2 (3 窗全关) | $($c2ResidualCurve['t0s'].deltaMiB) MiB ($($c2ResidualCurve['t0s'].webviewProcessCount) wv) | $($c2ResidualCurve['t5s'].deltaMiB) MiB ($($c2ResidualCurve['t5s'].webviewProcessCount) wv) | $($c2ResidualCurve['t15s'].deltaMiB) MiB ($($c2ResidualCurve['t15s'].webviewProcessCount) wv) | $($c2ResidualCurve['t30s'].deltaMiB) MiB ($($c2ResidualCurve['t30s'].webviewProcessCount) wv) | $($c2ResidualCurve["t${PostCloseWaitSeconds}s"].deltaMiB) MiB ($($c2ResidualCurve["t${PostCloseWaitSeconds}s"].webviewProcessCount) wv) |")
$mdLines.Add("| C3 (40MP 画布关窗) | $($c3ResidualCurve['t0s'].deltaMiB) MiB ($($c3ResidualCurve['t0s'].webviewProcessCount) wv) | $($c3ResidualCurve['t5s'].deltaMiB) MiB ($($c3ResidualCurve['t5s'].webviewProcessCount) wv) | $($c3ResidualCurve['t15s'].deltaMiB) MiB ($($c3ResidualCurve['t15s'].webviewProcessCount) wv) | $($c3ResidualCurve['t30s'].deltaMiB) MiB ($($c3ResidualCurve['t30s'].webviewProcessCount) wv) | $($c3ResidualCurve["t${PostCloseWaitSeconds}s"].deltaMiB) MiB ($($c3ResidualCurve["t${PostCloseWaitSeconds}s"].webviewProcessCount) wv) |")

Set-Content -LiteralPath $mdPath -Value ($mdLines -join "`n") -Encoding UTF8

Write-Host "================================================================="
Write-Host "实测完成！总判定: $(if ($overallPass) { 'PASS' } else { 'FAIL (' + ($failedGates -join ', ') + ')' })"
Write-Host "JSON 报告 : $jsonPath"
Write-Host "MD 报告   : $mdPath"
Write-Host "遥测日志  : $telemetryDst"
Write-Host "缓解建议  : $mitigationAdvice"
Write-Host "================================================================="
