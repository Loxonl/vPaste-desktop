// @ts-check
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync, mkdtempSync, rmSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import { scenarios, press, page } from "../preview/scenarios.js";
import { server, resolve } from "../tools/serve.js";

const dir = new URL("../preview/", import.meta.url);
const CSS = readFileSync(new URL("styles.css", dir), "utf8");
const INDEX = readFileSync(new URL("index.html", dir), "utf8");

test("the scenarios cover empty, busy, error and normal states", () => {
  const all = scenarios();
  for (const c of ["empty", "busy", "error", "normal"]) assert.ok(all.some((s) => s.covers.includes(/** @type {any} */ (c))), c);
  assert.equal(new Set(all.map((s) => s.id)).size, all.length);
  // The empty main window draws no entry at all.
  const none = all.find((s) => s.id === "entry-none");
  assert.ok(none && !none.view(none.state).includes("cs-entry"));
});

test("every scenario is well-formed, accessible by name and free of scripts, handlers and remote addresses", () => {
  for (const sc of scenarios()) {
    const html = sc.view(sc.state);
    assert.ok(html.length > 0, sc.id);
    assert.ok(!/<script|\son\w+=|javascript:|https?:\/\/(?!example\.test)/i.test(html), sc.id);
    const ids = [...html.matchAll(/\sid="([^"]+)"/g)].map((m) => m[1]);
    assert.equal(new Set(ids).size, ids.length, `${sc.id}: duplicate id`);
    for (const b of html.matchAll(/<button([^>]*)>([^<]*)<\/button>/g)) {
      assert.ok(/aria-label="[^"]+"/.test(b[1]) || b[2].trim().length > 0, `${sc.id}: unnamed button`);
    }
    for (const i of html.matchAll(/<(input|textarea|select)([^>]*)>/g)) {
      const named = /aria-label=|id="(paste-box)"/.test(i[2]) || /type="(radio|checkbox)"/.test(i[2]);
      assert.ok(named || html.includes("<label>"), `${sc.id}: unlabeled ${i[1]}`);
    }
    // Opening tags balance for the elements the renderers emit.
    for (const tag of ["div", "section", "ul", "ol", "li", "p", "button", "label", "header", "footer", "main", "pre", "select", "fieldset"]) {
      const open = (html.match(new RegExp(`<${tag}[\\s>]`, "g")) ?? []).length;
      const close = (html.match(new RegExp(`</${tag}>`, "g")) ?? []).length;
      assert.equal(open, close, `${sc.id}: <${tag}> ${open} vs ${close}`);
    }
  }
});

test("the preview drives the same state machines: keys go through each scenario's reducer", () => {
  const byId = Object.fromEntries(scenarios().map((s) => [s.id, s]));
  let send = byId.send;
  assert.match(send.view(send.state), /id="act-back" autofocus data-focused="true"/);
  send = press(press(send, "Tab"), "Tab");
  assert.match(send.view(send.state), /id="act-confirm" autofocus data-focused="true"/);
  assert.deepEqual(press(byId.send, "Enter").state.decision, { id: "back" }, "the page's Enter is the reducer's Enter");
  const sel = press(byId["selector-list"], "Escape");
  assert.equal(sel.view(sel.state), "", "Esc closes the selector through its own reducer");
  const entry = press(byId["entry-text"], "F6");
  assert.match(entry.view(entry.state), /class="cs-entry is-focused"/);
  const cropS = press(press(byId.crop, "Tab"), "ArrowUp", true);
  assert.equal(cropS.state.data.box.y, 30);
  assert.equal(press(byId["panel-busy"], "Enter"), byId["panel-busy"], "no reducer for keys: the browser keeps its own behaviour");
  const js = readFileSync(new URL("preview.js", dir), "utf8");
  assert.match(js, /from "\.\/scenarios\.js"/);
  assert.match(readFileSync(new URL("scenarios.js", dir), "utf8"), /from "\.\.\/src\/panel\.js"/);
});

