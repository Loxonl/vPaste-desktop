# 双端探针模板（P13-03，E01–E06、E11；P28 增至 18 条 × 两端 = 36 行）

本目录是给 Windows 与 macOS 工程师的手写探针模板，补在自动生成的 `harness/platform/probe/` 之上：那里列的是“测什么”（checklist 46 项、E04 四格 60 项），这里给的是“怎么测、测完交什么”。

- `probes.tsv`：18 条探针 × 两端 = 36 行（P13 的 14 条，加 P28-05 针对本轮修复的 E05-RUNID、E05-INTENT-FAIL、E05-RESTART-RECON、E06-LIMITS）。每行只属于一个类别：选区、截图归因、面板焦点、条件写回、崩溃恢复、有效权限、发行渠道，七类不混写。列：合成输入、前置、步骤、预期、失败分支、最小证据（必须填写的证据字段）、关联已有项（探针包里的 id）、云端已有（只说明模拟过什么，不代表任一端通过）。
- `EVIDENCE-TEMPLATE.md`：最小证据模板，字段与设计 14 的 E2 数据包一致；结论只能是通过、失败、待测、环境阻塞、不适用。
- `inputs/`：合成输入和 `SHA256SUMS`。都是本仓库生成的假数据，不含真实剪贴板、账号或凭据。

## 自检

```
cargo test -p cs-harness --test handover_probes --test probes_p28
```

检查覆盖（七个实验 × 两端、七个类别 × 两端、两端探针一一对应）、必填字段、类别唯一、关联项存在、合成输入摘要一致、证据字段已在模板中定义、“云端已有”没有写成通过。

在 Windows 上，若 Git 或解压工具把 `inputs/*.txt` 的换行改成 CRLF，摘要检查会失败；这是有意的，请按原始字节恢复后再测。

## 交回

每条探针一份证据，按 `EVIDENCE-TEMPLATE.md` 的字段顺序写成 TSV，交给比对入口与另一端比对：

```
cargo run -p cs-harness --bin cs-compare -- --design-digest "$CS_DESIGN_DIR"     # 得到设计摘要，填进每行
cargo run -p cs-harness --bin cs-compare -- --expect <包摘要> --design <设计摘要> windows.tsv macos.tsv
```

输出每条探针在两端各属哪一类（未测、模拟、失败、环境阻塞、不适用、平台限定、真实通过），并列出缺项、版本错配、模拟写成通过、证据缺项、非合成语料和未脱敏内容。退出码 0 无问题，3 有问题，2 输入不可用。`harness/handover/compare-samples/` 是两份合成报告，演示它能发现两个缺项和一处版本错配。真实素材留在本机，只交脱敏摘要。
