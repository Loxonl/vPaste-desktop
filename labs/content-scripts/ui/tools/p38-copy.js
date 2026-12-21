// @ts-check
// P38-06: the diagnosis copy shared by Windows, macOS and the lab preview, with the expected
// behaviour per category. Writes Markdown (argv[2]).
import { writeFileSync } from "node:fs";
import { CATEGORY, applicability, LIMITS } from "../src/applicable.js";

const base = { id: "x", version: "1.0.0", install: "i", name: "示例", description: "", input: ["text"], platforms: ["windows", "macos"], tier: "normal", output: "copyText", services: [], missing: [], configured: true, source: "本机创建" };
const T = { summary: "s", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };
/** @type {Record<string, [any, any, string]>} */
const CASES = {
  expired: [base, { ...T, expired: true }, "所有工具暂不可用；动作：回到来源重新选择；不重新读取"],
  limit: [{ ...base, input: ["files"] }, { summary: "s", kind: "files", origin: "selection", count: LIMITS.files + 1 }, "列在不可用；动作：回到来源重新选择更少的文件"],
  type: [{ ...base, input: ["files"] }, T, "不列入可选；诊断列出；动作：回到来源重新选择"],
  platform: [{ ...base, platforms: ["macos"] }, T, "列在不可用，固定或别名不能启用"],
  config: [{ ...base, configured: false }, T, "列在不可用；动作：前往配置；返回后重验"],
  deps: [{ ...base, missing: ["translate.demo"] }, T, "列在不可用；动作：重新检测依赖；不自动运行"],
  revoked: [{ ...base, disabled: "revoked" }, T, "列在不可用；不可绕过"],
  disabled: [{ ...base, disabled: "user" }, T, "列在不可用；在工具库中重新启用"],
  permission: [{ ...base, denied: "管理设置不允许" }, T, "列在不可用；不提供绕过"],
};
let md = "# P38 诊断文案（Windows、macOS、实验预览共用）\n\n由 ui/tools/p38-copy.js 从 ui/src/applicable.js 生成。平台参数不改变任何文案；“平台不支持”只说“仅支持另一平台”。\n\n| 代码 | 类别 | 文案 | 预期行为 |\n|---|---|---|---|\n";
for (const [code, label] of Object.entries(CATEGORY)) {
  const c = CASES[code];
  const text = c ? applicability(c[0], c[1], "windows").find((x) => x.code === code)?.text : code === "preset" ? "常用动作需要检查" : "名称、别名和说明都不含“<搜索词>”";
  const other = c ? applicability(c[0], c[1], "macos").find((x) => x.code === code)?.text : text;
  if (code !== "platform" && text !== other) throw new Error(`platform-dependent copy: ${code}`);
  md += `| ${code} | ${label} | ${text} | ${c ? c[2] : code === "preset" ? "常用动作列在不可用；在设置页检查后恢复" : "可用但不匹配；动作：清除搜索、查看全部适用项"} |\n`;
}
writeFileSync(process.argv[2] ?? "/dev/stdout", md);
