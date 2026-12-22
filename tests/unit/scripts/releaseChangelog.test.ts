import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
    checkReleaseNotes,
    findStandingNotes,
    mergeChangelog,
    parseReleaseNotes,
    releaseFromGitHub,
    validateChangelog,
} from "../../../scripts/release-changelog.mjs";
import { selectChangelog } from "../../../src/changelog/model";

const template = readFileSync("docs/open-source/releases/release-notes-template.md", "utf8")
    .match(/```markdown\r?\n([\s\S]+?)```/)![1];

function release(version: string, body = template) {
    return releaseFromGitHub({
        release: {
            tag_name: `v${version}`,
            published_at: "2026-12-01T12:00:00Z",
            draft: false,
            prerelease: version.includes("-rc."),
            body,
        },
    }, version.includes("-rc.") ? "rc" : "stable", `v${version}`);
}

describe("structured release notes", () => {
    it("keeps the documented bilingual category order and excludes the standing install section", () => {
        const { en, zh } = checkReleaseNotes(template);
        expect(en.map((item: { type: string }) => item.type)).toEqual(["feature", "improvement", "fix"]);
        expect(zh.map((item: { type: string }) => item.type)).toEqual(["feature", "improvement", "fix"]);
        expect(zh[0]).toEqual({ title: "功能名称", text: "用一句话说明新增功能", type: "feature" });
        expect([...en, ...zh].map((item: { title: string }) => item.title)).not.toEqual(
            expect.arrayContaining([
                "Windows App Runtime & fallback",
                "Windows signature",
                "macOS compatibility",
                "Rollback",
                "Windows App Runtime 与回退",
                "Windows 签名",
                "macOS 版本兼容",
                "旧版回退",
            ]),
        );
    });

    it("keeps leading and trailing release-specific notes in authored order through publication and display", () => {
        const body = template
            .replace("## English", "## English\n### ⚠️ Notes\n- **Migration**: Back up first")
            .replace("## 中文", "### ⚠️ Notes\n- **Windows installer**: Restart after upgrading\n\n## 中文\n### ⚠️ 注意事项\n- **迁移**：请先备份")
            .replace("## Install & compatibility notes", "### ⚠️ 注意事项\n- **Windows 安装器**：升级后请重启\n\n## Install & compatibility notes");
        const currentVersion = "2.1.0-rc.1";
        const { releases } = mergeChangelog(null, release(currentVersion, body), "rc");
        expect(releases[0].preserveNoteOrder).toBe(true);
        for (const language of ["en", "zh"] as const) {
            const { recent } = selectChangelog({
                currentVersion, previousVersion: null, platform: "windows", source: "direct", releases,
            }, language);
            expect(recent[0].items[0].title).toBe(language === "en" ? "Migration" : "迁移");
            expect(recent[0].items.at(-1)?.title).toBe(language === "en" ? "Windows installer" : "Windows 安装器");
            expect(recent[0].items.map(item => item.type)).toEqual(["note", "feature", "improvement", "fix", "note"]);
        }
    });

    it("strips managed downloads, explicit ignore blocks, collapsed references, fenced examples, and inline markup", () => {
        const notes = parseReleaseNotes([
            "## 中文", "### ⚙️ 优化",
            "- **搜索**：保留 [关键词](https://example.invalid) 和 `<kbd>`Enter`</kbd>`",
            "  并恢复焦点",
            "<!-- vpaste-changelog:ignore-start -->",
            "### ⚠️ 注意事项",
            "- **Windows 签名**：仅在 GitHub 页面展示",
            "<!-- vpaste-changelog:ignore-end -->",
            "<details><summary>PRs</summary>",
            "- **Reference**: hidden", "<details>", "</details>", "- **Other**: still hidden", "</details>",
            "## English", "### 🐛 Fixes",
            "```markdown", "<!-- vpaste-changelog:ignore-start -->", "<details>", "- **Example**: hidden", "```",
            "- **WinUI**: Restore **focused** state <em>after closing</em>",
            "<!-- vpaste-changelog:ignore-start -->",
            "- **Hidden fix**: excluded",
            "<!-- vpaste-changelog:ignore-end -->",
            "- **Windows installer and macOS packages**: Update shared packaging",
            "- **Keyboard**: Use `Esc` on Windows or macOS",
            "## Install & compatibility notes / 安装与兼容说明",
            "### English",
            "### ⚠️ Notes",
            "- **Windows signature**: Should stay on GitHub only",
            "### 中文",
            "### ⚠️ 注意事项",
            "- **Windows 签名**：不应进入应用内更新日志",
            "[Source / 源码](https://example.invalid/a) · [Full changelog / 完整变更](https://example.invalid/b)",
            "<!-- vpaste-downloads:start -->", "- **Download**: hidden", "<!-- vpaste-downloads:end -->",
        ].join("\r\n"));
        expect(notes.zh).toEqual([{ type: "improvement", title: "搜索", text: "保留 关键词 和 Enter 并恢复焦点" }]);
        expect(notes.en).toEqual([
            { type: "fix", title: "WinUI", text: "Restore focused state after closing", platform: "windows" },
            { type: "fix", title: "Windows installer and macOS packages", text: "Update shared packaging" },
            { type: "fix", title: "Keyboard", text: "Use Esc on Windows or macOS" },
        ]);
    });

    it("rejects malformed vpaste-changelog:ignore markers", () => {
        expect(() => parseReleaseNotes("## English\n<!-- vpaste-changelog:ignore-start -->\n- **A**: B"))
            .toThrow(/Malformed vpaste-changelog:ignore markers/);
        expect(() => parseReleaseNotes("## English\n<!-- vpaste-changelog:ignore-end -->"))
            .toThrow(/Malformed vpaste-changelog:ignore markers/);
        expect(() => parseReleaseNotes(
            "## English\n<!-- vpaste-changelog:ignore-start -->\n<!-- vpaste-changelog:ignore-start -->\n<!-- vpaste-changelog:ignore-end -->",
        )).toThrow(/Malformed vpaste-changelog:ignore markers/);
    });

    it("detects standing notices in Notes during --check while warning without blocking runtime generation", () => {
        const leakyBody = [
            "## English",
            "### 🐛 Fixes",
            "- **Search**: Keep focus after closing preview",
            "### ⚠️ Notes",
            "- **Windows App Runtime & fallback**: WinUI 3 requires Windows 10 1809+ and x64 Windows App Runtime 2.6.5+; use `--main-ui=webview` to fall back",
            "- **Windows signature**: Windows packages are unsigned and may show SmartScreen warnings",
            "- **macOS compatibility**: Supports macOS 11.0+; macOS 11–15 uses NSVisualEffectView",
            "- **Rollback & previous stable (`v1.7.0` / `v2.1.0`)**: Uninstall first because the installer blocks direct downgrades",
            "- **RC users (`v2.0.0-rc.*`)**: Install stable over RC to switch back to the stable channel",
            "- **Config migration**: Back up settings before upgrading",
            "## 中文",
            "### 🐛 修复",
            "- **搜索**：关闭预览后保持焦点",
            "### ⚠️ 注意事项",
            "- **Windows App Runtime 与回退**：未安装运行时自动回退，可用 `--main-ui=webview` 切换",
            "- **Windows 签名**：安装包暂未签名，可能显示 SmartScreen 提示",
            "- **macOS 版本兼容**：最低支持 macOS 11.0，macOS 11–15 降级为 NSVisualEffectView",
            "- **旧版兜底与回退（`v1.7.0` / `v2.1.0`）**：Windows 安装器默认阻止直接降级，回退前请先卸载当前版本",
            "- **RC 测试用户升级提醒**：请覆盖安装正式版以切回 stable 通道",
            "- **配置迁移**：升级前请导出备份",
        ].join("\n");

        const parsed = parseReleaseNotes(leakyBody);
        const matches = findStandingNotes(parsed);
        expect(matches.map((item: { language: string; rule: string }) => `${item.language}:${item.rule}`)).toEqual([
            "en:windows-app-runtime",
            "en:windows-signature",
            "en:macos-compatibility",
            "en:rollback-guidance",
            "en:rc-channel-switch",
            "zh:windows-app-runtime",
            "zh:windows-signature",
            "zh:macos-compatibility",
            "zh:rollback-guidance",
            "zh:rc-channel-switch",
        ]);
        expect(() => checkReleaseNotes(leakyBody)).toThrow(/Standing notice\(s\) found/);

        // 常规发布运行态仅输出 warning，不阻断也不删改条目
        const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => undefined);
        try {
            const generated = release("2.1.2", leakyBody);
            expect(generated.notes.en).toHaveLength(7);
            expect(generated.notes.zh).toHaveLength(7);
            expect(warnSpy).toHaveBeenCalledTimes(1);
            expect(warnSpy.mock.calls[0][0]).toContain("Release v2.1.2 includes standing notice(s)");
        } finally {
            warnSpy.mockRestore();
        }
    });

    it("does not flag release-specific notes or non-note platform features as standing notices", () => {
        const cleanWithSpecificNotes = [
            "## English",
            "### ✨ New features",
            "- **Windows signature**: Official Authenticode code signing is now enabled for Windows installers",
            "### ⚙️ Improvements",
            "- **macOS compatibility**: Refined Liquid Glass toolbar spacing on macOS 26",
            "### ⚠️ Notes",
            "- **Shortcut migration**: Export custom shortcuts before upgrading from v1.x",
            "- **About this changelog (v2.0.1 + v2.0.0)**: Includes highlights from v2.0.0",
            "## 中文",
            "### ✨ 新功能",
            "- **Windows 签名**：Windows 安装包现已启用正式代码签名",
            "### ⚙️ 优化",
            "- **macOS 版本兼容**：优化 macOS 26 液态玻璃工具栏间距",
            "### ⚠️ 注意事项",
            "- **快捷键迁移**：从 v1.x 升级前建议先备份自定义快捷键",
            "- **关于本版更新日志（含 v2.0.0 完整内容）**：汇总展示 v2.0.0 主要更新",
        ].join("\n");
        expect(findStandingNotes(parseReleaseNotes(cleanWithSpecificNotes))).toEqual([]);
        expect(checkReleaseNotes(cleanWithSpecificNotes).en).toHaveLength(4);
    });

    it("supports the --check CLI flag for Markdown and GitHub Release JSON inputs", () => {
        const dir = mkdtempSync(path.join(tmpdir(), "vpaste-release-notes-check-"));
        try {
            const cleanMd = path.join(dir, "clean.md");
            writeFileSync(cleanMd, template, "utf8");
            const okMd = execFileSync("node", ["scripts/release-changelog.mjs", "--check", cleanMd], { encoding: "utf8" });
            expect(okMd).toContain("Release notes check passed: 3 en item(s), 3 zh item(s), 0 standing note(s)");

            const cleanJson = path.join(dir, "clean.json");
            writeFileSync(cleanJson, JSON.stringify({ body: template }), "utf8");
            const okJson = execFileSync("node", ["scripts/release-changelog.mjs", "--check", cleanJson], { encoding: "utf8" });
            expect(okJson).toContain("Release notes check passed");

            const leakyMd = path.join(dir, "leaky.md");
            writeFileSync(
                leakyMd,
                template.replace("## 中文", "### ⚠️ Notes\n- **Windows signature**: Unsigned installer\n\n## 中文"),
                "utf8",
            );
            let failedStderr = "";
            try {
                execFileSync("node", ["scripts/release-changelog.mjs", "--check", leakyMd], { encoding: "utf8", stdio: "pipe" });
            } catch (error) {
                failedStderr = String((error as { stderr?: string }).stderr ?? "");
            }
            expect(failedStderr).toContain("Standing notice(s) found");
            expect(failedStderr).toContain("[en] \"Windows signature\" (windows-signature)");
        } finally {
            rmSync(dir, { recursive: true, force: true });
        }
    });

    it("requires published metadata and at least one structured item in each language", () => {
        expect(() => release("1.7.0", template.split("## 中文")[0])).toThrow(/no structured zh notes/);
        expect(() => releaseFromGitHub({ tagName: "v1.7.0", isDraft: true, isPrerelease: false }, "stable", "v1.7.0"))
            .toThrow(/must be published/);
        expect(() => releaseFromGitHub({ tagName: "v1.7.0", isDraft: false, isPrerelease: false }, "stable", "v1.7.1"))
            .toThrow(/must be published as v1.7.1/);
    });
});

