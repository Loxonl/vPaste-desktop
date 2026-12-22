import { describe, expect, it } from "vitest";
import { renderReleaseNotes } from "../../../scripts/update-release-downloads.mjs";

const repo = "Loxonl/vPaste-desktop";
const tag = "v1.6.1-rc.2";
const assets = [
  "windows_x64_setup.exe", "windows_x64_portable.zip",
  "macos_aarch64.dmg", "macos_x86_64.dmg", "macos_universal.dmg",
  "release-metadata.zip",
].map(suffix => ({ name: `vPaste_1.6.1-rc.2_${suffix}`, state: "uploaded" }));
assets.push({ name: "SHA256SUMS.txt", state: "uploaded" });

describe("release download table", () => {
  it("appends only the manual-download table after the complete existing release notes", () => {
    const body = "## English\nFixed an issue\n\n## 中文\n修复问题";
    const result = renderReleaseNotes({ body, assets }, repo, tag);
    expect(result.startsWith(`${body}\n\n<!-- vpaste-downloads:start -->`)).toBe(true);
    expect(result).toContain(`https://github.com/${repo}/releases/download/${tag}/vPaste_1.6.1-rc.2_windows_x64_setup.exe`);
    expect(result).toContain("Apple Silicon");
    expect(result).toContain("Universal");
    expect(result).not.toContain("SHA256SUMS.txt");
    expect(result).not.toContain("release-metadata.zip");
    expect(result.trimEnd().endsWith("<!-- vpaste-downloads:end -->")).toBe(true);
    expect(result).not.toContain(".app.tar.gz](");
    expect(result).not.toContain("## Downloads / 下载");
    expect(result).toContain("| Platform / 系统 | Package / 类型 | Download / 下载 |");
    expect(result).toContain("Installer / 安装版");
    const block = result.split("<!-- vpaste-downloads:start -->")[1].split("<!-- vpaste-downloads:end -->")[0].trim();
    expect(block.split("\n")).toHaveLength(7);
    expect(block.split("\n").every(line => line.startsWith("| ") && line.endsWith(" |"))).toBe(true);
  });

  it("preserves categorized bilingual notes, plain feature labels, warnings, and source links", () => {
    const body = [
      "## English", "", "### ✨ New features", "", "- **Mouse controls**: Add a hover preview option", "",
      "### ⚙️ Improvements", "", "- **Memory usage**: Load auxiliary windows on demand", "",
      "### 🐛 Fixes", "", "- **Windows installer**: Remove a blocking shutdown wait", "",
      "### ⚠️ Notes", "", "- **Windows signature**: Packages are unsigned and may show Unknown publisher or SmartScreen warnings", "",
      "## 中文", "", "### ✨ 新功能", "", "- **鼠标操作**：新增悬停预览开关", "",
      "### ⚙️ 优化", "", "- **内存占用**：辅助窗口按需加载", "",
      "### 🐛 修复", "", "- **Windows 安装器**：移除阻塞的进程关闭等待", "",
      "### ⚠️ 注意事项", "", "- **Windows 签名**：安装包暂未签名，可能显示未知发布者或 SmartScreen 提示", "",
      "[Source / 源码](https://github.com/Loxonl/vPaste-desktop/commit/abc123)",
    ].join("\n");
    const result = renderReleaseNotes({ body, assets }, repo, tag);
    expect(result.startsWith(`${body}\n\n<!-- vpaste-downloads:start -->`)).toBe(true);
    expect(result).not.toMatch(/^# vPaste|^## Packages|^## Downloads/m);
    expect(result).not.toMatch(/History formats|Older backups|历史格式|旧备份/);
    expect(renderReleaseNotes({ body: result, assets }, repo, tag)).toBe(result);
  });

  it("keeps the standalone Install & compatibility notes section after 中文 and before the download table", () => {
    const body = [
      "## 中文", "", "### 🐛 修复", "", "- **Windows 安装器**：移除阻塞的进程关闭等待", "",
      "## English", "", "### 🐛 Fixes", "", "- **Windows installer**: Remove a blocking shutdown wait", "",
      "## Install & compatibility notes / 安装与兼容说明", "",
      "### English", "", "- **Windows signature**: Packages are unsigned and may show SmartScreen warnings", "",
      "### 中文", "", "- **Windows 签名：**安装包暂未签名，可能显示 SmartScreen 提示", "",
      "[Source / 源码](https://github.com/Loxonl/vPaste-desktop/commit/abc123)",
    ].join("\n");
    const result = renderReleaseNotes({ body, assets }, repo, tag);
    const englishIndex = result.indexOf("## English");
    const chineseIndex = result.indexOf("## 中文");
    const standingIndex = result.indexOf("## Install & compatibility notes / 安装与兼容说明");
    const sourceIndex = result.indexOf("[Source / 源码]");
    const downloadsIndex = result.indexOf("<!-- vpaste-downloads:start -->");
    expect(englishIndex).toBe(0);
    expect(chineseIndex).toBeGreaterThan(englishIndex);
    expect(standingIndex).toBeGreaterThan(chineseIndex);
    expect(sourceIndex).toBeGreaterThan(standingIndex);
    expect(downloadsIndex).toBeGreaterThan(sourceIndex);
    expect(result).toContain("- **Windows 签名**：安装包暂未签名，可能显示 SmartScreen 提示");
    expect(renderReleaseNotes({ body: result, assets }, repo, tag)).toBe(result);
  });

  it("replaces legacy download boilerplate only inside the managed block", () => {
    const body = [
      "## English", "Keep this warning", "", "## 中文", "保留这条提醒", "",
      "<!-- vpaste-downloads:start -->", "## Downloads / 下载", "",
      "[SHA-256 checksums](https://example.com/SHA256SUMS.txt)", "",
      "Choose a package above for manual installation", "普通安装请选择上表文件",
      "<!-- vpaste-downloads:end -->", "", "Source: abc123",
    ].join("\n");
    const result = renderReleaseNotes({ body, assets }, repo, tag);
    expect(result).toContain("Keep this warning");
    expect(result).toContain("保留这条提醒");
    expect(result.indexOf("Source: abc123")).toBeLessThan(result.indexOf("<!-- vpaste-downloads:start -->"));
    expect(result).not.toContain("## Downloads / 下载");
    expect(result).not.toContain("SHA256SUMS.txt");
    expect(result).not.toContain("Choose a package above");
    expect(result).not.toContain("普通安装请选择");
  });

  it("puts English before Chinese while preserving the title, subsections, and shared notes", () => {
    const title = "# vPaste 1.6.1-rc.2\n\n";
    const chinese = "## 中文\n\n### 修复\n- 修复问题\n\n";
    const english = "## English\n\n### Fixes\n- Fixed an issue\n\n";
    const shared = "## Packages / 安装包\nKeep the publisher warning\n\nSource: abc123";
    const result = renderReleaseNotes({ body: title + chinese + english + shared, assets }, repo, tag);
    expect(result.startsWith(title + english + chinese + shared)).toBe(true);
    expect(renderReleaseNotes({ body: result, assets }, repo, tag)).toBe(result);
  });

  it("preserves single-language and unstructured notes without inventing translations", () => {
    for (const body of ["## English\nExisting notes", "## 中文\n原有说明", "## What's Changed\n- Existing change"]) {
      expect(renderReleaseNotes({ body, assets }, repo, tag).startsWith(`${body}\n\n<!-- vpaste-downloads:start -->`)).toBe(true);
    }
  });

  it("moves punctuation outside bold labels that run directly into the following text", () => {
    const body = "## 中文\n- **更灵活的鼠标操作：**支持单击\n- **预览：**Space 切换\n1. **更新:**支持重试\n\n## English\n- **Mouse controls:** choose an action";
    const result = renderReleaseNotes({ body, assets }, repo, tag);
    expect(result).toContain("- **更灵活的鼠标操作**：支持单击");
    expect(result).toContain("- **预览**：Space 切换");
    expect(result).toContain("1. **更新**:支持重试");
    expect(result).toContain("- **Mouse controls:** choose an action");
    expect(renderReleaseNotes({ body: result, assets }, repo, tag)).toBe(result);
  });

  it("does not rewrite fenced or inline examples of Markdown labels", () => {
    const body = [
      "## English", "Existing text", "", "## 中文",
      "```markdown", "- **示例：**正文", "```",
      "~~~markdown", "1. **示例:**正文", "~~~",
      "    - **缩进代码：**正文",
      "- **转义冒号\\:**正文", "- **转义全角\\：**正文",
      "- `**示例：**正文`", "- \\**示例：**正文", "- **正确标题**：正文",
    ].join("\r\n");
    const result = renderReleaseNotes({ body, assets }, repo, tag);
    expect(result.startsWith(body)).toBe(true);
  });

  it("keeps sections separated when the last language has no trailing newline", () => {
    const result = renderReleaseNotes({ body: "## 中文\n修复问题\n\n## English\nFixed an issue", assets }, repo, tag);
    expect(result).toContain("## English\nFixed an issue\n\n## 中文\n修复问题\n\n<!-- vpaste-downloads:start -->");
  });

  it("does not mistake fenced examples for release language headings", () => {
    const body = "## 中文\n示例：\n```markdown\n## English\nExample\n```\n\n## English\nActual updates";
    const result = renderReleaseNotes({ body, assets }, repo, tag);
    expect(result.startsWith("## English\nActual updates\n\n## 中文\n示例：\n```markdown\n## English\nExample\n```")).toBe(true);
  });

  it("is idempotent and moves the managed table below later handwritten notes", () => {
    const first = renderReleaseNotes({ body: "Notes", assets }, repo, tag);
    expect(renderReleaseNotes({ body: first, assets }, repo, tag)).toBe(first);
    const next = renderReleaseNotes({ body: `${first}\nLate note`, assets }, repo, tag);
    expect(next.indexOf("Late note")).toBeLessThan(next.indexOf("<!-- vpaste-downloads:start -->"));
    expect(next.match(/<!-- vpaste-downloads:start -->/g)).toHaveLength(1);
  });

  it("does not publish a broken table when a package is missing or still uploading", () => {
    expect(() => renderReleaseNotes({ body: "Notes", assets: assets.slice(1) }, repo, tag)).toThrow(/missing/i);
    expect(() => renderReleaseNotes({ body: "Notes", assets: assets.map((asset, i) => i ? asset : { ...asset, state: "new" }) }, repo, tag)).toThrow(/missing/i);
  });

  it("still requires uploaded checksums even though the table does not link them", () => {
    expect(() => renderReleaseNotes({ body: "Notes", assets: assets.filter(asset => asset.name !== "SHA256SUMS.txt") }, repo, tag)).toThrow(/SHA256SUMS/);
    expect(() => renderReleaseNotes({ body: "Notes", assets: assets.map(asset => asset.name === "SHA256SUMS.txt" ? { ...asset, state: "new" } : asset) }, repo, tag)).toThrow(/SHA256SUMS/);
  });

  it("supports older releases without a metadata archive and keeps auxiliary links out of the table", () => {
    const result = renderReleaseNotes({ body: "Old notes", assets: assets.filter(asset => !asset.name.endsWith("release-metadata.zip")) }, repo, tag);
    expect(result).not.toContain("release-metadata.zip");
    expect(result).not.toContain("SHA256SUMS.txt");
  });

  it("omits the Universal package on older releases but requires it for new releases", () => {
    const release = { body: "Old notes", assets: assets.filter(asset => !asset.name.endsWith("macos_universal.dmg")) };
    const result = renderReleaseNotes(release, repo, tag);
    expect(result).not.toContain("macos_universal.dmg");
    expect(result).toContain("macos_aarch64.dmg");
    expect(result).toContain("macos_x86_64.dmg");
    expect(() => renderReleaseNotes(release, repo, tag, { requireUniversal: true })).toThrow(/macos_universal/);
  });

  it("rejects malformed markers instead of discarding user text", () => {
    expect(() => renderReleaseNotes({ body: "Notes\n<!-- vpaste-downloads:start -->\nText", assets }, repo, tag)).toThrow(/marker/i);
  });
});
