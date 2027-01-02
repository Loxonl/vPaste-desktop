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
    [switch]$SelfTest,
    [switch]$AllowActiveBaselineFail,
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
    vPaste 3.0.0 Milestone 0 (PR4) — Windows Release 受限插件 WebView 内存与安全门禁实测脚本（R6 加固版）。
.DESCRIPTION
    严格遵循 Master RFC v1 D8 与红队复审加固要求：
    - 独占新建隔离 ProfileDir 与 OutputDir（Win32 CreateDirectoryW 原子创建，已存在直接拒绝）；
    - 使用独立隔离 CARGO_TARGET_DIR，绝不触碰运行中的桌面 vPaste.exe 或真实剪贴板历史；
    - 严禁缺测按 0 值入回归或均值/P95 统计：任何采样点缺失一律记为 null 并直接判 INCOMPLETE / FAIL；
    - 偶数样本中位数严格取中间两数平均；逐帧保存绝对时间戳（timestampUtc/timestampUnixMs）与原始字节数；
    - C4 50 轮关闭后等待自然回收周期采集 0/5/15/30/60s 残差曲线；句柄/GDI/USER 严禁严格单调递增且要求斜率<=0 或 95% CI 下界<=0；
    - 退出码语义（严格 fail-closed）：
        0 = 全部预注册门禁 PASS（或显式指定 -AllowActiveBaselineFail 且仅活跃期 3 项内存基座超标）；
        1 = 存在门禁 FAIL；
        2 = 参数/目录/构建前置错误；
        3 = 采样不完整（INCOMPLETE）。
    - 支持 -SelfTest 运行内置回归测试。
#>

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# 导入 Win32 CreateDirectoryW（原子独占创建目录，消除 TOCTOU）与 GetGuiResources（严格核查 LastWin32Error）
if (-not ('VpasteGateNative' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class VpasteGateNative {
    public const uint GR_GDIOBJECTS = 0;
    public const uint GR_USEROBJECTS = 1;
    public const int ERROR_INVALID_HANDLE = 6;
    public const int ERROR_ALREADY_EXISTS = 183;

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool CreateDirectoryW(string lpPathName, IntPtr lpSecurityAttributes);

    [DllImport("kernel32.dll")]
    public static extern void SetLastError(uint dwErrCode);

    [DllImport("user32.dll", SetLastError = true)]
    public static extern uint GetGuiResources(IntPtr hProcess, uint uiFlags);

    public static bool TryCreateDirectoryExclusive(string path, out int win32Error) {
        SetLastError(0);
        bool created = CreateDirectoryW(path, IntPtr.Zero);
        win32Error = created ? 0 : Marshal.GetLastWin32Error();
        return created;
    }

    public static bool TryReadGuiResources(IntPtr hProcess, out uint gdiObjects, out uint userObjects, out int win32Error) {
        gdiObjects = 0;
        userObjects = 0;
        if (hProcess == IntPtr.Zero) {
            win32Error = ERROR_INVALID_HANDLE;
            return false;
        }
        SetLastError(0);
        uint gdi = GetGuiResources(hProcess, GR_GDIOBJECTS);
        int gdiErr = Marshal.GetLastWin32Error();
        if (gdi == 0 && gdiErr != 0) {
            win32Error = gdiErr;
            return false;
        }
        SetLastError(0);
        uint usr = GetGuiResources(hProcess, GR_USEROBJECTS);
        int usrErr = Marshal.GetLastWin32Error();
        if (usr == 0 && usrErr != 0) {
            win32Error = usrErr;
            return false;
        }
        gdiObjects = gdi;
        userObjects = usr;
        win32Error = 0;
        return true;
    }
}
"@
}

function Read-ProcessGuiResources {
    param([System.Diagnostics.Process]$Process)
    $handle = [IntPtr]::Zero
    try {
        $handle = $Process.Handle
    } catch {
        return [pscustomobject]@{
            valid = $false
            gdiObjects = $null
            userObjects = $null
            win32Error = [System.Runtime.InteropServices.Marshal]::GetLastWin32Error()
            error = $_.Exception.Message
        }
    }
    return Read-ProcessGuiResourcesByHandle -Handle $handle
}

function Read-ProcessGuiResourcesByHandle {
    param([IntPtr]$Handle)
    [uint32]$gdi = 0
    [uint32]$userObj = 0
    [int]$win32Err = 0
    $ok = [VpasteGateNative]::TryReadGuiResources($Handle, [ref]$gdi, [ref]$userObj, [ref]$win32Err)
    if (-not $ok) {
        return [pscustomobject]@{
            valid = $false
            gdiObjects = $null
            userObjects = $null
            win32Error = $win32Err
            error = "GetGuiResources failed (Win32Error=$win32Err)"
        }
    }
    return [pscustomobject]@{
        valid = $true
        gdiObjects = [int]$gdi
        userObjects = [int]$userObj
        win32Error = 0
        error = $null
    }
}

function Initialize-ExclusiveDirectory {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$RoleName,
        [string]$RequiredLeafPrefix
    )
    if ([string]::IsNullOrWhiteSpace($Path)) {
        throw "$RoleName 路径不能为空。"
    }
    $fullPath = [System.IO.Path]::GetFullPath($Path)
    if ($RequiredLeafPrefix) {
        $leaf = Split-Path -Leaf $fullPath
        if (-not $leaf.StartsWith($RequiredLeafPrefix)) {
            throw "$RoleName 目录名必须以 '$RequiredLeafPrefix' 开头以防误碰生产目录: $fullPath"
        }
    }
    $parent = Split-Path -Parent $fullPath
    if ($parent -and -not (Test-Path -LiteralPath $parent)) {
        $null = New-Item -ItemType Directory -Path $parent -Force
    }
    # P1-2 (R3)：直接调用 Win32 CreateDirectoryW 原子独占新建并核查 ERROR_ALREADY_EXISTS (183)，彻底消除 TOCTOU 竞态
    [int]$win32Err = 0
    $created = [VpasteGateNative]::TryCreateDirectoryExclusive($fullPath, [ref]$win32Err)
    if (-not $created) {
        if ($win32Err -eq [VpasteGateNative]::ERROR_ALREADY_EXISTS) {
            throw "$RoleName 目标路径已存在（Win32 ERROR_ALREADY_EXISTS=183，原子独占创建拒绝复用或覆盖），请指定全新独占路径: $fullPath"
        }
        throw "$RoleName 原子独占创建失败（Win32Error=$win32Err）: $fullPath"
    }
    return $fullPath
}

function Get-Percentile {
    param([double[]]$Values, [double]$Percentile)
    if (-not $Values -or $Values.Count -eq 0) { return $null }
    $sorted = @($Values | Sort-Object)
    if ($Percentile -le 0) { return [double]$sorted[0] }
    if ($Percentile -ge 100) { return [double]$sorted[$sorted.Count - 1] }
    $idx = [math]::Ceiling(($sorted.Count * $Percentile) / 100.0) - 1
    $idx = [math]::Max(0, [math]::Min($sorted.Count - 1, [int]$idx))
    return [double]$sorted[$idx]
}

function Get-Median {
    param([double[]]$Values)
    if (-not $Values -or $Values.Count -eq 0) { return $null }
    $sorted = @($Values | Sort-Object)
    $n = $sorted.Count
    if (($n % 2) -eq 1) {
        return [double]$sorted[[math]::Floor($n / 2)]
    }
    $hi = [int]($n / 2)
    $lo = $hi - 1
    return ([double]$sorted[$lo] + [double]$sorted[$hi]) / 2.0
}

function To-MiB {
    param([double]$Bytes)
    return [math]::Round($Bytes / 1048576.0, 3)
}

function Test-ResourceTrendPass {
    param([double[]]$YValues)
    if (-not $YValues -or $YValues.Count -lt 3) {
        return [pscustomobject]@{
            pass = $false
            strictlyIncreasing = $false
            slope = $null
            ci95Low = $null
            ci95High = $null
        }
    }
    $strictlyInc = $true
    for ($i = 1; $i -lt $YValues.Count; $i++) {
        if ($YValues[$i] -le $YValues[$i - 1]) {
            $strictlyInc = $false
            break
        }
    }
    $reg = Compute-OlsSlopeCi95 -YValues $YValues
    # 收紧判据：严禁严格单调递增，且要求末 10 轮斜率 <= 0 或 95% CI 下界 <= 0（消除正容差放行单调泄露）
    $passed = (-not $strictlyInc) -and ($null -ne $reg.slope) -and ($null -ne $reg.ci95Low) -and (($reg.slope -le 0.0) -or ($reg.ci95Low -le 0.0))
    return [pscustomobject]@{
        pass = $passed
        strictlyIncreasing = $strictlyInc
        slope = $reg.slope
        ci95Low = $reg.ci95Low
        ci95High = $reg.ci95High
    }
}

function Resolve-GateExitCode {
    param(
        [bool]$MeasurementComplete,
        [AllowEmptyCollection()][string[]]$FailedGates,
        [bool]$AllowActiveBaselineFail
    )
    if (-not $MeasurementComplete) {
        return 3
    }
    if (-not $FailedGates -or $FailedGates.Count -eq 0) {
        return 0
    }
    if ($AllowActiveBaselineFail) {
        $activeBaselineGates = @(
            'c2_single_window_active_delta_p95',
            'c2_3w_total_delta_p95',
            'c3_canvas_webview_p95'
        )
        $nonActiveFailures = @($FailedGates | Where-Object { $activeBaselineGates -notcontains $_ })
        if ($nonActiveFailures.Count -eq 0) {
            return 0
        }
    }
    return 1
}

function Format-FrameRecord {
    param(
        [object]$Snapshot,
        [Nullable[double]]$BaselineBytes
    )
    $deltaBytes = if ($null -ne $BaselineBytes) {
        [int64]([double]$Snapshot.totalPrivateCommitBytes - [double]$BaselineBytes)
    } else {
        $null
    }
    return [pscustomobject]@{
        timestampUtc = $Snapshot.timestampUtc
        timestampUnixMs = $Snapshot.timestampUnixMs
        totalPrivateCommitBytes = [int64]$Snapshot.totalPrivateCommitBytes
        hostPrivateCommitBytes = [int64]$Snapshot.hostPrivateCommitBytes
        webviewPrivateCommitBytes = [int64]$Snapshot.webviewPrivateCommitBytes
        deltaBytes = $deltaBytes
        webviewProcessCount = [int]$Snapshot.webviewProcessCount
        handles = [int64]$Snapshot.handles
        gdiObjects = $Snapshot.gdiObjects
        userObjects = $Snapshot.userObjects
    }
}

