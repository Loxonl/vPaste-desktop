# Release Notes Format and Template

This is the shared release-note format for Windows and macOS maintainers, for
both Stable and RC releases. Use it with the [release checklist](release-checklist.md).
The [v1.7.0 notes](https://github.com/Loxonl/vPaste-desktop/releases/tag/v1.7.0)
are a published example, not a list of changes to copy into later versions.

## Writing rules

1. Set the GitHub Release title to exactly its tag, such as `v1.7.0` or
   `v1.7.1-rc.1`. Start the body with `## English`; do not repeat the product
   and version in a `# vPaste ...` heading.
2. Put `## English` before `## 中文`, with matching user-facing changes in
   both languages. Only these two `##` sections are extracted into the in-app
   `changelog.json` feed. Under each language, use these categories in order and
   omit empty categories:
   - `### ✨ New features` / `### ✨ 新功能`
   - `### ⚙️ Improvements` / `### ⚙️ 优化`
   - `### 🐛 Fixes` / `### 🐛 修复`
   - `### ⚠️ Notes` / `### ⚠️ 注意事项`, **only** for release-specific warnings
     or required actions (omit for routine releases)

   Only when a major change requires action before upgrading, put that warning
   under a leading `### ⚠️ Notes` / `### ⚠️ 注意事项` heading in both languages.
   The app follows the order you write on GitHub. Do **not** place recurring
   standing notices (Windows App Runtime / WebView fallback, unsigned Windows
   SmartScreen warning, macOS compatibility / Liquid Glass fallback, or generic
   rollback instructions) inside `## English` or `## 中文`; put them in the
   separate `## Install & compatibility notes / 安装与兼容说明` section below
   `## 中文` instead.
3. Use unordered lists. Each item is `- **Feature name**: one short sentence`
   or `- **功能名称**：一句简短说明`. Use the actual feature or component name,
   such as **Mouse controls**, **Preview focus**, **鼠标操作**, or **预览焦点**.
   Avoid vague comparisons, metaphors, and promotional labels such as
   “More flexible mouse controls” or “更灵活的鼠标操作”. Put the colon outside
   the bold delimiters so Chinese labels render correctly on GitHub.
4. Describe the addition, adjustment, or bug directly in one sentence. Do not
   substitute generated PR titles for reviewed bilingual summaries; original
   PR references may remain in a collapsed details block.
5. Keep `## English` and `## 中文` scoped to what actually changed in this
   release. Do not carry forward stock v1.6.x history-format reminders, old
   backup prompts, or standing platform boilerplate into `### ⚠️ Notes` /
   `### ⚠️ 注意事项`. Put standing GitHub-only notices—Windows App Runtime
   2.6.5+ & `--main-ui=webview` fallback, unsigned Windows packages ("Unknown
   publisher" / SmartScreen) while the unsigned policy is active, macOS 11+ /
   Liquid Glass fallback, and rollback instructions—under the separate
   `## Install & compatibility notes / 安装与兼容说明` heading after `## 中文`,
   with `### English` and `### 中文` subsections. Because `release-changelog.mjs`
   only parses `## English` and `## 中文`, this section stays visible on GitHub
   Releases without repeating in the in-app changelog. If a rare GitHub-only
   block must appear inside a language section, wrap it in
   `<!-- vpaste-changelog:ignore-start -->` and
   `<!-- vpaste-changelog:ignore-end -->` (or a `<details>` block).
6. Do not add a `Packages / 安装包` section or package-type boilerplate.
   Source and compare links may occupy one shared line after
   `## Install & compatibility notes / 安装与兼容说明` and before the download
   table. **Always verify both links before publishing or editing:**
   `<full-source-sha>` must match the exact commit SHA targeted by this tag,
   and `<new-tag>` in `compare/<previous-tag>...<new-tag>` must match the
   current Release tag (do not leave an earlier RC tag or commit SHA when
   revising notes across consecutive RCs).
7. End the body with the managed manual-download table immediately above Assets.
   The download block contains only the table: no `Downloads / 下载` heading,
   explanatory paragraphs, checksum links, or metadata links. Checksums,
   licenses, signatures, and updater archives remain available in Assets;
   removing note text does not remove those files or their validation.
8. Before publishing, run `npm run check:release-notes -- <path-to-notes.md>`
   to verify bilingual structure and confirm no standing notices were
   accidentally placed under `## English` or `## 中文` `Notes`. Preview the
   final body with GitHub's Markdown renderer. Check category order, bold
   labels, bilingual content, release-specific warnings, standing install notes,
   exact footer Source/compare links, and actual download URLs.
   When editing historical notes, preserve maintenance warnings and lifecycle
   metadata unless their removal was explicitly approved; never replace assets,
   tags, release dates, Stable/RC status, or updater feeds to restyle a page.

## Copyable body

Replace the example labels and descriptions, remove empty categories, and fill
in the actual source SHA and comparison tags. Add `### ⚠️ Notes` /
`### ⚠️ 注意事项` inside `## English` / `## 中文` **only** when this specific
release has a breaking change or required upgrade action. Keep the standing
`## Install & compatibility notes / 安装与兼容说明` section below `## 中文`
for GitHub Release visitors.

```markdown
## English

### ✨ New features

- **Feature name**: Describe the addition in one short sentence

### ⚙️ Improvements

- **Feature name**: Describe the adjustment in one short sentence

### 🐛 Fixes

- **Component name**: Describe the bug fixed in one short sentence

## 中文

### ✨ 新功能

- **功能名称**：用一句话说明新增功能

### ⚙️ 优化

- **功能名称**：用一句话说明调整内容

### 🐛 修复

- **组件名称**：用一句话说明修复的问题

## Install & compatibility notes / 安装与兼容说明

### English

- **Windows App Runtime & fallback**: WinUI 3 requires Windows 10 1809+ and x64 Windows App Runtime 2.6.5+; Windows 10 1709+ or systems without the runtime fall back automatically to WebView, and you can quit vPaste and launch with `--main-ui=webview` anytime
- **Windows signature**: Windows packages are currently unsigned and may show “Unknown publisher” or SmartScreen warnings
- **macOS compatibility**: Supports macOS 11.0+ on Apple silicon and Intel (Developer ID signed and notarized); Liquid Glass requires macOS 26+, while macOS 11–15 automatically uses native frosted glass (`NSVisualEffectView`)
- **Rollback**: History storage remains backward-compatible with previous stable releases; on Windows, uninstall the current version first (user data is kept by default) before installing an older version because the installer blocks direct downgrades

### 中文

- **Windows App Runtime 与回退**：WinUI 3 需要 Windows 10 1809+ 与 x64 Windows App Runtime 2.6.5+；Windows 10 1709+ 或未安装运行时将自动安全回退到 WebView，也可随时完全退出后通过 `--main-ui=webview` 手动切换
- **Windows 签名**：Windows 安装包暂未进行代码签名，可能显示「未知发布者」或 SmartScreen 提示
- **macOS 版本兼容**：最低支持 macOS 11.0（Apple 芯片与 Intel，已完成 Developer ID 签名与公证）；液态玻璃（Liquid Glass）需 macOS 26+，macOS 11–15 将自动降级为原生磨砂材质（`NSVisualEffectView`）
- **旧版回退**：历史数据保持向后兼容；Windows 安装器默认阻止直接降级，回退前请先卸载当前版本（默认保留数据）再安装旧版

[Source / 源码](https://github.com/Loxonl/vPaste-desktop/commit/<full-source-sha>) · [Full changelog / 完整变更](https://github.com/Loxonl/vPaste-desktop/compare/<previous-tag>...<new-tag>)
```

## Download automation

Do not copy a previous version's download URLs. After packages are uploaded,
the existing workflows call `scripts/update-release-downloads.mjs` to append
the real table between `<!-- vpaste-downloads:start -->` and
`<!-- vpaste-downloads:end -->`. Hidden markers are retained for safe refreshes.
For a manual refresh, preview before publishing:

```powershell
node scripts/update-release-downloads.mjs --repo Loxonl/vPaste-desktop --tag v<version>
node scripts/update-release-downloads.mjs --repo Loxonl/vPaste-desktop --tag v<version> --publish
```

The helper validates uploaded manual-install packages and `SHA256SUMS.txt`,
normalizes the language order and unsafe bold labels, and replaces only its
managed download block. It does not invent translations, classify changes,
rewrite feature names, or remove handwritten headings or warnings. Maintainers
must author and review the body using the format above, including for a private
draft whose initial workflow-generated notes are only a starting point.
