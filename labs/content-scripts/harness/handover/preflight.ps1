# P13-01: read-only preflight for the lab on Windows (native MSVC), Windows PowerShell 5.1 or 7.
# Saved as UTF-8 with a byte-order mark so Windows PowerShell 5.1 reads the Chinese text correctly.
#   powershell -ExecutionPolicy Bypass -File harness\handover\preflight.ps1 [-Lab <dir>] [-Out <file.tsv>]
# Same check ids as preflight.sh. Installs nothing, changes no setting, writes nothing except
# the optional -Out file (refused inside the lab). Exit 0: no FAIL; 1: at least one FAIL.
# NOT RUN in the cloud (no Windows there): the first Windows run is part of the hand-over.
param([string]$Lab = "", [string]$Out = "")
$ErrorActionPreference = "Continue"
if ($Lab -eq "") { $Lab = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path }
$rows = New-Object System.Collections.ArrayList
function Row($id, $item, $status, $detail, $hint) { [void]$rows.Add(@($id, $item, $status, $detail, $hint)) }
function Have($name) { return [bool](Get-Command $name -ErrorAction SilentlyContinue) }
function VerGe($a, $b) { try { return ([version]$a) -ge ([version]$b) } catch { return $false } }

# ---- platform
$arch = $env:PROCESSOR_ARCHITECTURE
Row "P00" "平台" "OK" ("Windows " + [System.Environment]::OSVersion.Version + " " + $arch) "原生 Windows；WSL 的结果只算 Linux 证据"

# ---- toolchain
if ((Have "rustc") -and (Have "cargo")) {
  $rv = ((& rustc --version) -split " ")[1]
  $hostLine = (& rustc -vV | Select-String "^host:").ToString(); $triple = ($hostLine -split " ")[1]
  if (VerGe $rv "1.91.0") { Row "T01" "Rust 工具链" "OK" "rustc $rv，host $triple" "" } else { Row "T01" "Rust 工具链" "FAIL" "rustc $rv，host $triple" "工作区要求 rustc ≥ 1.91：rustup update stable（本脚本不代装）" }
  if (-not $triple.EndsWith("-msvc")) { Row "T01b" "目标三元组" "FAIL" $triple "Windows 必须用 x86_64-pc-windows-msvc：rustup default stable-x86_64-pc-windows-msvc" }
} else { Row "T01" "Rust 工具链" "FAIL" "找不到 rustc 或 cargo" "安装 rustup 稳定版后重开终端；本脚本不代装" }
$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
if (Have "cl") { Row "T02" "C 编译器" "OK" "cl 在 PATH 上" "" }
elseif (Test-Path $vswhere) {
  $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
  if ($vs) { Row "T02" "C 编译器" "OK" "MSVC 生成工具：$vs" "cargo 会自行找到它；不必进开发者终端" } else { Row "T02" "C 编译器" "FAIL" "装了 Visual Studio 安装器但没有 C++ 生成工具" "在安装器里勾选“使用 C++ 的桌面开发”（需要你本人确认安装）" }
} else { Row "T02" "C 编译器" "FAIL" "找不到 MSVC" "安装 Visual Studio Build Tools 的 C++ 生成工具（需要你本人确认安装）" }
if (Have "node") { $nv = (& node --version).TrimStart("v"); if (VerGe $nv "24.0.0") { Row "T03" "Node" "OK" "node $nv" "" } else { Row "T03" "Node" "WARN" "node $nv" "云端实跑为 24.11.1" } }
else { Row "T03" "Node" "FAIL" "找不到 node" "界面测试需要 Node 24；本脚本不代装" }
$gitBash = $null; if (Have "git") { $gitDir = Split-Path (Split-Path (Get-Command git).Source); $cand = Join-Path $gitDir "bin\bash.exe"; if (Test-Path $cand) { $gitBash = $cand } }
if ($gitBash) { Row "T04" "bash" "OK" "Git Bash：$gitBash" "恢复与回归脚本在 Git Bash 里跑" } else { Row "T04" "bash" "FAIL" "找不到 Git for Windows 自带的 bash" "安装 Git for Windows；恢复脚本需要它" }
Row "T05" "摘要工具" "OK" "Get-FileHash（Git Bash 里另有 sha256sum）" ""
if ($gitBash) { Row "T06" "恢复脚本依赖" "OK" "随 Git for Windows 提供 tar、gzip、awk、sed、find、sort、mktemp" "" } else { Row "T06" "恢复脚本依赖" "FAIL" "缺少 Git Bash 工具集" "安装 Git for Windows" }

