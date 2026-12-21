// @ts-check
/**
 * HTML for the library page (52). Author identity and review status are shown apart; only
 * curated installs carry the curated badge; every blocked state says why in words; the
 * source is shown escaped and never run.
 */
import { esc, el } from "./html.js";
import { TABS, TAB_TEXT, curated, updates, blocked, freshness } from "./library.js";

const ORIGIN = { curated: "官方精选", local: "本机创建", private: "来源未验证" };

/** @param {import("./library.js").LibraryState} s @param {import("./library.js").Install} i */
function row(s, i) {
  const why = blocked(s, i);
  const badge = el("span", { class: `cs-badge cs-origin-${i.origin}` }, ORIGIN[i.origin]);
  const b = (/** @type {string} */ id, /** @type {string} */ label, /** @type {boolean} */ off = false) => el("button", { type: "button", "data-act": id, "data-install": i.install, disabled: off }, label);
  const user = i.disabled === "user";
  return el("li", { class: "cs-lib-row", "data-install": i.install },
    el("h3", {}, esc(i.name)) + el("p", {}, `${badge} 版本 ${esc(i.version)}${i.previous ? ` · 保留 ${esc(i.previous.version)}` : ""}${i.origin === "curated" ? "" : " · 仅本地，无自动更新"}`)
    + (why ? el("p", { class: "cs-blocked", role: "note" }, esc(why)) : "")
    // P10-06: whatever just happened, the row still says the way back and what waits for the user.
    + (why && i.recovery ? el("p", { class: "cs-recovery" }, `恢复：${esc(i.recovery)}`) : "")
    + (i.pending?.length ? el("p", { class: "cs-pending" }, `待确认权限：${esc(i.pending.join("、"))}（下次运行时询问）`) : "")
    + (i.unbound?.length ? el("p", { class: "cs-pending" }, `待绑定凭据：${esc(i.unbound.join("、"))}`) : "")
    + (i.deferred ? el("p", {}, `已暂缓 ${esc(i.deferred)}`) : "")
    + el("div", { class: "cs-actions" }, b("source", "查看源码") + b("share", "分享", i.origin === "curated" && !i.text) + b("disable", user ? "启用" : "禁用", !!i.disabled && !user)
      + b("rollback", "回退", !i.previous) + b("remove", "删除")));
}

/** @param {any} e @param {boolean} installed */
function entryRow(e, installed) {
  return el("li", { class: "cs-lib-row", "data-entry": `${e.source}/${e.id}` },
    el("h3", {}, esc(e.name)) + el("p", {}, esc(e.description))
    + el("dl", {}, el("dt", {}, "作者") + el("dd", {}, esc(e.author)) + el("dt", {}, "审核") + el("dd", {}, `已通过 · ${esc(e.reviewedAt)} · 版本 ${esc(e.version)}`)
      + el("dt", {}, "平台") + el("dd", {}, esc(e.platforms.join("、"))) + el("dt", {}, "能力") + el("dd", {}, esc(e.capabilities.join("、") || "仅本地计算"))
      + el("dt", {}, "许可") + el("dd", {}, esc(e.license)))
    + (installed ? el("p", {}, "已安装") : el("button", { type: "button", "data-act": "installEntry", "data-entry": `${e.source}/${e.id}` }, "预览并安装")));
}

/** @param {import("./library.js").LibraryState} s */
function panel(s) {
  if (s.tab === "mine") {
    if (!s.installs.length) return el("p", { class: "cs-empty" }, "还没有脚本。可以新建、导入文本或单个 .vpscript 文件，或从官方精选安装");
    return el("ul", { class: "cs-lib-list" }, s.installs.map((i) => row(s, i)).join(""));
  }
  if (s.tab === "curated") {
    if (!s.catalog) return el("p", { class: "cs-empty" }, "还没有可信目录。浏览精选不需要注册，首次联网会先说明网络行为");
    const list = curated(s);
    if (!list.length) return el("p", { class: "cs-empty" }, "没有匹配的精选脚本");
    return el("ul", { class: "cs-lib-list" }, list.map((e) => entryRow(e, s.installs.some((i) => i.origin === "curated" && i.source === e.source && i.id === e.id))).join(""));
  }
  const u = updates(s);
  if (!u.length) return el("p", { class: "cs-empty" }, "没有可用更新");
  return el("ul", { class: "cs-lib-list" }, u.map(({ install: i, entry: e }) => el("li", { class: "cs-lib-row" },
    el("h3", {}, esc(i.name)) + el("p", {}, `${esc(i.version)} → ${esc(e.version)}${i.deferred === e.version ? " · 已暂缓" : ""}`)
    + el("button", { type: "button", "data-act": "update", "data-install": i.install }, "查看差异"))).join(""));
}

/** @param {string} title @param {string} body @param {string} actions */
const dialog = (title, body, actions) => el("div", { role: "dialog", "aria-modal": "true", "aria-labelledby": "lib-dialog-title", class: "cs-dialog" },
  el("h2", { id: "lib-dialog-title" }, title) + body + el("div", { class: "cs-actions" }, actions));
const btn = (/** @type {string} */ act, /** @type {string} */ label, /** @type {Record<string, any>} */ more = {}) => el("button", { type: "button", "data-act": act, ...more }, label);
const list = (/** @type {string[]} */ xs) => el("ul", {}, xs.map((x) => el("li", {}, esc(x))).join(""));

