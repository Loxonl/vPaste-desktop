import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

// 单一图标数据源与目标头文件相对仓库根的路径。
const MANIFEST_REL_PATH = "src-tauri/native-demo/windows/winui/icons/card-icons.json";
const HEADER_REL_PATH = "src-tauri/native-demo/windows/winui/WinUiCardArtwork.h";

const ALLOWED_ACCENT_ROLES = new Set(["action-accent", "positive-accent", "danger-accent", "none"]);
const ALLOWED_SLOTS = new Set(["shortcut", "list"]);
const SVG_PATH_RE = /^[MmLlHhVvCcSsQqTtAaZz0-9.,+\-\sEe]+$/;
const IDENTIFIER_RE = /^[A-Z][A-Za-z0-9_]*$/;

// 校验清单结构，防止无效路径、缺失 MIT 标注或非法 C++ 标识符进入头文件。
export function validateManifest(manifest) {
    if (!manifest || typeof manifest !== "object") {
        throw new Error("card-icons.json must be a JSON object.");
    }
    if (manifest.schemaVersion !== 1) {
        throw new Error(`Unsupported schemaVersion: ${manifest.schemaVersion}`);
    }
    if (manifest.license !== "MIT") {
        throw new Error(`Expected MIT license, got: ${manifest.license}`);
    }
    if (manifest.viewBox !== 24) {
        throw new Error(`Expected viewBox 24, got: ${manifest.viewBox}`);
    }
    if (typeof manifest.upstream !== "string" || !manifest.upstream.startsWith("https://")) {
        throw new Error("upstream must be an https:// URL.");
    }
    if (!Array.isArray(manifest.icons) || manifest.icons.length === 0) {
        throw new Error("icons must be a non-empty array.");
    }
    const seen = new Set();
    for (const icon of manifest.icons) {
        if (!icon || typeof icon !== "object") {
            throw new Error("Each icon entry must be an object.");
        }
        if (typeof icon.id !== "string" || !IDENTIFIER_RE.test(icon.id)) {
            throw new Error(`Invalid icon id: ${String(icon.id)}`);
        }
        if (seen.has(icon.id)) {
            throw new Error(`Duplicate icon id: ${icon.id}`);
        }
        seen.add(icon.id);
        if (!ALLOWED_SLOTS.has(icon.slot)) {
            throw new Error(`Invalid slot for ${icon.id}: ${String(icon.slot)}`);
        }
        if (typeof icon.source !== "string" || !icon.source.includes("MIT") || /[\r\n]/.test(icon.source)) {
            throw new Error(`source for ${icon.id} must be a single-line string citing MIT.`);
        }
        if (!ALLOWED_ACCENT_ROLES.has(icon.accentRole)) {
            throw new Error(`Invalid accentRole for ${icon.id}: ${String(icon.accentRole)}`);
        }
        if (typeof icon.base !== "string" || icon.base.trim().length === 0 || !SVG_PATH_RE.test(icon.base)) {
            throw new Error(`Invalid base SVG path for ${icon.id}.`);
        }
        if (typeof icon.accent !== "string") {
            throw new Error(`accent for ${icon.id} must be a string.`);
        }
        if (icon.accentRole === "none" && icon.accent.trim().length > 0) {
            throw new Error(`${icon.id} declares accentRole="none" but has a non-empty accent path.`);
        }
        if (icon.accentRole !== "none") {
            if (icon.accent.trim().length === 0 || !SVG_PATH_RE.test(icon.accent)) {
                throw new Error(`Invalid accent SVG path for ${icon.id}.`);
            }
        }
        for (const metric of ["opticalScale", "offsetX", "offsetY"]) {
            if (typeof icon[metric] !== "number" || !Number.isFinite(icon[metric])) {
                throw new Error(`Invalid numeric ${metric} for ${icon.id}.`);
            }
        }
    }
}

// 将较长的 SVG path 拆分为每行 <= 104 字符的宽字符串字面量，便于 Diff 审阅。
function formatWideStringLiteral(pathText, indent) {
    if (!pathText) {
        return `${indent}L""`;
    }
    const maxChunk = 104;
    const chunks = [];
    for (let index = 0; index < pathText.length; index += maxChunk) {
        chunks.push(pathText.slice(index, index + maxChunk));
    }
    return chunks.map((chunk) => `${indent}L"${chunk}"`).join("\n");
}

