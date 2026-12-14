import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { mergeChangelog, parseReleaseNotes, releaseFromGitHub, validateChangelog } from "../../../scripts/release-changelog.mjs";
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
    it("keeps the documented bilingual category order", () => {
        const { en, zh } = parseReleaseNotes(template);
        expect(en.map((item: { type: string }) => item.type)).toEqual(["feature", "improvement", "fix", "note"]);
        expect(zh.map((item: { type: string }) => item.type)).toEqual(["feature", "improvement", "fix", "note"]);
        expect(en[3]).toMatchObject({ title: "Windows signature", platform: "windows" });
        expect(zh[3]).toMatchObject({ title: "Windows 签名", platform: "windows" });
        expect(zh[0]).toEqual({ title: "功能名称", text: "用一句话说明新增功能", type: "feature" });
    });

    it("keeps a leading migration warning separate from routine notes through publication and display", () => {
        const body = template
            .replace("## English", "## English\n### ⚠️ Notes\n- **Migration**: Back up first")
            .replace("## 中文", "## 中文\n### ⚠️ 注意事项\n- **迁移**：请先备份");
        const currentVersion = "2.1.0-rc.1";
        const { releases } = mergeChangelog(null, release(currentVersion, body), "rc");
        expect(releases[0].preserveNoteOrder).toBe(true);
        for (const language of ["en", "zh"] as const) {
            const { recent } = selectChangelog({
                currentVersion, previousVersion: null, platform: "windows", source: "direct", releases,
            }, language);
            expect(recent[0].items[0].title).toBe(language === "en" ? "Migration" : "迁移");
            expect(recent[0].items.map(item => item.type)).toEqual(["note", "feature", "improvement", "fix", "note"]);
        }
    });

    it("strips managed downloads, collapsed references, fenced examples, and inline markup", () => {
        const notes = parseReleaseNotes([
            "## 中文", "### ⚙️ 优化",
            "- **搜索**：保留 [关键词](https://example.invalid) 和 `<kbd>`Enter`</kbd>`",
            "  并恢复焦点",
            "<details><summary>PRs</summary>",
            "- **Reference**: hidden", "<details>", "</details>", "- **Other**: still hidden", "</details>",
            "## English", "### 🐛 Fixes",
            "```markdown", "<details>", "- **Example**: hidden", "```",
            "- **WinUI**: Restore **focused** state <em>after closing</em>",
            "- **Windows installer and macOS packages**: Update shared packaging",
            "- **Keyboard**: Use `Esc` on Windows or macOS",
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
