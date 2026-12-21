// @ts-check
/**
 * Work order 52: the independent library page (L1, L3, L4). Three tabs (我的脚本 / 官方精选 /
 * 可用更新); browse, view source, share, disable, delete in three separate parts, install a
 * curated version, update after the full difference, roll back as its own choice, and explain
 * every state offline. The catalog body comes from the host after it verified signatures
 * (work order 50/51); this page never verifies, downloads or runs anything. Sharing copies
 * only the stored package text; importing previews and installs without running.
 */

/**
 * @typedef {{ version: string, digest: string }} Prev
 * @typedef {{ install: string, origin: "local" | "private" | "curated", source?: string, id: string, name: string, version: string, digest: string,
 *   previous: Prev | null, disabled: null | "user" | "revoked" | "risk" | "broken", grants: string[], secrets: string[], settings: Record<string, any>,
 *   text: string, running: number, deferred?: string | null, platforms?: string[], draft?: boolean, hostStart?: string | null,
 *   pending?: string[], unbound?: string[], recovery?: string | null }} Install
 * @typedef {{ revision: number, expires: number, entries: any[], revoked: { source: string, id: string, version: string }[], delisted: { id: string, version: string }[], riskDisabled: string[], lifted: string[] }} CatalogBody
 * @typedef {"mine" | "curated" | "updates"} Tab
 * @typedef {{ kind: "source", install: string } | { kind: "shareBlocked", install: string }
 *   | { kind: "remove", install: string, script: boolean, settings: boolean, secrets: boolean, problem: string | null }
 *   | { kind: "rollback", install: string, to: string, problem: string | null }
 *   | { kind: "install", entry: any, problem: string | null }
 *   | { kind: "update", install: string, entry: any, added: string[], removed: string[], reselect: string[], problem: string | null, pending: boolean, running?: string | null }
 *   | { kind: "import", text: string, result: any }} Dialog
 */

export const TABS = /** @type {const} */ (["mine", "curated", "updates"]);
export const TAB_TEXT = { mine: "我的脚本", curated: "官方精选", updates: "可用更新" };
export const SHARE_NOTE = "已复制脚本文本：只含清单和代码，不含设置、凭据、授权、历史和结果";

/** @param {{ installs?: Install[], catalog?: CatalogBody | null, now: number, lastCheck?: number | null, online?: boolean, platform?: string }} o */
export function library(o) {
  return {
    tab: /** @type {Tab} */ ("mine"), query: "", installs: o.installs ?? [], catalog: o.catalog ?? null, now: o.now,
    lastCheck: o.lastCheck ?? null, online: o.online ?? true, platform: o.platform ?? "windows",
    /** @type {Dialog | null} */ dialog: null, /** @type {string | null} */ notice: null,
    /** @type {{ text: string, host: boolean }[]} */ clipboard: [], /** @type {string[]} */ log: [], runs: 0, next: 1, revision: 0,
    // X-P26-2: every revocation a trusted catalog ever carried, as the host keeps it. A later
    // catalog that leaves a notice out does not bring that version back.
    /** @type {{ source: string, id: string, version: string }[]} */ revokedSeen: [...(o.catalog?.revoked ?? [])],
  };
}
/** @typedef {ReturnType<typeof library>} LibraryState */

/** Three-part version, numerically. @param {string} v */
export const ver = (v) => v.split(".").map(Number);
/** @param {string} a @param {string} b */
export const newer = (a, b) => { const [x, y] = [ver(a), ver(b)]; for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] > y[i]; return false; };

/** @param {LibraryState} s */
export function expired(s) { return !!s.catalog && s.now >= s.catalog.expires; }
/** @param {CatalogBody} c @param {string} src @param {string} id @param {string} v */
const revoked = (c, src, id, v) => c.revoked.some((r) => r.source === src && r.id === id && r.version === v);
/** @param {CatalogBody} c @param {string} id @param {string} v */
const delisted = (c, id, v) => c.delisted.some((r) => r.id === id && r.version === v);

