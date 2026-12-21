// @ts-check
/**
 * Work order 43: result actions and the host's trusted views (W2, W4, K3 ui.crop, I4 copy,
 * C5 save, S4 trust preview, send preview, grant page, consent for lossy conversion).
 *
 * Every view is a small dialog: a fixed list of host controls, a focus index, and one
 * decision. Trusted views open on the safe control (返回 / 拒绝 / 取消); Enter or Space acts
 * only on the control that has focus, so a stray Enter never confirms. After the first
 * decision nothing else counts, so a double click delivers once. A script supplies content
 * blocks from an allowlist and may ask for result actions by name; it can never add, relabel
 * or reorder host buttons, and anything that looks like a button or markup is refused.
 */

/**
 * @typedef {{ id: string, label: string, disabled?: boolean }} Control
 * @typedef {{ kind: string, controls: Control[], focus: number, decision: null | { id: string, value?: unknown }, data: any, log: string[] }} Dialog
 */

const SAFE = /** @type {Record<string, string>} */ ({ send: "back", grant: "deny", trust: "cancel", consent: "cancel" });

/** @param {string} kind @param {Control[]} controls @param {any} data @param {string} [initial] @returns {Dialog} */
function dialog(kind, controls, data, initial) {
  const at = Math.max(0, controls.findIndex((c) => c.id === (initial ?? SAFE[kind])));
  return { kind, controls, focus: at, decision: null, data, log: [] };
}

// ---- content blocks from scripts ----------------------------------------------------------

const BLOCKS = ["text", "list", "field", "steps", "error", "image"];

/**
 * Keep only allowlisted blocks with plain-string fields; an image must be a bound resource.
 * @param {any[]} blocks
 * @returns {{ kept: any[], refused: string[] }}
 */
export function content(blocks) {
  /** @type {any[]} */ const kept = [];
  /** @type {string[]} */ const refused = [];
  for (const b of blocks) {
    const kind = b && typeof b === "object" ? b.kind : undefined;
    if (!BLOCKS.includes(kind)) { refused.push(String(kind)); continue; }
    if (kind === "image" && !(typeof b.ref === "string" && /^res:[A-Za-z0-9_-]{1,64}$/.test(b.ref))) { refused.push("image"); continue; }
    const extra = Object.keys(b).filter((k) => !["kind", "text", "items", "label", "value", "ref"].includes(k));
    if (extra.length) { refused.push(kind); continue; } // style, html, onClick, url, action, ...
    kept.push(b);
  }
  return { kept, refused };
}

// ---- result view: several results, explicit copy, save as ----------------------------------

/**
 * @param {string} tag task label from the host
 * @param {{ label: string, text: string }[]} items
 * @param {{ saveAs?: boolean }} [o]
 */
export function results(tag, items, o = {}) {
  /** @type {Control[]} */
  const controls = items.map((it, i) => ({ id: `copy-${i}`, label: `${tag} · ${it.label} · 复制` }));
  if (o.saveAs) controls.push({ id: "save", label: "另存为…" });
  controls.push({ id: "done", label: "完成" });
  return { ...dialog("results", controls, { items, clipboard: /** @type {string[]} */ ([]), save: /** @type {null | string} */ (null), notice: null }, "copy-0"), open: true };
}

// ---- crop -----------------------------------------------------------------------------------

/** @param {{ width: number, height: number }} img @param {{ x: number, y: number, width: number, height: number }} [box] */
export function crop(img, box) {
  const b = box ?? { x: 0, y: 0, width: img.width, height: img.height };
  const d = dialog("crop", [{ id: "x", label: "左" }, { id: "y", label: "上" }, { id: "width", label: "宽" }, { id: "height", label: "高" },
    { id: "cancel", label: "取消" }, { id: "confirm", label: "确认裁剪" }], { img, box: { ...b } }, "x");
  return refreshCrop(d);
}