function formatNumber(value) {
    return Number.isInteger(value) ? `${value}.0` : String(value);
}

// 由清单确定性渲染 WinUiCardArtwork.h 文本（始终使用 LF 换行）。
export function renderWinUiCardArtworkHeader(manifest) {
    validateManifest(manifest);
    const lines = [
        "#pragma once",
        "",
        `// Auto-generated from ${MANIFEST_REL_PATH}`,
        "// by scripts/generate-winui-card-artwork.mjs. Do not edit by hand.",
        "// Microsoft Fluent UI System Icons, 24 Regular.",
        `// ${manifest.upstream}`,
        "/*",
        "MIT License",
        "",
        "Copyright (c) 2020 Microsoft Corporation",
        "",
        'Permission is hereby granted, free of charge, to any person obtaining a copy',
        'of this software and associated documentation files (the "Software"), to deal',
        "in the Software without restriction, including without limitation the rights",
        "to use, copy, modify, merge, publish, distribute, sublicense, and/or sell",
        "copies of the Software, and to permit persons to whom the Software is",
        "furnished to do so, subject to the following conditions:",
        "",
        "The above copyright notice and this permission notice shall be included in all",
        "copies or substantial portions of the Software.",
        "",
        'THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR',
        "IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,",
        "FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE",
        "AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER",
        "LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,",
        "OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE",
        "SOFTWARE.",
        "*/",
        "",
        "namespace vpaste::winui::CardArtwork {",
        "",
        "// 双层点睛矢量图元数据：base 沿用原生四态前景色，accent 在非高对比度可用态使用强调色。",
        "struct DualLayerGlyph {",
        "    const wchar_t *base;",
        "    const wchar_t *accent;",
        "    double opticalScale = 1.12;",
        "    double offsetX = 0.0;",
        "    double offsetY = 0.0;",
        "};",
        "",
    ];

    for (const icon of manifest.icons) {
        lines.push(`// ${icon.source} [${icon.slot}, accentRole=${icon.accentRole}]`);
        lines.push(`inline constexpr DualLayerGlyph ${icon.id}{`);
        lines.push(`${formatWideStringLiteral(icon.base, "    ")},`);
        lines.push(`${formatWideStringLiteral(icon.accent, "    ")},`);
        lines.push(
            `    ${formatNumber(icon.opticalScale)}, ${formatNumber(icon.offsetX)}, ${formatNumber(icon.offsetY)},`,
        );
        lines.push("};");
        lines.push("");
    }

    lines.push("}  // namespace vpaste::winui::CardArtwork");
    lines.push("");
    return lines.join("\n");
}

function escapeHtml(text) {
    return String(text)
        .replaceAll("&", "&amp;")
        .replaceAll("<", "&lt;")
        .replaceAll(">", "&gt;")
        .replaceAll('"', "&quot;");
}