/** Newest installable entry per source and id (not delisted, revoked or risk-disabled). @param {LibraryState} s */
export function curated(s) {
  const c = s.catalog;
  if (!c) return [];
  /** @type {Map<string, any>} */
  const best = new Map();
  for (const e of c.entries) {
    if (delisted(c, e.id, e.version) || everRevoked(s, e.source, e.id, e.version) || c.riskDisabled.includes(e.canonicalSha256)) continue;
    const k = `${e.source}\0${e.id}`;
    const cur = best.get(k);
    if (!cur || newer(e.version, cur.version)) best.set(k, e);
  }
  const q = s.query.trim().toLowerCase();
  return [...best.values()].filter((e) => !q || `${e.name} ${e.description} ${e.id}`.toLowerCase().includes(q));
}

/** @param {LibraryState} s */
export function updates(s) {
  const list = curated({ ...s, query: "" });
  return s.installs.filter((i) => i.origin === "curated").flatMap((i) => {
    const e = list.find((x) => x.source === i.source && x.id === i.id);
    return e && newer(e.version, i.version) ? [{ install: i, entry: e }] : [];
  });
}

/** Why an install cannot run now, in words, or null. @param {LibraryState} s @param {Install} i */
export function blocked(s, i) {
  if (i.disabled === "risk") return "内容风险禁用：这份脚本内容已被标记为有风险，不能运行、安装或回退";
  if (i.disabled === "revoked") return "发布已撤回：该版本不能再启动，已开始的任务按取消流程结束";
  if (i.disabled === "broken") return "本地包损坏，等待修复";
  if (i.disabled === "user") return "你已禁用这个脚本";
  // P10-01: the host's start check also refuses a draft its SDK cannot run and a package not
  // written for this platform; the page says so instead of offering a run the host refuses.
  if (i.draft) return "草稿：本机宿主不支持这个脚本的 SDK 版本，不能运行，可以查看源码或删除";
  const plats = i.platforms ?? manifestOf(i)?.platforms;
  if (Array.isArray(plats) && !plats.includes(s.platform)) return "当前平台不支持：这个脚本没有写明支持本机系统";
  if (i.origin === "curated" && expired(s)) return "精选证明已过期：联网刷新目录前暂停新运行和切换";
  if (i.origin === "curated" && !s.catalog) return "没有可信目录记录，暂停新运行";
  return null;
}

/** The banner the page shows about catalog freshness. @param {LibraryState} s */
export function freshness(s) {
  if (s.lastCheck === null) return "尚未检查精选目录。已安装的脚本离线也能使用";
  const when = stamp(s.lastCheck);
  if (expired(s)) return `精选证明已过期（上次成功检查 ${when}）。精选脚本暂停新运行和切换，本机创建和私下导入的脚本不受影响`;
  if (!s.online) return `离线 · 上次成功检查 ${when}。之后的撤回和风险通知还看不到`;
  return `上次检查 ${when}`;
}

/** Synthetic clock to text (UTC, no locale APIs). @param {number} t */
export function stamp(t) { return new Date(t * 1000).toISOString().slice(0, 16).replace("T", " ") + " UTC"; }

