#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const MAX_RELEASES = 20;
const MAX_BYTES = 512 * 1024;
const VERSION_PATTERN = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-rc\.(0|[1-9]\d*))?$/;
const CATEGORIES = {
  en: new Map([["Notes", "note"], ["New features", "feature"], ["Improvements", "improvement"], ["Fixes", "fix"]]),
  zh: new Map([["注意事项", "note"], ["新功能", "feature"], ["优化", "improvement"], ["修复", "fix"]]),
};
const TYPES = new Set(CATEGORIES.en.values());
const PLATFORMS = new Set(["windows", "macos", "linux"]);
const STANDING_NOTE_RULES = [
  {
    id: "windows-signature",
    matches: (title, text) =>
      /^Windows\s*(?:signature|code\s*signing|签名|代码签名)$/i.test(title)
      || (/\bWindows\b/i.test(title) && /(?:SmartScreen|Unknown publisher|未知发布者)/i.test(text)),
  },
  {
    id: "windows-app-runtime",
    matches: (title, text) =>
      /^Windows\s+App\s+Runtime(?:\s*(?:&|and|\/|与|和)\s*(?:fallback|WebView(?:\s+fallback)?|回退(?:说明)?))?$/i.test(title)
      || (/(?:Windows\s+App\s+Runtime|\bWinUI\b)/i.test(title)
        && /--main-ui=webview/i.test(text)
        && /(?:fall\s*back|fallback|回退)/i.test(text)),
  },
  {
    id: "macos-compatibility",
    matches: (title, text) =>
      /^macOS\s*(?:compatibility|version\s+compatibility|版本兼容|兼容说明)$/i.test(title)
      || (/\bmacOS\b/i.test(title)
        && /(?:NSVisualEffectView|Liquid Glass|液态玻璃)/i.test(text)
        && /(?:11\.0|11[–-]15)/i.test(text)),
  },
  {
    id: "rollback-guidance",
    matches: (title, text) =>
      /^(?:Rollback(?:\s*(?:&|and|\/)\s*previous\s+stable)?|Previous\s+stable|旧版兜底(?:与回退)?|旧版回退|上一稳定版兜底)(?:\s*[（(][^）)]*[）)])?$/i.test(title)
      || (/(?:blocks?\s+direct\s+downgrades?|installer\s+downgrade\s+block|阻止直接降级)/i.test(text)
        && /(?:uninstall|卸载)/i.test(text)),
  },
  {
    id: "rc-channel-switch",
    matches: (title, text) =>
      /^RC\s*(?:users?|测试用户(?:升级提醒)?)(?:\s*[（(][^）)]*[）)])?$/i.test(title)
      || /(?:switch\s+(?:back\s+)?to\s+the\s+stable\s+channel|切回\s*stable\s*通道)/i.test(text),
  },
];

function parseVersion(version) {
  const match = typeof version === "string" && VERSION_PATTERN.exec(version);
  if (!match) throw new Error(`Unsupported release version: ${version}`);
  return { core: match.slice(1, 4).map(BigInt), rc: match[4] === undefined ? null : BigInt(match[4]) };
}

export function compareReleaseVersions(left, right) {
  const a = parseVersion(left);
  const b = parseVersion(right);
  for (let index = 0; index < a.core.length; index += 1) {
    if (a.core[index] !== b.core[index]) return a.core[index] < b.core[index] ? -1 : 1;
  }
  if (a.rc === b.rc) return 0;
  if (a.rc === null) return 1;
  if (b.rc === null) return -1;
  return a.rc < b.rc ? -1 : 1;
}

export function assertChannelVersion(channel, version) {
  if (channel !== "stable" && channel !== "rc") throw new Error(`Unsupported update channel: ${channel}`);
  const { rc } = parseVersion(version);
  if (channel === "stable" && rc !== null) throw new Error(`Stable channel cannot publish prerelease ${version}`);
  if (channel === "rc" && rc === null) throw new Error(`RC channel only publishes -rc versions, got ${version}`);
}

