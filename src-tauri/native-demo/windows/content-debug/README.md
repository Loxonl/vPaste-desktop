# Windows 内容脚本隔离 Debug

## 第七至十一阶段 · 离线工具体验

用下方命令启动独立 Debug，在短文本上运行去除首尾空格。点“行号”查看 1. Hello  vPaste，点“放弃”返回结果。再点“引用”查看带 > 前缀的文本，可应用和撤销。两项仅用于结果加工，标题和延迟重跑保留原工具，不改变管理页三项工具及已保存的开关。没有选区时处理全文，空结果禁用这两个入口。更多工具、共享预期和复测方法见 [SDK 1.0 离线说明](../../../../labs/content-scripts/examples/text/offline/AUTHOR.zh-CN.md)。

自动化在原任务期限内等待当前任务的预览或确认按钮可用。主窗口首帧仍以 80 ms 为限。日志 cpuMs 为该 UI 线程累计内核及用户时间，liveMs 从启动子进程前到 Live 完成，含通信和临时库操作。执行器使用独立进程、清空环境和 QuickJS 限额，未建立系统权限沙箱。仅使用可信的本机实验二进制和合成样例。

## 第五阶段 · WinUI 结果加工与模拟输出

沿用下方构建和唯一启动参数。运行短文本去首尾空格，结果为 Hello··vPaste。在右侧选中两个空格和 v，再点去除首尾空格，可预览 HellovPaste。未选中时处理全文。预览仅可应用或放弃，应用后可撤销，最多保留 32 次。每次执行单独计时 10 秒，应用、放弃和撤销不延长当前期限。调试选项默认折叠。

主面板选择模拟目标 A 或 B，运行后可复制到进程内存、粘贴到自建静态文本窗口、另存到实验库，三者只能成功一次。目标切换或失焦后需要重新运行。粘贴直接设置本线程目标窗口文字，不使用系统剪贴板、用户选区或键盘注入。仅支持内置合成样本，展示中一个 ↵ 对应一个 LF，不用于任意外部文本。

## 构建和隔离历史

在已安装前端依赖、Windows App SDK、MSVC 和离线依赖的仓库根运行 `& .\src-tauri\native-demo\windows\content-debug\build-winui.ps1`。构建会生成前端 dist，在新临时目录构建两套 Rust 依赖，并打印体验命令。只对该目录生成的 Debug 客户端运行 `vPaste.exe --synthetic-trim`。不带参数会进入常规产品启动流程。请勿对日常版本使用实验命令。

点击短文本、水果清单或多段文字的“运行脚本”。在独立窗口中搜索中文名或 ID，上下选择，Enter 运行，Esc 返回。短文本可去除首尾空格，清单可按行去重，多段文字可整理空行。圆点表示空格。脚本管理可停用和启用，个人工具库可固定，固定和启用状态保存在同目录 synthetic-A.sqlite3。可在启动前将 VPASTE_TRIM_LIBRARY 设为 B 选择 synthetic-B.sqlite3。退出后删除对应实验库即可复位。只有在启动后 10 秒内点击另存为新记录才新增纯文本，复制结果只写内存。富文本只使用纯文，图片和文件仅显示禁用原因，临时文本不入库。延迟重跑将回调延迟 3 秒，可立即取消或模拟复制 B 验证冲突。普通运行从工作线程启动起至少展示处理状态 450 毫秒，含执行时间。取消撤销交付资格，不强杀执行器。关闭体验后等待清理。

实验仅在显式 feature 和 Windows Debug 下启用。主面板保留原生历史列表和卡片，隐藏普通工具栏，禁用常规卡片操作。进程从 main 提前分流，使用专用请求回调，无常规单例、用户配置、监听、系统剪贴板和粘贴路径。仅运行同目录可信本地 vpaste-trim-host.exe 和 cs-executor.exe，前者使用隔离历史 SQLite 以及独立工作区的 Live 和每任务一次性 SQLite，后者每任务独立。只验证执行器诊断，未校验签名。

自动化时将子进程环境变量 `VPASTE_TRIM_EVIDENCE` 设为新建的空目录绝对路径，在新库会调用真实 XAML 按钮、改变工具设置并另存一条样本，第二次验证恢复状态，验证局部预览、应用、撤销、复制、双目标焦点、冲突、超时和另存，写入多张 PNG 后关闭。请单独重定向 stderr 核对执行器、交付与丢弃次数。退出码仅说明自动化步骤是否走完。推荐使用隔离桌面，截图只覆盖 XAML。

## 第一阶段 · 独立 Win32 窗口