test("themes, zoom, reduced motion and forced colours are all in the stylesheet", () => {
  assert.match(CSS, /@media \(prefers-color-scheme: dark\)/);
  assert.match(CSS, /:root\[data-theme="dark"\]/);
  assert.match(CSS, /:root:not\(\[data-theme="light"\]\)/, "an explicit light theme wins over a dark system");
  assert.match(CSS, /@media \(prefers-reduced-motion: reduce\)/);
  assert.match(CSS, /:root\[data-motion="reduce"\] \*[^{]*\{ animation: none !important; transition: none !important; \}/);
  assert.match(CSS, /@media \(forced-colors: active\)/);
  assert.match(CSS, /font-size: calc\(100% \* var\(--cs-zoom\)\)/);
  // Lengths are relative so zoom scales everything; only the 1px clip of the hidden helper is fixed.
  const px = [...CSS.matchAll(/(\d+(?:\.\d+)?)px/g)].map((m) => m[0]);
  assert.deepEqual(px, ["1px", "1px"]);
  assert.ok(!/url\(|@import|https?:/.test(CSS));
  assert.match(CSS, /:focus-visible, \[data-focused="true"\] \{ outline:/);
});

test("the page is offline: strict CSP, local module only", () => {
  assert.match(INDEX, /default-src 'none'; script-src 'self'/);
  assert.ok(!/https?:\/\//.test(INDEX));
  assert.match(INDEX, /<script type="module" src="preview\.js"><\/script>/);
  const p = page(scenarios()[0], { theme: "dark", zoom: 2, motion: "reduce", css: "s.css" });
  assert.match(p, /<html lang="zh-CN" data-theme="dark" data-motion="reduce" style="--cs-zoom:2">/);
  assert.ok(!p.includes("<script"));
});

test("snapshot and sample tools write every display variant", () => {
  const out = mkdtempSync(join(tmpdir(), "cs-snap-"));
  try {
    execFileSync(process.execPath, [fileURLToPath(new URL("../tools/snapshot.js", import.meta.url)), out]);
    execFileSync(process.execPath, [fileURLToPath(new URL("../tools/samples.js", import.meta.url)), join(out, "samples")]);
    assert.equal(readdirSync(join(out, "samples")).filter((f) => f.endsWith(".html") && f !== "index.html").length, 42);
    const files = readdirSync(out);
    assert.equal(files.filter((f) => f.endsWith(".html")).length, scenarios().length * 4);
    assert.ok(files.includes("44-styles.css") && files.includes("44-index.tsv"));
  } finally { rmSync(out, { recursive: true, force: true }); }
});

test("the static server binds locally and serves only preview and src", async () => {
  assert.equal(resolve("/../../etc/passwd"), null);
  assert.equal(resolve("/test/panel.test.js"), null);
  assert.equal(resolve("/preview/%2e%2e/%2e%2e/x.js"), null);
  assert.ok(resolve("/")?.endsWith(join("preview", "index.html")));
  const s = server();
  await new Promise((r) => s.listen(0, "127.0.0.1", () => r(null)));
  try {
    const port = /** @type {any} */ (s.address()).port;
    const ok = await fetch(`http://127.0.0.1:${port}/`);
    assert.equal(ok.status, 200);
    assert.match(await ok.text(), /离线界面预览/);
    const js = await fetch(`http://127.0.0.1:${port}/src/panel.js`);
    assert.equal(js.headers.get("content-type"), "text/javascript; charset=utf-8");
    assert.equal((await fetch(`http://127.0.0.1:${port}/package.json`)).status, 404);
    assert.equal((await fetch(`http://127.0.0.1:${port}/preview/`)).status, 404, "no listing");
    // P11-05: the page's own relative links (stylesheet, script, and the modules it imports)
    // must load from the address the page is actually at, or a browser shows an unstyled, dead page.
    const page = await fetch(`http://127.0.0.1:${port}/`);
    const html = await page.text();
    for (const [, ref] of html.matchAll(/(?:src|href)="([^"#:]+)"/g)) {
      const u = new URL(ref, page.url);
      assert.equal((await fetch(u)).status, 200, `${ref} from ${page.url}`);
    }
    for (const f of ["preview.js", "scenarios.js"]) {
      const u = new URL(f, page.url), body = await (await fetch(u)).text();
      for (const [, ref] of body.matchAll(/from "(\.[^"]+)"/g)) assert.equal((await fetch(new URL(ref, u))).status, 200, `${ref} from ${u}`);
    }
  } finally { s.close(); }
});

test("the library preview data is exactly what the Rust gate published and imported", async () => {
  const { build } = await import("../tools/library-data.js");
  assert.equal(readFileSync(new URL("library-data.js", dir), "utf8"), build(), "regenerate with node tools/library-data.js");
  const lib = scenarios().filter((s) => s.id.startsWith("library-"));
  assert.ok(lib.length >= 10);
  for (const c of ["empty", "busy", "error", "normal"]) assert.ok(lib.some((s) => s.covers.includes(/** @type {any} */ (c))), c);
  const html = (/** @type {string} */ id) => { const s = /** @type {any} */ (lib.find((x) => x.id === id)); return s.view(s.state); };
  assert.match(html("library-mine"), /发布已撤回/);
  assert.match(html("library-update-voided"), /目标版本已变化或被撤回/);
  assert.match(html("library-share-blocked"), /暂不能直接分享/);
  assert.ok(!html("library-share-blocked").includes("Q2hpbmEtc3ludGhldGljLXRva2VuLTAwMQ"), "the blocked text is not shown or copied");
  for (const s of lib) assert.equal(s.state.runs, 0, `${s.id}: the library never runs a script`);
});

// 2026-12-15 DOM check (tools/domcheck.js with jsdom) found these; the rules below keep them
// fixed without needing jsdom in the test run.
const tags = (/** @type {string} */ html) => [...html.matchAll(/<([a-z0-9]+)((?:\s[^>]*)?)>/g)].map((m) => ({ tag: m[1], attrs: m[2] }));
const attr = (/** @type {string} */ a, /** @type {string} */ k) => a.match(new RegExp(`\\s${k}="([^"]*)"`))?.[1];
const KEYS = /** @type {[string, boolean][]} */ ([["Tab", false], ["Tab", false], ["Tab", true], ["ArrowDown", false], ["ArrowDown", false], ["Enter", false], ["Escape", false]]);
/** @param {any} sc */
function* states(sc) {
  let cur = sc; yield cur;
  if (sc.toEvent("Tab", false) || sc.toEvent("ArrowRight", false)) for (const [k, sh] of sc.keys ?? KEYS) { cur = press(cur, k, sh); yield cur; }
}

test("every keyboard state redraws with exactly one place for focus to land", () => {
  for (const sc of scenarios()) {
    if (!sc.toEvent("Tab", false) && !sc.toEvent("ArrowRight", false)) continue;
    for (const cur of states(sc)) {
      if (cur.state.open === false) continue;
      const marks = tags(cur.view(cur.state)).filter((t) => /\s(autofocus|data-focused="true")(\s|$)/.test(t.attrs));
      assert.equal(marks.length, 1, `${sc.id}: ${marks.length} focus landings`);
      assert.ok(!/\sdisabled(\s|$)/.test(marks[0].attrs), `${sc.id}: focus lands on a disabled control`);
      const focusable = ["button", "input", "select", "textarea", "summary"].includes(marks[0].tag) || /\stabindex="-?[01]"/.test(marks[0].attrs);
      assert.ok(focusable, `${sc.id}: focus lands on a ${marks[0].tag} that cannot take focus`);
    }
  }
});

test("ids are unique and every id reference points at an element that exists", () => {
  const html = scenarios().flatMap((sc) => [...states(sc)].map((cur) => [sc.id, cur.view(cur.state)]));
  for (const [id, h] of html) {
    const t = tags(h);
    const ids = t.map((x) => attr(x.attrs, "id")).filter(Boolean);
    assert.equal(new Set(ids).size, ids.length, `${id}: duplicate id`);
    for (const k of ["aria-controls", "aria-labelledby", "aria-describedby", "aria-activedescendant", "for"]) {
      for (const x of t) for (const ref of (attr(x.attrs, k) ?? "").split(" ").filter(Boolean)) assert.ok(ids.includes(ref), `${id}: ${k}="${ref}" points nowhere`);
    }
    for (const x of t) if (x.tag === "pre" && /\stabindex=/.test(x.attrs)) assert.ok(attr(x.attrs, "aria-label"), `${id}: focusable text block without a name`);
  }
});

test("the preview stage is not a main landmark, so a task window inside it keeps the only one", () => {
  for (const sc of scenarios()) assert.equal((page(sc).match(/<main[\s>]/g) ?? []).length, (sc.view(sc.state).match(/<main[\s>]/g) ?? []).length, sc.id);
  assert.ok(!/<main/.test(INDEX), "index.html");
  assert.ok(!/<\/(input|img|br|hr|meta|link)>/.test(scenarios().map((sc) => sc.view(sc.state)).join("")), "void elements take no end tag");
});