function stripReleaseExtras(markdown) {
  let fence;
  const body = markdown.replace(/\r\n?/g, "\n").split("\n").map(line => {
    const marker = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line);
    if (!fence && marker) {
      fence = marker[1];
      return "";
    }
    if (!fence) return line;
    if (marker && marker[1][0] === fence[0] && marker[1].length >= fence.length && !marker[2].trim()) {
      fence = undefined;
    }
    return "";
  }).join("\n");
  const markers = /<!--\s*vpaste-downloads:start\s*-->[\s\S]*?(?:<!--\s*vpaste-downloads:end\s*-->|$)|<!--\s*vpaste-changelog:ignore-(start|end)\s*-->|<!--[\s\S]*?-->|<\/?details\b[^>]*>/gi;
  let text = "";
  let depth = 0;
  let inIgnore = false;
  let end = 0;
  for (const match of body.matchAll(markers)) {
    const ignoreDirective = match[1]?.toLowerCase();
    if (ignoreDirective) {
      if (depth > 0) continue;
      if (ignoreDirective === "start") {
        if (inIgnore) {
          throw new Error("Malformed vpaste-changelog:ignore markers: nested ignore-start marker");
        }
        text += body.slice(end, match.index);
        inIgnore = true;
      } else {
        if (!inIgnore) {
          throw new Error("Malformed vpaste-changelog:ignore markers: unexpected ignore-end marker");
        }
        inIgnore = false;
      }
      end = match.index + match[0].length;
      continue;
    }
    if (inIgnore) continue;
    const openingDetails = /^<details\b/i.test(match[0]);
    const closingDetails = /^<\/details\b/i.test(match[0]);
    if (depth === 0) {
      const lineStart = body.lastIndexOf("\n", match.index - 1) + 1;
      if (closingDetails || (openingDetails && body.slice(lineStart, match.index).trim())) continue;
      text += body.slice(end, match.index);
    }
    end = match.index + match[0].length;
    if (openingDetails) depth += 1;
    if (closingDetails) depth -= 1;
  }
  if (inIgnore) {
    throw new Error("Malformed vpaste-changelog:ignore markers: missing closing ignore-end marker");
  }
  if (depth === 0) text += body.slice(end);
  return text.replace(/^[ \t]*\[Source \/ 源码\]\(.*\)\s*·\s*\[Full changelog \/ 完整变更\]\(.*\)[ \t]*$/gim, "");
}

function plainText(value) {
  return value
    .replace(/!?\[([^\]]+)\]\((?:[^()\s]|\([^()]*\))+(?:\s+"[^"]*")?\)/g, "$1")
    .replace(/<\/?[a-z][a-z\d-]*(?:\s[^<>]*?)?\s*\/?>|<https?:\/\/[^>]+>/gi, "")
    .replace(/`+([^`]+)`+|\*\*([^*]+)\*\*|__([^_]+)__/g, "$1$2$3")
    .replace(/\\([\\`*_{}\[\]()#+.!-])/g, "$1")
    .trim();
}

function itemPlatform(title) {
  // Shared notes can mention operating systems; only classify clearly scoped labels.
  const platformsInTitle = [/\b(?:Windows|WinUI)\b/i, /\b(?:macOS|AppKit)\b/i, /\bLinux\b/i];
  if (platformsInTitle.filter(pattern => pattern.test(title)).length > 1) return undefined;
  if (/^(?:Windows\s*(?:signature\b|code signing\b|app runtime\b|installer\b|packages?\b|only\b|签名|安装包|安装程序|专属)|WinUI\b)/i.test(title)) return "windows";
  if (/^(?:macOS\s*(?:only\b|专属)|AppKit\b)/i.test(title)) return "macos";
  if (/^Linux\s*(?:only\b|专属)/i.test(title)) return "linux";
  return undefined;
}