/** @param {import("./library.js").LibraryState} s */
function renderDialogBox(s) {
  const d = s.dialog;
  if (!d) return "";
  const problem = "problem" in d && d.problem ? el("p", { role: "alert" }, esc(d.problem)) : "";
  switch (d.kind) {
    case "source": {
      const i = s.installs.find((x) => x.install === d.install);
      const text = i?.text || "精选包源码以宿主保存的已核验包为准，此预览无内容";
      return dialog(`源码 · ${esc(i?.name ?? "")}`, el("pre", { "aria-label": "完整代码", tabindex: 0 }, esc(text)), btn("cancel", "关闭", { autofocus: true }));
    }
    case "shareBlocked": return dialog("暂不能直接分享", el("p", { role: "alert" }, "源码里像有密钥或令牌。请先人工检查并改为设置项，再分享"), btn("cancel", "返回", { autofocus: true }));
    case "remove": {
      const box = (/** @type {"script" | "settings" | "secrets"} */ k, /** @type {string} */ t) => el("label", {}, el("input", { type: "checkbox", "data-part": k, checked: d[k] }) + t);
      return dialog("删除什么？", problem + el("fieldset", {}, el("legend", {}, "分别选择") + box("script", "移除脚本") + box("settings", "清除设置") + box("secrets", "解绑凭据"))
        + el("p", {}, "不会影响其他脚本和剪贴板历史"), btn("cancel", "取消", { autofocus: true }) + btn("confirm", "删除所选"));
    }
    case "rollback": return dialog(`回退到 ${esc(d.to)}？`, problem + el("p", {}, "回退是一次单独的版本选择。需要重新授权和绑定凭据，已发出的邮件、导出的文件和历史不会撤销。之后的检查仍会提示新版本"),
      btn("cancel", "取消", { autofocus: true }) + btn("confirm", "回退", { disabled: !!d.problem }));
    case "install": {
      const e = d.entry;
      return dialog(`安装 ${esc(e.name)} ${esc(e.version)}？`, problem
        + el("dl", {}, el("dt", {}, "作者") + el("dd", {}, esc(e.author)) + el("dt", {}, "审核") + el("dd", {}, `${esc(e.reviewer)} · ${esc(e.reviewedAt)}`)
          + el("dt", {}, "源码修订") + el("dd", {}, esc(e.sourceRevision)) + el("dt", {}, "能力") + el("dd", {}, esc(e.capabilities.join("、") || "仅本地计算"))
          + el("dt", {}, "服务") + el("dd", {}, esc(e.services.map((/** @type {any} */ x) => x.id).join("、") || "无")) + el("dt", {}, "输出") + el("dd", {}, esc(e.output)))
        + el("p", {}, "安装不会运行脚本"), btn("cancel", "取消", { autofocus: true }) + btn("confirm", "安装此版本", { disabled: !!d.problem }));
    }
    case "update": {
      const e = d.entry;
      return dialog(`更新到 ${esc(e.version)}？`, problem
        + el("h3", {}, "增加的能力") + (d.added.length ? list(d.added) : el("p", {}, "无"))
        + el("h3", {}, "减少的能力") + (d.removed.length ? list(d.removed) : el("p", {}, "无"))
        + (d.reselect.length ? el("h3", {}, "需要重新选择的设置") + list(d.reselect) : "")
        + el("p", {}, "更新后需要重新授权和绑定凭据，保留当前版本以便回退")
        + (d.running ? el("p", {}, esc(d.running)) : "")
        + (d.pending ? el("p", { role: "status" }, "正在核验并切换…") : ""),
      btn("cancel", "取消", { autofocus: true }) + btn("defer", "暂缓") + btn("confirm", "更新", { disabled: !!d.problem || d.pending }));
    }
    case "import": {
      const r = d.result;
      if (!r?.ok) return dialog("无法导入", el("p", { role: "alert" }, `格式不合规${r?.field ? `：${esc(r.field)}` : ""}${r?.line ? `（第 ${r.line} 行）` : ""}`), btn("cancel", "返回", { autofocus: true }));
      return dialog(`导入 ${esc(r.manifest.name)} ${esc(r.manifest.version)}？`, el("p", {}, "来源未验证。即使名称或 ID 与精选相同，也作为新的私下脚本安装，不显示精选标记")
        + el("pre", { "aria-label": "完整代码", tabindex: 0 }, esc(r.canonical)), btn("cancel", "取消", { autofocus: true }) + btn("confirm", "安装此版本"));
    }
  }
  return "";
}

/** @param {import("./library.js").LibraryState} s */
export function renderLibrary(s) {
  const n = updates(s).length;
  const tabs = el("div", { role: "tablist", "aria-label": "脚本管理" }, TABS.map((t) => el("button", {
    type: "button", role: "tab", id: `tab-${t}`, "aria-controls": `panel-${t}`, "aria-selected": String(s.tab === t), tabindex: s.tab === t ? 0 : -1,
    "data-focused": s.tab === t && !s.dialog ? "true" : null,
  }, TAB_TEXT[t] + (t === "updates" && n ? el("span", { class: "cs-count", "aria-label": `${n} 个可用更新` }, String(n)) : ""))).join(""));
  const top = el("div", { class: "cs-actions" }, btn("new", "新建") + btn("importText", "导入文本") + btn("importFile", "导入文件"));
  return el("section", { class: "cs-library", "aria-label": "脚本管理" },
    el("h1", {}, "脚本管理") + el("p", { role: "status", class: "cs-fresh" }, esc(freshness(s)))
    + (s.notice ? el("p", { role: "status", class: "cs-note" }, esc(s.notice)) : "")
    + top + tabs + TABS.map((t) => el("div", { role: "tabpanel", id: `panel-${t}`, "aria-labelledby": `tab-${t}`, hidden: s.tab !== t }, s.tab === t ? panel(s) : "")).join("")
    + renderDialogBox(s));
}
