# 内容脚本实验层复跑

本目录是公开的 3.0 候选实验代码，独立于产品构建。请在本目录执行以下合成测试，勿将私有设计、交接包或运行证据加入仓库。

```sh
cd ui
node --test --test-skip-pattern="^one click copies the whole spec," test/*.test.js
cd ..
cargo test --locked -p cs-core --test run_services
cargo test --locked -p cs-store --test p18_recovery
```

Windows 验证环境为 Node 24 和 Rust 1.91。首次运行 Cargo 可能需要下载依赖。上述公开命令显式排除一项依赖私有规范的复制测试。严格验收时将 `CS_DESIGN_DIR` 指向仓库外的 `handoff/design`，在 `ui` 目录运行 `node --test test/*.test.js`。缺少目录或规范文件会导致该项失败。完整的 `cs-core` 测试另需该目录下的 `17-vectors.md`。这些测试不覆盖真实宿主、服务或跨端交互。

## 历史归档说明（P4，2026-12-17）

以下路径、提交和恢复步骤仅适用于当时的私有归档。请勿在当前检出中执行恢复操作。

本说明不依赖任何固定绝对路径。下文用三个变量表示你自己机器上的位置，先赋值再照抄命令：

```sh
W=$HOME/vpaste-p4                         # 任选的工作目录：放外层包、克隆、台账
CS_DESIGN_DIR=$W/design/handoff/design    # 私有设计副本解开后的 design 目录（20 份，只读）
CS_JSDOM=$W/tools/node_modules/jsdom      # 可选：已有的 jsdom 安装；不设则 DOM 检查跳过并在日志里写明
export CS_DESIGN_DIR CS_JSDOM
```

## 1 实际目录树（恢复后）

```
$W/
├─ vPaste-CS-P4-delivery.tar.gz           外层主包（摘要见包外验收附件）
├─ vPaste-CS-P4-delivery/                 解开后的唯一顶层目录（README.md 在这里）
├─ repo/                                   vPaste-desktop @ d313af5e…（干净克隆）
│  └─ labs/content-scripts/                由 checkpoint.sh restore 放入，未跟踪
│     ├─ Cargo.toml  Cargo.lock  RERUN.md
│     ├─ contract/ wire/ engine/ executor/ core/ store/ harness/ fixtures/ checks/
│     ├─ adapters/{document,image,services,tool}/  examples/text/  catalog/  regress/
│     └─ ui/{src,test,tools}/              零依赖，node --test
├─ ledger/                                 由 checkpoint.sh unpack-ledger 放入的台账
└─ design/handoff/design/                  私有设计副本（单独附件解开）
```

## 2 需要准备的东西

| 项 | 版本（云端实跑） | 来源 | 离线前提 |
| --- | --- | --- | --- |
| 代码底座 | vPaste-desktop `d313af5e085dec738e07d7ea9454e112823290d1` | 公开仓库的固定提交或你手里的镜像 | 克隆一次即可 |
| 私有设计 | CS-0.2-r1，20 份 | 单独私有附件，摘要清单在包内 `DESIGN-INPUT.md` | 只读，用 `CS_DESIGN_DIR` 指向；不设时测试和脚本直接报“set CS_DESIGN_DIR …”退出 |
| Rust | rustc / cargo 1.97.0（工作区要求 ≥ 1.91） | rustup 稳定版 | — |
| crates | 227 个包，版本在 Cargo.toml 用 `=` 钉死，Cargo.lock 随包 | crates.io | 首次联网 `cargo fetch`；之后 `CARGO_NET_OFFLINE=true` + `--offline`，缓存在 `~/.cargo/registry` |
| C 编译器 | Linux gcc/cc；Windows MSVC；macOS Xcode 命令行工具 | 系统 | rusqlite 用 bundled SQLite、rquickjs 编 QuickJS-NG，都需要 C 编译器 |
| Node | 24.11.1 | nodejs.org 官方包 | 无 npm 依赖 |
| jsdom（可选） | 31.3.0 | 你已有的安装；本阶段不新装 | 只做 DOM 检查 |
| V8 对照（可选） | 既有可信 `librusty_v8.a` | `RUSTY_V8_ARCHIVE` | 默认构建不下载、不编译、不链接 V8；本阶段未重跑 |
| 恢复脚本 | bash、git、tar（GNU 或 bsdtar）、gzip、awk、sed、find、sort、mktemp，及 `sha256sum` / `shasum -a 256` / `openssl dgst -sha256` 之一 | 系统 | `bash checkpoint.sh tools` 打印本机实际用的工具 |

## 3 恢复

见包内 `vPaste-CS-P4-delivery/README.md` 第 3–6 步：核对外层包 → 解包 → `checkpoint.sh sums` → `restore` 到 `$W/repo` → `unpack-ledger` 到 `$W/ledger` → 自检。

## 4 复跑

```sh
cd "$W/repo/labs/content-scripts"
export CARGO_NET_OFFLINE=true
cargo tree --workspace -e normal | grep -c ' v8 '   # 期望 0
cargo test --workspace --offline                    # 期望 461 passed、0 failed、4 ignored（各测试二进制求和）
(cd ui && node --test test/*.test.js)               # 期望 tests 86、pass 86、fail 0；裸 node --test 会多算辅助模块 test/fixtures.js
bash harness/regress.sh                             # 期望最后一行“结论：全部一致”：证据 430 一致、自检 8/8、计数一致
```

`regress.sh` 任何一项不一致都会返回非零并列出差异。**不要先加 `--update`**：先跑普通回归，看清差异，再决定。`REGRESS_KEEP=<目录>` 保留新生成的证据和日志。

### DOM 检查是否被跳过，怎么看