export function parseReleaseNotes(markdown) {
  if (typeof markdown !== "string") throw new Error("Release notes have no Markdown body");
  const notes = { en: [], zh: [] };
  let language;
  let type;
  let item;
  const finishItem = () => {
    if (!item) return;
    const title = plainText(item.title);
    const text = plainText(item.text);
    if (title && text) {
      const platform = itemPlatform(title);
      notes[item.language].push({ type: item.type, title, text, ...(platform ? { platform } : {}) });
    }
    item = undefined;
  };
  for (const line of stripReleaseExtras(markdown).split("\n")) {
    const heading = /^\s{0,3}(#{1,6})\s+(.+?)\s*$/.exec(line);
    if (heading) {
      finishItem();
      const [, level, label] = heading;
      if (level.length <= 2) {
        language = level === "##" && label === "English" ? "en" : level === "##" && label === "中文" ? "zh" : undefined;
      }
      type = language && level === "###" ? CATEGORIES[language].get(label.replace(/^(?:⚠|✨|⚙|🐛)\uFE0F?\s*/, "")) : undefined;
      continue;
    }
    const bullet = /^\s*[-+*]\s+\*\*(.+?)\*\*\s*[:：]\s*(.*)$/.exec(line);
    if (language && type && bullet) {
      finishItem();
      item = { language, type, title: bullet[1], text: bullet[2] };
    } else if (item && /^ {2,}\S/.test(line) && !/^\s*[-+*]\s/.test(line)) {
      item.text += ` ${line.trim()}`;
    } else {
      finishItem();
    }
  }
  finishItem();
  return notes;
}

function validateRelease(release, channel) {
  assertChannelVersion(channel, release?.version);
  if (typeof release.publishedAt !== "string"
      || !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d)$/.test(release.publishedAt)
      || !Number.isFinite(Date.parse(release.publishedAt))) {
    throw new Error(`Invalid publication date for v${release.version}`);
  }
  if (release.preserveNoteOrder !== undefined && typeof release.preserveNoteOrder !== "boolean") {
    throw new Error(`Invalid preserveNoteOrder for v${release.version}`);
  }
  for (const language of ["en", "zh"]) {
    const entries = release.notes?.[language];
    if (!Array.isArray(entries) || entries.length === 0) {
      throw new Error(`Release v${release.version} has no structured ${language} notes; use the bilingual release template`);
    }
    for (const entry of entries) {
      if (!TYPES.has(entry?.type) || typeof entry.title !== "string" || !entry.title.trim()
          || typeof entry.text !== "string" || !entry.text.trim()
          || (entry.platform !== undefined && !PLATFORMS.has(entry.platform))) {
        throw new Error(`Invalid ${language} changelog item for v${release.version}`);
      }
    }
  }
}

export function findStandingNotes(notes) {
  const matches = [];
  for (const language of ["en", "zh"]) {
    for (const entry of notes?.[language] ?? []) {
      if (entry?.type !== "note") continue;
      const rule = STANDING_NOTE_RULES.find(candidate => candidate.matches(entry.title ?? "", entry.text ?? ""));
      if (rule) {
        matches.push({ language, rule: rule.id, title: entry.title, text: entry.text });
      }
    }
  }
  return matches;
}

function formatStandingNoteSummary(standingNotes) {
  return standingNotes
    .map(item => `  - [${item.language}] "${item.title}" (${item.rule})`)
    .join("\n");
}

function warnStandingNotes(notes, version) {
  const standingNotes = findStandingNotes(notes);
  if (standingNotes.length === 0) return;
  console.warn(
    `Warning: Release v${version} includes standing notice(s) under ## English / ## 中文 Notes:\n`
    + `${formatStandingNoteSummary(standingNotes)}\n`
    + "Move standing notices into the standalone '## Install & compatibility notes / 安装与兼容说明' section "
    + "(or wrap with <!-- vpaste-changelog:ignore-start --> / <!-- vpaste-changelog:ignore-end -->) "
    + "so they do not repeat in the in-app changelog.",
  );
}

export function checkReleaseNotes(markdown) {
  const notes = parseReleaseNotes(markdown);
  for (const language of ["en", "zh"]) {
    if (!Array.isArray(notes[language]) || notes[language].length === 0) {
      throw new Error(`Release notes have no structured ${language} items; use the bilingual release template`);
    }
  }
  const standingNotes = findStandingNotes(notes);
  if (standingNotes.length > 0) {
    throw new Error(
      "Standing notice(s) found inside ## English / ## 中文 Notes (would repeat in the in-app changelog):\n"
      + `${formatStandingNoteSummary(standingNotes)}\n`
      + "Move them to '## Install & compatibility notes / 安装与兼容说明' after '## 中文' "
      + "(or wrap with <!-- vpaste-changelog:ignore-start --> / <!-- vpaste-changelog:ignore-end -->).",
    );
  }
  return notes;
}