// 生成浅色 / 深色 / 高对比度三栏对照验收页，供后续新增图标时快速肉眼验收。
export function renderPreviewHtml(manifest) {
    validateManifest(manifest);
    const themes = [
        {
            name: "Light (SystemAccentColorDark2)",
            bg: "#F3F3F3",
            card: "#FFFFFF",
            border: "#E0E0E0",
            text: "#1B1B1B",
            muted: "#5E5E5E",
            base: "#1B1B1B",
            accent: "#003E92",
            positive: "#16734B",
            danger: "#C42B1C",
        },
        {
            name: "Dark (SystemAccentColorLight3)",
            bg: "#202020",
            card: "#2C2C2C",
            border: "#3D3D3D",
            text: "#FFFFFF",
            muted: "#B8B8B8",
            base: "#FFFFFF",
            accent: "#99EBFF",
            positive: "#65D9A0",
            danger: "#FF99A4",
        },
        {
            name: "High Contrast (Fallback to Base)",
            bg: "#000000",
            card: "#000000",
            border: "#FFFFFF",
            text: "#FFFFFF",
            muted: "#FFFF00",
            base: "#FFFFFF",
            accent: "#FFFFFF",
            positive: "#FFFFFF",
            danger: "#FFFFFF",
        },
    ];

    const sections = themes
        .map((theme) => {
            const cells = manifest.icons
                .map((icon) => {
                    const size = icon.slot === "shortcut" ? 18 : 16;
                    const accentColor =
                        icon.accentRole === "positive-accent"
                            ? theme.positive
                            : icon.accentRole === "danger-accent"
                              ? theme.danger
                              : theme.accent;
                    const accentPath = icon.accent
                        ? `<path d="${escapeHtml(icon.accent)}" fill="${accentColor}" />`
                        : "";
                    const svg = (px) =>
                        `<svg width="${px}" height="${px}" viewBox="0 0 24 24" aria-hidden="true">` +
                        `<path d="${escapeHtml(icon.base)}" fill="${theme.base}" />` +
                        `${accentPath}</svg>`;
                    return `
          <div class="cell" style="background:${theme.card};border-color:${theme.border}">
            <div class="glyphs">
              <span class="badge">${svg(size)}</span>
              <span class="zoom">${svg(36)}</span>
            </div>
            <div class="id">${escapeHtml(icon.id)}</div>
            <div class="meta" style="color:${theme.muted}">${size} DIP · ${escapeHtml(icon.accentRole)}</div>
          </div>`;
                })
                .join("\n");
            return `
      <section style="background:${theme.bg};color:${theme.text};border-color:${theme.border}">
        <h2>${escapeHtml(theme.name)}</h2>
        <div class="grid">${cells}</div>
      </section>`;
        })
        .join("\n");

    return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>WinUI Card Duotone Artwork Preview</title>
  <style>
    body { margin: 0; padding: 24px; font: 13px/1.4 "Segoe UI", system-ui, sans-serif; background: #141414; color: #f0f0f0; }
    h1 { margin: 0 0 16px; font-size: 18px; }
    section { border: 1px solid; border-radius: 10px; padding: 16px; margin-bottom: 18px; }
    h2 { margin: 0 0 12px; font-size: 14px; }
    .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 10px; }
    .cell { border: 1px solid; border-radius: 8px; padding: 10px; display: flex; flex-direction: column; gap: 6px; }
    .glyphs { display: flex; align-items: center; justify-content: space-between; min-height: 40px; }
    .badge { display: inline-flex; align-items: center; justify-content: center; width: 32px; height: 32px; border-radius: 6px; background: rgba(128,128,128,0.12); }
    .zoom { display: inline-flex; align-items: center; justify-content: center; }
    .id { font-weight: 600; }
    .meta { font-size: 11px; }
  </style>
</head>
<body>
  <h1>WinUI Card Duotone Artwork (${manifest.icons.length} icons, viewBox ${manifest.viewBox})</h1>
  ${sections}
</body>
</html>
`;
}

function main() {
    const args = process.argv.slice(2);
    const checkMode = args.includes("--check");
    const previewIndex = args.indexOf("--preview");
    const previewPath = previewIndex !== -1 ? args[previewIndex + 1] : null;
    if (previewIndex !== -1 && !previewPath) {
        console.error("--preview requires an output HTML path.");
        process.exit(1);
    }

    const scriptPath = fileURLToPath(import.meta.url);
    const repoRoot = resolve(dirname(scriptPath), "..");
    const manifestPath = resolve(repoRoot, MANIFEST_REL_PATH);
    const headerPath = resolve(repoRoot, HEADER_REL_PATH);
    const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
    const expectedHeader = renderWinUiCardArtworkHeader(manifest);

    if (previewPath) {
        const absolutePreview = resolve(previewPath);
        mkdirSync(dirname(absolutePreview), { recursive: true });
        writeFileSync(absolutePreview, renderPreviewHtml(manifest), "utf8");
        console.log(`Wrote WinUI card artwork preview to ${absolutePreview}`);
        if (!checkMode) return;
    }

    if (checkMode) {
        const currentHeader = readFileSync(headerPath, "utf8").replaceAll("\r\n", "\n");
        if (currentHeader !== expectedHeader) {
            console.error(
                `${HEADER_REL_PATH} is out of sync with ${MANIFEST_REL_PATH}. Run: npm run generate:winui-card-artwork`,
            );
            process.exit(1);
        }
        console.log(`Verified ${HEADER_REL_PATH} matches ${MANIFEST_REL_PATH} (${manifest.icons.length} icons).`);
        return;
    }

    writeFileSync(headerPath, expectedHeader, "utf8");
    console.log(`Generated ${HEADER_REL_PATH} from ${MANIFEST_REL_PATH} (${manifest.icons.length} icons).`);
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url))) {
    main();
}
