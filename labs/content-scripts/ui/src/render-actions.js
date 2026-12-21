// @ts-check
/**
 * HTML for result actions and the host's trusted views. Every button here is the host's;
 * script content goes through `content()` and is rendered as text only.
 */
import { esc, el } from "./html.js";
import { validBox, opWords } from "./actions.js";

const FIELD_NAMES = /** @type {Record<string, string>} */ ({ version: "版本", packageDigest: "代码", assets: "随附项", platform: "平台", tools: "外部工具", permissions: "权限", source: "来源", id: "标识", install: "安装" });

/** @param {any[]} blocks already filtered by content() */
export function renderContent(blocks) {
  return blocks.map((b) => {
    switch (b.kind) {
      case "text": return el("p", {}, esc(b.text));
      case "error": return el("p", { class: "cs-error" }, esc(b.text));
      case "field": return el("p", {}, `${esc(b.label)}：${esc(b.value)}`);
      case "list": return el("ul", {}, (b.items ?? []).map((/** @type {unknown} */ x) => el("li", {}, esc(x))).join(""));
      case "steps": return el("ol", {}, (b.items ?? []).map((/** @type {unknown} */ x) => el("li", {}, esc(x))).join(""));
      case "image": return el("img", { "data-ref": b.ref, alt: esc(b.label ?? "图片预览") });
      default: return "";
    }
  }).join("");
}

/** @param {import("./actions.js").Dialog} d */
function buttons(d) {
  return el("div", { class: "cs-actions" }, d.controls.filter((c) => !["x", "y", "width", "height"].includes(c.id)).map((c) => {
    const i = d.controls.indexOf(c);
    return el("button", { type: "button", id: `act-${c.id}`, disabled: c.disabled === true, autofocus: i === d.focus, "data-focused": i === d.focus ? "true" : null,
      "aria-label": c.label }, esc(c.label.split(" · ").at(-1)));
  }).join(""));
}

/** @param {any} d @param {{ scale?: number }} [o] */
export function renderDialog(d, o = {}) {
  switch (d.kind) {
    case "results": {
      if (!d.open) return "";
      const rows = d.data.items.map((/** @type {any} */ it, /** @type {number} */ i) => el("li", {}, el("span", { class: "cs-label" }, esc(it.label)) + " " + esc(it.text)
        + el("button", { type: "button", id: `act-copy-${i}`, "aria-label": d.controls[i].label, "data-focused": d.focus === i ? "true" : null }, "复制此条"))).join("");
      const rest = d.controls.slice(d.data.items.length).map((/** @type {any} */ c, /** @type {number} */ j) => el("button", { type: "button", id: `act-${c.id}`,
        "data-focused": d.focus === d.data.items.length + j ? "true" : null, disabled: c.id === "save" && d.data.save === "pending" }, esc(c.label))).join("");
      const note = d.data.notice ? el("p", { role: "status" }, esc(d.data.notice)) : "";
      return el("section", { "aria-label": "结果" }, el("ul", {}, rows) + note + el("div", { class: "cs-actions" }, rest));
    }
    case "crop": {
      const { img, box } = d.data;
      const scale = o.scale ?? 1;
      const field = (/** @type {string} */ id, /** @type {string} */ label) => el("label", {}, label + el("input", { type: "number", inputmode: "numeric", id: `crop-${id}`,
        value: box[id], min: 0, "aria-label": `${label}（像素）`, autofocus: d.controls[d.focus].id === id }));
      const ok = validBox(img, box);
      return el("section", { "aria-label": "裁剪图片" },
        el("p", {}, `原图 ${img.width} × ${img.height} 像素，预览缩放 ${Math.round(scale * 100)}%，坐标按原图计`)
        + el("div", { class: "cs-crop-frame", style: `width:${Math.round(img.width * scale)}px;height:${Math.round(img.height * scale)}px` })
        + field("x", "左") + field("y", "上") + field("width", "宽") + field("height", "高")
        + (ok ? "" : el("p", { role: "alert" }, "选框超出图片或尺寸无效，无法确认")) + buttons(d));
    }
    case "send": {
      const m = d.data.mail;
      const group = (/** @type {string} */ name, /** @type {string[] | undefined} */ xs) => (xs && xs.length ? el("p", {}, `${name}（${xs.length}）：${xs.map(esc).join("、")}`) : "");
      return el("section", { role: "alertdialog", "aria-label": "发送预览", "aria-describedby": "send-what" },
        el("h2", { id: "send-what" }, `将通过 ${esc(m.account)} 发送这封邮件`)
        + group("收件人", m.to) + group("抄送", m.cc) + group("密送", m.bcc)
        + el("p", {}, `主题：${esc(m.subject)}`) + el("pre", { tabindex: 0, "aria-label": "正文" }, esc(m.body))
        + el("p", {}, m.attachments.length ? `附件：${m.attachments.map(esc).join("、")}` : "无附件")
        + el("p", { role: "note" }, "确认后发送，无法撤回") + buttons(d));
    }
    case "grant":
      return el("section", { role: "alertdialog", "aria-label": "在线处理授权" },
        el("h2", {}, `允许把${esc(d.data.shown)}交给 ${esc(d.data.service)}？`)
        + (d.data.op ? el("p", {}, `动作：${esc(opWords(d.data.op))}`) : "")
        + (d.data.purpose ? el("p", {}, `用途：${esc(d.data.purpose)}`) : "")
        + el("p", {}, `内容类别：${d.data.types.map(esc).join("、")}`) + el("p", { role: "note" }, "在线服务会收到所示数据，提供方可能留存，离开设备后无法保证删除")
        + (d.data.canRemember ? "" : el("p", {}, "这是临时输入，只能允许本次")) + buttons(d));
    case "trust": {
      const what = d.data.changed === "new" ? "首次运行，需要你核对并信任" : `与上次信任的版本不同：${d.data.changed.map((/** @type {string} */ f) => FIELD_NAMES[f] ?? "其他").join("、")}`;
      return el("section", { role: "alertdialog", "aria-label": "高权限信任预览" },
        el("p", { role: "note", class: "cs-warn" }, esc(d.data.notice)) + el("p", {}, esc(what))
        + el("ul", { "aria-label": "执行对象" }, d.data.sources.map((/** @type {string} */ s) => el("li", {}, esc(s))).join("")) + buttons(d));
    }
    case "consent": {
      const words = d.data.loses.map((/** @type {string} */ l) => (l === "transparency" ? "透明区域会变成白色" : "动画只保留第一帧"));
      return el("section", { role: "alertdialog", "aria-label": "转换前确认" }, el("p", {}, esc(words.join("，"))) + buttons(d));
    }
    default:
      return "";
  }
}
