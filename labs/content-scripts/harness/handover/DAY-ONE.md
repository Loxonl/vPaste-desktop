# 工程师首日路线（P13-05）

一条路线从校验走到真实子进程 local.trim，再到平台实验。`bash harness/handover/day-one.sh route` 打印同一张表；`run` 在本机依次执行第 1–6 步并写出 `day-one.tsv`（每步退出码和秒数）；`gate` 判断第 9 步能不能做。

| 步 | 内容 | 在哪跑 | Linux 云端 |
|---|---|---|---|
| 1 | 校验交接包：`bash harness/checkpoint.sh verify <仓库根> <清单>` | 任一 | 已跑 |
| 2 | 环境预检：macOS 和 Git Bash 用 `preflight.sh`，Windows 原生用 `preflight.ps1` | 任一 | 已跑（仅 Linux 部分） |
| 3 | 全量测试：`cargo test --workspace`、`(cd ui && node --test)`、`bash harness/regress.sh` | 任一 | 已跑 |
| 4 | 真实子进程 local.trim：先 `cargo build -p cs-harness --bin cs-executor`，再跑 `process` 测试里的 `trim_basic_runs_in_a_child_process` 与 `v3_local_trim_cases_match_across_the_boundary` | 任一 | 已跑（Linux 子进程） |
| 5 | 同源最短例逐帧比对：`cargo test -p cs-harness --test probe` | 任一 | 已跑 |
| 6 | 交接工具自检：`cargo test -p cs-harness --test handover_probes --test compare` | 任一 | 已跑 |
| 7 | 平台实验 E01–E06、E11：按 `probes/probes.tsv` 逐条执行，证据按 `probes/EVIDENCE-TEMPLATE.md` | **须本机** | 未跑，云端做不到 |
| 8 | 双端比对：`cargo run -p cs-harness --bin cs-compare -- --expect <包摘要> --design <设计摘要> windows.tsv macos.tsv` | 任一 | 仅合成样例 |
| 9 | 真实选区 → local.trim → 条件写回 | **须本机** | 未跑 |

## 第 9 步的前置门槛

真实选区写回只在以下两条都满足后才做，而且只在一次性目标文档上做：

1. `bash harness/handover/day-one.sh gate <windows|macos> --expect <包摘要> --design <设计摘要> 报告.tsv…` 退出码为 0：比对没有任何问题，包摘要与设计摘要都已指定且与报告一致（P28-04，旧候选或别的设计版本的结果不能签署本候选），并且 E01-SEL-TEXT、E01-SEL-NEG、E04-COPY、E04-REPLACE、E05-RUNID、E05-INTENT-FAIL、E05-RESTART-RECON、E06-PERM-EFFECTIVE、E06-REAP、E06-LIMITS 在该端都是“真实通过”（“平台限定”只在其已知限制写明的范围内算数）。这对应原有前置：E01–E06 早期实验先于真实链路，条件写回须证明末检到生效之间受保护（G-14-1、G-24-1）。
2. 独立复核 G-62-2 已由用户指定、未参与实现的复核人在 `harness/handover/review-pack.sh` 生成的复核包里按 SIGNOFF-TEMPLATE.md 签字。脚本无法核实签字，也不会替任何人宣称已签。

任一条不满足，只继续相应实验，不碰真实选区写回。

## Windows 原生 PowerShell

没有 Git Bash 时，第 2 步用 `powershell -File harness\handover\preflight.ps1`，第 3–6、8 步的 cargo 与 node 命令原样在 PowerShell 里执行；第 1 步与 `gate` 需要 bash（Git Bash 即可），也可以直接运行 `cargo run -p cs-harness --bin cs-compare -- --gate windows --expect <包摘要> --design <设计摘要> 报告.tsv`。
