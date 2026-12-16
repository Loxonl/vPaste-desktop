# 双端同源探针包（工作单 70，自动生成，勿手改）

本包由 `labs/content-scripts/harness/tests/probe.rs` 从当前实验代码生成，`identity.tsv` 记录生成时的接口摘要。接口一变，测试即失败，须用 `CS_PROBE=write cargo test -p cs-harness --test probe` 重新生成，所以每轮接口调整都会同步修订本包。

所有平台项一律标“未验证”。云端只验证了宿主判定和假平台（闭合默认、逐次计数），不能据此宣称任一端通过。

## 文件

- `identity.tsv`：设计与协议版本、local.trim 包摘要、端口与协议源文件摘要。先核对与你手里的工程一致。
- `shortest/`：云端最短例逐帧记录（trim-basic、chinese-whitespace，QuickJS 与 V8 逐字节相同）。在原生宿主上复跑同一输入，逐帧比较 sha256，报告第一处分歧的序号与方向。
- `ports.tsv`：18 个平台端口方法，各端候选实现、设计出处和必须保留的能力缺失分支。
- `e04-four-cells.tsv`：E04 四格（Windows 与 macOS 的 copyText、replaceText）× 三个插入时机 × 五种干扰，共 60 项，每项单独记末检、实际生效点和保护方。
- `checklist.tsv`：焦点、权限与早期子集（E01–E03、E05、E06、E11），两端各一行，共 46 项。

## 交回

每项交回 S/U/X/A/M 证据及未测说明：系统、架构、构建参数、权限起点、真实目标见证、窗口变化、回退和已知限制。无法指出保护机制的格记未通过并留窗，自己串行排队不算保证。实机素材留本地，只共享脱敏结论。