/** Suspected hard-coded secrets block direct sharing (same idea as the host check). @param {string} text */
export function secretLike(text) {
  if (/(sk-|ghp_|gho_|xoxb-|xoxp-|AKIA|AIza)[A-Za-z0-9_-]{16,}/.test(text)) return true;
  if (/-----BEGIN[^\n]*PRIVATE KEY/.test(text)) return true;
  return /(token|secret|password|apikey|api_key|passwd)["'\s:=]*[A-Za-z0-9+/=_-]{20,}/i.test(text);
}

/** The manifest of an install's stored text, or null. @param {Install} i @returns {any} */
function manifestOf(i) {
  const line = i.text.split("\n")[1] ?? "";
  if (!line.startsWith("// @manifest ")) return null;
  try { return JSON.parse(line.slice("// @manifest ".length)); } catch { return null; }
}

/** Capabilities of an install's manifest. @param {Install} i */
function caps(i) {
  return (manifestOf(i)?.permissions ?? []).map((/** @type {any} */ p) => p.op);
}

/** Settings that cannot carry over to an entry's fields. @param {Record<string, any>} saved @param {any[]} fields */
export function reselect(saved, fields) {
  return Object.entries(saved).filter(([k, v]) => {
    const f = fields.find((x) => x.key === k);
    if (!f) return true;
    if (f.type === "choice") return !(f.options ?? []).includes(v);
    return !((f.type === "text" && typeof v === "string") || (f.type === "boolean" && typeof v === "boolean"));
  }).map(([k]) => k);
}

/** @param {LibraryState} s @param {string} id */
const find = (s, id) => s.installs.find((i) => i.install === id);
/** @param {LibraryState} s @param {string} id @param {(i: Install) => Install} f */
const patch = (s, id, f) => ({ ...s, installs: s.installs.map((i) => (i.install === id ? f(i) : i)) });

/** X-P26-2: revoked by the current catalog or by any earlier one. @param {LibraryState} s @param {string} src @param {string} id @param {string} v */
const everRevoked = (s, src, id, v) => (!!s.catalog && revoked(s.catalog, src, id, v)) || (s.revokedSeen ?? []).some((r) => r.source === src && r.id === id && r.version === v);

/** Rollback check against the newest trusted state. @param {LibraryState} s @param {Install} i */
function rollbackProblem(s, i) {
  if (!i.previous) return "没有可回退的已验证版本";
  if (i.disabled === "risk") return "内容风险禁用不能靠回退解除";
  if (i.origin === "curated") {
    const c = s.catalog;
    if (!c || expired(s)) return "精选证明已过期，联网刷新后才能回退";
    const prev = i.previous;
    if (everRevoked(s, i.source ?? "", i.id, prev.version)) return `${prev.version} 已撤回，不能回退到这个版本`;
    if (c.riskDisabled.includes(prev.digest)) return `${prev.version} 已因风险禁用`;
    if (!c.entries.some((e) => e.source === i.source && e.id === i.id && e.version === prev.version)) return `${prev.version} 已不在可信目录中`;
  }
  return null;
}

/** @param {LibraryState} s @param {any} e */
function installProblem(s, e) {
  if (!s.catalog || expired(s)) return "精选证明已过期，联网刷新后才能安装";
  if (!e.platforms.includes(s.platform)) return "当前平台不支持";
  if (e.tier !== "normal") return "目录不应含高权限条目";
  return null;
}

/** P10-03: tasks already running finish on the version they started with.
 * @param {Install} i @param {string} to */
function runningNote(i, to) {
  return i.running > 0 ? `进行中的 ${i.running} 个任务继续用 ${i.version} 完成，之后的运行使用 ${to}` : null;
}

/** @param {LibraryState} s @param {Install} i @param {any} e */
function updateDialog(s, i, e) {
  const old = caps(i);
  const neu = e.capabilities;
  return { kind: /** @type {const} */ ("update"), install: i.install, entry: e, added: neu.filter((/** @type {string} */ x) => !old.includes(x)),
    removed: old.filter((/** @type {string} */ x) => !neu.includes(x)), reselect: reselect(i.settings, e.settings ?? []), problem: installProblem(s, e), pending: false,
    running: runningNote(i, e.version) };
}

/**
 * @typedef {{ type: "tab", tab: Tab } | { type: "search", query: string } | { type: "key", key: string, shift?: boolean }
 *   | { type: "source" | "share" | "remove" | "rollback" | "update" | "defer", install: string } | { type: "disable", install: string, on: boolean }
 *   | { type: "removeToggle", part: "script" | "settings" | "secrets" } | { type: "confirm" } | { type: "cancel" }
 *   | { type: "installEntry", source: string, id: string } | { type: "switched", ok: boolean }
 *   | { type: "catalog", catalog: CatalogBody, now?: number } | { type: "online", on: boolean } | { type: "import", text: string, result: any }} LibraryEvent
 */

/** @param {LibraryState} s @param {LibraryEvent} e @returns {LibraryState} */
export function reduce(s, e) {
  s = { ...s, revision: s.revision + 1 };
  switch (e.type) {
    case "tab": return { ...s, tab: e.tab, notice: null };
    case "search": return { ...s, query: e.query };
    case "online": return { ...s, online: e.on };
    case "key": {
      if (s.dialog) return e.key === "Escape" ? { ...s, dialog: null, log: [...s.log, "escape:cancel"] } : s;
      const at = TABS.indexOf(s.tab);
      const to = { ArrowRight: (at + 1) % 3, ArrowLeft: (at + 2) % 3, Home: 0, End: 2 }[e.key];
      return to === undefined ? s : { ...s, tab: TABS[to] };
    }
    case "source": return find(s, e.install) ? { ...s, dialog: { kind: "source", install: e.install } } : s;
    case "share": {
      const i = find(s, e.install);
      if (!i) return s;
      if (secretLike(i.text)) return { ...s, dialog: { kind: "shareBlocked", install: i.install } };
      return { ...s, clipboard: [...s.clipboard, { text: i.text, host: true }], notice: SHARE_NOTE };
    }
    case "disable": {
      const i = find(s, e.install);
      if (!i || (i.disabled && i.disabled !== "user")) return s;
      return patch(s, e.install, (x) => ({ ...x, disabled: e.on ? "user" : null }));
    }
    case "remove": return find(s, e.install) ? { ...s, dialog: { kind: "remove", install: e.install, script: false, settings: false, secrets: false, problem: null } } : s;
    case "removeToggle": {
      const d = s.dialog;
      if (d?.kind !== "remove") return s;
      return { ...s, dialog: { ...d, [e.part]: !d[e.part], problem: null } };
    }
    case "rollback": {
      const i = find(s, e.install);
      if (!i) return s;
      return { ...s, dialog: { kind: "rollback", install: i.install, to: i.previous?.version ?? "", problem: rollbackProblem(s, i) } };
    }
    case "installEntry": {
      const entry = curated({ ...s, query: "" }).find((x) => x.source === e.source && x.id === e.id);
      return entry ? { ...s, dialog: { kind: "install", entry, problem: installProblem(s, entry) } } : s;
    }
    case "update": {
      const u = updates(s).find((x) => x.install.install === e.install);
      return u ? { ...s, dialog: updateDialog(s, u.install, u.entry) } : s;
    }
    case "defer": {
      const d = s.dialog;
      if (d?.kind !== "update") return s;
      return { ...patch(s, d.install, (x) => ({ ...x, deferred: d.entry.version })), dialog: null, notice: `已暂缓 ${d.entry.version}，下次检查仍会提示` };
    }
    case "import": return { ...s, dialog: { kind: "import", text: e.text, result: e.result } };
    case "catalog": {
      // A newer trusted state: statuses apply at once; an open update keeps its target
      // unless that very target changed or was withdrawn.
      const c = e.catalog;
      const now = e.now ?? s.now;
      const seen = [...(s.revokedSeen ?? [])];
      for (const r of c.revoked) if (!seen.some((x) => x.source === r.source && x.id === r.id && x.version === r.version)) seen.push(r);
      let n = { ...s, catalog: c, now, lastCheck: now, online: true, revokedSeen: seen };
      n = { ...n, installs: n.installs.map((i) => {
        if (c.riskDisabled.includes(i.digest) && !c.lifted.includes(i.digest)) return { ...i, disabled: /** @type {const} */ ("risk") };
        if (i.origin === "curated" && everRevoked(n, i.source ?? "", i.id, i.version)) return { ...i, disabled: /** @type {const} */ ("revoked") };
        if (i.disabled === "revoked" || (i.disabled === "risk" && c.lifted.includes(i.digest))) return { ...i, disabled: null };
        return i;
      }) };
      const d = n.dialog;
      if (d?.kind === "update") {
        const same = c.entries.find((x) => x.source === d.entry.source && x.id === d.entry.id && x.version === d.entry.version);
        const gone = !same || same.unit !== d.entry.unit || revoked(c, d.entry.source, d.entry.id, d.entry.version) || c.riskDisabled.includes(d.entry.canonicalSha256);
        if (gone) n = { ...n, dialog: { ...d, problem: "目标版本已变化或被撤回，请重新查看", pending: false } };
      }
      return n;
    }
    case "cancel": return { ...s, dialog: null };
    case "confirm": return confirm(s);
    case "switched": {
      const d = s.dialog;
      if (d?.kind !== "update" || !d.pending) return s;
      if (!e.ok) return { ...s, dialog: null, notice: `更新没有完成，仍在使用 ${find(s, d.install)?.version}` };
      const n = patch(s, d.install, (i) => ({ ...i, previous: { version: i.version, digest: i.digest }, version: d.entry.version, digest: d.entry.canonicalSha256,
        grants: [], secrets: [], deferred: undefined, platforms: d.entry.platforms, draft: false, settings: Object.fromEntries(Object.entries(i.settings).filter(([k]) => !d.reselect.includes(k))) }));
      return { ...n, dialog: null, notice: `已更新到 ${d.entry.version}，需要重新授权和绑定凭据${d.reselect.length ? `，并重新选择：${d.reselect.join("、")}` : ""}${d.running ? `。${d.running}` : ""}` };
    }
  }
  return s;
}

/** @param {LibraryState} s @returns {LibraryState} */
function confirm(s) {
  const d = s.dialog;
  if (!d) return s;
  switch (d.kind) {
    case "remove": {
      if (!d.script && !d.settings && !d.secrets) return { ...s, dialog: { ...d, problem: "请选择要删除的内容" } };
      const i = find(s, d.install);
      if (!i) return { ...s, dialog: null };
      if (d.script && i.running > 0) return { ...s, dialog: { ...d, problem: "先结束这个脚本进行中的任务" } };
      let n = s;
      if (d.settings) n = patch(n, d.install, (x) => ({ ...x, settings: {} }));
      if (d.secrets) n = patch(n, d.install, (x) => ({ ...x, secrets: [] }));
      if (d.script) n = { ...n, installs: n.installs.filter((x) => x.install !== d.install) };
      const parts = [d.script && "脚本", d.settings && "设置", d.secrets && "凭据绑定"].filter(Boolean).join("、");
      return { ...n, dialog: null, notice: `已删除${parts}。剪贴板历史和其他脚本未受影响` };
    }
    case "rollback": {
      if (d.problem) return s;
      const n = patch(s, d.install, (i) => ({ ...i, version: i.previous?.version ?? i.version, digest: i.previous?.digest ?? i.digest,
        previous: { version: i.version, digest: i.digest }, deferred: i.version, grants: [], secrets: [], platforms: undefined }));
      return { ...n, dialog: null, notice: `已回退到 ${d.to}，需要重新授权和绑定凭据。已发出的邮件、导出的文件和历史不会撤销` };
    }
    case "install": {
      if (d.problem) return s;
      const e = d.entry;
      const install = { install: `ui-${s.next}`, origin: /** @type {const} */ ("curated"), source: e.source, id: e.id, name: e.name, version: e.version, digest: e.canonicalSha256,
        previous: null, disabled: null, grants: [], secrets: [], settings: {}, text: "", running: 0, platforms: e.platforms, draft: false };
      return { ...s, next: s.next + 1, installs: [...s.installs, install], dialog: null, notice: "已安装此版本，需要时再运行" };
    }
    case "update": return d.problem || d.pending ? s : { ...s, dialog: { ...d, pending: true } };
    case "import": {
      const r = d.result;
      if (!r?.ok) return s;
      const install = { install: `ui-${s.next}`, origin: /** @type {const} */ ("private"), id: r.manifest.id, name: r.manifest.name, version: r.manifest.version, digest: r.digest,
        previous: null, disabled: null, grants: [], secrets: [], settings: {}, text: r.canonical, running: 0, platforms: r.manifest.platforms, draft: !!r.sdkProblem };
      return { ...s, next: s.next + 1, installs: [...s.installs, install], dialog: null,
        notice: r.sdkProblem ? "已保存为草稿：来源未验证，本机宿主不支持它的 SDK 版本，不能运行" : "已安装为新的私下脚本，来源未验证，需要时再运行" };
    }
    default: return { ...s, dialog: null };
  }
}
