/**
 * EgoLite 桥接器 (`globalThis.__APT_BRIDGE__`)
 *
 * 通过 `ego-browser nodejs --session` stdin 注入，将 Rust `EgoLiteDriver` 的采集语义命令
 * 分发到对应的 TaskSpace 页面 (ozon / source1688 / pdd)，内部通过 `page.evaluate()` 执行共享探针。
 */

export const SUPPORTED_COMMANDS = Object.freeze([
  // Ozon / 毛子面板
  "open",
  "evaluate",
  "collect_once",
  "scroll_once",
  "scroll_wheel",
  "collect_api",
  "open_pdp",
  "fetch_pdp_panel",
  "pdp_panel",
  "pdp_panel_batch",
  "enrich_maozi_panel",
  "get_cookies",
  "close_window",
  // 1688
  "source_open",
  "source_navigate",
  "source_evaluate",
  "source_extract_detail",
  "source_close",
  // 拼多多
  "pdd_source_open",
  "pdd_source_navigate",
  "pdd_source_navigate_force",
  "pdd_source_evaluate",
  "pdd_source_extract_detail",
  "pdd_source_image_search",
  "pdd_check_login",
  "pdd_source_close",
  "pdd_source_reset",
  // 人机交接
  "hand_off",
  "wait_for_control",
  // 会话清理（任务结束时 finish 整个 space，避免 space 累积）
  "finish_space",
  // 会话重置（重启时清空 bridge 侧缓存的 space 与 pages，避免复用失效的 taskSpace）
  "reset",
]);

function isDeadlineError(err) {
  if (!err) return false;
  const msg = String(err.message || err);
  return err.code === "EGO_DEADLINE" || msg.includes("EGO_DEADLINE");
}

function isRendererHungError(err) {
  if (!err) return false;
  const msg = String(err.message || err);
  return /renderer is probably hung|still unresponsive|execution could not be confirmed stopped|target closed|page has been closed/i.test(msg);
}

function isBlankPageUrl(rawUrl) {
  const u = String(rawUrl ?? "").trim().toLowerCase();
  if (u === "") return true;
  return /^(about:blank|(chrome|edge|ego):\/\/(newtab|new-tab-page)\/?)$/.test(u);
}

