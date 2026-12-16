# 内容脚本实验层：复跑说明

本目录是 vPaste 内容脚本的共享实验层（Rust 工作区 + `ui/` 零依赖界面状态机）。它只存在于私有恢复包里，不进公开仓库，也不属于 2.0。

## 需要准备的东西

| 项 | 要求 | 说明 |
| --- | --- | --- |
| 代码底座 | vPaste-desktop `main` @ `d313af5e085dec738e07d7ea9454e112823290d1` 的干净克隆 | 只在其中新增未跟踪的 `labs/content-scripts/`，不改任何已跟踪文件 |
| 私有设计包 | CS-0.2-r1 的 `handoff/design/` 目录（只读） | 测试从这里读向量、K5 样例和 AI 规范。用 `CS_DESIGN_DIR` 指向它；缺了会报“design package not found …” |
| Rust | 稳定版，能编 rust-version 1.91 | 依赖全部来自 crates.io，版本在各 Cargo.toml 中用 `=` 锁定，Cargo.lock 随包提供 |
| 依赖缓存 | 首次需联网拉 crates.io；之后加 `--offline` | 离线复跑需本机 `~/.cargo/registry` 已有这些包 |
| Node | 24.11.1（nodejs.org 官方包） | 只跑 `ui/` 的 `node --test`，没有 npm 依赖 |
| jsdom（可选） | `CS_JSDOM=<jsdom 包目录>` | 不设时 DOM 检查跳过并注明 skipped，其余照常 |
| V8 对照（可选） | `RUSTY_V8_ARCHIVE=<librusty_v8.a>` | 只有 `--with-v8` 需要。默认构建不下载、不编译、不链接 V8 |

## 恢复

```sh
git clone <vPaste-desktop 私有镜像> vpaste && cd vpaste && git checkout d313af5e085dec738e07d7ea9454e112823290d1
bash <包内>/labs/content-scripts/harness/checkpoint.sh restore <包>.tar.gz <包>.manifest .
```

`restore` 解包后逐文件核对摘要，打印 `verified N files`。

## 复跑

```sh
cd labs/content-scripts
export CS_DESIGN_DIR=/path/to/handoff/design
export CARGO_NET_OFFLINE=true             # 依赖已缓存时
cargo test --workspace --offline          # 默认构建：只有 QuickJS-NG
cargo test --offline -p cs-harness --test cases v3_trim_basic   # 首个目标 local.trim 链路
(cd ui && node --test test/*.test.js)     # 界面状态机，84 项；裸 node --test 会多算辅助模块 fixtures.js
bash harness/regress.sh                   # 全量回归：测试、证据、基线对照、变异自检、计数
bash harness/regress.sh --with-v8         # 可选：V8 对照，逐帧一致
```

`regress.sh` 最后一行是总结论；任何一项不一致都会返回非零并列出差异。`REGRESS_KEEP=<目录>` 可保留新生成的证据和日志（必须是目录路径）。

## 结果怎么读

- 在线服务、本机工具、PDF 转换器都是进程内替身，证据里标 `simulated` 或 `stand-in`，不代表真实格式支持或真实外发。
- 云端通过不等于 Windows、macOS 实机通过；双端验收见 HANDOFF-WINDOWS.md、HANDOFF-MACOS.md。

## 第三阶段新增（2026-12-16）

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
