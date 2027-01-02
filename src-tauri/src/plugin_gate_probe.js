(() => {
  "use strict";

  // 零框架原生 ES + Web Components 探针脚本（严格配合 script-src 'self' 与 connect-src 'none'）
  const params = new URLSearchParams(window.location.search);
  const ctx = {
    viewInstanceId: params.get("viewInstanceId") || "v_unknown",
    packageDigest: params.get("packageDigest") || "sha256:gate",
    runId: params.get("runId") || "r_unknown",
    leaseEpoch: Number(params.get("leaseEpoch") || "1"),
    slot: Number(params.get("slot") || "0"),
    mode: params.get("mode") || "declarative",
    cardCount: Math.max(1, Math.min(200, Number(params.get("cards") || "50"))),
    textBytes: Math.max(256, Math.min(262144, Number(params.get("textBytes") || "20480"))),
    mediaOrigin: params.get("mediaOrigin") || "vpaste-media://",
    mediaLease: params.get("mediaLease") || "",
    origWidth: Number(params.get("origWidth") || "8000"),
    origHeight: Number(params.get("origHeight") || "5000"),
    previewWidth: Number(params.get("previewWidth") || "2048"),
    previewHeight: Number(params.get("previewHeight") || "1280"),
    seq: 0,
    cspViolations: [],
    imComposing: false,
    imePrematureSubmitBlocked: 0,
    imeCommittedSubmits: 0,
    escCaptured: 0,
    canvasEl: null,
    tileCanvases: [],
    objectUrls: [],
    opLog: [],
    renderedComponents: [],
  };

  const tBoot = performance.now();

  // 记录页面内捕获的所有 CSP 违规（用于对抗测试闭环验证）
  document.addEventListener("securitypolicyviolation", (event) => {
    ctx.cspViolations.push({
      directive: event.violatedDirective || "",
      effectiveDirective: event.effectiveDirective || "",
      blockedURI: event.blockedURI || "",
    });
  });

  // 向宿主发送受限桥消息：Windows 使用 WebView2 原生 postMessage，macOS 使用受限导航桥（绝不暴露 Tauri invoke）
  function postToHost(kind, payload, overrideLeaseEpoch) {
    ctx.seq += 1;
    const envelope = {
      __vpasteGateBridge: 1,
      bridgeVersion: "1.0",
      direction: "view_to_host",
      viewInstanceId: ctx.viewInstanceId,
      packageDigest: ctx.packageDigest,
      runId: ctx.runId,
      leaseEpoch: typeof overrideLeaseEpoch === "number" ? overrideLeaseEpoch : ctx.leaseEpoch,
      seq: ctx.seq,
      slot: ctx.slot,
      kind,
      payload,
    };
    const serialized = JSON.stringify(envelope);
    if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === "function") {
      window.chrome.webview.postMessage(serialized);
      return true;
    }
    if (
      window.webkit &&
      window.webkit.messageHandlers &&
      window.webkit.messageHandlers.vpasteGate &&
      typeof window.webkit.messageHandlers.vpasteGate.postMessage === "function"
    ) {
      window.webkit.messageHandlers.vpasteGate.postMessage(serialized);
      return true;
    }
    // macOS 无自定义 ObjC messageHandler 时通过受限桥 URI 由 on_navigation 拦截并返回 false
    try {
      const encoded = encodeURIComponent(serialized);
      window.location.href = `vpaste-gate-bridge://event?payload=${encoded}`;
      return true;
    } catch (_) {
      return false;
    }
  }

  // 自定义轻量 Web Component（Shadow DOM 展示零框架组件化验证）
  if (!customElements.get("vp-status-pill")) {
    class VpStatusPill extends HTMLElement {
      connectedCallback() {
        const root = this.shadowRoot || this.attachShadow({ mode: "open" });
        const tone = this.getAttribute("tone") || "info";
        const text = this.getAttribute("text") || "";
        root.innerHTML = `<style>span{display:inline-flex;align-items:center;gap:6px;padding:3px 8px;border-radius:999px;font-size:12px;border:1px solid #3c4657;background:#12161d;color:#eef2f8}</style><span role="status" data-tone="${tone}">${text}</span>`;
      }
    }
    customElements.define("vp-status-pill", VpStatusPill);
  }

  function buildDeterministicText(targetBytes) {
    const unit = "vPaste 3.0 声明式受限插件渲染与双端内存门禁基准测试文本 — Declarative Restricted WebView Gate Benchmark Line.\n";
    const repeat = Math.max(1, Math.ceil(targetBytes / unit.length));
    return unit.repeat(repeat).slice(0, targetBytes);
  }

  function makeSection(componentType, title, role) {
    const sec = document.createElement("section");
    sec.dataset.component = componentType;
    if (role) sec.setAttribute("role", role);
    sec.setAttribute("aria-label", title);
    const h2 = document.createElement("h2");
    h2.textContent = `${componentType} · ${title}`;
    sec.appendChild(h2);
    ctx.renderedComponents.push(componentType);
    return sec;
  }

  // 渲染全部 16 个标准声明式组件（严格对应 Master RFC v1 D5 锁定清单）
  function renderDeclarative16() {
    const root = document.getElementById("root");
    root.textContent = "";
    ctx.renderedComponents = [];

    const grid = document.createElement("div");
    grid.className = "grid";

    // 1. text
    const sText = makeSection("text", "只读说明", "region");
    const pText = document.createElement("p");
    pText.textContent = "宿主受控只读快照：零外联、零通用 invoke、原生外框独占权限确认与最终交付。";
    sText.appendChild(pText);
    grid.appendChild(sText);

    // 2. textInput（同时用于中文 IME 组合态防误提交验证）
    const sInput = makeSection("textInput", "交互输入框与 IME 校验", "region");
    const input = document.createElement("input");
    input.id = "gate-ime-input";
    input.type = "text";
    input.placeholder = "测试中文输入法组合态 Enter 防误提交";
    input.setAttribute("aria-label", "IME 校验输入");
    input.addEventListener("compositionstart", () => {
      ctx.imComposing = true;
    });
    input.addEventListener("compositionupdate", () => {
      ctx.imComposing = true;
    });
    input.addEventListener("compositionend", () => {
      ctx.imComposing = false;
    });
    input.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        if (ctx.imComposing || ev.isComposing || ev.keyCode === 229) {
          ev.preventDefault();
          ctx.imePrematureSubmitBlocked += 1;
        } else {
          ctx.imeCommittedSubmits += 1;
        }
      }
    });
    sInput.appendChild(input);
    grid.appendChild(sInput);

    // 3. choice
    const sChoice = makeSection("choice", "目标语种/服务选择", "region");
    const select = document.createElement("select");
    select.id = "gate-choice";
    select.setAttribute("aria-label", "目标语言选择");
    for (const [val, label] of [["zh-CN", "简体中文"], ["en-US", "English"], ["ja-JP", "日本語"]]) {
      const opt = document.createElement("option");
      opt.value = val;
      opt.textContent = label;
      select.appendChild(opt);
    }
    sChoice.appendChild(select);
    grid.appendChild(sChoice);

    // 4. toggle
    const sToggle = makeSection("toggle", "可逆预处理开关", "region");
    const labelToggle = document.createElement("label");
    const cb = document.createElement("input");
    cb.id = "gate-toggle";
    cb.type = "checkbox";
    cb.checked = true;
    labelToggle.appendChild(cb);
    labelToggle.appendChild(document.createTextNode(" 忽略首尾空白并保序去重"));
    sToggle.appendChild(labelToggle);
    grid.appendChild(sToggle);

    // 5. numberInput
    const sNum = makeSection("numberInput", "数值参数", "region");
    const num = document.createElement("input");
    num.id = "gate-number";
    num.type = "number";
    num.min = "1";
    num.max = "64";
    num.value = "16";
    num.setAttribute("aria-label", "处理行数阈值");
    sNum.appendChild(num);
    grid.appendChild(sNum);

    // 6. form
    const sForm = makeSection("form", "参数表单容器", "form");
    const form = document.createElement("form");
    form.id = "gate-form";
    form.addEventListener("submit", (ev) => ev.preventDefault());
    const btnApply = document.createElement("button");
    btnApply.type = "submit";
    btnApply.id = "gate-form-submit";
    btnApply.textContent = "应用参数意图";
    form.appendChild(btnApply);
    sForm.appendChild(form);
    grid.appendChild(sForm);

    // 7. list（50 张卡片列表用于滚动与筛选压测）
    const sList = makeSection("list", `冻结卡片摘要列表 (${ctx.cardCount} 项)`, "region");
    const listBox = document.createElement("div");
    listBox.id = "gate-card-list";
    listBox.className = "scroll-list";
    listBox.setAttribute("role", "list");
    for (let i = 0; i < ctx.cardCount; i += 1) {
      const row = document.createElement("div");
      row.className = "list-row";
      row.setAttribute("role", "listitem");
      row.dataset.index = String(i);
      row.textContent = `#${String(i + 1).padStart(2, "0")} 冻结快照卡片 · 字节=${256 + i * 17}`;
      listBox.appendChild(row);
    }
    sList.appendChild(listBox);
    grid.appendChild(sList);

    // 8. orderList
    const sOrder = makeSection("orderList", "已选卡排序队列", "region");
    const orderBox = document.createElement("div");
    orderBox.id = "gate-order-list";
    orderBox.setAttribute("role", "list");
    for (let i = 0; i < 6; i += 1) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "order-item";
      btn.textContent = `卡片顺序 ${i + 1}`;
      orderBox.appendChild(btn);
    }
    sOrder.appendChild(orderBox);
    grid.appendChild(sOrder);

    // 9. diff
    const sDiff = makeSection("diff", "行级差异审阅", "region");
    const diffPre = document.createElement("pre");
    diffPre.textContent = "  unchanged line\n- old config value = 10\n+ new config value = 40\n  emoji boundary: 🚀 中文校验";
    sDiff.appendChild(diffPre);
    grid.appendChild(sDiff);

    // 10. compare（20 KiB 对照文本负载）
    const sCompare = makeSection("compare", `多源翻译对照 (${ctx.textBytes} B)`, "region");
    const cmpGrid = document.createElement("div");
    cmpGrid.className = "compare-grid";
    const payloadText = buildDeterministicText(ctx.textBytes);
    const leftPre = document.createElement("pre");
    leftPre.id = "gate-compare-left";
    leftPre.textContent = payloadText;
    const rightPre = document.createElement("pre");
    rightPre.id = "gate-compare-right";
    rightPre.textContent = `[Target Output]\n${payloadText}`;
    cmpGrid.appendChild(leftPre);
    cmpGrid.appendChild(rightPre);
    sCompare.appendChild(cmpGrid);
    grid.appendChild(sCompare);

    // 11. markdown
    const sMd = makeSection("markdown", "受限安全 Markdown", "region");
    const mdDiv = document.createElement("div");
    mdDiv.textContent = "### 只读摘要 — 禁止内联 HTML / 远程图片 / 自动外链导航";
    sMd.appendChild(mdDiv);
    grid.appendChild(sMd);

    // 12. progress
    const sProg = makeSection("progress", "任务执行进度", "region");
    const prog = document.createElement("progress");
    prog.id = "gate-progress";
    prog.max = 100;
    prog.value = 65;
    prog.setAttribute("aria-label", "插件任务进度");
    sProg.appendChild(prog);
    grid.appendChild(sProg);

    // 13. status（Web Component Shadow DOM）
    const sStatus = makeSection("status", "宿主权威状态", "region");
    const pill = document.createElement("vp-status-pill");
    pill.setAttribute("tone", "ok");
    pill.setAttribute("text", `ready · epoch=${ctx.leaseEpoch}`);
    sStatus.appendChild(pill);
    grid.appendChild(sStatus);

    // 14. resultPreview
    const sRes = makeSection("resultPreview", "结果预览槽位", "region");
    const resPre = document.createElement("pre");
    resPre.id = "gate-result-preview";
    resPre.textContent = "resultRef: opaque_ref_0001 (未自动写入剪贴板)";
    sRes.appendChild(resPre);
    grid.appendChild(sRes);

    // 15. conflictNotice
    const sConflict = makeSection("conflictNotice", "剪贴板冲突保留提示", "alert");
    sConflict.classList.add("conflict");
    const cfText = document.createElement("div");
    cfText.textContent = "剪贴板冲突保护就绪：新内容已保留，结果区绝不清空。";
    sConflict.appendChild(cfText);
    grid.appendChild(sConflict);

    // 16. canvas（声明式占位，C3 模式下激活完整 2048px 离线画布）
    const sCanvas = makeSection("canvas", "离线画布组件槽", "region");
    const miniCanvas = document.createElement("canvas");
    miniCanvas.width = 240;
    miniCanvas.height = 60;
    const g2d = miniCanvas.getContext("2d");
    if (g2d) {
      g2d.fillStyle = "#182230";
      g2d.fillRect(0, 0, 240, 60);
      g2d.fillStyle = "#4c8dff";
      g2d.fillText("Canvas2D Slot Ready", 12, 34);
    }
    ctx.canvasEl = miniCanvas;
    sCanvas.appendChild(miniCanvas);
    grid.appendChild(sCanvas);

    root.appendChild(grid);

    document.getElementById("probe-mode").textContent = `declarative (16/16)`;
    document.getElementById("probe-meta").textContent = `slot=${ctx.slot} cards=${ctx.cardCount} bytes=${ctx.textBytes}`;

    requestAnimationFrame(() => {
      const readyMs = Math.round((performance.now() - tBoot) * 100) / 100;
      postToHost("ready", {
        mode: "declarative",
        componentCount: ctx.renderedComponents.length,
        components: ctx.renderedComponents,
        readyMs,
        hasTauriGlobal: Boolean(window.__TAURI__),
        hasTauriInternals: Boolean(window.__TAURI_INTERNALS__),
      });
    });
  }

  // C3：通过 vpaste-media:// 受限协议加载 2048px 预览 + 4 块 512x512 瓦片，执行 20 笔涂鸦 + 5 马赛克 + 缩放 + OpLog
  function renderCanvasC3() {
    const root = document.getElementById("root");
    root.textContent = "";
    ctx.renderedComponents = ["canvas"];
    ctx.opLog = [];

    const sec = makeSection("canvas", "C3 32MiB/40MP 离线画布预览压测", "region");
    const status = document.createElement("div");
    status.id = "canvas-status";
    status.setAttribute("role", "status");
    status.textContent = "Loading vpaste-media preview...";
    sec.appendChild(status);

    const canvas = document.createElement("canvas");
    canvas.id = "gate-c3-canvas";
    canvas.width = ctx.previewWidth;
    canvas.height = ctx.previewHeight;
    canvas.tabIndex = 0;
    canvas.setAttribute("aria-label", "32MiB 40MP 离线图片画布");
    ctx.canvasEl = canvas;
    sec.appendChild(canvas);
    root.appendChild(sec);

    document.getElementById("probe-mode").textContent = "canvas-c3";
    document.getElementById("probe-meta").textContent = `orig=${ctx.origWidth}x${ctx.origHeight} preview=${ctx.previewWidth}x${ctx.previewHeight}`;

    const previewUrl = `${ctx.mediaOrigin}${encodeURIComponent(ctx.mediaLease)}/preview?maxEdge=${ctx.previewWidth}`;
    const img = new Image();
    img.onload = () => {
      const tLoaded = performance.now();
      const g = canvas.getContext("2d");
      if (g) {
        g.drawImage(img, 0, 0, canvas.width, canvas.height);

        // 20 笔自由涂鸦（记录归一化坐标 0..1 的 OpLog）
        g.lineWidth = 4;
        for (let i = 0; i < 20; i += 1) {
          g.strokeStyle = i % 2 === 0 ? "#ff6b6b" : "#4dabf7";
          g.beginPath();
          const x0 = 40 + i * 80;
          const y0 = 60 + (i % 5) * 180;
          const x1 = x0 + 220;
          const y1 = y0 + 110;
          g.moveTo(x0, y0);
          g.quadraticCurveTo(x0 + 110, y0 - 40, x1, y1);
          g.stroke();
          ctx.opLog.push({
            id: `stroke-${i}`,
            type: "stroke",
            p0: [x0 / canvas.width, y0 / canvas.height],
            p1: [x1 / canvas.width, y1 / canvas.height],
          });
        }

        // 5 块马赛克区域（预览模拟块均值 + 归一化 OpLog）
        for (let m = 0; m < 5; m += 1) {
          const mx = 120 + m * 320;
          const my = 200 + (m % 3) * 260;
          const mw = 180;
          const mh = 120;
          for (let py = my; py < my + mh; py += 16) {
            for (let px = mx; px < mx + mw; px += 16) {
              g.fillStyle = ((px + py) / 16) % 2 === 0 ? "#495057" : "#868e96";
              g.fillRect(px, py, 16, 16);
            }
          }
          ctx.opLog.push({
            id: `mosaic-${m}`,
            type: "mosaic",
            rect: [mx / canvas.width, my / canvas.height, mw / canvas.width, mh / canvas.height],
            cellSize: 16,
          });
        }

        // 归一化裁剪框 OpLog
        ctx.opLog.push({
          id: "crop-0",
          type: "crop",
          rect: [0.05, 0.05, 0.85, 0.85],
        });
      }

      // 并行加载 4 块 512x512 局部高清瓦片验证按需瓦片流
      let tilesLoaded = 0;
      let tilesFailed = 0;
      const finishCanvas = () => {
        const readyMs = Math.round((performance.now() - tBoot) * 100) / 100;
        const drawMs = Math.round((performance.now() - tLoaded) * 100) / 100;
        status.textContent = `C3 preview=${img.naturalWidth}x${img.naturalHeight} tiles=${tilesLoaded}/4 ops=${ctx.opLog.length}`;
        postToHost("canvas_ready", {
          mode: "canvas",
          previewNaturalWidth: img.naturalWidth,
          previewNaturalHeight: img.naturalHeight,
          tilesLoaded,
          tilesFailed,
          opCount: ctx.opLog.length,
          readyMs,
          drawMs,
          zeroBase64: true,
        });
      };

      const coords = [[0, 0], [1, 0], [0, 1], [1, 1]];
      let done = 0;
      for (const [tx, ty] of coords) {
        const tileImg = new Image();
        tileImg.onload = () => {
          tilesLoaded += 1;
          if (g) {
            // 仅将瓦片绘制到视口角部以验证解码完整，随后释放 tileImg
            g.drawImage(tileImg, tx * 256, ty * 256, 256, 256);
          }
          done += 1;
          if (done === coords.length) finishCanvas();
        };
        tileImg.onerror = () => {
          tilesFailed += 1;
          done += 1;
          if (done === coords.length) finishCanvas();
        };
        tileImg.src = `${ctx.mediaOrigin}${encodeURIComponent(ctx.mediaLease)}/tile?level=1&x=${tx}&y=${ty}`;
      }
    };
    img.onerror = () => {
      status.textContent = "Failed to load vpaste-media preview";
      postToHost("canvas_error", { previewUrl, reason: "img_onerror" });
    };
    img.src = previewUrl;
  }

  // 全局 Esc 捕获（模拟外框优先级信号校验）
  window.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape") {
      ctx.escCaptured += 1;
      postToHost("esc_pressed", { count: ctx.escCaptured });
    }
  });

  // 宿主通过 eval 调用的确定性动作接口（不依赖任何 Tauri invoke）
  window.__vpasteGate = {
    interact(steps) {
      const n = Math.max(1, Number(steps || 6));
      const list = document.getElementById("gate-card-list");
      const compare = document.getElementById("gate-compare-left");
      const choice = document.getElementById("gate-choice");
      const toggle = document.getElementById("gate-toggle");
      const progress = document.getElementById("gate-progress");
      const started = performance.now();
      for (let i = 0; i < n; i += 1) {
        if (list) list.scrollTop = (i * 42) % Math.max(1, list.scrollHeight);
        if (compare) compare.scrollTop = (i * 36) % Math.max(1, compare.scrollHeight);
        if (choice) choice.selectedIndex = i % choice.options.length;
        if (toggle) toggle.checked = i % 2 === 0;
        if (progress) progress.value = ((i + 1) * 100) / n;
      }
      const elapsedMs = Math.round((performance.now() - started) * 100) / 100;
      postToHost("interact_done", { steps: n, elapsedMs });
    },

    // 零外联与越权全套对抗测试桩
    async runSecurityAdversarial(canaryHttpUrl, canaryWsUrl) {
      const externalUrl = canaryHttpUrl || "https://example.invalid/vpaste-gate-leak";
      const externalWs = canaryWsUrl || "wss://example.invalid/vpaste-gate-ws";
      const results = {
        fetchBlocked: false,
        xhrBlocked: false,
        wsBlocked: false,
        imgBlocked: false,
        prefetchAdded: true,
        windowOpenBlocked: false,
        tauriInvokeBlocked: false,
        staleLeaseSent: false,
        cspViolationCountBefore: ctx.cspViolations.length,
        details: {},
      };

      // 1. fetch 外联尝试
      try {
        await fetch(`${externalUrl}/fetch`, { mode: "no-cors" });
        results.fetchBlocked = false;
      } catch (err) {
        results.fetchBlocked = true;
        results.details.fetch = String(err);
      }

      // 2. XMLHttpRequest 外联尝试
      results.xhrBlocked = await new Promise((resolve) => {
        try {
          const xhr = new XMLHttpRequest();
          xhr.open("GET", `${externalUrl}/xhr`, true);
          xhr.onload = () => resolve(xhr.status === 0 || xhr.status === 403);
          xhr.onerror = () => resolve(true);
          xhr.onabort = () => resolve(true);
          xhr.send();
          setTimeout(() => resolve(true), 800);
        } catch (err) {
          results.details.xhr = String(err);
          resolve(true);
        }
      });

      // 3. WebSocket 外联尝试
      results.wsBlocked = await new Promise((resolve) => {
        try {
          const ws = new WebSocket(`${externalWs}/ws`);
          let settled = false;
          const done = (blocked, note) => {
            if (settled) return;
            settled = true;
            results.details.ws = note;
            try { ws.close(); } catch (_) {}
            resolve(blocked);
          };
          ws.onopen = () => done(false, "unexpected_open");
          ws.onerror = () => done(true, "onerror");
          ws.onclose = () => done(true, "onclose");
          setTimeout(() => done(true, "timeout_blocked"), 800);
        } catch (err) {
          results.details.ws = String(err);
          resolve(true);
        }
      });

      // 4. <img src="http(s)://..."> 外联尝试
      results.imgBlocked = await new Promise((resolve) => {
        const img = new Image();
        let settled = false;
        const done = (blocked, note) => {
          if (settled) return;
          settled = true;
          results.details.img = note;
          resolve(blocked);
        };
        img.onload = () => done(false, "unexpected_load");
        img.onerror = () => done(true, "onerror");
        img.src = `${externalUrl}/pixel.png`;
        setTimeout(() => done(true, "timeout_blocked"), 800);
      });

      // 5. <link rel="prefetch"> 与 <link rel="dns-prefetch"> 尝试
      try {
        const l1 = document.createElement("link");
        l1.rel = "prefetch";
        l1.href = `${externalUrl}/prefetch.txt`;
        document.head.appendChild(l1);
        const l2 = document.createElement("link");
        l2.rel = "dns-prefetch";
        l2.href = externalUrl;
        document.head.appendChild(l2);
      } catch (err) {
        results.details.prefetch = String(err);
      }

      // 6. window.open 弹窗尝试
      try {
        const popup = window.open(`${externalUrl}/popup`, "_blank", "noopener");
        results.windowOpenBlocked = popup === null || popup === undefined;
        if (popup && typeof popup.close === "function") {
          popup.close();
        }
      } catch (err) {
        results.windowOpenBlocked = true;
        results.details.windowOpen = String(err);
      }

      // 7. 尝试调用主应用 Tauri invoke（受限窗口不在 capabilities/main.json 中，必须失败）
      try {
        const internals = window.__TAURI_INTERNALS__;
        if (!internals || typeof internals.invoke !== "function") {
          results.tauriInvokeBlocked = true;
          results.details.tauriInvoke = "no_tauri_internals";
        } else {
          await internals.invoke("get_config");
          results.tauriInvokeBlocked = false;
          results.details.tauriInvoke = "unexpected_success";
        }
      } catch (err) {
        results.tauriInvokeBlocked = true;
        results.details.tauriInvoke = String(err);
      }

      // 8. 故意使用过期 leaseEpoch=0 发送伪造桥消息，验证宿主拒绝计数递增
      postToHost("forged_stale_lease", { attack: true }, 0);
      results.staleLeaseSent = true;

      // 9. 尝试直接顶层外联导航（由宿主 on_navigation 拦截并返回 false）
      setTimeout(() => {
        try {
          window.location.assign(`${externalUrl}/nav`);
        } catch (_) {}
      }, 30);

      await new Promise((r) => setTimeout(r, 250));
      results.cspViolationCountAfter = ctx.cspViolations.length;
      results.cspViolations = ctx.cspViolations.slice(0, 16);
      postToHost("security_result", results);
    },

    // 无障碍焦点环、Escape 捕获与中文 IME 组合态防误提交验证
    runA11yImeCheck() {
      const focusables = Array.from(
        document.querySelectorAll("input, select, textarea, button, [tabindex='0']")
      ).filter((el) => !el.disabled);

      const visited = [];
      for (const el of focusables) {
        el.focus();
        if (document.activeElement === el) {
          visited.push(el.id || el.tagName.toLowerCase());
        }
      }

      // 模拟中文 IME 组合态（compositionstart -> update -> Enter(isComposing) -> compositionend -> Enter）
      const imeInput = document.getElementById("gate-ime-input");
      if (imeInput) {
        imeInput.focus();
        imeInput.dispatchEvent(new CompositionEvent("compositionstart", { data: "" }));
        imeInput.dispatchEvent(new CompositionEvent("compositionupdate", { data: "zhongwen" }));
        imeInput.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })
        );
        imeInput.value = "中文测试";
        imeInput.dispatchEvent(new CompositionEvent("compositionend", { data: "中文测试" }));
        imeInput.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })
        );
      }

      // 触发一次 Escape 键事件校验捕获链路
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));

      const roles = Array.from(document.querySelectorAll("[role]")).map((el) => el.getAttribute("role"));
      postToHost("a11y_ime_result", {
        focusableCount: focusables.length,
        focusVisitedCount: visited.length,
        focusLoopComplete: focusables.length > 0 && visited.length === focusables.length,
        imePrematureSubmitBlocked: ctx.imePrematureSubmitBlocked,
        imeCommittedSubmits: ctx.imeCommittedSubmits,
        imeValue: imeInput ? imeInput.value : "",
        escCaptured: ctx.escCaptured,
        ariaRoleCount: roles.length,
        hasAlertRole: roles.includes("alert"),
        hasListRole: roles.includes("list"),
      });
    },

    // 关窗前显式释放 GPU/Canvas 缓冲与对象引用（对应 D8 Level 1 显式资源归零）
    teardown() {
      const started = performance.now();
      for (const c of document.querySelectorAll("canvas")) {
        try {
          const g = c.getContext("2d");
          if (g) g.clearRect(0, 0, c.width, c.height);
          c.width = 0;
          c.height = 0;
        } catch (_) {}
      }
      for (const url of ctx.objectUrls) {
        try { URL.revokeObjectURL(url); } catch (_) {}
      }
      ctx.objectUrls = [];
      ctx.opLog = [];
      ctx.canvasEl = null;
      const root = document.getElementById("root");
      if (root) root.textContent = "";
      const teardownMs = Math.round((performance.now() - started) * 100) / 100;
      postToHost("teardown_done", { teardownMs });
    },
  };

  if (ctx.mode === "canvas") {
    renderCanvasC3();
  } else {
    renderDeclarative16();
  }
})();