只在 Windows Debug 显式开启。独立 Win32 客户端使用实验工作区的 Rust Live 宿主、每次新建的 SQLite 库和同目录 QuickJS 子进程。窗口没有 Tauri、主库、全局热键、真实输入端口或系统剪贴板入口。仅接受编译内置的 local.trim，执行器需来自同一次可信本地构建。未提供任意脚本沙箱或二进制签名校验。

在仓库根目录的新 PowerShell 会话运行以下命令。构建目录位于临时目录，首次构建需要本机已有 Cargo 依赖缓存。

```powershell
Set-Location labs/content-scripts
$env:CARGO_TARGET_DIR = Join-Path $env:TEMP ("vpaste-trim-build-" + [guid]::NewGuid())
$opt = @('--locked', '--offline', '-p', 'cs-harness', '--features', 'windows-content-debug')
cargo build @opt --bin cs-executor --bin vpaste-content-debug
if ($LASTEXITCODE) { throw 'build' }
cargo test @opt --bin vpaste-content-debug
if ($LASTEXITCODE) { throw 'tests' }
& "$env:CARGO_TARGET_DIR\debug\vpaste-content-debug.exe" --synthetic-trim
```

## 复测

- 运行后查看处理结果 `a  b`、子进程退出和历史 1 条。确认模拟交付两次，窗口内累计次数只增加一次。临时运行应显示历史 0 条。
- 点击延迟回调，3 秒内分别测试取消、撤销授权、模拟复制 B、模拟换窗或再次运行。旧结果计入丢弃数，不能覆盖新任务或交付。复制 B 后模拟剪贴板保留 B。
- 结果就绪后切换窗口或等待启动满 10 秒，确认不可用。关闭窗口会等待专属工作线程回收。授权只适用于本次运行。
- 延迟开关延迟客户端接收回调。取消使当前任务即时失效，短脚本可以在子进程内完成，窗口不会提交该结果。模拟交付使用内存中的条件写，重启不重发。正常结束删除临时目录，异常断电后的目录回收未覆盖。

这个入口的验证范围限于原生 Win32 实验窗口。正式 WinUI、WebView、真实选区、系统剪贴板、跨屏 DPI、读屏、物理焦点和平台权限需分别验收。
## 双端内置动作契约

[共享样例](../../../../labs/content-scripts/examples/text/shared-actions.json) 每行是 `[语义 ID, 输入, 预期纯文本]`。语义 ID 用于对照，平台入口沿用各自的 ID。以下均为 text 输入、copyText 包、空权限，返回 `{type:"text",text:string}`。空字符串是有效结果。运行完成只展示，交付另需显式操作。

| 语义 ID | Windows 实验工具 | macOS M1 动作 | 参数与语义 |
| --- | --- | --- | --- |
| trim | local.trim | trim → builtin.text | Windows 无参数，Mac action=trim。JS trim() 仅去掉整个输入两端的空白及换行 |
| dedupe | example.dedupe | dedupe → example.dedupe | ignoreEdgeSpace=false、keepBlank=true。按行精确比较，保留首次出现与所有空白行，不做 Unicode 归一化 |
| blank.collapse | example.blanklines | 未提供 | 默认 mode=合并连续空行，内部每段保留首个空白行 |
| blank.delete | 未提供 | blank → example.blanklines | 显式 mode=删除全部空行，内部也不保留 |

空行工具均移除首尾空白行。空白行只认空格、制表符和全角空格。两个行工具保留各行自己的 CRLF、CR 或 LF，最后保留行是否带结束符取决于原输入末尾。Windows 选择器只针对内置 LF 样本推荐，不承诺任意输入的适用性检测。Mac 另有 upper、lower、compact、encode、decode 和 format，format 只取 panel 首项“整理结果”，不纳入此表。

构建后在同一 lab target 下执行 `cargo test --locked --offline --manifest-path labs/content-scripts/Cargo.toml -p cs-harness --features windows-content-debug --bin vpaste-trim-host`。shared_actions 用 Windows 子进程跑已提供动作，再用本机 QuickJS 跑 Mac 脚本及两种空行设置。Mac 待验项包括实际 worker 参数、空结果预览、取消及过期响应、原卡变化和显式复制目标。Windows 的模拟复制、模拟粘贴和另存互斥，Mac 的预览复制单独验收。

首帧诊断从 dock prepare 到 applied（查询应用完成）、dispatched（随后排队的回调）、loading、Rendered、finish、commit 各自计时。事件可能乱序。必须同时核对 rendered、commit 和加载状态，超时显示不计为通过。