# ---- directory
if ((Test-Path (Join-Path $Lab "Cargo.toml")) -and (Test-Path (Join-Path $Lab "Cargo.lock")) -and (Test-Path (Join-Path $Lab "harness")) -and (Test-Path (Join-Path $Lab "ui"))) { Row "D01" "实验目录" "OK" $Lab "" } else { Row "D01" "实验目录" "FAIL" "$Lab 不是实验层根目录" "传入 labs\content-scripts 的路径" }
if ($Lab.Contains(" ")) { Row "D02" "路径含空格" "WARN" $Lab "已支持，但手抄命令时请给路径加引号" } else { Row "D02" "路径含空格" "OK" "无" "" }
if ($Lab -match "[^\x20-\x7E]") { Row "D03" "路径含非 ASCII" "WARN" $Lab "已支持；旧代码页终端里日志路径可能显示为乱码，建议 chcp 65001 后再看" } else { Row "D03" "路径含非 ASCII" "OK" "无" "" }
if ($env:CS_DESIGN_DIR -and (Test-Path (Join-Path $env:CS_DESIGN_DIR "17-vectors.md"))) {
  $n = @(Get-ChildItem $env:CS_DESIGN_DIR -Filter *.md | Where-Object { $_.Name -ne "README.md" }).Count
  if ($n -eq 20) { Row "D04" "私有设计目录" "OK" "$n 份" "" } else { Row "D04" "私有设计目录" "WARN" "$n 份（期望 20 份，另有 README）" "核对设计附件是否完整" }
} else { Row "D04" "私有设计目录" "FAIL" "CS_DESIGN_DIR 未设置或不对" '$env:CS_DESIGN_DIR = "<私有设计副本>\design"' }