/** K3: non-negative start, positive size, inside the corrected raster. @param {{ width: number, height: number }} img @param {{ x: number, y: number, width: number, height: number }} b */
export function validBox(img, b) {
  return [b.x, b.y, b.width, b.height].every(Number.isSafeInteger) && b.x >= 0 && b.y >= 0 && b.width > 0 && b.height > 0
    && b.x + b.width <= img.width && b.y + b.height <= img.height;
}

/** @param {Dialog} d */
function refreshCrop(d) {
  const ok = validBox(d.data.img, d.data.box);
  d.controls = d.controls.map((c) => (c.id === "confirm" ? { ...c, disabled: !ok } : c));
  return d;
}

// ---- trusted views ---------------------------------------------------------------------------

/**
 * Send preview: every recipient group, subject, body, attachment names and the host-chosen account.
 * @param {{ to: string[], cc?: string[], bcc?: string[], subject: string, body: string, attachments: string[], account: string }} mail
 */
export function sendPreview(mail) {
  return dialog("send", [{ id: "back", label: "返回" }, { id: "edit", label: "编辑" }, { id: "confirm", label: "确认发送" }], { mail, deliveries: 0 });
}

const SCOPE_WORDS = /** @type {Record<string, string>} */ ({
  original: "选中的原文", fileNameAttrs: "文件名及属性", image: "图片", fileContent: "文件内容",
  settings: "脚本设置", answer: "你填写的回答", toolOutput: "外部程序的输出",
});

/**
 * S3 "接收范围" in words, one phrase per category the host names (P8-05). A category the
 * page does not know is refused rather than shown as something harmless.
 * @param {string[]} scope
 */
export function scopeWords(scope) {
  return scope.map((c) => {
    if (Object.hasOwn(SCOPE_WORDS, c)) return SCOPE_WORDS[c];
    const m = /^serviceResult:(.+)$/.exec(c);
    if (m) return `${m[1]} 返回的结果`;
    throw new Error(`unknown scope ${c}`);
  });
}

const OP_WORDS = /** @type {Record<string, string>} */ ({
  "process.translate": "翻译", "mail.send": "发送邮件", "document.toPdf": "合成 PDF", "local.exec": "启动外部程序",
});

/** P24-02: the action a grant is for, in words; an action the page does not know is refused. @param {string} op */
export function opWords(op) {
  if (Object.hasOwn(OP_WORDS, op)) return OP_WORDS[op];
  throw new Error(`unknown op ${op}`);
}

/**
 * Grant page for an online service. Temporary input can only be allowed once. `types` are the
 * category words (scopeWords), `op` the action asked for; neither ever carries a secret.
 * @param {{ service: string, types: string[], shown: string, canRemember: boolean, op?: string, purpose?: string }} g
 */
export function grantPage(g) {
  if (g.op !== undefined) opWords(g.op);
  /** @type {Control[]} */
  const c = [{ id: "deny", label: "拒绝" }, { id: "once", label: "仅本次" }];
  if (g.canRemember) c.push({ id: "remember", label: "记住此范围" });
  return dialog("grant", c, g);
}

export const TRUST_NOTICE = "此脚本可启动外部程序。程序可能读取其他文件或联网发送，vPaste 无法拦截每一次发送。只运行你信任并核对过的版本。";

/** S4 trust preview. @param {{ changed: string[] | "new", sources: string[] }} t */
export function trustPreview(t) {
  return dialog("trust", [{ id: "cancel", label: "取消" }, { id: "trust", label: "信任并运行" }], { ...t, notice: TRUST_NOTICE });
}

/** Consent before a lossy conversion (drop transparency or animation). @param {{ loses: ("transparency" | "animation")[] }} c */
export function consent(c) {
  return dialog("consent", [{ id: "cancel", label: "取消" }, { id: "agree", label: "同意并继续" }], c);
}

// ---- events ---------------------------------------------------------------------------------

/**
 * @typedef {{ type: "key", key: string, shift?: boolean } | { type: "click", id: string } | { type: "set", field: string, value: number }
 *   | { type: "saveResult", status: "saved" | "cancelled", name?: string } | { type: "scriptControl", label: string }} ActionEvent
 */

