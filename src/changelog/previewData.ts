import type { ChangelogItem, ChangelogPayload, ChangelogRelease } from "./model";

function item(type: ChangelogItem["type"], en: [string, string], zh: [string, string], platform?: ChangelogItem["platform"]) {
    return {
        en: { type, title: en[0], text: en[1], ...(platform ? { platform } : {}) },
        zh: { type, title: zh[0], text: zh[1], ...(platform ? { platform } : {}) },
    };
}

function release(version: string, publishedAt: string, ...items: ReturnType<typeof item>[]): ChangelogRelease {
    return { version, publishedAt, notes: { en: items.map(entry => entry.en), zh: items.map(entry => entry.zh) } };
}

export const previewReleases = [
    release("1.6.0", "2026-12-01T08:00:00Z",
        item("feature", ["Release notes", "Review what changed across the versions you installed"], ["更新日志", "一次回顾本次升级跨过的版本"]),
        item("improvement", ["Quick search", "Keep the search results visible while switching filters"], ["快速搜索", "切换筛选条件时保留搜索结果"]),
        item("note", ["Shortcut migration", "Windows builds migrated legacy global paste shortcuts to the new profile format"], ["快捷键迁移", "Windows 版本已将旧版全局粘贴快捷键迁移至新的配置格式"], "windows"),
    ),
    release("1.5.5", "2026-11-27T08:00:00Z",
        item("feature", ["Paste queue", "Undo the removal of a queue item"], ["粘贴队列", "可撤销移除队列项目的操作"]),
        item("improvement", ["Image preview", "Keep the preview in place as text recognition finishes"], ["图片预览", "文字识别完成时保持预览位置"]),
        item("fix", ["Text editor", "Restore focus after closing the editor"], ["文本编辑器", "关闭编辑器后正确恢复焦点"]),
    ),
    release("1.5.4", "2026-11-23T08:00:00Z",
        item("improvement", ["History search", "Include recognized text in image results"], ["历史搜索", "图片搜索结果可匹配识别文字"]),
        item("fix", ["Tags", "Keep the selected tag when history refreshes"], ["标签", "刷新历史时保留选中的标签"]),
    ),
    release("1.5.3", "2026-11-17T08:00:00Z",
        item("fix", ["Paste target", "Remember the previous input field when the panel closes"], ["粘贴目标", "面板关闭后记住之前的输入位置"]),
    ),
    release("1.5.2", "2026-11-10T08:00:00Z",
        item("feature", ["Panel size", "Choose a size from the appearance settings"], ["面板大小", "在外观设置中选择面板尺寸"]),
    ),
    release("1.5.1", "2026-11-02T08:00:00Z",
        item("improvement", ["Pinned items", "Keep pinned items visible while browsing history"], ["置顶项目", "浏览历史时保持置顶项目可见"]),
    ),
];

export const previewScenarios = ["upgrade", "expanded", "single", "offline", "history", "mac-store"] as const;
export type PreviewScenario = typeof previewScenarios[number];

export function previewPayload(scenario: PreviewScenario): ChangelogPayload {
    return {
        currentVersion: previewReleases[0].version,
        previousVersion: scenario === "history" ? null : scenario === "single" ? "1.5.5" : "1.5.0",
        openedForUpgrade: scenario !== "history",
        platform: scenario === "mac-store" ? "macos" : "windows",
        source: scenario === "mac-store" ? "macAppStore" : "direct",
        releases: scenario === "offline" ? [] : previewReleases,
    };
}