# ---- digests
$exp = Join-Path $Lab "harness\handover\expect.tsv"
if (Test-Path $exp) {
  $bad = @(); $n = 0
  foreach ($line in [System.IO.File]::ReadAllLines($exp, [System.Text.Encoding]::UTF8)) {
    $p = $line -split "`t"; if ($p.Count -lt 2 -or $p[0] -eq "文件" -or $p[0].StartsWith("#")) { continue }
    $n++; $f = Join-Path $Lab ($p[0] -replace "/", "\")
    $got = if (Test-Path $f) { (Get-FileHash -Algorithm SHA256 $f).Hash.ToLower() } else { "" }
    if ($got -ne $p[1]) { $bad += $p[0] }
  }
  if ($bad.Count -eq 0) { Row "S01" "关键文件摘要" "OK" "$n 个与 expect.tsv 一致" "" } else { Row "S01" "关键文件摘要" "FAIL" ("不一致: " + ($bad -join " ")) "常见原因是检出时 LF 被改成 CRLF（见 L01）；不要改 expect.tsv 迁就" }
} else { Row "S01" "关键文件摘要" "SKIP" "缺 expect.tsv" "" }
if ($env:CS_DESIGN_SUMS -and (Test-Path $env:CS_DESIGN_SUMS) -and $env:CS_DESIGN_DIR) {
  $bad = @(); $n = 0
  foreach ($line in [System.IO.File]::ReadAllLines($env:CS_DESIGN_SUMS, [System.Text.Encoding]::UTF8)) {
    $p = $line -split "\s+", 2; if ($p.Count -lt 2) { continue }; $n++
    $name = Split-Path ($p[1].TrimStart("*")) -Leaf; $f = Join-Path $env:CS_DESIGN_DIR $name
    $got = if (Test-Path $f) { (Get-FileHash -Algorithm SHA256 $f).Hash.ToLower() } else { "" }
    if ($got -ne $p[0]) { $bad += $name }
  }
  if ($n -eq 0) { Row "S02" "设计摘要" "FAIL" "清单里没有一行可用的摘要" "指向交付包里的 design-files 摘要清单；空清单不能算一致" }
  elseif ($bad.Count -eq 0) { Row "S02" "设计摘要" "OK" "$n 份一致" "" } else { Row "S02" "设计摘要" "FAIL" ("不一致: " + ($bad -join " ")) "换回交付时的设计附件" }
} else { Row "S02" "设计摘要" "SKIP" "未设置 CS_DESIGN_SUMS" "可选：指向交付包里的设计摘要清单" }

# ---- dependency cache (offline, locked: resolves from the local cache, writes nothing)
if ((Have "cargo") -and (Test-Path (Join-Path $Lab "Cargo.lock"))) {
  Push-Location $Lab; $env:CARGO_NET_OFFLINE = "true"
  $tree = & cargo tree --offline --locked --workspace -e normal 2>&1; $rc = $LASTEXITCODE
  Pop-Location
  if ($rc -eq 0) {
    $v8 = @($tree | Select-String " v8 ").Count
    if ($v8 -eq 0) { Row "C01" "依赖缓存" "OK" "离线解析成功，默认构建不含 V8" "" } else { Row "C01" "依赖缓存" "FAIL" "默认构建出现 v8（$v8 处）" "默认构建不应链接 V8；检查 features" }
  } else { Row "C01" "依赖缓存" "FAIL" "离线解析失败" "首次需联网执行一次 cargo fetch --locked（由你决定何时联网）" }
} else { Row "C01" "依赖缓存" "SKIP" "没有 cargo 或 Cargo.lock" "" }

# ---- line endings
$ac = if (Have "git") { (& git -C $Lab config --get core.autocrlf) } else { $null }; if (-not $ac) { $ac = "unset" }
if ($ac -eq "true") { Row "L01" "Git 换行设置" "WARN" "core.autocrlf=true" "检出时会把 LF 改成 CRLF，摘要会对不上；建议在这份克隆里设为 false 后重新检出（本脚本不改）" } else { Row "L01" "Git 换行设置" "OK" "core.autocrlf=$ac" "" }
$exts = @(".rs", ".js", ".sh", ".tsv", ".md", ".json", ".toml", ".lock", ".html", ".css")
$labOk = @($rows | Where-Object { $_[0] -eq "D01" -and $_[2] -eq "OK" }).Count -gt 0
$cr = if (-not $labOk) { @() } else { @(Get-ChildItem $Lab -Recurse -File | Where-Object { $_.FullName -notmatch "\\target\\" -and $exts -contains $_.Extension } | Where-Object { [System.IO.File]::ReadAllBytes($_.FullName) -contains 13 }) }
if (-not $labOk) { Row "L02" "文件换行" "SKIP" "实验目录不可用" "先解决 D01" }
elseif ($cr.Count -eq 0) { Row "L02" "文件换行" "OK" "全部 LF" "" } else { Row "L02" "文件换行" "FAIL" ("$($cr.Count) 个文件含 CR，如 " + (($cr | Select-Object -First 3 | ForEach-Object { $_.Name }) -join " ")) "CRLF 会让 bash 脚本报错、摘要不符；重新检出或换用交付包原件" }

# ---- report
$head = "id`t项目`t结果`t详情`t怎么处理"
$lines = @($head) + ($rows | ForEach-Object { $_ -join "`t" })
$lines | ForEach-Object { Write-Output $_ }
if ($Out -ne "") {
  # P28-02: resolve against the PowerShell location (not the process directory), compare
  # case-insensitively and on whole path segments. NOT RUN on Windows yet.
  if (-not [System.IO.Path]::IsPathRooted($Out)) { $Out = Join-Path (Get-Location).Path $Out }
  $full = [System.IO.Path]::GetFullPath($Out)
  $labFull = [System.IO.Path]::GetFullPath($Lab).TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
  if ($full.StartsWith($labFull, [System.StringComparison]::OrdinalIgnoreCase)) { Write-Error "out.tsv 不能写在实验目录里"; exit 2 }
  [System.IO.File]::WriteAllLines($full, $lines, (New-Object System.Text.UTF8Encoding($false)))
}
$fails = @($rows | Where-Object { $_[2] -eq "FAIL" }).Count
Write-Output ("== windows：$fails 项失败，" + @($rows | Where-Object { $_[2] -eq "WARN" }).Count + " 项提醒")
if ($fails -gt 0) { exit 1 } else { exit 0 }