describe("channel changelog history", () => {
    it("keeps the 20 newest versions and makes repeat publication idempotent", () => {
        let feed = mergeChangelog(null, release("1.7.0-rc.10"), "rc");
        for (let index = 1; index <= 22; index++) {
            feed = mergeChangelog(feed, release(`1.7.0-rc.${index}`), "rc");
        }
        expect(feed.releases.map((entry: { version: string }) => entry.version))
            .toEqual(Array.from({ length: 20 }, (_, index) => `1.7.0-rc.${22 - index}`));
        expect(mergeChangelog(feed, release("1.7.0-rc.10"), "rc")).toEqual(feed);
        const revised = release("1.7.0-rc.10", template.replace("Describe the addition", "Add a new search field"));
        const corrected = mergeChangelog(feed, revised, "rc");
        expect(corrected.releases.filter((entry: { version: string }) => entry.version === revised.version)).toEqual([revised]);
    });

    it("rejects corrupted release data, duplicate or out-of-order entries, and mixed channels", () => {
        const feed = mergeChangelog(null, release("1.7.0"), "stable");
        const [entry] = feed.releases;
        expect(() => validateChangelog({ ...feed, releases: [entry, entry] }, "stable")).toThrow(/unique versions/);
        expect(() => validateChangelog({ ...feed, releases: [entry, release("1.7.1")] }, "stable")).toThrow(/descending order/);
        expect(() => mergeChangelog(feed, release("1.7.1-rc.1"), "stable")).toThrow(/cannot publish prerelease/);
        expect(() => validateChangelog({ ...feed, releases: [{ ...entry, publishedAt: "yesterday" }] }, "stable")).toThrow(/publication date/);
        expect(() => validateChangelog({ ...feed, releases: [{ ...entry, preserveNoteOrder: "true" }] }, "stable")).toThrow(/preserveNoteOrder/);
        const notes = { ...entry.notes, en: [{ type: "fix", title: "Search", text: "works", platform: "other" }] };
        expect(() => validateChangelog({ ...feed, releases: [{ ...entry, notes }] }, "stable")).toThrow(/Invalid en changelog item/);
    });
});