export function releaseFromGitHub(payload, channel, expectedTag) {
  const source = payload?.release ?? payload;
  const tag = source?.tag_name ?? source?.tagName;
  const draft = source?.draft ?? source?.isDraft;
  const prerelease = source?.prerelease ?? source?.isPrerelease;
  if (tag !== expectedTag || draft !== false || prerelease !== (channel === "rc")) {
    throw new Error(`GitHub Release must be published as ${expectedTag} on the ${channel} channel`);
  }
  const release = {
    version: tag.slice(1),
    publishedAt: source.published_at ?? source.publishedAt,
    preserveNoteOrder: true,
    notes: parseReleaseNotes(source.body),
  };
  validateRelease(release, channel);
  warnStandingNotes(release.notes, release.version);
  return release;
}

export function validateChangelog(feed, channel) {
  if (feed?.schemaVersion !== 1 || feed.channel !== channel || !Array.isArray(feed.releases)
      || feed.releases.length === 0 || feed.releases.length > MAX_RELEASES
      || Buffer.byteLength(JSON.stringify(feed, null, 2)) + 1 > MAX_BYTES) {
    throw new Error(`Invalid ${channel} changelog feed`);
  }
  for (let index = 0; index < feed.releases.length; index += 1) {
    const release = feed.releases[index];
    validateRelease(release, channel);
    if (index > 0 && compareReleaseVersions(feed.releases[index - 1].version, release.version) <= 0) {
      throw new Error(`The ${channel} changelog must contain unique versions in descending order`);
    }
  }
  return feed;
}

export function mergeChangelog(existing, release, channel) {
  if (existing !== null) validateChangelog(existing, channel);
  validateRelease(release, channel);
  const releases = (existing?.releases ?? []).filter(item => item.version !== release.version);
  releases.push(release);
  releases.sort((a, b) => compareReleaseVersions(b.version, a.version));
  return validateChangelog({ schemaVersion: 1, channel, releases: releases.slice(0, MAX_RELEASES) }, channel);
}

function readReleaseMarkdown(filePath) {
  const raw = fs.readFileSync(filePath, "utf8");
  const trimmed = raw.trimStart();
  if (filePath.toLowerCase().endsWith(".json") || trimmed.startsWith("{")) {
    const parsed = JSON.parse(raw);
    const body = parsed?.release?.body ?? parsed?.body;
    if (typeof body !== "string") {
      throw new Error(`JSON file ${filePath} does not contain a release body string`);
    }
    return body;
  }
  return raw;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const args = process.argv.slice(2);
  if (args[0] === "--check") {
    try {
      const targetFile = args[1];
      if (!targetFile || args.length !== 2) {
        throw new Error("Usage: node scripts/release-changelog.mjs --check <release-notes.md|release.json>");
      }
      const notes = checkReleaseNotes(readReleaseMarkdown(targetFile));
      console.log(`Release notes check passed: ${notes.en.length} en item(s), ${notes.zh.length} zh item(s), 0 standing note(s) in language sections.`);
    } catch (error) {
      console.error(`Release notes check failed: ${error.message}`);
      process.exitCode = 1;
    }
  } else {
    try {
      const [releaseFile, outputFile, channel, tag] = args;
      const release = releaseFromGitHub(JSON.parse(fs.readFileSync(releaseFile, "utf8")), channel, tag);
      fs.mkdirSync(path.dirname(outputFile), { recursive: true });
      fs.writeFileSync(outputFile, `${JSON.stringify(mergeChangelog(null, release, channel), null, 2)}\n`);
    } catch (error) {
      console.error(`Generating release changelog failed: ${error.message}`);
      process.exitCode = 1;
    }
  }
}
