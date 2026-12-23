# 给 AI 的 vPaste SDK 1.0 离线文本脚本说明

将下方说明和一个虚构需求一起交给撰写者。范围限定为单次纯文本转换。示例需求可从 vectors.json 每项的第二列选取，第三列是合成输入与预期。不要发送真实剪贴板、密钥、文件或用户记录。

## 可直接复制的说明

请为 vPaste 编写一个离线文本工具。信息不足时只问清输入、期望输出、空白或异常规则。若需要网络、系统应用、文件、凭据、交互授权或持久状态，请说明超出本次范围，不要伪造接口。可完成时只返回一个完整 UTF-8 纯文本脚本，使用 LF，末尾一个换行，无 Markdown 围栏、说明或额外文件。

以这个可运行骨架为准。保留第一行，第二行必须是单行严格 JSON，保留全部 13 个字段和字段类型。替换 id、名称、说明和函数内部逻辑。第三行函数签名照写，辅助函数写在 run 内。

    // @vpaste-script 1
    // @manifest {"id":"local.my-tool","name":"示例","description":"原样返回输入","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[],"settings":[],"dependencies":[],"assets":[]}
    async function run(ctx) {
      const s = ctx.input.text;
      return { type: "text", text: s };
    }

id 每段以小写字母开头，只用小写字母、数字和连字符，段间用点。名称最多 40 字，说明最多 160 字。修改已保存版本时保留 id 并递增 version。此范围要求权限、设置、依赖和资源数组都为空。

采用 ECMAScript 2022 严格模式。只使用 ctx.input.text 和 Object、Array、String、Number、Boolean、Math（不用 random）、JSON、RegExp。没有 Set、Map、Date、fetch、console、require、定时器、DOM 或 Node。避免 localeCompare、toLocale 系列、constructor、__proto__、eval 和 import。去重可用 Object.create(null) 以及加前缀的键。控制输出规模，避免无限循环和高回溯正则。

返回值的 text 始终是字符串，允许空结果。不要自行写剪贴板。区分 CRLF、CR、LF，明确尾换行策略。需要按码点遍历时使用 Array.from，注意组合字符和多码点 emoji。按需求检查中文、英文、空白、混合换行和畸形输入。本组向量的空输入在进入脚本前被宿主拒绝（noRun）。修订时按检查器给出的行列、原因和期望样例修正，重新输出完整脚本。

## 本地复核

本目录每个 .vps 都可独立导入实验库。vectors.json 的每项为短 ID、需求、输入与预期对列表，null 表示宿主应拒绝空输入，空字符串表示有效输出。两个平台参数使用同一套预期。CSV、SQL、邮箱遮盖等仅演示格式处理，不保证外部软件安全或完整脱敏。

在仓库根运行以下命令。此用例只使用公开样例。

    cargo test --locked --manifest-path labs/content-scripts/Cargo.toml -p cs-harness --test offline -- --nocapture

测试检查权限、预览、安装、重开、包摘要及独立 QuickJS 进程。模拟用户在运行中复制其他内容，让结果转入预览并检查模拟内容不变。平台参数只切换脚本上下文。Windows Debug 可在运行结果下点“行号”或“引用”体验选区预览。