/**
 * @template {Dialog} D
 * @param {D} d
 * @param {ActionEvent} e
 * @returns {D}
 */
export function reduce(d, e) {
  /** @type {any} */
  const n = structuredClone(d);
  if (e.type === "scriptControl") { n.log.push(`refused:${e.label}`); return n; } // scripts never add host controls
  if (n.kind === "results") return resultsEvent(n, e);
  if (n.decision) { n.log.push("afterDecision"); return n; }
  const enabled = n.controls.map((/** @type {Control} */ c, /** @type {number} */ i) => (c.disabled ? -1 : i)).filter((/** @type {number} */ i) => i >= 0);
  const move = (/** @type {number} */ dir) => {
    const pos = enabled.indexOf(n.focus);
    n.focus = enabled[(pos + dir + enabled.length) % enabled.length];
  };
  /** @param {string} id */
  const activate = (id) => {
    const c = n.controls.find((/** @type {Control} */ x) => x.id === id);
    if (!c || c.disabled) { n.log.push(`disabled:${id}`); return; }
    if (n.kind === "crop" && ["x", "y", "width", "height"].includes(id)) return; // Enter in a field never confirms
    if (n.kind === "crop" && id === "confirm") { n.decision = { id, value: { ...n.data.box } }; return; }
    if (n.kind === "send" && id === "confirm") n.data.deliveries += 1;
    n.decision = { id };
  };
  switch (e.type) {
    case "key": {
      const field = n.kind === "crop" ? n.controls[n.focus].id : null;
      if (e.key === "Tab") move(e.shift ? -1 : 1);
      else if (e.key === "Escape") n.decision = { id: SAFE[n.kind] ?? "cancel" };
      else if (field && ["x", "y", "width", "height"].includes(field) && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
        n.data.box[field] += (e.key === "ArrowUp" ? 1 : -1) * (e.shift ? 10 : 1);
        refreshCrop(n);
      } else if (e.key === "Enter" || e.key === " ") activate(n.controls[n.focus].id);
      return n;
    }
    case "click":
      activate(e.id);
      return n;
    case "set":
      if (n.kind !== "crop" || !(e.field in n.data.box)) return n;
      n.data.box[e.field] = e.value;
      refreshCrop(n);
      return n;
    default:
      return n;
  }
}

/** @param {any} n @param {ActionEvent} e */
function resultsEvent(n, e) {
  if (!n.open) return n;
  const act = (/** @type {string} */ id) => {
    if (id.startsWith("copy-")) {
      const it = n.data.items[Number(id.slice(5))];
      if (!it) return;
      n.data.clipboard.push(it.text);
      n.data.notice = `已复制“${it.label}”，替换了剪贴板原有内容`;
    } else if (id === "save") {
      if (n.data.save === "pending") return; // one system dialog at a time
      n.data.save = "pending";
    } else if (id === "done") n.open = false;
  };
  switch (e.type) {
    case "key":
      if (e.key === "Tab") n.focus = (n.focus + (e.shift ? -1 : 1) + n.controls.length) % n.controls.length;
      else if (e.key === "Enter" || e.key === " ") act(n.controls[n.focus].id);
      else if (e.key === "Escape") n.open = false; // closing a finished result window releases the view only
      return n;
    case "click":
      act(e.id);
      return n;
    case "saveResult":
      if (n.data.save !== "pending") return n;
      // Cancelling the system dialog keeps the window and the result; nothing is written.
      n.data.save = e.status === "saved" ? `saved:${e.name}` : null;
      n.data.notice = e.status === "saved" ? `已另存为 ${e.name}` : "未保存，结果仍可领取";
      return n;
    default:
      return n;
  }
}

/** The tab order a keyboard user meets, by label. @param {Dialog} d */
export function tabOrder(d) {
  return d.controls.filter((c) => !c.disabled).map((c) => c.label);
}