- `node --test` 输出里固定有一行诊断：`DOM 检查：已启用（CS_JSDOM 已设置）` 或 `DOM 检查：已跳过（未设置 CS_JSDOM）`（测试 “DOM check status is reported”，任何情况下都运行）。
- `CS_JSDOM` 设了但指向的目录不对时，`flows.test.js` 在加载时就报错（整个文件失败），不会静默跳过。
- 单独的整页检查 `node ui/tools/domcheck.js` 不设 `CS_JSDOM` 时退出码 2 并提示，不会产出空结果。
- 无论哪种，DOM 检查只用 jsdom 解析标记，不是浏览器渲染；真实渲染仍待验。

### 平台差异

- **Windows**：原生 MSVC 工具链（`x86_64-pc-windows-msvc`）跑 `cargo test`；恢复脚本和 `regress.sh` 在 Git for Windows 自带的 Git Bash 里跑（它带 GNU tar 和 sha256sum）。WSL 里跑出的结果只算 Linux 证据，不算 Windows，登记时必须分开写。
- **macOS**：系统自带 `/bin/bash` 是 3.2；恢复脚本按 3.2 写，但尚未实机验证。没有 `sha256sum` 时脚本自动改用 `shasum -a 256`（或 `openssl dgst -sha256`），tar 用系统 bsdtar。`regress.sh` 和恢复脚本里查不到关联数组、`mapfile` 等 bash 4 专有写法，但都未在 3.2 上实跑过；如失败，改用 Homebrew bash 并在登记里写明版本，不要改脚本迁就。
- 进程测试用平台自带的进程 API；强杀测试在 Linux 用 SIGKILL，Windows 是 TerminateProcess，macOS 是 SIGKILL，都只在 Linux 上实测过。

## 5 结果怎么读

- 在线服务、本机工具、PDF 转换器都是进程内替身，证据里标 `simulated` 或 `stand-in`，不代表真实格式支持或真实外发。
- 云端通过不等于 Windows、macOS 实机通过。Linux 上执行器是独立子进程，但没有受限令牌或沙箱，不等于双端权限隔离。断电、OOM、真实渲染、未实测的系统功能均待验。

## 6 第四阶段新增（2026-12-17）

| 项 | 命令（在 `labs/content-scripts` 下） | 期望 |
| --- | --- | --- |
| F-11c：未接管的发送 | `cargo test --offline -p cs-core --test run_send_not_taken` 与 `-p cs-harness --test send_not_taken` | 8 + 5 通过 |
| F-12：共享启动协调 | `cargo test --offline -p cs-core --test start_commit` 与 `-p cs-harness --test start_busy` | 7 + 9 通过；start_busy 用临时 SQLite 文件和第二连接制造真实写锁 |
| 跨进程与账本（含新增） | `cargo test --offline -p cs-harness --test process --test process_host --test journal_run --test journal_restart` | 17 + 3（另 1 ignored 辅助宿主）+ 8 + 24（另 1 ignored 辅助宿主） |
| 测试代码与证据中的固定路径 | `env -u CS_DESIGN_DIR cargo test --offline -p cs-checks` | 失败并提示“set CS_DESIGN_DIR …”，不再回落到云端路径 |

计数从 P3 到 P4 的变化：Rust 429 → 461（F-11c +16：core 8、harness 5、journal_run 1、journal_restart 2；F-12 +16：core 7、start_busy 9；journal_run、journal_restart 各有 1 项预期按 F-12 改写，计数不变），界面 84 → 86（F-11c 面板 1、DOM 状态 1），证据 414 → 430（f11c 6、f12 10，原 414 份不变）。说明与前后差异见台账 `evidence/p4-02` … `p4-05` 和 `P3-TO-P4.md`。

## 附：第三阶段新增（2026-12-16，计数为 P3 时）

| 项 | 命令（在 `labs/content-scripts` 下） | 期望 |
| --- | --- | --- |
| 跨进程 local.trim（宿主 + 独立 `cs-executor` 子进程） | `cargo test --offline -p cs-harness --test process --test process_host` | 17 + 3 通过 |
| 运行账本接入真实路径 | `cargo test --offline -p cs-harness --test journal_run` | 7 通过 |
| 强杀、正常退出、升级、执行器异常与重启组合 | `cargo test --offline -p cs-harness --test journal_restart` | 22 通过（另有 1 个 ignored 的辅助宿主，由测试自己调用） |
| 全量回归 | `bash harness/regress.sh` | Rust 429、界面 84 全部通过；基线 414 全部一致；自测 8 处全部发现；计数一致 |
| 恢复脚本自测 | `bash harness/checkpoint-selftest.sh <vPaste-desktop 克隆路径> <解开的 vPaste-CS-P3-delivery 目录> P3-FINAL` | 54 项全过（含 d313af5 的克隆即可，脚本只在临时目录里工作） |
| 默认构建不含 V8 | `cargo tree --workspace -e normal \| grep -c ' v8 '` | 0 |
| 可选：release 复测 | `CS_P3_MEASURE_N=200 cargo test --release --offline -p cs-harness --test measure -- --ignored --nocapture` | 打印各段 P50/P95/最大值，宿主 fd、线程、子进程数前后相同 |
| 可选：墙钟取消延迟 | `cargo test --offline -p cs-engine --test quickjs_limits -- --ignored` | 取消在 250 ms 内生效（需安静的机器） |
| 可选：DOM 检查含静态页 | `node ui/tools/snapshot.js <d> 44 '!library-' && node ui/tools/snapshot.js <d> 52 library- && CS_JSDOM=… node ui/tools/domcheck.js out.tsv <d>` | states 212、pages 148、problems 0 |

跨进程测试需要先编出 `cs-executor`（`cargo test` 会自动编）。测试用的数据库都在系统临时目录里新建，结束即弃，不触碰任何真实历史库。