/** 规范化比较导航目标与实际 URL（忽略 query/hash），用于诊断底层导航串扰。 */
function isUrlMismatch(expected, actual) {
  if (!actual) return "unknown";
  const norm = (raw) => String(raw || "").split(/[?#]/)[0].replace(/\/+$/, "");
  const product = (raw) => norm(raw).match(/^https:\/\/www\.ozon\.ru\/product\/(?:[^/]*-)?(\d+)$/)?.[1];
  if (product(expected) && product(expected) === product(actual)) return "false";
  return norm(expected) === norm(actual) ? "false" : "true";
}

/**
 * 创建桥接器实例（支持注入 mock sdk 以便单测）
 */
export function createAptBridge(sdk = globalThis, options = {}) {
  const spaceName = options.spaceName || "ai-product-tool-collect";
  const profileId = options.profileId || undefined;
  const probes = options.probes || {};

  const state = {
    space: null,
    spacePromise: null,
    pages: {
      ozon: null,
      source1688: null,
      pdd: null,
    },
    /// 正在创建中的页面槽位 Promise：并发 PDP 补全时避免同槽位重复 newPage。
    pagePromises: {},
    /// 页面创建串行锁：避免并发 ensurePage 同时 findReusableBlankPage 拿到同一个 blank tab。
    pageCreateLock: Promise.resolve(),
    /// Page 操作串行锁：规避 ego-browser 共享 active target / cached CDP session 导致的并发导航串扰。
    pageOpLock: Promise.resolve(),
    handedOff: false,
  };

  // 页面对象稳定标识：用于诊断并发 PDP 槽位是否复用了同一个底层 Page。
  const pageIds = new WeakMap();
  let pageIdSeq = 0;
  function pageIdOf(page) {
    if (!page || typeof page !== "object") return "-";
    let id = pageIds.get(page);
    if (!id) {
      pageIdSeq += 1;
      id = String(pageIdSeq);
      pageIds.set(page, id);
    }
    return id;
  }

  /** 串行化单 bridge 内所有 Page-scoped 操作，避免共享 active target 在并发下互相覆盖。 */
  async function withPageOpLock(fn) {
    const prev = state.pageOpLock;
    let release;
    state.pageOpLock = new Promise((r) => { release = r; });
    await prev;
    try {
      return await fn();
    } finally {
      release();
    }
  }

  async function ensureSpace() {
    if (state.space) return state.space;
    if (state.spacePromise) return await state.spacePromise;
    state.spacePromise = (async () => {
      if (typeof sdk.taskSpace !== "function") {
        throw new Error("EgoLite SDK taskSpace() 不可用");
      }

      // 始终创建**全新独立**的 task space，绝不复用/接管已有 space：
      // - spaceName 由 Rust 侧生成为本次采集任务专用的唯一 run_id；
      // - 用户日常浏览器 space（user-owned）必须保持隔离，不被采集干扰。
      const errors = [];
      try {
        state.space = await sdk.taskSpace(spaceName, profileId ? { profileId } : {});
        return state.space;
      } catch (e) {
        errors.push(String(e && e.message || e));
      }

      // profileId 无效（如填了目录名而非 profiles() 返回的 id）时，去掉 profileId
      // 用默认 Profile 新建——仍是用户浏览器登录态，满足免登录采集需求。
      if (profileId) {
        try {
          state.space = await sdk.taskSpace(spaceName);
          return state.space;
        } catch (e) {
          errors.push(String(e && e.message || e));
        }
      }

      throw new Error(`创建 EgoLite task space 失败: ${errors.join(" | ")}`);
    })();
    try {
      return await state.spacePromise;
    } finally {
      state.spacePromise = null;
    }
  }

  async function findReusableBlankPage(space) {
    if (!space || typeof space.tabs !== "function") return null;
    let tabs;
    try {
      tabs = await space.tabs();
    } catch (_) {
      return null;
    }
    const claimed = Object.values(state.pages).filter(Boolean);
    const usedPages = new Set(claimed);
    // SDK 可能对同一底层 target 返回不同 Page 代理对象：仅按引用去重会漏判，
    // 导致两个槽位认领同一个 tab、并发 goto 互相覆盖，需同时按 targetId 排除。
    const usedTargetIds = new Set(
      claimed.map((p) => p && p.targetId).filter((id) => typeof id === "string" && id !== "")
    );
    for (const t of Array.isArray(tabs) ? tabs : []) {
      if (!t || t.openedBy === "unknown") continue;
      const page =
        t.page ||
        (t.label && typeof space.page === "function" ? space.page(t.label) : null);
      // 重启后 SDK 可能返回仅含 url/goto 的 tab 描述对象（无 evaluate），
      // 复用它会导致 "页面槽位 ozon 不支持 evaluate()" 连续失败；必须跳过。
      if (
        !page ||
        typeof page.evaluate !== "function" ||
        usedPages.has(page) ||
        (typeof page.targetId === "string" && usedTargetIds.has(page.targetId))
      ) continue;
      let tabUrl = typeof t.url === "string" ? t.url : null;
      if (tabUrl === null && typeof page.url === "function") {
        try {
          const resolved = await page.url();
          tabUrl = typeof resolved === "string" ? resolved : null;
        } catch (_) {
          tabUrl = null;
        }
      }
      if (tabUrl === null) continue;
      if (isBlankPageUrl(tabUrl)) {
        return page;
      }
    }
    return null;
  }

  async function ensurePage(slot) {
    const cached = state.pages[slot];
    if (cached && typeof cached.evaluate === "function") return cached;
    if (cached) state.pages[slot] = null;
    if (state.pagePromises[slot]) return await state.pagePromises[slot];
    const creating = (async () => {
      // 串行化「找空白页 + newPage」：PDP 多 Page 池并发初始化时，
      // 若不加锁，多个 slot 会同时把同一个 about:blank 认领为自己的页面。
      const prev = state.pageCreateLock;
      let release;
      state.pageCreateLock = new Promise((r) => { release = r; });
      await prev;
      try {
        const current = state.pages[slot];
        if (current && typeof current.evaluate === "function") return current;
        const space = await ensureSpace();
        const reusable = await findReusableBlankPage(space);
        if (reusable) {
          state.pages[slot] = reusable;
          return state.pages[slot];
        }
        if (typeof space.newPage === "function") {
          try {
            state.pages[slot] = await space.newPage();
          } catch (e) {
            // page budget 满（8/8）时：刚结束的并发 driver 的 tab 可能还没被 SDK 异步回收。
            // 短暂等待后重试一次，避免历史遗留/回收延迟导致整个任务 0 商品。
            const msg = String(e && e.message || e);
            if (/budget|limit|too many|8\/8/i.test(msg)) {
              await new Promise((r) => setTimeout(r, 800));
              state.pages[slot] = await space.newPage();
            } else {
              throw e;
            }
          }
        } else if (Array.isArray(space.pages) && space.pages.length > 0) {
          state.pages[slot] = space.pages[0];
        } else {
          throw new Error(`无法为槽位 ${slot} 创建页面`);
        }
        return state.pages[slot];
      } finally {
        release();
      }
    })();
    state.pagePromises[slot] = creating;
    try {
      return await creating;
    } finally {
      if (state.pagePromises[slot] === creating) delete state.pagePromises[slot];
    }
  }

  async function closePage(slot) {
    const page = state.pages[slot];
    state.pages[slot] = null;
    if (page && typeof page.close === "function") {
      await page.close();
    }
    return { closed: true, slot };
  }

  async function recoverControl(timeoutSecs = 300) {
    const space = await ensureSpace();
    if (typeof space.waitForControl === "function") {
      await space.waitForControl({ timeoutMs: timeoutSecs * 1000 });
    } else if (typeof sdk.waitForControl === "function") {
      await sdk.waitForControl({ timeoutMs: timeoutSecs * 1000 });
    } else {
      throw new Error("EgoLite SDK waitForControl() 不可用");
    }
    state.handedOff = false;
  }

  async function evalProbeOrScript(slot, scriptOrProbeName, fallbackScript) {
    const page = await ensurePage(slot);
    const script =
      typeof probes[scriptOrProbeName] === "string"
        ? probes[scriptOrProbeName]
        : fallbackScript || scriptOrProbeName;
    if (typeof page.evaluate !== "function") {
      // 自愈：清掉坏槽位与 space 引用后重建一次；仍不合格才抛错，避免重启后连续失败。
      if (state.pages[slot] === page) state.pages[slot] = null;
      state.space = null;
      const retry = await ensurePage(slot);
      if (typeof retry.evaluate !== "function") {
        throw new Error(`页面槽位 ${slot} 不支持 evaluate()`);
      }
      return await retry.evaluate(script);
    }
    try {
      return await page.evaluate(script);
    } catch (err) {
      if (isRendererHungError(err)) {
        // 渲染进程假死时：关闭失效 Page、清空槽位、并清空 space 引用，
        // 强制下一次 ensurePage 创建全新 taskSpace（配合 Rust 侧 restart 的新 session_id）。
        if (state.pages[slot] === page) {
          state.pages[slot] = null;
        }
        if (typeof page.close === "function") {
          try {
            await page.close();
          } catch (_) {}
        }
        // 关键：渲染进程挂起意味着当前 taskSpace 已失效，必须清空 space 引用，
        // 否则下轮 ensureSpace 会复用旧 space → newPage 仍在挂起的 renderer 上 → 循环失败。
        state.space = null;
      }
      throw err;
    }
  }

  // 导航提交后由业务探针判断就绪，避免被不相关资源拖到 DOMContentLoaded 超时。
  async function openPanelDocument(page, url) {
    try {
      await page.goto(url, { waitUntil: "commit", timeout: 20000 });
    } catch (error) {
      if (!/timed out/i.test(String(error?.message))) throw error;
      const wanted = url.split(/[?#]/)[0].match(/(\d{6,})\/?$/)?.[1];
      const actual = await page.evaluate(() => location.origin === "https://www.ozon.ru"
        ? location.pathname.match(/(\d{6,})\/?$/)?.[1] : null);
      if (!wanted || actual !== wanted) throw error;
    }
  }

  // 长请求拆成启动、等待和取回。每次调用独立键，导航中断、迟到响应都不能串页。
  async function runCursor(page, path, probe) {
    const prefix = path === null ? "" : "window.__APT_API_PATH__ = " + JSON.stringify(path) + ";\n";
    if (!probe || typeof page.waitForFunction !== "function") {
      return await page.evaluate(prefix + probe);
    }
    const key = "__aptCursor_" + Date.now() + "_" + Math.random().toString(36).slice(2);
    const slot = "window[" + JSON.stringify(key) + "]";
    const expr = probe.trim().replace(/;$/, "");
    try {
      await page.evaluate(prefix + "(() => {const slot = " + slot + " = {done:false};" +
        "Promise.resolve(" + expr + ").then(value=>{slot.value=value;slot.done=true}," +
        "()=>{slot.done=true});return true})()");
      await page.waitForFunction(k => window[k]?.done === true, key, {timeout: 39000});
      const result = await page.evaluate(k => window[k]?.value, key);
      if (!result) throw new Error("异步请求未完成或文档已切换");
      return result;
    } finally {
      await page.evaluate(k => {delete window[k];}, key).catch(() => {});
    }
  }

  /** 在同一 PDP 文档内轮询毛子面板，直到 widgets_found > 0 或超时（禁止重新 goto 重置文档）。 */
  // 面板先返回销量，卖家报价可能晚到；复用当前详情页，禁止跨 SKU 或币种补价。
  async function completeSellerQuote(page, panel, url) {
    const sku = url.split("?")[0].match(/(\d+)\/?$/)?.[1];
    const row = panel?.data?.[sku];
    if (!row || !probes.pdp_sellers) return;
    const hasQuote = item => /₽\s*[1-9]/.test(item?.["跟卖最低价"] || "");
    if (hasQuote(row)) return;
    try {
      const late = await page.evaluate(probes.maozi_pdp_panel);
      if (hasQuote(late?.data?.[sku])) {
        for (const key of ["跟卖列表", "跟卖数量", "跟卖最低价", "跟卖最高价"]) {
          if (late.data[sku][key]) row[key] = late.data[sku][key];
        }
        return;
      }
      const result = await runCursor(page, null, probes.pdp_sellers);
      panel.diagnostic.quote_status = result?.ok ? "ok" : result?.reason || "unknown";
      if (!result?.ok || String(result.sku) !== sku || result.currency !== "RUB") return;
      const offers = result.offers.filter(o => Number.isFinite(o.price) && o.price > 0);
      if (!offers.length) return;
      row.follow_offers = offers;
      row["跟卖最低价"] = "₽" + Math.min(...offers.map(o => o.price));
      row["跟卖列表"] = "等" + offers.length + "个卖家";
    } catch (e) {
      if (isRendererHungError(e) || /handoff|user_control|control expired/i.test(String(e))) throw e;
      panel.diagnostic.quote_error = "卖家明细未就绪";
    }
  }

  async function pollMaoziPdpPanel(page, timeoutMs = 26000) {
    const script = probes.maozi_pdp_panel ||
      "window.__APT_MAOZI_PDP_PANEL__ && window.__APT_MAOZI_PDP_PANEL__()";
    let panel = { widgets_found: 0, data: {} };
    let lastReady;
    let attempts = 0;
    let evalError = "";
    const started = Date.now();
    const deadline = started + timeoutMs;
    while (Date.now() < deadline) {
      attempts += 1;
      try {
        panel = await page.evaluate(script);
        evalError = "";
      } catch (e) {
        panel = { widgets_found: 0, data: {} };
        evalError = String(e && e.message || e);
      }
      if (panel && Number(panel.widgets_found) > 0) {
        const item = Object.values(panel.data || {})[0];
        // 销量与跟卖分两次返回。不得把占位符当作无卖家，也不能丢掉已加载的销量。
        if (!item) break;
        const sales = String(item["月销量"] ?? "").trim();
        const low = String(item["跟卖最低价"] ?? "").replace(/[\s,]/g, "");
        if (/\d/.test(sales)) {
          lastReady = panel;
          if (Number(sales) === 0 || /^(?:₽)?[1-9]\d*/.test(low)) break;
        } else if (Date.now() - started > 14000 && !lastReady && /₽\s*[1-9]/.test(low)) break;
      }
      await new Promise((r) => setTimeout(r, 500));
    }
    if (lastReady) panel = lastReady;
    const result = panel && typeof panel === "object" ? panel : { widgets_found: 0, data: {} };
    result.diagnostic = Object.assign({}, result.diagnostic || {}, {
      poll_ms: Date.now() - started,
      attempts,
      eval_error: evalError,
    });
    return result;
  }

  /** 读取滚动容器位置与卡片数，供原生滚轮前后对比滚动距离与懒加载结果。 */
  async function readScrollState() {
    const raw = await evalProbeOrScript(
      "ozon",
      "scroll_state",
      "JSON.stringify({ top: window.pageYOffset || 0, maxScroll: Math.max(0, document.documentElement.scrollHeight - window.innerHeight), tiles: document.querySelectorAll('.tile-root').length })"
    );
    if (typeof raw === "string") {
      try {
        return JSON.parse(raw || "{}");
      } catch (e) {
        return { top: 0, maxScroll: 0, tiles: 0 };
      }
    }
    return raw && typeof raw === "object" ? raw : { top: 0, maxScroll: 0, tiles: 0 };
  }

  /**
   * Node 侧下载图片转成 base64 dataURL，供拼多多图搜探针读取。
   *
   * 探针 `pdd_image_search.js` 从 `window.__JZC_PDD_IMAGE_DATA_URL__` 取图片字节；
   * 该变量必须由主进程在调用探针前写好（页面内 fetch 外链会跨域，故走 Node 下载）。
   * EgoLite 迁移时桥接器只把 imageUrl 当参数传给探针，漏了这一步，导致探针永远拿到
   * undefined → "未提供图片数据" → 拼多多图搜全部失败。
   * 下载失败返回 null：仍执行探针，由它给出明确的缺失原因，不中断整批采集。
   */
  async function fetchImageDataUrl(imageUrl) {
    if (!imageUrl || typeof imageUrl !== "string") return null;
    try {
      // 优先用宿主注入的 sdk.fetch（便于覆盖/测试），再回退 Node 全局 fetch。
      const fetchFn = (typeof sdk.fetch === "function" ? sdk.fetch : null) || globalThis.fetch;
      if (!fetchFn) return null;
      const resp = await fetchFn(imageUrl);
      if (!resp || resp.ok === false) return null;
      const buf = Buffer.from(await resp.arrayBuffer());
      // 探针侧 MAX_BYTES=5MB，这里留一点余量；超限直接放弃，避免 MB 级字符串进页面。
      if (!buf.length || buf.length > 6 * 1024 * 1024) return null;
      const ct = String(resp.headers?.get?.("content-type") || "");
      const mime = (ct.split(";")[0] || "").trim();
      if (!/^image\//i.test(mime)) return null;
      return `data:${mime};base64,${buf.toString("base64")}`;
    } catch (_) {
      return null;
    }
  }

  async function executeCommand(cmd, args = {}) {
    switch (cmd) {
      // -----------------------------------------------------------------------
      // Ozon / 毛子面板
      // -----------------------------------------------------------------------
      case "open": {
        const page = await ensurePage("ozon");
        if (typeof page.goto === "function") {
          // Ozon 页面资源多，等 load 事件常超 15s（图片/字体/统计脚本慢）。
          // DOM 就绪即可执行探针，用 domcontentloaded 避免无谓超时。
          try {
            await page.goto(args.url || "", { waitUntil: 'domcontentloaded', timeout: 20000 });
          } catch (e) {
            // 导航已提交但 load/domcontentloaded 超时属常见，继续用当前页面。
          }
        }
        // 等待页面主体就绪：列表页等商品链接，详情页(PDP)等 data-state widget。
        // 原实现只等商品链接，PDP 上没有商品列表 → 必然白等 10s。
        try {
          if (typeof page.waitForFunction === "function") {
            // SDK 签名：waitForFunction(fn, argument?, options)——options 是第三个参数，
            // 第二个必须显式传 undefined，否则抛错导致整个等待被跳过。
            await page.waitForFunction(
              () => document.querySelectorAll('a[href*="/product/"]').length > 0 ||
                    document.querySelectorAll('[data-state]').length > 0,
              undefined,
              { timeout: 8000 }
            );
          }
        } catch (e) {
          // 等待超时不阻断，保留页面现状返回。
        }
        return { ok: true, url: args.url || "" };
      }
      case "evaluate":
        // 逐规格卖家探针与批量补采共用异步等待，不受单次 evaluate 的 15 秒上限影响。
        if (args.script?.startsWith("// APT_SELLER_ASYNC")) {
          return await runCursor(await ensurePage("ozon"), null, args.script);
        }
        return await evalProbeOrScript("ozon", "__raw__", args.script || "");
      case "collect_once": {
        // stage1_collect.js 探针返回裸数组；包装成 Electron 契约的 {items, count}。
        const result = await evalProbeOrScript(
          "ozon",
          "stage1_collect",
          args.script || "window.__APT_COLLECT_ONCE__ && window.__APT_COLLECT_ONCE__()"
        );
        var items = Array.isArray(result) ? result : (result && Array.isArray(result.items) ? result.items : []);
        var wrapped = { items: items, count: items.length };
        // 透传探针对象上的 ok/error 字段（mock 与部分探针返回 {ok,...}），保持契约兼容。
        if (result && typeof result === "object" && !Array.isArray(result)) {
          if (result.ok !== undefined) wrapped.ok = result.ok;
          if (result.error !== undefined) wrapped.error = result.error;
        }
        return wrapped;
      }
      case "scroll_once":
        return await evalProbeOrScript(
          "ozon",
          "stage1_scroll",
          args.script || "window.scrollBy(0, window.innerHeight)"
        );
      case "scroll_wheel": {
        const page = await ensurePage("ozon");
        const fallback = () =>
          evalProbeOrScript(
            "ozon",
            "stage1_scroll",
            args.script || "window.scrollBy(0, window.innerHeight)"
          );
        if (typeof page.cdp !== "function") return await fallback();
        const total = Math.max(0, Number(args.deltaY) || 600);
        const x = Number(args.x) || 400;
        const y = Number(args.y) || 400;
        const before = await readScrollState();
        const startTop = Number(before.top || 0);
        // 模拟真人滚轮：按 60px 一格分批派发原生 mouseWheel，逐格检查实际位置。
        // 避免浏览器惯性滚动与触底增高叠加导致步长失控（实测 800px 请求曾滚出 2621px）。
        const step = 60;
        const count = Math.max(1, Math.ceil(total / step));
        for (let i = 0; i < count; i++) {
          if (i > 0) {
            let cur = null;
            try { cur = await readScrollState(); } catch {}
            if (cur) {
              const curTop = Number(cur.top || 0);
              // 已达目标距离（含惯性贡献）或已触底即停；首格始终发出以轻量探测懒加载。
              if (curTop - startTop >= total) break;
              if (Number(cur.maxScroll || 0) > 0 && curTop >= Number(cur.maxScroll) - 10) break;
            }
          }
          try {
            await page.cdp("Input.dispatchMouseEvent", {
              type: "mouseWheel",
              x,
              y,
              deltaX: 0,
              deltaY: step,
              modifiers: 0,
            });
          } catch {
            return await fallback();
          }
          // 每格之间留 120ms 给 Chromium 滚轮惯性/平滑滚动衰减：
          // 旧版 30ms 时惯性跨格叠加，请求 800px 实际滚出 2617px（实测），
          // 一次跳过 2~3 屏，中间卡片的毛子面板来不及进视口懒加载。
          await new Promise((r) => setTimeout(r, 120));
        }
        await new Promise((r) => setTimeout(r, 350));
        const after = await readScrollState();
        const actualTop = Number(after.top || 0);
        const distance = Math.max(0, actualTop - startTop);
        return {
          scrolled: distance > 10,
          bottom: actualTop >= Number(after.maxScroll || 0) - 10,
          distance,
          beforeTiles: Number(before.tiles || 0),
          afterTiles: Number(after.tiles || 0),
          tag: "mouseWheel",
          startTop,
          targetTop: actualTop,
          actualTop,
          pluginH: 0,
          scrollStep: total,
        };
      }
      case "collect_api": {
        // 游标驱动发现层：在同源页面上下文请求 Ozon 列表 JSON，不滚动、不渲染列表 DOM。
        const path = String(args.path || "");
        const page = await ensurePage("ozon");
        // open 阶段导航超时被吞时，槽位可能仍停在 chrome://new-tab-page 或 about:blank，
        // 此时 window.fetch 会因跨源被拒并报 "Failed to fetch"；发游标请求前先校正同源导航。
        const curUrl = typeof page.url === "function" ? String((await page.url()) || "") : "";
        if (!curUrl.startsWith("https://www.ozon.ru") && typeof page.goto === "function") {
          const target = "https://www.ozon.ru" + (path.startsWith("/") ? path : "/" + path);
          await page.goto(target, { waitUntil: "domcontentloaded", timeout: 25000 });
        }
        const probe = typeof probes.ozon_list_api === "string" ? probes.ozon_list_api : "";
        return await runCursor(page, path, probe);
      }
      case "open_pdp": {
        // 打开商品详情页让毛子插件渲染 .mz-widget-product（MDP 面板数据来源）。
        const page = await ensurePage("ozon");
        if (typeof page.goto === "function") {
          try {
            await page.goto(args.url || "", { waitUntil: "domcontentloaded", timeout: 20000 });
          } catch (e) {
            if (isRendererHungError(e)) {
              state.pages.ozon = null;
              state.space = null;
            }
            throw e;
          }
        }
        try {
          if (typeof page.waitForFunction === "function") {
            // 容器先渲染、数据后异步填充：等「月销量」出现再返回，避免读到空壳面板。
            await page.waitForFunction(
              () => {
                const w = document.querySelector(".mz-widget-product");
                return !!(w && w.innerText && w.innerText.includes("月销量"));
              },
              undefined,
              { timeout: 5000 }
            );
          }
        } catch (e) {
          // 毛子插件首次注入常需 2~5s；未就绪不阻断，由后续 fetch_pdp_panel 判定。
        }
        return { ok: true, url: args.url || "" };
      }
      case "fetch_pdp_panel":
        return await evalProbeOrScript(
          "ozon",
          "maozi_pdp_panel",
          args.script || "window.__APT_MAOZI_PDP_PANEL__ && window.__APT_MAOZI_PDP_PANEL__()"
        );
      case "pdp_panel": {
        // `slot: "ozon"` 复用主 ozon Page（实测毛子扩展只在主 space 稳定注入）；
        // 数字 slot 走 pdp_N 独立 Page 池，供按需扩展。
        const slot = args.slot === "ozon"
          ? "ozon"
          : "pdp_" + Math.max(0, Math.min(7, Number(args.slot) || 0));
        const page = await ensurePage(slot);
        const url = args.url || "";
        if (typeof page.goto === "function") {
          try {
            await openPanelDocument(page, url);
          } catch (e) {
            if (isRendererHungError(e)) {
              if (state.pages[slot] === page) state.pages[slot] = null;
              state.space = null;
            }
            throw e;
          }
        }
        // 毛子扩展异步注入：在**同一 PDP 文档**内短轮询探针，直到解析出 SKU 数据。
        // 曾因 Rust 侧重试重新 goto 把文档重置为加载中，插件反复重新注入导致命中率骤降。
        const panel = await pollMaoziPdpPanel(page);
        return { ok: true, slot, url, panel };
      }
      case "pdp_panel_batch": {
        // 单 session + 单 space 内复用固定 pdp_0..pdp_2 槽位。
        // 串行化 ensurePage → goto → 轮询 → url()，规避共享 active target 的并发导航串扰；
        // 复用 tab 避免撞 EgoLite 8/8 page budget。
        const rawItems = Array.isArray(args.items) ? args.items.slice(0, 3) : [];
        const results = [];
        for (const [idx, entry] of rawItems.entries()) {
          results.push(await withPageOpLock(async () => {
          const slot = Math.max(0, Math.min(2, Number(entry.slot) || 0));
          const url = String(entry.url || "");
          const label = `pdp_${slot}`;
          let page = null;
          let gotoStarted = 0;
          let gotoElapsedMs = "-";
          try {
            page = await ensurePage(label);
            if (typeof page.goto === "function") {
              gotoStarted = Date.now();
              try {
                await openPanelDocument(page, url);
              } catch (e) {
                gotoElapsedMs = Date.now() - gotoStarted;
                if (isRendererHungError(e)) {
                  if (state.pages[label] === page) state.pages[label] = null;
                  state.space = null;
                }
                throw e;
              }
              gotoElapsedMs = Date.now() - gotoStarted;
            }
            const panel = await pollMaoziPdpPanel(page);
            // 在复用槽位前读取当前商品属性，不把其他变体的属性带入找源。
            let characteristics = [];
            let listingPrice = null;
            if (probes.sku_specs && panel.widgets_found > 0) {
              try {
                const detail = await page.evaluate(probes.sku_specs);
                if (detail?.ok && detail.sku && url.split("?")[0].match(/(\d+)\/?$/)?.[1] === String(detail.sku)) {
                  listingPrice = detail.listingPrice;
                }
                if (detail?.ok && Array.isArray(detail.characteristics) &&
                    (!detail.sku || url.split("?")[0].match(/(\d+)\/?$/)?.[1] === String(detail.sku))) {
                  characteristics = detail.characteristics;
                }
              } catch (_) { /* 缺少关键规格时由单件校验拒绝 */ }
            }
            await completeSellerQuote(page, panel, url);
            let postGotoUrl = "";
            if (typeof page.url === "function") {
              try {
                postGotoUrl = String((await page.url()) || "");
              } catch (_) {}
            }
            return {
              ok: true,
              slot,
              url,
              page_id: pageIdOf(page),
              target_id: String((page && page.targetId) || "-"),
              goto_seq: idx + 1,
              goto_elapsed_ms: gotoElapsedMs,
              url_mismatch: isUrlMismatch(url, postGotoUrl),
              post_goto_url: postGotoUrl,
              panel,
              listingPrice: listingPrice || panel.listingPrice,
              characteristics,
            };
          } catch (e) {
            return {
              ok: false,
              slot,
              url,
              page_id: pageIdOf(page),
              target_id: String((page && page.targetId) || "-"),
              goto_seq: idx + 1,
              goto_elapsed_ms: gotoStarted ? Date.now() - gotoStarted : "-",
              url_mismatch: "unknown",
              post_goto_url: "",
              panel: { widgets_found: 0, data: {} },
              error: String(e && e.message || e),
            };
          }
          }));
        }
        return { ok: true, results };
      }
      case "enrich_maozi_panel":
        return await evalProbeOrScript(
          "ozon",
          "maozi_panel_extract",
          args.script || "window.__APT_MAOZI_PANEL__ && window.__APT_MAOZI_PANEL__()"
        );
      case "get_cookies": {
        const page = await ensurePage("ozon");
        if (typeof page.cookies === "function") {
          return await page.cookies();
        }
        return await page.evaluate("document.cookie");
      }
      case "close_window":
        return await closePage("ozon");

      // -----------------------------------------------------------------------
      // 1688 货源采集
      // -----------------------------------------------------------------------
      case "source_open": {
        return { ok: true, lazy: true };
      }
      case "source_navigate": {
        const page = await ensurePage("source1688");
        if (typeof page.goto === "function") {
          await page.goto(args.url || "");
        }
        return { ok: true, url: args.url || "" };
      }
      case "source_evaluate":
        return await evalProbeOrScript("source1688", "__raw__", args.script || "");
      case "source_extract_detail":
        return await evalProbeOrScript(
          "source1688",
          "extract_detail",
          args.script || "window.__APT_1688_DETAIL__ && window.__APT_1688_DETAIL__()"
        );
      case "source_close":
        return await closePage("source1688");

      // -----------------------------------------------------------------------
      // 拼多多货源采集
      // -----------------------------------------------------------------------
      case "pdd_source_open": {
        return { ok: true, lazy: true };
      }
      case "pdd_source_navigate":
      case "pdd_source_navigate_force": {
        const page = await ensurePage("pdd");
        if (typeof page.goto === "function") {
          // 与 Electron 契约一致：goto 用 domcontentloaded，避免 Ozon/PDD 页面等 load 超时。
          try {
            await page.goto(args.url || "", { waitUntil: 'domcontentloaded', timeout: 20000 });
          } catch (e) {
            // 导航已提交但生命周期超时，继续用当前页面（下方返回 navigated:true）。
          }
        }
        // Rust 侧 pdd_source_collector 检查 `navigated === true`（对齐 Electron app 返回），
        // 此前 EgoLite 只返回 ok → Rust 判定导航失败 → 拼多多货源全变 [页面异常] 不入库。
        let finalUrl = "";
        try { finalUrl = await page.url(); } catch (e) {}
        return {
          ok: true,
          url: args.url || "",
          navigated: true,
          finalUrl: finalUrl,
          forced: cmd === "pdd_source_navigate_force"
        };
      }
      case "pdd_source_evaluate":
        return await evalProbeOrScript("pdd", "__raw__", args.script || "");
      case "pdd_source_extract_detail":
        return await evalProbeOrScript(
          "pdd",
          "pdd_extract_detail",
          args.script || "window.__APT_PDD_DETAIL__ && window.__APT_PDD_DETAIL__()"
        );
      case "pdd_source_image_search": {
        // 探针从 window.__JZC_PDD_IMAGE_DATA_URL__ 取图；先由 Node 下载并注入，
        // 再执行探针。两步在同一 pdd 页面上下文，window 共享。
        const page = await ensurePage("pdd");
        const dataUrl = await fetchImageDataUrl(args.imageUrl || "");
        if (dataUrl) {
          await page.evaluate("window.__JZC_PDD_IMAGE_DATA_URL__ = " + JSON.stringify(dataUrl) + ";");
        }
        return await evalProbeOrScript(
          "pdd",
          "pdd_image_search",
          args.script ||
            `window.__APT_PDD_IMAGE_SEARCH__ && window.__APT_PDD_IMAGE_SEARCH__(${JSON.stringify(args.imageUrl || "")})`
        );
      }
      case "pdd_check_login":
        return await evalProbeOrScript(
          "pdd",
          "pdd_check_login",
          args.script || "window.__APT_PDD_CHECK_LOGIN__ && window.__APT_PDD_CHECK_LOGIN__()"
        );
      case "pdd_source_close":
        return await closePage("pdd");
      case "pdd_source_reset":
        await closePage("pdd");
        await ensurePage("pdd");
        return { reset: true };

      // -----------------------------------------------------------------------
      // 人机交接
      // -----------------------------------------------------------------------
      case "hand_off": {
        const space = await ensureSpace();
        if (typeof space.handOff === "function") {
          await space.handOff({ reason: args.reason || "human_action_required" });
        }
        state.handedOff = true;
        return { handedOff: true, reason: args.reason || "" };
      }
      case "wait_for_control": {
        await recoverControl(args.timeoutSecs || 300);
        return { resumed: true };
      }

      // 任务结束：只关闭「本 driver/session 自己创建的 tab」，不 finish 整个 space。
      // 多个 driver 共享同一个固定 space（一个 space 多 tab），各自 session 独立；
      // 若在这里 space.finish({keep:[]}) 会误关其他并发 driver 的 tab。
      case "finish_space": {
        if (args.all === true) {
          // 任务级统一清理：关闭该 space 内所有 agent 创建的 tab。
          // 关键：采集主 driver 长任务中途若命令超时触发 restart（session id 换 gen 后缀），
          // bridge 实例随之切换，旧实例持有的 state.pages 引用丢失，逐个 close 关不到旧 tab
          // → 采集页残留，用户长时间挂着该 Ozon 重页最终 renderer 崩溃（error code 5）。
          // 这里走 SDK 层 space.tabs()，不依赖 bridge.state.pages，故不受 restart 影响；
          // 且只关 agent 创建的 tab（openedBy === 'unknown' 视为用户所有，受保护不关）。
          const space = state.space
            || (typeof sdk.taskSpace === "function"
              ? await sdk.taskSpace(spaceName, profileId ? { profileId } : {})
              : null);
          let closed = 0;
          if (space && typeof space.tabs === "function") {
            const tabs = await space.tabs();
            for (const t of tabs) {
              if (t && t.openedBy === "unknown") continue; // 用户 tab 保护
              try {
                const page = t.page || (t.label && typeof space.page === "function" ? space.page(t.label) : null);
                if (page && typeof page.close === "function") {
                  await page.close();
                  closed += 1;
                }
              } catch (e) {}
            }
          }
          // 兜底：本 bridge 实例持有的 tab 也一并关掉（可能与上面重复，close 幂等）。
          for (const slot of Object.keys(state.pages)) {
            await closePage(slot);
          }
          // 真正结束 space：让它由「运行中」退出（从 agent space 列表移除）。
          // 仅当 space 内已无用户所有（openedBy=unknown）的 tab 时 finish 才会整体关闭；
          // 若有用户 tab，SDK 保护它们、不会整体关闭（此时 space 保留是合理的）。
          let spaceFinished = false;
          if (space && typeof space.finish === "function") {
            try {
              await space.finish({ keep: [] });
              spaceFinished = true;
            } catch (e) {}
          }
          state.space = null;
          return { finished: true, closed, spaceFinished };
        }
        // 默认：只关闭本 bridge 实例自己持有的 tab（enrichment job 单独结束时调用，
        // 不影响同 space 内其他仍在运行的 driver 的 tab）。
        for (const slot of Object.keys(state.pages)) {
          await closePage(slot);
        }
        state.space = null;
        return { finished: true };
      }
      case "reset": {
        // 会话重启时调用：清空所有缓存的 pages 与 space 引用，
        // 强制下一次 ensurePage/ensureSpace 创建全新对象（配合新 session_id）。
        for (const slot of Object.keys(state.pages)) {
          await closePage(slot);
        }
        state.space = null;
        return { reset: true };
      }

      default:
        throw new Error(`未知采集语义命令: ${cmd}`);
    }
  }

  async function dispatch(cmd, args = {}) {
    try {
      return await executeCommand(cmd, args);
    } catch (err) {
      if (isDeadlineError(err) && cmd !== "wait_for_control") {
        // 会话重建 / EGO_DEADLINE 时自动 waitForControl() 恢复控制权并重试一次
        await recoverControl(args.timeoutSecs || 300);
        return await executeCommand(cmd, args);
      }
      throw err;
    }
  }

  return {
    dispatch,
    ensurePage,
    recoverControl,
    // 让宿主从外部补齐探针（session 中 bridge 可能早于探针注入而创建）。
    setProbes: (p) => { if (p && typeof p === "object") { for (var k in p) probes[k] = p[k]; } },
    getState: () => ({
      handedOff: state.handedOff,
      pages: {
        ozon: Boolean(state.pages.ozon),
        source1688: Boolean(state.pages.source1688),
        pdd: Boolean(state.pages.pdd),
      },
    }),
  };
}

// 仅在没有外部宿主（node --test 单测）时自初始化。
// 注入式宿主（Rust build_script）会在下方用带 probes 的配置显式创建/补齐。
if (typeof globalThis !== "undefined" && !globalThis.__APT_BRIDGE__ && !globalThis.__APT_SKIP_AUTO_INIT__) {
  globalThis.__APT_BRIDGE__ = createAptBridge(globalThis);
}
