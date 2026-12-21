# 离线作者练习包（P25）

本目录全部内容为人工编写的练习材料：需求是虚构的，合法包、错误包、修正版和“做不到”的说明都由人工写成，用来练习“写脚本 → 离线检查 → 修订 → 导入 → 安装 → 首次运行”。没有调用任何在线模型，不代表任何真实模型的生成效果，也不统计 AI 生成成功率。

- `REQUESTS.tsv`：编号、类别、虚构需求、支持情况、合法包、错误包、期望（rejected/hint:类别:错误码:字段）、错误行、定位文字、修正版、运行输入、期望结果。
- 运行输入写法：`text:` 文字，`image:宽x高` 合成图片，`ask:键=值` 表单回答，`translate` 用假翻译服务并绑定合成凭据，`replace` 表示从一段选中文字启动且运行中不变（结果写回原处）。
- `pNN-legal.vps` 合法包，`pNN-error.vps` 典型错误包，`pNN-fixed.vps` 修正版（同 id，版本递增）。
- `p08`–`p10-explain.txt`：不支持的需求应得到的自然语言说明（不含脚本标记）。
- `FEEDBACK-SAMPLE.md`：可复制的反馈样例，只含虚构内容与 cs-check 生成的修订提示。

## 复跑

在实验目录 `labs/content-scripts` 下（先 `source` 环境脚本，设置 `CS_DESIGN_DIR`，见 RERUN.md）：

```sh
cargo run -q -p cs-checks --bin cs-check -- checks/tests/author-practice/p01-error.vps        # 文字报告：位置、类别、改法
cargo run -q -p cs-checks --bin cs-check -- --json checks/tests/author-practice/*.vps          # 机器可读
cargo run -q -p cs-checks --bin cs-check -- --prompt checks/tests/author-practice/p01-error.vps # 修订提示
cargo test -p cs-checks --test practice_p25     # 静态：定位、错误码、字段、改法、修正版
cargo test -p cs-harness --test practice_p25    # 同包路径：检查 → 预览 → 安装 → 两引擎首次运行
```

离线检查只读文件，不运行脚本。退出码 0 全部可导入可运行，1 有问题，2 用法错误。