function Compute-OlsSlopeCi95 {
    param([double[]]$YValues)
    # 针对末 10 轮 (n=10, df=8, t_{0.975,8}=2.306004) 计算 OLS 斜率与双侧 95% 置信区间
    $n = $YValues.Count
    if ($n -lt 3) {
        return [pscustomobject]@{ n = $n; df = 0; tCritical = $null; slope = $null; se = $null; ci95Low = $null; ci95High = $null }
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

function Evaluate-C4Series {
    param(
        [Parameter(Mandatory = $true)][object[]]$Rounds,
        [Parameter(Mandatory = $true)][int]$ExpectedRounds
    )
    # P1-1：严禁将任何缺测轮次以 0 填充后送入 OLS 回归；必须全部 ExpectedRounds/ExpectedRounds 有效非空
    $validRows = @($Rounds | Where-Object {
        $_.valid -eq $true -and
        $null -ne $_.deltaMiB -and
        $null -ne $_.handles -and
        $null -ne $_.gdiObjects -and
        $null -ne $_.userObjects
    })
    $validCount = $validRows.Count
    $missingCount = $ExpectedRounds - $validCount
    $tailCount = [math]::Min(10, $ExpectedRounds)

    if ($Rounds.Count -ne $ExpectedRounds -or $validCount -ne $ExpectedRounds) {
        return [pscustomobject]@{
            complete = $false
            status = 'INCOMPLETE'
            expectedRounds = $ExpectedRounds
            validRounds = $validCount
            missingRounds = [math]::Max(0, $missingCount)
            tailRegression = $null
            handlesSlope = $null
            gdiSlope = $null
            userSlope = $null
            slopeGatePass = $false
            resourceGatePass = $false
            slopeObserved = "INCOMPLETE ($validCount/$ExpectedRounds valid rounds; $missingCount missing; zero-fill forbidden)"
            resourceObserved = "INCOMPLETE ($validCount/$ExpectedRounds valid rounds; $missingCount missing; zero-fill forbidden)"
        }
    }

    $tailRounds = @($Rounds | Select-Object -Last $tailCount)
    $tailDeltas = @($tailRounds | ForEach-Object { [double]$_.deltaMiB })
    $tailHandles = @($tailRounds | ForEach-Object { [double]$_.handles })
    $tailGdi = @($tailRounds | ForEach-Object { [double]$_.gdiObjects })
    $tailUser = @($tailRounds | ForEach-Object { [double]$_.userObjects })

    $reg = Compute-OlsSlopeCi95 -YValues $tailDeltas
    $handlesTrend = Test-ResourceTrendPass -YValues $tailHandles
    $gdiTrend = Test-ResourceTrendPass -YValues $tailGdi
    $userTrend = Test-ResourceTrendPass -YValues $tailUser

    $slopePass = ($null -ne $reg.slope -and $null -ne $reg.ci95Low -and $reg.slope -le 0.1 -and $reg.ci95Low -le 0.0)
    $resPass = ($handlesTrend.pass -and $gdiTrend.pass -and $userTrend.pass)

    return [pscustomobject]@{
        complete = $true
        status = 'COMPLETE'
        expectedRounds = $ExpectedRounds
        validRounds = $validCount
        missingRounds = 0
        tailRegression = $reg
        handlesSlope = $handlesTrend.slope
        gdiSlope = $gdiTrend.slope
        userSlope = $userTrend.slope
        handlesTrend = $handlesTrend
        gdiTrend = $gdiTrend
        userTrend = $userTrend
        slopeGatePass = $slopePass
        resourceGatePass = $resPass
        slopeObserved = "slope=$($reg.slope) MiB/轮, CI95=[$($reg.ci95Low), $($reg.ci95High)] ($validCount/$ExpectedRounds valid)"
        resourceObserved = "handles(slope=$($handlesTrend.slope),ciLow=$($handlesTrend.ci95Low),strictInc=$($handlesTrend.strictlyIncreasing)), gdi(slope=$($gdiTrend.slope),ciLow=$($gdiTrend.ci95Low),strictInc=$($gdiTrend.strictlyIncreasing)), user(slope=$($userTrend.slope),ciLow=$($userTrend.ci95Low),strictInc=$($userTrend.strictlyIncreasing)) ($validCount/$ExpectedRounds valid)"
    }
}

function Evaluate-WindowSamples {
    param(
        [Parameter(Mandatory = $true)][AllowEmptyCollection()][double[]]$Values,
        [Parameter(Mandatory = $true)][int]$InvalidCount,
        [int]$SkippedChurnCount = 0,
        [int]$MinValidSamples = 1
    )
    $validCount = if ($Values) { $Values.Count } else { 0 }
    # R4 fail-closed：只要存在任何无效/跳过样本（invalidCount > 0 或 skippedChurn > 0）或有效样本低于预期完整采样数，
    # 严禁仅靠剩余样本继续计算 P95/中位数判通过，一律判 INCOMPLETE。
    if ($InvalidCount -gt 0 -or $SkippedChurnCount -gt 0 -or $validCount -lt $MinValidSamples) {
        return [pscustomobject]@{
            complete = $false
            status = 'INCOMPLETE'
            validCount = $validCount
            invalidCount = $InvalidCount
            skippedChurn = $SkippedChurnCount
            minValidSamples = $MinValidSamples
            median = $null
            p95 = $null
        }
    }
    return [pscustomobject]@{
        complete = $true
        status = 'COMPLETE'
        validCount = $validCount
        invalidCount = 0
        skippedChurn = 0
        minValidSamples = $MinValidSamples
        median = [double](Get-Median -Values $Values)
        p95 = [double](Get-Percentile -Values $Values -Percentile 95)
    }
}

function Resolve-C0Baseline {
    param(
        [Parameter(Mandatory = $true)][AllowEmptyCollection()][double[]]$TotalCommits,
        [Parameter(Mandatory = $true)][AllowEmptyCollection()][double[]]$HostCommits,
        [Parameter(Mandatory = $true)][int]$InvalidCount,
        [int]$SkippedChurnCount = 0,
        [int]$MinValidSamples = 1
    )
    $totalEval = Evaluate-WindowSamples -Values $TotalCommits -InvalidCount $InvalidCount -SkippedChurnCount $SkippedChurnCount -MinValidSamples $MinValidSamples
    $hostEval = Evaluate-WindowSamples -Values $HostCommits -InvalidCount $InvalidCount -SkippedChurnCount $SkippedChurnCount -MinValidSamples $MinValidSamples
    if (-not $totalEval.complete -or -not $hostEval.complete) {
        # R5 fail-closed：C0 基线不完整时严禁调用 Get-Median 计算非 null 基线，必须保持 $null
        return [pscustomobject]@{
            complete = $false
            status = 'INCOMPLETE'
            baseCommitBytes = $null
            baseHostBytes = $null
            totalEval = $totalEval
            hostEval = $hostEval
        }
    }
    return [pscustomobject]@{
        complete = $true
        status = 'COMPLETE'
        baseCommitBytes = $totalEval.median
        baseHostBytes = $hostEval.median
        totalEval = $totalEval
        hostEval = $hostEval
    }
}

function Compute-DeltaBytes {
    param(
        [Nullable[double]]$ObservedBytes,
        [Nullable[double]]$BaselineBytes
    )
    if ($null -eq $ObservedBytes -or $null -eq $BaselineBytes) {
        return $null
    }
    return [double]($ObservedBytes - $BaselineBytes)
}

function Evaluate-DeltaWindowSamples {
    param(
        [Parameter(Mandatory = $true)][AllowEmptyCollection()][double[]]$ObservedBytes,
        [Nullable[double]]$BaselineBytes,
        [Parameter(Mandatory = $true)][int]$InvalidCount,
        [int]$SkippedChurnCount = 0,
        [int]$MinValidSamples = 1
    )
    # R5 fail-closed：当 C0 基线为 $null 时，所有下游 delta 与 P95 必须自动保持 $null 并判 INCOMPLETE
    if ($null -eq $BaselineBytes) {
        return [pscustomobject]@{
            complete = $false
            status = 'INCOMPLETE'
            reason = 'c0_baseline_incomplete'
            validCount = if ($ObservedBytes) { $ObservedBytes.Count } else { 0 }
            invalidCount = $InvalidCount
            skippedChurn = $SkippedChurnCount
            minValidSamples = $MinValidSamples
            median = $null
            p95 = $null
        }
    }
    $deltas = @($ObservedBytes | ForEach-Object { [double]($_ - $BaselineBytes) })
    return Evaluate-WindowSamples -Values $deltas -InvalidCount $InvalidCount -SkippedChurnCount $SkippedChurnCount -MinValidSamples $MinValidSamples
}

function Invoke-ScriptSelfTest {
    Write-Host "[SelfTest] 开始执行 Windows 门禁脚本 P1-1 / P1-2 自动化回归校验..."
    $tmpRoot = Join-Path $env:TEMP ("vpaste-gate-selftest-" + [Guid]::NewGuid().ToString('N').Substring(0, 8))
    $null = New-Item -ItemType Directory -Path $tmpRoot -Force
    try {
        # 1. P1-1 回归：50 轮中缺失 1 轮（记为 null），必须判 INCOMPLETE/FAIL 且禁止生成斜率
        $incompleteRounds = @()
        for ($i = 1; $i -le 50; $i++) {
            if ($i -eq 45) {
                $incompleteRounds += [pscustomobject]@{
                    round = $i; valid = $false; deltaMiB = $null; handles = $null; gdiObjects = $null; userObjects = $null
                }
            } else {
                $incompleteRounds += [pscustomobject]@{
                    round = $i; valid = $true; deltaMiB = 2.0; handles = 1200; gdiObjects = 13; userObjects = 55
                }
            }
        }
        $evalMissing = Evaluate-C4Series -Rounds $incompleteRounds -ExpectedRounds 50
        if ($evalMissing.complete -or $evalMissing.status -ne 'INCOMPLETE' -or $evalMissing.slopeGatePass -or $evalMissing.resourceGatePass -or $null -ne $evalMissing.tailRegression) {
            throw "P1-1 自测失败：C4 缺失 1 轮时未判定为 INCOMPLETE/FAIL！"
        }

        # 2. P1-1 回归：50/50 有效非空平稳序列必须 PASS
        $completeRounds = @()
        for ($i = 1; $i -le 50; $i++) {
            $completeRounds += [pscustomobject]@{
                round = $i; valid = $true; deltaMiB = 2.0; handles = 1200; gdiObjects = 13; userObjects = 55
            }
        }
        $evalComplete = Evaluate-C4Series -Rounds $completeRounds -ExpectedRounds 50
        if (-not $evalComplete.complete -or -not $evalComplete.slopeGatePass -or -not $evalComplete.resourceGatePass -or $evalComplete.validRounds -ne 50) {
            throw "P1-1 自测失败：50/50 完整序列未判定为 PASS！"
        }

        # 3. P1-2 回归：已有非空目录作为 ProfileDir 必须拒绝且不得覆写原文件
        $existingProfile = Join-Path $tmpRoot 'vpaste-plugin-gate-existing'
        $null = New-Item -ItemType Directory -Path $existingProfile -Force
        $sentinelFile = Join-Path $existingProfile 'do-not-overwrite.txt'
        Set-Content -LiteralPath $sentinelFile -Value 'keep-me' -Encoding ASCII
        $rejectedProfile = $false
        try {
            $null = Initialize-ExclusiveDirectory -Path $existingProfile -RoleName 'ProfileDir' -RequiredLeafPrefix 'vpaste-plugin-gate-'
        } catch {
            $rejectedProfile = $true
        }
        if (-not $rejectedProfile -or (Get-Content -LiteralPath $sentinelFile -Raw).Trim() -ne 'keep-me') {
            throw "P1-2 自测失败：非空已有 ProfileDir 未被拒绝或文件被修改！"
        }

        # 4. P1-2 回归：已有非空 OutputDir 必须拒绝
        $existingOut = Join-Path $tmpRoot 'existing-report-dir'
        $null = New-Item -ItemType Directory -Path $existingOut -Force
        Set-Content -LiteralPath (Join-Path $existingOut 'report.json') -Value '{}' -Encoding ASCII
        $rejectedOut = $false
        try {
            $null = Initialize-ExclusiveDirectory -Path $existingOut -RoleName 'OutputDir'
        } catch {
            $rejectedOut = $true
        }
        if (-not $rejectedOut) {
            throw "P1-2 自测失败：非空已有 OutputDir 未被拒绝！"
        }

        # 5. P1-2 回归：全新独占目录必须通过 CreateDirectoryW 创建成功，且二次重复调用必须以 ERROR_ALREADY_EXISTS 原子拒绝
        $freshProfile = Join-Path $tmpRoot 'vpaste-plugin-gate-fresh'
        $created = Initialize-ExclusiveDirectory -Path $freshProfile -RoleName 'ProfileDir' -RequiredLeafPrefix 'vpaste-plugin-gate-'
        if (-not (Test-Path -LiteralPath $created -PathType Container)) {
            throw "P1-2 自测失败：全新独占 ProfileDir 创建失败！"
        }
        $atomicDuplicateRejected = $false
        try {
            $null = Initialize-ExclusiveDirectory -Path $freshProfile -RoleName 'ProfileDir' -RequiredLeafPrefix 'vpaste-plugin-gate-'
        } catch {
            if ($_.Exception.Message -match 'ERROR_ALREADY_EXISTS=183') {
                $atomicDuplicateRejected = $true
            }
        }
        if (-not $atomicDuplicateRejected) {
            throw "P1-2 自测失败：CreateDirectoryW 二次重复创建未返回 ERROR_ALREADY_EXISTS=183！"
        }

        # 6. R3 回归：GetGuiResources / OpenProcess 失败时（零句柄或无效句柄）严禁返回 0 标 valid，必须返回 valid=false 且 GDI/USER 为 null
        $zeroGui = Read-ProcessGuiResourcesByHandle -Handle ([IntPtr]::Zero)
        if ($zeroGui.valid -or $null -ne $zeroGui.gdiObjects -or $null -ne $zeroGui.userObjects -or $zeroGui.win32Error -eq 0) {
            throw "R3 自测失败：零句柄调用 GetGuiResources 未 fail-closed！"
        }
        $badGui = Read-ProcessGuiResourcesByHandle -Handle ([IntPtr]::new(0xDEAD))
        if ($badGui.valid -or $null -ne $badGui.gdiObjects -or $null -ne $badGui.userObjects -or $badGui.win32Error -eq 0) {
            throw "R3 自测失败：无效句柄调用 GetGuiResources 未通过 LastWin32Error 判 invalid！"
        }

        # 7. R3 回归：将 GetGuiResources 失败的 invalid 快照注入 C4 序列，必须导致该轮 fail closed 并判 INCOMPLETE/FAIL
        $guiFailRounds = @()
        for ($i = 1; $i -le 50; $i++) {
            if ($i -eq 48) {
                $guiFailRounds += [pscustomobject]@{
                    round = $i; valid = $badGui.valid; deltaMiB = 2.0; handles = 1200; gdiObjects = $badGui.gdiObjects; userObjects = $badGui.userObjects
                }
            } else {
                $guiFailRounds += [pscustomobject]@{
                    round = $i; valid = $true; deltaMiB = 2.0; handles = 1200; gdiObjects = 13; userObjects = 55
                }
            }
        }
        $evalGuiFail = Evaluate-C4Series -Rounds $guiFailRounds -ExpectedRounds 50
        if ($evalGuiFail.complete -or $evalGuiFail.status -ne 'INCOMPLETE' -or $evalGuiFail.slopeGatePass -or $evalGuiFail.resourceGatePass) {
            throw "R3 自测失败：含 GetGuiResources 失败快照的 C4 序列未 fail closed！"
        }

        # 8. R3 回归：当前进程真实有效句柄必须成功读取 GDI/USER 且标 valid=true
        $selfProc = Get-Process -Id $PID
        try {
            $selfGui = Read-ProcessGuiResources -Process $selfProc
            if (-not $selfGui.valid -or $null -eq $selfGui.gdiObjects -or $null -eq $selfGui.userObjects) {
                throw "R3 自测失败：当前有效进程句柄未能正常读取 GetGuiResources！"
            }
        } finally {
            $selfProc.Dispose()
        }

        # 9. R4 回归：采集窗口含 1 个有效样本 + 1 个无效样本（invalidCount=1）时严禁仅靠剩余 1 个样本算 P95 判通过，必判 INCOMPLETE/FAIL
        $winMixedInvalid = Evaluate-WindowSamples -Values @([double]10485760.0) -InvalidCount 1 -SkippedChurnCount 0 -MinValidSamples 1
        if ($winMixedInvalid.complete -or $winMixedInvalid.status -ne 'INCOMPLETE' -or $null -ne $winMixedInvalid.p95 -or $null -ne $winMixedInvalid.median) {
            throw "R4 自测失败：1 个有效样本 + 1 个无效样本未 fail closed 判 INCOMPLETE！"
        }
        $winMixedSkipped = Evaluate-WindowSamples -Values @([double]10485760.0) -InvalidCount 0 -SkippedChurnCount 1 -MinValidSamples 1
        if ($winMixedSkipped.complete -or $winMixedSkipped.status -ne 'INCOMPLETE' -or $null -ne $winMixedSkipped.p95) {
            throw "R4 自测失败：1 个有效样本 + 1 个 skipped 样本未 fail closed 判 INCOMPLETE！"
        }
        $winInsufficient = Evaluate-WindowSamples -Values @([double]10485760.0) -InvalidCount 0 -SkippedChurnCount 0 -MinValidSamples 5
        if ($winInsufficient.complete -or $winInsufficient.status -ne 'INCOMPLETE' -or $null -ne $winInsufficient.p95) {
            throw "R4 自测失败：有效样本数低于预期最低完整采样数时未 fail closed 判 INCOMPLETE！"
        }
        $winComplete = Evaluate-WindowSamples -Values @([double]10.0, [double]20.0, [double]30.0) -InvalidCount 0 -SkippedChurnCount 0 -MinValidSamples 3
        if (-not $winComplete.complete -or $winComplete.status -ne 'COMPLETE' -or $winComplete.p95 -ne 30.0 -or $winComplete.median -ne 20.0) {
            throw "R4 自测失败：完整有效样本窗口未正常返回 COMPLETE 与准确 P95！"
        }

        # 10. R5 回归：C0 baseline 不完整时，baseCommitBytes/baseHostBytes 及全部下游 C2/C2-3W/C3 delta 与 P95 必须保持 $null 且整体 FAIL
        $c0Bad = Resolve-C0Baseline -TotalCommits @([double]104857600.0) -HostCommits @([double]104857600.0) -InvalidCount 1 -SkippedChurnCount 0 -MinValidSamples 1
        if ($c0Bad.complete -or $c0Bad.status -ne 'INCOMPLETE' -or $null -ne $c0Bad.baseCommitBytes -or $null -ne $c0Bad.baseHostBytes) {
            throw "R5 自测失败：C0 不完整时 baseCommitBytes/baseHostBytes 未保持 null！"
        }
        $c2Downstream = Evaluate-DeltaWindowSamples -ObservedBytes @([double]209715200.0, [double]220200960.0) -BaselineBytes $c0Bad.baseCommitBytes -InvalidCount 0 -SkippedChurnCount 0 -MinValidSamples 2
        $c23wDownstream = Evaluate-DeltaWindowSamples -ObservedBytes @([double]314572800.0, [double]325058560.0) -BaselineBytes $c0Bad.baseCommitBytes -InvalidCount 0 -SkippedChurnCount 0 -MinValidSamples 2
        $c3Downstream = Evaluate-DeltaWindowSamples -ObservedBytes @([double]230686720.0, [double]241172480.0) -BaselineBytes $c0Bad.baseCommitBytes -InvalidCount 0 -SkippedChurnCount 0 -MinValidSamples 2
        $singlePointDelta = Compute-DeltaBytes -ObservedBytes ([double]209715200.0) -BaselineBytes $c0Bad.baseCommitBytes
        $hostDelta = Compute-DeltaBytes -ObservedBytes ([double]109051904.0) -BaselineBytes $c0Bad.baseHostBytes
        $overallPassWhenC0Bad = ($c0Bad.complete -and $c2Downstream.complete -and $c23wDownstream.complete -and $c3Downstream.complete -and $null -ne $c2Downstream.p95 -and $null -ne $singlePointDelta -and $null -ne $hostDelta)
        if ($overallPassWhenC0Bad -or $null -ne $c2Downstream.p95 -or $null -ne $c2Downstream.median -or $null -ne $c23wDownstream.p95 -or $null -ne $c3Downstream.p95 -or $null -ne $singlePointDelta -or $null -ne $hostDelta) {
            throw "R5 自测失败：C0 不完整时下游 delta/P95 未保持 null 或整体未 FAIL！"
        }

        # 11. R6 回归：偶数样本中位数必须严格取中间两数平均，奇数样本取中间值
        $evenMed = Get-Median -Values @([double]40.0, [double]10.0, [double]30.0, [double]20.0)
        $oddMed = Get-Median -Values @([double]30.0, [double]10.0, [double]20.0)
        if ($evenMed -ne 25.0 -or $oddMed -ne 20.0) {
            throw "R6 自测失败：中位数公式错误 (even=$evenMed, odd=$oddMed)！"
        }

        # 12. R6 回归：句柄严格单调递增（如 1267..1276）与显著正向增长（CI95Low > 0）必判 FAIL，平稳无泄漏序列判 PASS
        $strictIncHandles = @([double]1267, 1268, 1269, 1270, 1271, 1272, 1273, 1274, 1275, 1276)
        $trendStrict = Test-ResourceTrendPass -YValues $strictIncHandles
        if ($trendStrict.pass -or -not $trendStrict.strictlyIncreasing) {
            throw "R6 自测失败：严格单调递增句柄序列 (1267..1276) 未被判 FAIL！"
        }
        $driftHandles = @([double]1267, 1267, 1269, 1270, 1271, 1272, 1273, 1274, 1275, 1276)
        $trendDrift = Test-ResourceTrendPass -YValues $driftHandles
        if ($trendDrift.pass) {
            throw "R6 自测失败：显著正向增长句柄序列 (ci95Low > 0) 未被判 FAIL！"
        }
        $noisyFlatHandles = @([double]1200, 1202, 1199, 1201, 1200, 1202, 1199, 1200, 1201, 1200)
        $trendFlat = Test-ResourceTrendPass -YValues $noisyFlatHandles
        if (-not $trendFlat.pass) {
            throw "R6 自测失败：无泄漏波动句柄序列未被判 PASS！"
        }
        # 端到端通过 Evaluate-C4Series 验证严格递增句柄必判 FAIL
        $leakRounds = @()
        for ($i = 1; $i -le 50; $i++) {
            $hVal = if ($i -gt 40) { 1266 + ($i - 40) } else { 1266 }
            $leakRounds += [pscustomobject]@{
                round = $i; valid = $true; deltaMiB = 2.0; handles = $hVal; gdiObjects = 13; userObjects = 55
            }
        }
        $evalLeak = Evaluate-C4Series -Rounds $leakRounds -ExpectedRounds 50
        if ($evalLeak.resourceGatePass) {
            throw "R6 自测失败：C4 末 10 轮句柄严格递增 (1267..1276) 未导致 resourceGatePass FAIL！"
        }

        # 13. R6 回归：门禁退出码严格 fail-closed 验证
        if ((Resolve-GateExitCode -MeasurementComplete $true -FailedGates @() -AllowActiveBaselineFail $false) -ne 0) {
            throw "R6 自测失败：全 PASS 退出码应为 0！"
        }
        if ((Resolve-GateExitCode -MeasurementComplete $false -FailedGates @('measurement_completeness') -AllowActiveBaselineFail $true) -ne 3) {
            throw "R6 自测失败：INCOMPLETE 即使带 AllowActiveBaselineFail 也必须返回 3！"
        }
        if ((Resolve-GateExitCode -MeasurementComplete $true -FailedGates @('c2_single_window_active_delta_p95') -AllowActiveBaselineFail $false) -ne 1) {
            throw "R6 自测失败：默认模式任一门禁 FAIL 必须返回非零 (1)！"
        }
        if ((Resolve-GateExitCode -MeasurementComplete $true -FailedGates @('c2_single_window_active_delta_p95', 'c2_3w_total_delta_p95', 'c3_canvas_webview_p95') -AllowActiveBaselineFail $true) -ne 0) {
            throw "R6 自测失败：显式 -AllowActiveBaselineFail 且仅活跃基座门禁失败时应返回 0！"
        }
        if ((Resolve-GateExitCode -MeasurementComplete $true -FailedGates @('c2_single_window_active_delta_p95', 'c4_post_50round_60s_residual') -AllowActiveBaselineFail $true) -ne 1) {
            throw "R6 自测失败：非活跃基座门禁（残差/安全/句柄）失败时即使带 AllowActiveBaselineFail 也必须返回非零 (1)！"
        }

        Write-Host "[SelfTest] ALL_PS1_SELFTESTS_PASSED (13/13)"
    } finally {
        if (Test-Path -LiteralPath $tmpRoot) {
            Remove-Item -LiteralPath $tmpRoot -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

if ($SelfTest) {
    Invoke-ScriptSelfTest
    exit 0
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$runStamp = (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + [Guid]::NewGuid().ToString('N').Substring(0, 6)

if (-not $ProfileDir) {
    $ProfileDir = Join-Path $env:TEMP "vpaste-plugin-gate-$ReclaimMode-$runStamp"
}
if (-not $OutputDir) {
    $OutputDir = Join-Path $env:TEMP "vpaste-m0-pr4-report-$ReclaimMode-$runStamp"
}

# P1-2：严格独占新建隔离 ProfileDir 与 OutputDir，拒绝任何已存在目录复用或覆盖
$ProfileDir = Initialize-ExclusiveDirectory -Path $ProfileDir -RoleName 'ProfileDir' -RequiredLeafPrefix 'vpaste-plugin-gate-'
$OutputDir = Initialize-ExclusiveDirectory -Path $OutputDir -RoleName 'OutputDir'
[System.IO.File]::WriteAllText((Join-Path $ProfileDir '.vpaste-plugin-gate-profile'), "vpaste-plugin-gate-v1`n", [System.Text.Encoding]::ASCII)

$controlDir = Join-Path $ProfileDir 'control'
$null = [System.IO.Directory]::CreateDirectory($controlDir)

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
    $guiValid = $true

    foreach ($pidKey in $ids) {
        try {
            $proc = Get-Process -Id $pidKey -ErrorAction Stop
            $cmdLine = if ($procMap.ContainsKey($pidKey)) { [string]$procMap[$pidKey].CommandLine } else { '' }
            $role = Classify-WebViewRole -ProcessName $proc.ProcessName -CommandLine $cmdLine
            # R3 fail-closed：GetGuiResources 或 OpenProcess 失败时严禁转 0 标 valid，必须记 null 且标 snapshot invalid
            $gui = Read-ProcessGuiResources -Process $proc
            if (-not $gui.valid) {
                $guiValid = $false
            }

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
            if ($guiValid -and $gui.valid) {
                $totalGdi += [int64]$gui.gdiObjects
                $totalUser += [int64]$gui.userObjects
            }

            $rows.Add([pscustomobject]@{
                pid = $pidKey
                name = if ($procMap.ContainsKey($pidKey)) { $procMap[$pidKey].Name } else { '' }
                role = $role
                privateCommitBytes = $commit
                workingSetBytes = $ws
                handles = $handles
                gdiObjects = $gui.gdiObjects
                userObjects = $gui.userObjects
                guiValid = $gui.valid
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
    $nowUtc = [DateTimeOffset]::UtcNow
    return [pscustomobject]@{
        valid = $guiValid
        timestampUtc = $nowUtc.ToString('o')
        timestampUnixMs = $nowUtc.ToUnixTimeMilliseconds()
        totalPrivateCommitBytes = [int64]$totalCommit
        hostPrivateCommitBytes = [int64]$hostCommit
        webviewPrivateCommitBytes = [int64]$webviewCommit
        totalWorkingSetBytes = [int64]$totalWs
        webviewProcessCount = $webviewCount
        processCount = $rows.Count
        handles = [int64]$totalHandles
        gdiObjects = if ($guiValid) { [int64]$totalGdi } else { $null }
        userObjects = if ($guiValid) { [int64]$totalUser } else { $null }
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
    $invalidCount = 0
    $skippedChurn = 0
    $minValidSamples = [math]::Max(1, [int][math]::Floor($DurationSeconds * 0.5))
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt $DurationSeconds) {
        $snap = Get-ProcessTreeSnapshot -RootPid $RootPid -RootCreationDate $RootCreationDate -PluginWebViewDataDir $PluginWebViewDataDir
        if ($null -eq $snap) {
            $skippedChurn++
        } elseif (-not $snap.valid) {
            $invalidCount++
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
        validCount = $samples.Count
        invalidCount = $invalidCount
        skippedChurn = $skippedChurn
        totalInvalidOrSkipped = ($invalidCount + $skippedChurn)
        minValidSamples = $minValidSamples
        complete = ($invalidCount -eq 0 -and $skippedChurn -eq 0 -and $samples.Count -ge $minValidSamples)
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
Write-Host "vPaste 3.0.0 M0-PR4 Windows 受限 WebView 门禁实测 (R6)"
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
$missingPoints = [System.Collections.Generic.List[string]]::new()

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
    if ($c0Sample.samples.Count -eq 0) {
        throw "C0 基线采样点为 0（invalid=$($c0Sample.invalidCount), skipped=$($c0Sample.skippedChurn)），无法建立基线。"
    }
    $c0Commits = @($c0Sample.samples | ForEach-Object { [double]$_.totalPrivateCommitBytes })
    $c0HostCommits = @($c0Sample.samples | ForEach-Object { [double]$_.hostPrivateCommitBytes })
    $c0Base = Resolve-C0Baseline -TotalCommits $c0Commits -HostCommits $c0HostCommits -InvalidCount $c0Sample.invalidCount -SkippedChurnCount $c0Sample.skippedChurn -MinValidSamples $c0Sample.minValidSamples
    $c0Eval = $c0Base.totalEval
    if (-not $c0Base.complete) {
        $missingPoints.Add("c0_baseline_window(valid=$($c0Sample.validCount),invalid=$($c0Sample.invalidCount),skipped=$($c0Sample.skippedChurn))")
    }
    $c0MaxWv = if ($c0Base.complete) { [int]($c0Sample.samples | Measure-Object webviewProcessCount -Maximum).Maximum } else { $null }
    $baseCommitBytes = $c0Base.baseCommitBytes
    $baseHostBytes = $c0Base.baseHostBytes
    Write-Host ("[C0] Base PrivateCommit Median = {0} MiB (MaxWebViewProcs={1}, valid={2}, invalid={3}, skipped={4})" -f $(if ($null -ne $baseCommitBytes) { To-MiB $baseCommitBytes } else { 'INCOMPLETE' }), $c0MaxWv, $c0Sample.validCount, $c0Sample.invalidCount, $c0Sample.skippedChurn)

    # ---------------- C1: 无窗逻辑执行 (20 轮 x 64 KiB, 0 WebView) ----------------
    Write-Host "[C1] 执行无窗文本逻辑基准 (20 轮 x 64 KiB)..."
    $c1Ack = Send-HarnessCommand -Payload @{ action = 'run_c1_headless'; rounds = 20; payloadBytes = 65536 }
    $c1Snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
    $c1MaxWv = if ($null -ne $c1Snap -and $c1Snap.valid) { [int]$c1Snap.webviewProcessCount } else { $missingPoints.Add('c1_snapshot'); $null }
    Write-Host ("[C1] Done totalMs=$($c1Ack.data.totalMs) p95Us=$($c1Ack.data.p95Us) WebViewProcs=$c1MaxWv")

    # ---------------- C2: 单窗声明式 16 组件 + 零外联对抗 + A11y/IME ----------------
    Write-Host "[C2] 打开单窗声明式 16 组件并采样活跃内存 (${ActiveSeconds}s)..."
    $c2ColdAck = Send-HarnessCommand -Payload @{ action = 'open_declarative'; slot = 0; cardCount = 50; textBytes = 20480 }
    $null = Send-HarnessCommand -Payload @{ action = 'interact_declarative'; slot = 0; steps = 12 }
    $c2Active = Sample-ProcessTreeWindow -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf -DurationSeconds $ActiveSeconds
    $c2Observed = @($c2Active.samples | ForEach-Object { [double]$_.totalPrivateCommitBytes })
    $c2Eval = Evaluate-DeltaWindowSamples -ObservedBytes $c2Observed -BaselineBytes $baseCommitBytes -InvalidCount $c2Active.invalidCount -SkippedChurnCount $c2Active.skippedChurn -MinValidSamples $c2Active.minValidSamples
    if (-not $c2Eval.complete) {
        $missingPoints.Add("c2_active_window(valid=$($c2Active.validCount),invalid=$($c2Active.invalidCount),skipped=$($c2Active.skippedChurn),baseNull=$($null -eq $baseCommitBytes))")
        $c2DeltaP95Bytes = $null
        $c2DeltaMedianBytes = $null
        $c2LastRoleBreakdown = $null
    } else {
        $c2DeltaP95Bytes = $c2Eval.p95
        $c2DeltaMedianBytes = $c2Eval.median
        $c2LastRoleBreakdown = ($c2Active.samples | Select-Object -Last 1).byRoleBytes
    }
    Write-Host ("[C2] ColdReadyMs=$($c2ColdAck.data.createToReadyMs) Components=$($c2ColdAck.data.page.componentCount) ActiveDeltaP95={0} MiB" -f $(if ($null -ne $c2DeltaP95Bytes) { To-MiB $c2DeltaP95Bytes } else { 'INCOMPLETE' }))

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
    Write-Host ("[Security] CanaryConnections=$canaryConnections CanaryBytes=$canaryBytes BlockedRes=$($secAck.data.hostCountersDelta.blockedWebResources) BlockedNav=$($secAck.data.hostCountersDelta.blockedNavigations) BlockedNewWin=$($secAck.data.hostCountersDelta.blockedNewWindows) BlockedInvoke=$($secAck.data.hostCountersDelta.blockedTauriInvokes) RejectedBridge=$($secAck.data.hostCountersDelta.rejectedBridgeMessages)")

    # 无障碍焦点环与中文 IME 组合态校验（X 级合成事件）
    Write-Host "[A11y/IME] 执行键盘焦点环、Escape 与中文 IME 组合态合成校验..."
    $a11yAck = Send-HarnessCommand -Payload @{ action = 'run_a11y_ime_check'; slot = 0 }
    Write-Host ("[A11y/IME] FocusLoop=$($a11yAck.data.focusLoopComplete) ($($a11yAck.data.focusVisitedCount)/$($a11yAck.data.focusableCount)) ImeBlocked=$($a11yAck.data.imePrematureSubmitBlocked) ImeCommitted=$($a11yAck.data.imeCommittedSubmits) Esc=$($a11yAck.data.escCaptured)")

    # ---------------- C2-3W: 3 窗声明式并发总增量与边际增量 ----------------
    Write-Host "[C2-3W] 打开第 2、第 3 声明式窗实测 3 窗并发总增量与边际增量..."
    $c2W2Ack = Send-HarnessCommand -Payload @{ action = 'open_declarative'; slot = 1; cardCount = 50; textBytes = 20480 }
    $null = Send-HarnessCommand -Payload @{ action = 'interact_declarative'; slot = 1; steps = 6 }
    Start-Sleep -Seconds 3
    $snap2W = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
    $delta2WBytes = if ($null -ne $snap2W -and $snap2W.valid -and $null -ne $baseCommitBytes) { Compute-DeltaBytes -ObservedBytes ([double]$snap2W.totalPrivateCommitBytes) -BaselineBytes $baseCommitBytes } else { $missingPoints.Add('c2_2w_snapshot'); $null }

    $c2W3Ack = Send-HarnessCommand -Payload @{ action = 'open_declarative'; slot = 2; cardCount = 50; textBytes = 20480 }
    $null = Send-HarnessCommand -Payload @{ action = 'interact_declarative'; slot = 2; steps = 6 }
    $c23wActive = Sample-ProcessTreeWindow -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf -DurationSeconds 12
    $c23wObserved = @($c23wActive.samples | ForEach-Object { [double]$_.totalPrivateCommitBytes })
    $c23wEval = Evaluate-DeltaWindowSamples -ObservedBytes $c23wObserved -BaselineBytes $baseCommitBytes -InvalidCount $c23wActive.invalidCount -SkippedChurnCount $c23wActive.skippedChurn -MinValidSamples $c23wActive.minValidSamples
    if (-not $c23wEval.complete) {
        $missingPoints.Add("c2_3w_window(valid=$($c23wActive.validCount),invalid=$($c23wActive.invalidCount),skipped=$($c23wActive.skippedChurn),baseNull=$($null -eq $baseCommitBytes))")
        $c23wDeltaP95Bytes = $null
    } else {
        $c23wDeltaP95Bytes = $c23wEval.p95
    }
    $marginalW2Bytes = if ($null -ne $delta2WBytes -and $null -ne $c2DeltaP95Bytes) { $delta2WBytes - $c2DeltaP95Bytes } else { $null }
    $marginalW3Bytes = if ($null -ne $c23wDeltaP95Bytes -and $null -ne $delta2WBytes) { $c23wDeltaP95Bytes - $delta2WBytes } else { $null }
    $marginalAvgBytes = if ($null -ne $c23wDeltaP95Bytes -and $null -ne $c2DeltaP95Bytes) { ($c23wDeltaP95Bytes - $c2DeltaP95Bytes) / 2.0 } else { $null }
    Write-Host ("[C2-3W] 3W TotalDeltaP95={0} MiB (avg marginal={1} MiB/窗)" -f $(if ($null -ne $c23wDeltaP95Bytes) { To-MiB $c23wDeltaP95Bytes } else { 'INCOMPLETE' }), $(if ($null -ne $marginalAvgBytes) { To-MiB $marginalAvgBytes } else { 'INCOMPLETE' }))

    # 关闭全部 3 窗并采样 0 / 5 / 15 / 30 / 60s 残差曲线
    Write-Host "[C2-Close] 关闭全部声明式窗并采样 0/5/15/30/${PostCloseWaitSeconds}s 残差曲线..."
    $c2CloseAck = Send-HarnessCommand -Payload @{ action = 'close_window'; all = $true }
    $c2ResidualCurve = [ordered]@{}
    $checkpoints = @(0, 5, 15, 30, $PostCloseWaitSeconds) | Where-Object { $_ -le $PostCloseWaitSeconds } | Select-Object -Unique | Sort-Object
    $closeWatch = [System.Diagnostics.Stopwatch]::StartNew()
    foreach ($cp in $checkpoints) {
        $waitMs = [int]($cp * 1000 - $closeWatch.Elapsed.TotalMilliseconds)
        if ($waitMs -gt 0) { Start-Sleep -Milliseconds $waitMs }
        $snap = $null
        for ($retry = 0; $retry -lt 5 -and ($null -eq $snap -or -not $snap.valid); $retry++) {
            $snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
            if ($null -eq $snap -or -not $snap.valid) { Start-Sleep -Milliseconds 150 }
        }
        $snapValid = ($null -ne $snap -and $snap.valid -and $null -ne $baseCommitBytes)
        if (-not $snapValid) { $missingPoints.Add("c2_residual_t${cp}s") }
        $deltaBytes = if ($snapValid) { Compute-DeltaBytes -ObservedBytes ([double]$snap.totalPrivateCommitBytes) -BaselineBytes $baseCommitBytes } else { $null }
        $deltaMiB = if ($null -ne $deltaBytes) { To-MiB $deltaBytes } else { $null }
        $c2ResidualCurve["t${cp}s"] = [pscustomobject]@{
            seconds = $cp
            valid = $snapValid
            timestampUtc = if ($snapValid) { $snap.timestampUtc } else { [DateTimeOffset]::UtcNow.ToString('o') }
            timestampUnixMs = if ($snapValid) { $snap.timestampUnixMs } else { [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() }
            deltaBytes = if ($null -ne $deltaBytes) { [int64]$deltaBytes } else { $null }
            deltaMiB = $deltaMiB
            totalPrivateCommitBytes = if ($snapValid) { [int64]$snap.totalPrivateCommitBytes } else { $null }
            hostPrivateCommitBytes = if ($snapValid) { [int64]$snap.hostPrivateCommitBytes } else { $null }
            webviewPrivateCommitBytes = if ($snapValid) { [int64]$snap.webviewPrivateCommitBytes } else { $null }
            totalCommitMiB = if ($snapValid) { To-MiB $snap.totalPrivateCommitBytes } else { $null }
            hostCommitMiB = if ($snapValid) { To-MiB $snap.hostPrivateCommitBytes } else { $null }
            webviewCommitMiB = if ($snapValid) { To-MiB $snap.webviewPrivateCommitBytes } else { $null }
            webviewProcessCount = if ($snapValid) { $snap.webviewProcessCount } else { $null }
            handles = if ($snapValid) { $snap.handles } else { $null }
            gdiObjects = if ($snapValid) { $snap.gdiObjects } else { $null }
            userObjects = if ($snapValid) { $snap.userObjects } else { $null }
            byRoleBytes = if ($snapValid) { $snap.byRoleBytes } else { $null }
        }
        Write-Host ("  [C2 Residual t={0}s] delta={1} MiB, webviewProcs={2}" -f $cp, $c2ResidualCurve["t${cp}s"].deltaMiB, $c2ResidualCurve["t${cp}s"].webviewProcessCount)
    }

    # ---------------- C3: 32 MiB/40MP 离线画布预览 + 10.49MP/40MP 双导出 + 5s 宿主回落 + 60s 残差 ----------------
    Write-Host "[C3] 打开 32 MiB/40MP 离线画布 (2048px 预览 + 4 瓦片 + 20 涂鸦 + 5 马赛克)..."
    $c3OpenAck = Send-HarnessCommand -Payload @{ action = 'open_canvas_c3'; width = 8000; height = 5000; previewMaxEdge = 2048 } -TimeoutSeconds 35
    $c3Active = Sample-ProcessTreeWindow -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf -DurationSeconds 12
    $c3WvObserved = @($c3Active.samples | ForEach-Object { [double]$_.webviewPrivateCommitBytes })
    $c3TotalObserved = @($c3Active.samples | ForEach-Object { [double]$_.totalPrivateCommitBytes })
    $c3WvEval = Evaluate-WindowSamples -Values $c3WvObserved -InvalidCount $c3Active.invalidCount -SkippedChurnCount $c3Active.skippedChurn -MinValidSamples $c3Active.minValidSamples
    $c3TotalEval = Evaluate-DeltaWindowSamples -ObservedBytes $c3TotalObserved -BaselineBytes $baseCommitBytes -InvalidCount $c3Active.invalidCount -SkippedChurnCount $c3Active.skippedChurn -MinValidSamples $c3Active.minValidSamples
    if (-not $c3WvEval.complete -or -not $c3TotalEval.complete) {
        $missingPoints.Add("c3_active_window(valid=$($c3Active.validCount),invalid=$($c3Active.invalidCount),skipped=$($c3Active.skippedChurn),baseNull=$($null -eq $baseCommitBytes))")
        $c3WvP95Bytes = $null
        $c3TotalP95Bytes = $null
    } else {
        $c3WvP95Bytes = $c3WvEval.p95
        $c3TotalP95Bytes = $c3TotalEval.p95
    }
    Write-Host ("[C3] CanvasReadyMs=$($c3OpenAck.data.createToReadyMs) Tiles=$($c3OpenAck.data.page.tilesLoaded)/4 WebViewP95={0} MiB TotalDeltaP95={1} MiB" -f $(if ($null -ne $c3WvP95Bytes) { To-MiB $c3WvP95Bytes } else { 'INCOMPLETE' }), $(if ($null -ne $c3TotalP95Bytes) { To-MiB $c3TotalP95Bytes } else { 'INCOMPLETE' }))

    Write-Host "[C3-Export-10MP] 执行 10.49MP (4096x2560) 裁剪参照导出并监测导出后 5s 宿主回落..."
    $c3Export10MpAck = Send-HarnessCommand -Payload @{ action = 'export_canvas_c3'; width = 8000; height = 5000; exportWidth = 4096; exportHeight = 2560 } -TimeoutSeconds 45
    Start-Sleep -Seconds 5
    $c3Post10Snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
    $c3HostDelta5s10MpBytes = if ($null -ne $c3Post10Snap -and $c3Post10Snap.valid -and $null -ne $baseHostBytes) { Compute-DeltaBytes -ObservedBytes ([double]$c3Post10Snap.hostPrivateCommitBytes) -BaselineBytes $baseHostBytes } else { $missingPoints.Add('c3_post_export_10mp'); $null }
    Write-Host ("[C3-Export-10MP] Exported=$($c3Export10MpAck.data.exportedWidth)x$($c3Export10MpAck.data.exportedHeight) ($($c3Export10MpAck.data.exportedMegapixels) MP, $($c3Export10MpAck.data.encodedBytes) B, $($c3Export10MpAck.data.elapsedMs) ms) HostDeltaAfter5s={0} MiB" -f $(if ($null -ne $c3HostDelta5s10MpBytes) { To-MiB $c3HostDelta5s10MpBytes } else { 'INCOMPLETE' }))

    Write-Host "[C3-Export-40MP] 执行真 40MP (8000x5000) 全尺寸合成导出并监测导出后 5s 宿主回落..."
    $c3Export40MpAck = Send-HarnessCommand -Payload @{ action = 'export_canvas_c3'; width = 8000; height = 5000 } -TimeoutSeconds 90
    Start-Sleep -Seconds 5
    $c3Post40Snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
    $c3HostDelta5s40MpBytes = if ($null -ne $c3Post40Snap -and $c3Post40Snap.valid -and $null -ne $baseHostBytes) { Compute-DeltaBytes -ObservedBytes ([double]$c3Post40Snap.hostPrivateCommitBytes) -BaselineBytes $baseHostBytes } else { $missingPoints.Add('c3_post_export_40mp'); $null }
    Write-Host ("[C3-Export-40MP] Exported=$($c3Export40MpAck.data.exportedWidth)x$($c3Export40MpAck.data.exportedHeight) ($($c3Export40MpAck.data.exportedMegapixels) MP, $($c3Export40MpAck.data.encodedBytes) B, $($c3Export40MpAck.data.elapsedMs) ms) HostDeltaAfter5s={0} MiB" -f $(if ($null -ne $c3HostDelta5s40MpBytes) { To-MiB $c3HostDelta5s40MpBytes } else { 'INCOMPLETE' }))

    Write-Host "[C3-Close] 关闭画布窗并采样 0/5/15/30/${PostCloseWaitSeconds}s 残差曲线..."
    $c3CloseAck = Send-HarnessCommand -Payload @{ action = 'close_window' }
    $c3ResidualCurve = [ordered]@{}
    $c3Watch = [System.Diagnostics.Stopwatch]::StartNew()
    foreach ($cp in $checkpoints) {
        $waitMs = [int]($cp * 1000 - $c3Watch.Elapsed.TotalMilliseconds)
        if ($waitMs -gt 0) { Start-Sleep -Milliseconds $waitMs }
        $snap = $null
        for ($retry = 0; $retry -lt 5 -and ($null -eq $snap -or -not $snap.valid); $retry++) {
            $snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
            if ($null -eq $snap -or -not $snap.valid) { Start-Sleep -Milliseconds 150 }
        }
        $snapValid = ($null -ne $snap -and $snap.valid -and $null -ne $baseCommitBytes)
        if (-not $snapValid) { $missingPoints.Add("c3_residual_t${cp}s") }
        $deltaBytes = if ($snapValid) { Compute-DeltaBytes -ObservedBytes ([double]$snap.totalPrivateCommitBytes) -BaselineBytes $baseCommitBytes } else { $null }
        $deltaMiB = if ($null -ne $deltaBytes) { To-MiB $deltaBytes } else { $null }
        $c3ResidualCurve["t${cp}s"] = [pscustomobject]@{
            seconds = $cp
            valid = $snapValid
            timestampUtc = if ($snapValid) { $snap.timestampUtc } else { [DateTimeOffset]::UtcNow.ToString('o') }
            timestampUnixMs = if ($snapValid) { $snap.timestampUnixMs } else { [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() }
            deltaBytes = if ($null -ne $deltaBytes) { [int64]$deltaBytes } else { $null }
            deltaMiB = $deltaMiB
            totalPrivateCommitBytes = if ($snapValid) { [int64]$snap.totalPrivateCommitBytes } else { $null }
            hostPrivateCommitBytes = if ($snapValid) { [int64]$snap.hostPrivateCommitBytes } else { $null }
            webviewPrivateCommitBytes = if ($snapValid) { [int64]$snap.webviewPrivateCommitBytes } else { $null }
            totalCommitMiB = if ($snapValid) { To-MiB $snap.totalPrivateCommitBytes } else { $null }
            hostCommitMiB = if ($snapValid) { To-MiB $snap.hostPrivateCommitBytes } else { $null }
            webviewCommitMiB = if ($snapValid) { To-MiB $snap.webviewPrivateCommitBytes } else { $null }
            webviewProcessCount = if ($snapValid) { $snap.webviewProcessCount } else { $null }
            handles = if ($snapValid) { $snap.handles } else { $null }
            gdiObjects = if ($snapValid) { $snap.gdiObjects } else { $null }
            userObjects = if ($snapValid) { $snap.userObjects } else { $null }
        }
        Write-Host ("  [C3 Residual t={0}s] delta={1} MiB, webviewProcs={2}" -f $cp, $c3ResidualCurve["t${cp}s"].deltaMiB, $c3ResidualCurve["t${cp}s"].webviewProcessCount)
    }

    # ---------------- C4: 连续 50 轮开闭循环 + 第 50 轮后自然回收 60s 残差曲线 ----------------
    Write-Host "[C4] 执行连续 ${CycleRounds} 轮开闭循环（记录热启耗时、每轮末绝对时间戳与原始字节/句柄）..."
    $c4Rounds = [System.Collections.Generic.List[object]]::new()
    $warmReadyList = [System.Collections.Generic.List[double]]::new()
    $c4FinalCloseWatch = $null
    for ($r = 1; $r -le $CycleRounds; $r++) {
        $openAck = Send-HarnessCommand -Payload @{ action = 'open_declarative'; slot = 0; cardCount = 50; textBytes = 20480 }
        $null = Send-HarnessCommand -Payload @{ action = 'interact_declarative'; slot = 0; steps = 4 }
        $null = Send-HarnessCommand -Payload @{ action = 'close_window'; slot = 0 }
        if ($r -eq $CycleRounds) {
            # 第 50 轮关闭瞬间立即启动自然回收计时器（严禁立即 shutdown）
            $c4FinalCloseWatch = [System.Diagnostics.Stopwatch]::StartNew()
        }
        Start-Sleep -Milliseconds 600
        $snap = $null
        for ($retry = 0; $retry -lt 5 -and ($null -eq $snap -or -not $snap.valid); $retry++) {
            $snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
            if ($null -eq $snap -or -not $snap.valid) { Start-Sleep -Milliseconds 150 }
        }
        $readyMs = [double]$openAck.data.createToReadyMs
        if ($r -ge 2) { $warmReadyList.Add($readyMs) }
        if ($null -eq $snap -or -not $snap.valid -or $null -eq $baseCommitBytes) {
            $missingPoints.Add("c4_round_$r")
            $nowUtc = [DateTimeOffset]::UtcNow
            $c4Rounds.Add([pscustomobject]@{
                round = $r
                valid = $false
                timestampUtc = $nowUtc.ToString('o')
                timestampUnixMs = $nowUtc.ToUnixTimeMilliseconds()
                reused = [bool]$openAck.data.reused
                createToReadyMs = $readyMs
                totalPrivateCommitBytes = $null
                hostPrivateCommitBytes = $null
                webviewPrivateCommitBytes = $null
                deltaBytes = $null
                totalCommitMiB = $null
                deltaMiB = $null
                webviewProcessCount = $null
                handles = $null
                gdiObjects = $null
                userObjects = $null
            })
        } else {
            $c4DeltaBytes = Compute-DeltaBytes -ObservedBytes ([double]$snap.totalPrivateCommitBytes) -BaselineBytes $baseCommitBytes
            $c4Rounds.Add([pscustomobject]@{
                round = $r
                valid = $true
                timestampUtc = $snap.timestampUtc
                timestampUnixMs = $snap.timestampUnixMs
                reused = [bool]$openAck.data.reused
                createToReadyMs = $readyMs
                totalPrivateCommitBytes = [int64]$snap.totalPrivateCommitBytes
                hostPrivateCommitBytes = [int64]$snap.hostPrivateCommitBytes
                webviewPrivateCommitBytes = [int64]$snap.webviewPrivateCommitBytes
                deltaBytes = [int64]$c4DeltaBytes
                totalCommitMiB = To-MiB $snap.totalPrivateCommitBytes
                deltaMiB = To-MiB $c4DeltaBytes
                webviewProcessCount = $snap.webviewProcessCount
                handles = $snap.handles
                gdiObjects = $snap.gdiObjects
                userObjects = $snap.userObjects
            })
        }
        if ($r % 10 -eq 0 -or $r -eq 1) {
            $cur = $c4Rounds[$r - 1]
            Write-Host ("  [C4 Round {0}/{1}] valid={2} readyMs={3} delta={4} MiB handles={5} gdi={6} user={7} wvProcs={8}" -f $r, $CycleRounds, $cur.valid, $readyMs, $cur.deltaMiB, $cur.handles, $cur.gdiObjects, $cur.userObjects, $cur.webviewProcessCount)
        }
    }

    # P1（R6）：第 50 轮关闭后严禁立即 shutdown，等待完整自然回收周期并采集 0/5/15/30/60s 残差曲线
    Write-Host "[C4-PostClose] 等待第 ${CycleRounds} 轮后自然回收并采样 0/5/15/30/${PostCloseWaitSeconds}s 残差曲线..."
    if ($null -eq $c4FinalCloseWatch) {
        $c4FinalCloseWatch = [System.Diagnostics.Stopwatch]::StartNew()
    }
    $c4PostResidualCurve = [ordered]@{}
    foreach ($cp in $checkpoints) {
        $waitMs = [int]($cp * 1000 - $c4FinalCloseWatch.Elapsed.TotalMilliseconds)
        if ($waitMs -gt 0) { Start-Sleep -Milliseconds $waitMs }
        $snap = $null
        for ($retry = 0; $retry -lt 5 -and ($null -eq $snap -or -not $snap.valid); $retry++) {
            $snap = Get-ProcessTreeSnapshot -RootPid $rootPid -RootCreationDate $rootCreation -PluginWebViewDataDir $wv2Udf
            if ($null -eq $snap -or -not $snap.valid) { Start-Sleep -Milliseconds 150 }
        }
        $snapValid = ($null -ne $snap -and $snap.valid -and $null -ne $baseCommitBytes)
        if (-not $snapValid) { $missingPoints.Add("c4_post_residual_t${cp}s") }
        $deltaBytes = if ($snapValid) { Compute-DeltaBytes -ObservedBytes ([double]$snap.totalPrivateCommitBytes) -BaselineBytes $baseCommitBytes } else { $null }
        $deltaMiB = if ($null -ne $deltaBytes) { To-MiB $deltaBytes } else { $null }
        $c4PostResidualCurve["t${cp}s"] = [pscustomobject]@{
            seconds = $cp
            valid = $snapValid
            timestampUtc = if ($snapValid) { $snap.timestampUtc } else { [DateTimeOffset]::UtcNow.ToString('o') }
            timestampUnixMs = if ($snapValid) { $snap.timestampUnixMs } else { [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() }
            deltaBytes = if ($null -ne $deltaBytes) { [int64]$deltaBytes } else { $null }
            deltaMiB = $deltaMiB
            totalPrivateCommitBytes = if ($snapValid) { [int64]$snap.totalPrivateCommitBytes } else { $null }
            hostPrivateCommitBytes = if ($snapValid) { [int64]$snap.hostPrivateCommitBytes } else { $null }
            webviewPrivateCommitBytes = if ($snapValid) { [int64]$snap.webviewPrivateCommitBytes } else { $null }
            totalCommitMiB = if ($snapValid) { To-MiB $snap.totalPrivateCommitBytes } else { $null }
            hostCommitMiB = if ($snapValid) { To-MiB $snap.hostPrivateCommitBytes } else { $null }
            webviewCommitMiB = if ($snapValid) { To-MiB $snap.webviewPrivateCommitBytes } else { $null }
            webviewProcessCount = if ($snapValid) { $snap.webviewProcessCount } else { $null }
            handles = if ($snapValid) { $snap.handles } else { $null }
            gdiObjects = if ($snapValid) { $snap.gdiObjects } else { $null }
            userObjects = if ($snapValid) { $snap.userObjects } else { $null }
        }
        Write-Host ("  [C4 Post-50 Residual t={0}s] delta={1} MiB, webviewProcs={2}" -f $cp, $c4PostResidualCurve["t${cp}s"].deltaMiB, $c4PostResidualCurve["t${cp}s"].webviewProcessCount)
    }

    $c4Eval = Evaluate-C4Series -Rounds $c4Rounds.ToArray() -ExpectedRounds $CycleRounds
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

$telemetrySrc = Join-Path $ProfileDir 'telemetry.jsonl'
$telemetryDst = Join-Path $OutputDir 'telemetry.jsonl'
if (Test-Path -LiteralPath $telemetrySrc) {
    Copy-Item -LiteralPath $telemetrySrc -Destination $telemetryDst -Force
}

# ---------------- 对照 Master RFC v1 D8 全部 16 项预注册红线判定（缺测必判 INCOMPLETE / FAIL） ----------------
$c2Residual60MiB = $c2ResidualCurve["t${PostCloseWaitSeconds}s"].deltaMiB
$c3Residual60MiB = $c3ResidualCurve["t${PostCloseWaitSeconds}s"].deltaMiB
$c4Residual60MiB = $c4PostResidualCurve["t${PostCloseWaitSeconds}s"].deltaMiB
$allC2ResValid = (@($checkpoints | Where-Object { $c2ResidualCurve["t${_}s"].valid -ne $true }).Count -eq 0)
$allC3ResValid = (@($checkpoints | Where-Object { $c3ResidualCurve["t${_}s"].valid -ne $true }).Count -eq 0)
$allC4ResValid = (@($checkpoints | Where-Object { $c4PostResidualCurve["t${_}s"].valid -ne $true }).Count -eq 0)
$totalWindowInvalidCount = $c0Sample.invalidCount + $c2Active.invalidCount + $c23wActive.invalidCount + $c3Active.invalidCount
$totalWindowSkippedChurn = $c0Sample.skippedChurn + $c2Active.skippedChurn + $c23wActive.skippedChurn + $c3Active.skippedChurn
$measurementComplete = ($missingPoints.Count -eq 0 -and $totalWindowInvalidCount -eq 0 -and $totalWindowSkippedChurn -eq 0 -and $c4Eval.complete -and $allC2ResValid -and $allC3ResValid -and $allC4ResValid)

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
    measurement_completeness = [pscustomobject]@{
        threshold = "All checkpoints valid + C4 ${CycleRounds}/${CycleRounds} non-null"
        observed = if ($measurementComplete) { "COMPLETE (C4 $($c4Eval.validRounds)/$CycleRounds, 0 missing points)" } else { "INCOMPLETE (C4 $($c4Eval.validRounds)/$CycleRounds, missing: $($missingPoints -join ', '))" }
        pass = $measurementComplete
    }
    c0_zero_webview = [pscustomobject]@{
        threshold = '0 WebView processes'
        observed = if ($null -ne $c0MaxWv) { "$c0MaxWv" } else { "INCOMPLETE (invalid=$($c0Sample.invalidCount), skipped=$($c0Sample.skippedChurn))" }
        pass = ($null -ne $c0MaxWv -and $c0MaxWv -eq 0)
    }
    c1_headless_zero_webview = [pscustomobject]@{
        threshold = '0 WebView processes'
        observed = if ($null -ne $c1MaxWv) { "$c1MaxWv" } else { 'INCOMPLETE (snapshot missing)' }
        pass = ($null -ne $c1MaxWv -and $c1MaxWv -eq 0)
    }
    c2_single_window_active_delta_p95 = [pscustomobject]@{
        threshold = '<= 40 MiB'
        observed = if ($null -ne $c2DeltaP95Bytes) { "$(To-MiB $c2DeltaP95Bytes) MiB" } else { 'INCOMPLETE' }
        pass = ($null -ne $c2DeltaP95Bytes -and (To-MiB $c2DeltaP95Bytes) -le 40.0)
    }
    c2_warm_ready_p95 = [pscustomobject]@{
        threshold = '<= 150 ms'
        observed = if ($null -ne $warmReadyP95) { "$warmReadyP95 ms (P50=$warmReadyP50 ms, Cold=$($c2ColdAck.data.createToReadyMs) ms)" } else { 'INCOMPLETE' }
        pass = ($null -ne $warmReadyP95 -and $warmReadyP95 -le 150.0)
    }
    c2_3w_total_delta_p95 = [pscustomobject]@{
        threshold = '<= 90 MiB'
        observed = if ($null -ne $c23wDeltaP95Bytes) { "$(To-MiB $c23wDeltaP95Bytes) MiB" } else { 'INCOMPLETE' }
        pass = ($null -ne $c23wDeltaP95Bytes -and (To-MiB $c23wDeltaP95Bytes) -le 90.0)
    }
    c2_3w_marginal_per_window = [pscustomobject]@{
        threshold = '<= 25 MiB/窗'
        observed = if ($null -ne $marginalAvgBytes -and $null -ne $marginalW2Bytes -and $null -ne $marginalW3Bytes) { "$(To-MiB $marginalAvgBytes) MiB/窗 (W2=$(To-MiB $marginalW2Bytes), W3=$(To-MiB $marginalW3Bytes))" } else { 'INCOMPLETE' }
        pass = ($null -ne $marginalAvgBytes -and (To-MiB $marginalAvgBytes) -le 25.0)
    }
    c3_canvas_webview_p95 = [pscustomobject]@{
        threshold = '<= 80 MiB'
        observed = if ($null -ne $c3WvP95Bytes -and $null -ne $c3TotalP95Bytes) { "$(To-MiB $c3WvP95Bytes) MiB (TotalDeltaP95=$(To-MiB $c3TotalP95Bytes) MiB)" } else { 'INCOMPLETE' }
        pass = ($null -ne $c3WvP95Bytes -and (To-MiB $c3WvP95Bytes) -le 80.0)
    }
    c3_host_reclaim_after_export_5s = [pscustomobject]@{
        threshold = '<= +5 MiB (40MP full-res export + 5s)'
        observed = if ($null -ne $c3HostDelta5s40MpBytes -and $null -ne $c3HostDelta5s10MpBytes) { "40MP=$(To-MiB $c3HostDelta5s40MpBytes) MiB (10.49MP=$(To-MiB $c3HostDelta5s10MpBytes) MiB)" } else { 'INCOMPLETE' }
        pass = ($null -ne $c3HostDelta5s40MpBytes -and (To-MiB $c3HostDelta5s40MpBytes) -le 5.0)
    }
    c2_post_close_60s_residual = [pscustomobject]@{
        threshold = '<= 10 MiB (all checkpoints valid)'
        observed = if ($allC2ResValid -and $null -ne $c2Residual60MiB) { "$c2Residual60MiB MiB" } else { 'INCOMPLETE' }
        pass = ($allC2ResValid -and $null -ne $c2Residual60MiB -and [double]$c2Residual60MiB -le 10.0)
    }
    c3_post_close_60s_residual = [pscustomobject]@{
        threshold = '<= 10 MiB (all checkpoints valid)'
        observed = if ($allC3ResValid -and $null -ne $c3Residual60MiB) { "$c3Residual60MiB MiB" } else { 'INCOMPLETE' }
        pass = ($allC3ResValid -and $null -ne $c3Residual60MiB -and [double]$c3Residual60MiB -le 10.0)
    }
    c4_50round_slope_and_ci95 = [pscustomobject]@{
        threshold = 'slope <= +0.1 MiB/轮 AND 95% CI low <= 0 (50/50 valid)'
        observed = $c4Eval.slopeObserved
        pass = $c4Eval.slopeGatePass
    }
    c4_post_50round_60s_residual = [pscustomobject]@{
        threshold = '<= 10 MiB (natural post-50 reclaim, all checkpoints valid)'
        observed = if ($allC4ResValid -and $null -ne $c4Residual60MiB) { "$c4Residual60MiB MiB" } else { 'INCOMPLETE' }
        pass = ($allC4ResValid -and $null -ne $c4Residual60MiB -and [double]$c4Residual60MiB -le 10.0)
    }
    c4_handle_gdi_user_non_monotonic = [pscustomobject]@{
        threshold = 'non-strictly-increasing AND (tail slope <= 0 OR 95% CI low <= 0) for Handles/GDI/USER'
        observed = $c4Eval.resourceObserved
        pass = $c4Eval.resourceGatePass
    }
    security_zero_outbound_and_isolation = [pscustomobject]@{
        threshold = '0 connections, 0 bytes outbound, 100% blocked (observed endpoints)'
        observed = "conn=$canaryConnections, bytes=$canaryBytes, blockedRes=$($secAck.data.hostCountersDelta.blockedWebResources), blockedNav=$($secAck.data.hostCountersDelta.blockedNavigations), blockedNewWin=$($secAck.data.hostCountersDelta.blockedNewWindows), blockedInvoke=$($secAck.data.hostCountersDelta.blockedTauriInvokes), rejBridge=$($secAck.data.hostCountersDelta.rejectedBridgeMessages)"
        pass = $zeroOutboundPass
    }
    a11y_keyboard_and_ime = [pscustomobject]@{
        threshold = 'Synthetic X-level: focus loop 100%, IME Enter blocked during composition, Esc captured'
        observed = "focus=$($a11yAck.data.focusVisitedCount)/$($a11yAck.data.focusableCount), imeBlocked=$($a11yAck.data.imePrematureSubmitBlocked), imeCommit=$($a11yAck.data.imeCommittedSubmits), esc=$($a11yAck.data.escCaptured)"
        pass = $a11yPass
    }
}

$failedGates = @($gates.Keys | Where-Object { -not $gates[$_].pass })
$overallPass = ($failedGates.Count -eq 0)

    $mitigationAdvice = if (-not $measurementComplete) {
    "测量数据不完整（INCOMPLETE：$($missingPoints -join ', ')），必须重跑完整采样，禁止依据残缺数据签字。"
} elseif ($overallPass) {
    "当前策略 ($ReclaimMode) 全部 16 项预注册红线 PASS，可直接作为 Windows M2 正式基线。"
} elseif (-not $gates.security_zero_outbound_and_isolation.pass -or -not $gates.c0_zero_webview.pass -or -not $gates.c1_headless_zero_webview.pass) {
    "触发一票否决安全/零感红线，禁止进入 M2，须先修复隔离边界后再复测。"
} elseif (-not $gates.c2_post_close_60s_residual.pass -or -not $gates.c3_post_close_60s_residual.pass -or -not $gates.c4_post_50round_60s_residual.pass -or -not $gates.c4_50round_slope_and_ci95.pass) {
    if ($ReclaimMode -eq 'destroy' -and -not $LowMemArgs) {
        "60s 残差或 50 轮斜率超标：按 D8 预案先对比 Level 2 (-ReclaimMode idle-30s) 与 Level 3 (-LowMemArgs)；若仍 >10 MiB 则升级 Level 4。"
    } else {
        "启用 Level 2/3 后 60s 残差或 50 轮斜率仍超标：按 D8 预案评估 Level 4（独立无特权外置插件视图子进程 + Job Object 强杀回收）。"
    }
} elseif (-not $gates.c2_warm_ready_p95.pass) {
    "热启 P95 超过 150 ms：按 D8 预案评估 Level 2（单共享受限空壳复用 + 30s 闲置硬销毁）。"
} elseif (-not $gates.c2_single_window_active_delta_p95.pass -or -not $gates.c2_3w_total_delta_p95.pass -or -not $gates.c3_canvas_webview_p95.pass) {
    "活跃期私有提交超出预注册预算：已观测到该机 WebView2 6 进程私有提交基座，保留 FAIL 原状供架构评审（可评估单受限 WebView 多标签收敛或下轮预注册基线）。"
} else {
    "存在未通过门禁项 ($($failedGates -join ', '))，请按详细指标排查后复测。"
}

$reportObj = [ordered]@{
    schemaVersion = 'm0-pr4-webview-gate-v3'
    generatedAtUtc = [DateTime]::UtcNow.ToString('o')
    platform = 'windows'
    metricTool = 'Get-Process.PrivateMemorySize64 + Win32_Process + GetGuiResources'
    metricDefinition = 'Complete process-tree Private Commit bytes (zero-fill strictly forbidden)'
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
    measurementComplete = $measurementComplete
    missingPoints = @($missingPoints)
    overallPass = $overallPass
    failedGates = $failedGates
    mitigationRecommendation = $mitigationAdvice
    gates = $gates
    metrics = [ordered]@{
        c0 = [ordered]@{
            durationSeconds = $BaselineSeconds
            sampleCount = $c0Sample.samples.Count
            invalidCount = $c0Sample.invalidCount
            skippedChurn = $c0Sample.skippedChurn
            complete = $c0Base.complete
            basePrivateCommitBytes = if ($null -ne $baseCommitBytes) { [int64]$baseCommitBytes } else { $null }
            baseHostCommitBytes = if ($null -ne $baseHostBytes) { [int64]$baseHostBytes } else { $null }
            basePrivateCommitMiB = if ($null -ne $baseCommitBytes) { To-MiB $baseCommitBytes } else { $null }
            baseHostCommitMiB = if ($null -ne $baseHostBytes) { To-MiB $baseHostBytes } else { $null }
            maxWebviewProcessCount = $c0MaxWv
            frames = @($c0Sample.samples | ForEach-Object { Format-FrameRecord -Snapshot $_ -BaselineBytes $baseCommitBytes })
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
            sampleCount = $c2Active.validCount
            invalidCount = $c2Active.invalidCount
            skippedChurn = $c2Active.skippedChurn
            complete = $c2Eval.complete
            activeDeltaMedianBytes = if ($null -ne $c2DeltaMedianBytes) { [int64]$c2DeltaMedianBytes } else { $null }
            activeDeltaP95Bytes = if ($null -ne $c2DeltaP95Bytes) { [int64]$c2DeltaP95Bytes } else { $null }
            activeDeltaMedianMiB = if ($null -ne $c2DeltaMedianBytes) { To-MiB $c2DeltaMedianBytes } else { $null }
            activeDeltaP95MiB = if ($null -ne $c2DeltaP95Bytes) { To-MiB $c2DeltaP95Bytes } else { $null }
            activeRoleBreakdownBytes = $c2LastRoleBreakdown
            frames = @($c2Active.samples | ForEach-Object { Format-FrameRecord -Snapshot $_ -BaselineBytes $baseCommitBytes })
            closeAck = $c2CloseAck.data
            residualCurve = $c2ResidualCurve
        }
        c2_3w = [ordered]@{
            w2ReadyMs = $c2W2Ack.data.createToReadyMs
            w3ReadyMs = $c2W3Ack.data.createToReadyMs
            sampleCount = $c23wActive.validCount
            invalidCount = $c23wActive.invalidCount
            skippedChurn = $c23wActive.skippedChurn
            complete = $c23wEval.complete
            twoWindowDeltaMiB = if ($null -ne $delta2WBytes) { To-MiB $delta2WBytes } else { $null }
            threeWindowDeltaP95Bytes = if ($null -ne $c23wDeltaP95Bytes) { [int64]$c23wDeltaP95Bytes } else { $null }
            threeWindowDeltaP95MiB = if ($null -ne $c23wDeltaP95Bytes) { To-MiB $c23wDeltaP95Bytes } else { $null }
            marginalW2MiB = if ($null -ne $marginalW2Bytes) { To-MiB $marginalW2Bytes } else { $null }
            marginalW3MiB = if ($null -ne $marginalW3Bytes) { To-MiB $marginalW3Bytes } else { $null }
            marginalAvgMiB = if ($null -ne $marginalAvgBytes) { To-MiB $marginalAvgBytes } else { $null }
            frames = @($c23wActive.samples | ForEach-Object { Format-FrameRecord -Snapshot $_ -BaselineBytes $baseCommitBytes })
        }
        c3 = [ordered]@{
            open = $c3OpenAck.data
            sampleCount = $c3Active.validCount
            invalidCount = $c3Active.invalidCount
            skippedChurn = $c3Active.skippedChurn
            complete = ($c3WvEval.complete -and $c3TotalEval.complete)
            webviewActiveP95Bytes = if ($null -ne $c3WvP95Bytes) { [int64]$c3WvP95Bytes } else { $null }
            totalActiveDeltaP95Bytes = if ($null -ne $c3TotalP95Bytes) { [int64]$c3TotalP95Bytes } else { $null }
            webviewActiveP95MiB = if ($null -ne $c3WvP95Bytes) { To-MiB $c3WvP95Bytes } else { $null }
            totalActiveDeltaP95MiB = if ($null -ne $c3TotalP95Bytes) { To-MiB $c3TotalP95Bytes } else { $null }
            frames = @($c3Active.samples | ForEach-Object { Format-FrameRecord -Snapshot $_ -BaselineBytes $baseCommitBytes })
            export10Mp = $c3Export10MpAck.data
            hostDeltaAfterExport5s10MpMiB = if ($null -ne $c3HostDelta5s10MpBytes) { To-MiB $c3HostDelta5s10MpBytes } else { $null }
            export40Mp = $c3Export40MpAck.data
            hostDeltaAfterExport5s40MpMiB = if ($null -ne $c3HostDelta5s40MpBytes) { To-MiB $c3HostDelta5s40MpBytes } else { $null }
            closeAck = $c3CloseAck.data
            residualCurve = $c3ResidualCurve
        }
        c4 = [ordered]@{
            totalRounds = $CycleRounds
            validRounds = $c4Eval.validRounds
            missingRounds = $c4Eval.missingRounds
            complete = $c4Eval.complete
            tailRegression = $c4Eval.tailRegression
            handlesSlope = $c4Eval.handlesSlope
            gdiSlope = $c4Eval.gdiSlope
            userSlope = $c4Eval.userSlope
            handlesTrend = $c4Eval.handlesTrend
            gdiTrend = $c4Eval.gdiTrend
            userTrend = $c4Eval.userTrend
            rounds = $c4Rounds
            postResidualCurve = $c4PostResidualCurve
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

$mdLines = [System.Collections.Generic.List[string]]::new()
$mdLines.Add("# vPaste 3.0.0 M0-PR4 Windows Release 受限 WebView 门禁实测报告 (R6)")
$mdLines.Add("")
$mdLines.Add("- **生成时间 (UTC)**：$($reportObj.generatedAtUtc)")
$mdLines.Add("- **操作系统**：$($reportObj.os) ($($reportObj.arch))")
$mdLines.Add("- **采集口径**：``$($reportObj.metricTool)``（严禁缺测填 0）")
$mdLines.Add("- **Git SHA**：``$gitSha``")
$mdLines.Add("- **受测二进制**：``$exePath``")
$mdLines.Add("- **SHA-256**：``$binarySha256``")
$mdLines.Add("- **回收策略**：``$ReclaimMode``（idle=${IdleReclaimSeconds}s, lowMemArgs=$($LowMemArgs.IsPresent), winuiInitialized=$($readyInfo.winuiInitialized)）")
$mdLines.Add("- **采样完整性**：**$(if ($measurementComplete) { "COMPLETE ($($c4Eval.validRounds)/$CycleRounds)" } else { "INCOMPLETE" })**")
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
$mdLines.Add("## C3 大图导出对比（10.49MP 裁剪参照 vs 真 40MP 全尺寸）")
$mdLines.Add("")
$mdLines.Add("| 导出档位 | 导出分辨率 | 像素量 | PNG 字节 | 导出+回读耗时 | 导出后 5s 宿主增量 |")
$mdLines.Add("| :--- | :--- | ---: | ---: | ---: | ---: |")
$mdLines.Add("| 10.49MP 裁剪参照 | $($c3Export10MpAck.data.exportedWidth)x$($c3Export10MpAck.data.exportedHeight) | $($c3Export10MpAck.data.exportedMegapixels) MP | $($c3Export10MpAck.data.encodedBytes) B | $($c3Export10MpAck.data.elapsedMs) ms | $($reportObj.metrics.c3.hostDeltaAfterExport5s10MpMiB) MiB |")
$mdLines.Add("| **真 40MP 全尺寸** | **$($c3Export40MpAck.data.exportedWidth)x$($c3Export40MpAck.data.exportedHeight)** | **$($c3Export40MpAck.data.exportedMegapixels) MP** | **$($c3Export40MpAck.data.encodedBytes) B** | **$($c3Export40MpAck.data.elapsedMs) ms** | **$($reportObj.metrics.c3.hostDeltaAfterExport5s40MpMiB) MiB** |")

Set-Content -LiteralPath $mdPath -Value ($mdLines -join "`n") -Encoding UTF8

$exitCode = Resolve-GateExitCode -MeasurementComplete $measurementComplete -FailedGates $failedGates -AllowActiveBaselineFail ($AllowActiveBaselineFail.IsPresent)
Write-Host "================================================================="
Write-Host "实测完成！完整性: $(if ($measurementComplete) { 'COMPLETE' } else { 'INCOMPLETE' }) | 总判定: $(if ($overallPass) { 'PASS' } else { 'FAIL (' + ($failedGates -join ', ') + ')' }) | ExitCode: $exitCode"
Write-Host "JSON 报告 : $jsonPath"
Write-Host "MD 报告   : $mdPath"
Write-Host "遥测日志  : $telemetryDst"
Write-Host "缓解建议  : $mitigationAdvice"
Write-Host "================================================================="
exit $exitCode
