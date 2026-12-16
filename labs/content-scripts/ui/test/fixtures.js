// @ts-check
/** The K5 samples as local catalog rows (names and descriptions as the design has them). */
/** @returns {import("../src/selector.js").Script[]} */
export function catalog() {
  const base = { version: "1.0.0", platforms: ["windows", "macos"], tier: /** @type {"normal"} */ ("normal"), services: [], missing: [], configured: true, source: "本机" };
  return [
    { ...base, id: "local.trim", install: "i-trim", name: "去掉首尾空白", description: "保留正文内部的空格和换行", input: ["text"], output: "copyText" },
    { ...base, id: "local.compare", install: "i-compare", name: "对照大小写", description: "分别展示大写和小写结果", input: ["text"], output: "panel" },
    { ...base, id: "example.translate", install: "i-translate", name: "译成英文并替换", description: "通过已配置的翻译服务处理文字", input: ["text"], output: "replaceText", services: ["process.translate#translate.demo"] },
    { ...base, id: "example.mail", install: "i-mail", name: "发送选中文字", description: "预览后通过已绑定的邮箱发送文字", input: ["text"], output: "mailReceipt", services: ["mail.send#mail.demo"], configured: false },
    { ...base, id: "example.crop", install: "i-crop", name: "裁剪并压缩", description: "裁剪所选图片并另存为 JPEG", input: ["image"], output: "saveFile" },
    { ...base, id: "example.pdf", install: "i-pdf", name: "按顺序合成 PDF", description: "调整所选文件的顺序，另存一个新文件", input: ["files"], output: "saveFile", missing: ["PDF 转换器"] },
    { ...base, id: "me.toolcheck", install: "i-tool", name: "工具检查", description: "用本机已绑定的检查工具处理文字", input: ["text"], output: "panel", tier: "high", source: "私人导入", platforms: ["windows"] },
  ];
}
