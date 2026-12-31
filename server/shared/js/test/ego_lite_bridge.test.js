import test from "node:test";
import assert from "node:assert/strict";
import { createAptBridge, SUPPORTED_COMMANDS } from "../ego_lite_bridge.mjs";

function createMockSdk(options = {}) {
  const calls = [];
  let pageSeq = 0;
  let deadlineOnce = false;

  const makePage = (id) => ({
    id,
    async goto(url) {
      calls.push({ op: "goto", id, url });
    },
    async evaluate(script) {
      if (deadlineOnce) {
        deadlineOnce = false;
        const err = new Error("EGO_DEADLINE: control expired");
        err.code = "EGO_DEADLINE";
        throw err;
      }
      calls.push({ op: "evaluate", id, script });
      if (script === "sku_specs") return options.detail;
      if (script === "pdp_sellers") return options.sellers;
      if (options.nextPanel && String(script).includes("__APT_MAOZI_PDP_PANEL__")) return options.nextPanel();
      if (options.pdpPanelHit && String(script).includes("__APT_MAOZI_PDP_PANEL__")) {
        return { widgets_found: 1, data: {} };
      }
      return { ok: true, id, scriptLen: String(script).length };
    },
    async cookies() {
      calls.push({ op: "cookies", id });
      return [{ name: "sid", value: "abc" }];
    },
    async url() {
      return "about:blank";
    },
    async close() {
      calls.push({ op: "close", id });
    },
  });

  const pages = [];
  const space = {
    async newPage() {
      pageSeq += 1;
      const pg = makePage(`p${pageSeq}`);
      pages.push(pg);
      return pg;
    },
    async tabs() {
      return pages.map((p) => ({ label: p.id, page: p, openedBy: "agent", url: "" }));
    },
    page(label) {
      return pages.find((p) => p.id === label) || null;
    },
    async handOff(opts) {
      calls.push({ op: "handOff", opts });
    },
    async waitForControl(opts) {
      calls.push({ op: "waitForControl", opts });
    },
    async finish(opts) {
      calls.push({ op: "space.finish", opts });
    },
  };

  return {
    sdk: {
      async taskSpace(name, opts) {
        calls.push({ op: "taskSpace", name, opts });
        return space;
      },
    },
    calls,
    triggerDeadlineOnce() {
      deadlineOnce = true;
    },
  };
}

test("SUPPORTED_COMMANDS 覆盖 31 条采集语义命令且不含通用 UI 原语", () => {
  assert.equal(SUPPORTED_COMMANDS.length, 31);
  for (const forbidden of ["click", "type", "screenshot", "add_cookie", "execute_cdp"]) {
    assert.ok(!SUPPORTED_COMMANDS.includes(forbidden), `不应包含通用原语 ${forbidden}`);
  }
});

test("Ozon / 1688 / 拼多多三槽位独立创建与命令分发", async () => {
  const { sdk, calls } = createMockSdk();
  const bridge = createAptBridge(sdk, { profileId: "prof-1" });

  // Ozon
  await bridge.dispatch("open", { url: "https://www.ozon.ru" });
  const evalRes = await bridge.dispatch("evaluate", { script: "1+1" });
  assert.equal(evalRes.id, "p1");
  const cookies = await bridge.dispatch("get_cookies");
  assert.equal(cookies[0].name, "sid");

  // 1688（懒打开：source_open 不预占 tab，首次导航时再创建）
  const sOpenRes = await bridge.dispatch("source_open");
  assert.equal(sOpenRes.lazy, true);
  assert.equal(bridge.getState().pages.source1688, false);
  await bridge.dispatch("source_navigate", { url: "https://detail.1688.com/offer/1.html" });
  assert.equal(bridge.getState().pages.source1688, true);
  const s1688 = await bridge.dispatch("source_extract_detail");
  assert.equal(s1688.id, "p2");

  // 拼多多（懒打开：pdd_source_open 不预占 tab，首次导航时再创建）
  const pddOpenRes = await bridge.dispatch("pdd_source_open");
  assert.equal(pddOpenRes.lazy, true);
  assert.equal(bridge.getState().pages.pdd, false);
  await bridge.dispatch("pdd_source_navigate_force", { url: "https://mobile.yangkeduo.com" });
  assert.equal(bridge.getState().pages.pdd, true);
  const pdd = await bridge.dispatch("pdd_source_image_search", { imageUrl: "https://img/a.jpg" });
  assert.equal(pdd.id, "p3");

  assert.deepEqual(bridge.getState().pages, {
    ozon: true,
    source1688: true,
    pdd: true,
  });

  // 重置与关闭
  await bridge.dispatch("pdd_source_reset");
  await bridge.dispatch("source_close");
  await bridge.dispatch("close_window");

  assert.deepEqual(bridge.getState().pages, {
    ozon: false,
    source1688: false,
    pdd: true,
  });
  assert.ok(calls.some((c) => c.op === "taskSpace" && c.opts.profileId === "prof-1"));
});

test("hand_off 与 wait_for_control 调用真实 API 且 EGO_DEADLINE 自动恢复", async () => {
  const { sdk, calls, triggerDeadlineOnce } = createMockSdk();
  const bridge = createAptBridge(sdk);

  await bridge.dispatch("hand_off", { reason: "captcha" });
  assert.equal(bridge.getState().handedOff, true);

  await bridge.dispatch("wait_for_control", { timeoutSecs: 60 });
  assert.equal(bridge.getState().handedOff, false);

  // 模拟 EGO_DEADLINE 后自动 waitForControl() 并重试
  triggerDeadlineOnce();
  const res = await bridge.dispatch("collect_once");
  assert.equal(res.ok, true);
  const waitCalls = calls.filter((c) => c.op === "waitForControl");
  assert.equal(waitCalls.length, 2);
});

test("collect_api / open_pdp / fetch_pdp_panel 游标与 PDP 面板命令分发", async () => {
  const { sdk, calls } = createMockSdk();
  const bridge = createAptBridge(sdk, {
    probes: {
      ozon_list_api: "window.__APT_OZON_LIST_API__()",
      maozi_pdp_panel: "window.__APT_MAOZI_PDP_PANEL__()",
    },
  });

  const api = await bridge.dispatch("collect_api", { path: "/highlight/x/?sorting=score" });
  assert.equal(api.ok, true);
  const apiEval = calls.filter((c) => c.op === "evaluate").at(-1);
  assert.ok(apiEval.script.includes('window.__APT_API_PATH__ = "/highlight/x/?sorting=score"'));
  assert.ok(apiEval.script.includes("window.__APT_OZON_LIST_API__()"));

  const pdp = await bridge.dispatch("open_pdp", { url: "https://www.ozon.ru/product/x-123/" });
  assert.deepEqual(pdp, { ok: true, url: "https://www.ozon.ru/product/x-123/" });
  assert.equal(calls.filter((c) => c.op === "goto").at(-1).url, "https://www.ozon.ru/product/x-123/");

  const panel = await bridge.dispatch("fetch_pdp_panel");
  assert.equal(panel.ok, true);
  assert.ok(calls.filter((c) => c.op === "evaluate").at(-1).script.includes("window.__APT_MAOZI_PDP_PANEL__()"));
});

test("collect_api 在槽位仍停留空白页时先补同源导航，避免跨源 Failed to fetch", async () => {
  const { sdk, calls } = createMockSdk();
  const bridge = createAptBridge(sdk, {
    probes: { ozon_list_api: "window.__APT_OZON_LIST_API__()" },
  });
  await bridge.dispatch("collect_api", { path: "/category/umnye-chasy-15516/" });
  const goto = calls.filter((c) => c.op === "goto").at(-1);
  assert.equal(goto.url, "https://www.ozon.ru/category/umnye-chasy-15516/");
  const evalScript = calls.filter((c) => c.op === "evaluate").at(-1).script;
  assert.ok(evalScript.includes('window.__APT_API_PATH__ = "/category/umnye-chasy-15516/"'));
  assert.ok(evalScript.includes("window.__APT_OZON_LIST_API__()"));
});

test("pdp_panel 并发多 Page 池按 slot 独立导航与提取", async () => {
  const { sdk, calls } = createMockSdk({ pdpPanelHit: true });
  const bridge = createAptBridge(sdk, {
    probes: { maozi_pdp_panel: "window.__APT_MAOZI_PDP_PANEL__()" },
  });

  const results = await Promise.all([
    bridge.dispatch("pdp_panel", { slot: 0, url: "https://www.ozon.ru/product/a-1/" }),
    bridge.dispatch("pdp_panel", { slot: 1, url: "https://www.ozon.ru/product/b-2/" }),
    bridge.dispatch("pdp_panel", { slot: 2, url: "https://www.ozon.ru/product/c-3/" }),
  ]);

  assert.deepEqual(results.map((r) => r.slot), ["pdp_0", "pdp_1", "pdp_2"]);
  assert.deepEqual(results.map((r) => r.url), [
    "https://www.ozon.ru/product/a-1/",
    "https://www.ozon.ru/product/b-2/",
    "https://www.ozon.ru/product/c-3/",
  ]);
  // 三个并发任务各自绑定独立 Page，evaluate 分布在 3 个不同 id 上。
  const panelEvals = calls.filter((c) => c.op === "evaluate" && c.script.includes("__APT_MAOZI_PDP_PANEL__"));
  assert.equal(panelEvals.length, 3);
  assert.equal(new Set(panelEvals.map((c) => c.id)).size, 3);
  assert.equal(calls.filter((c) => c.op === "taskSpace").length, 1);
});

test("pdp_panel_batch 单 space 复用 3 个 tab 并行导航与提取", async () => {
  const { sdk, calls } = createMockSdk({ pdpPanelHit: true });
  const bridge = createAptBridge(sdk, {
    probes: { maozi_pdp_panel: "window.__APT_MAOZI_PDP_PANEL__()" },
  });

  const batch = await bridge.dispatch("pdp_panel_batch", {
    items: [
      { slot: 0, url: "https://www.ozon.ru/product/a-1/" },
      { slot: 1, url: "https://www.ozon.ru/product/b-2/" },
      { slot: 2, url: "https://www.ozon.ru/product/c-3/" },
    ],
  });
  assert.equal(batch.ok, true);
  assert.deepEqual(batch.results.map((r) => r.slot), [0, 1, 2]);
  assert.equal(batch.results.every((r) => r.panel.widgets_found === 1), true);
  assert.equal(
    batch.results.every((r) => r.panel.diagnostic && r.panel.diagnostic.attempts >= 1),
    true,
    "轮询诊断应透传到 pdp_panel_batch 结果"
  );
  const panelEvals = calls.filter((c) => c.op === "evaluate" && c.script.includes("__APT_MAOZI_PDP_PANEL__"));
  assert.equal(panelEvals.length, 3);
  assert.equal(new Set(panelEvals.map((c) => c.id)).size, 3);
  assert.equal(calls.filter((c) => c.op === "taskSpace").length, 1);

  // 第二批复用同一 slot 池：不新建 Page，仅对原 slot 0 的 tab 重新 goto
  const firstSlots = new Set(panelEvals.map((c) => c.id));
  await bridge.dispatch("pdp_panel_batch", {
    items: [{ slot: 0, url: "https://www.ozon.ru/product/d-4/" }],
  });
  const lastGoto = calls.filter((c) => c.op === "goto").at(-1);
  assert.ok(firstSlots.has(lastGoto.id), "复用已存在的 pdp_0 tab");
  assert.equal(lastGoto.url, "https://www.ozon.ru/product/d-4/");
  assert.equal(calls.filter((c) => c.op === "taskSpace").length, 1);
});

test("未知命令抛出明确错误", async () => {
  const { sdk } = createMockSdk();
  const bridge = createAptBridge(sdk);
  await assert.rejects(
    () => bridge.dispatch("unknown_cmd"),
    /未知采集语义命令: unknown_cmd/
  );
});

test("finish_space 只关闭本 driver 的 tab，不 finish 整个共享 space", async () => {
  const { sdk, calls } = createMockSdk();
  const bridge = createAptBridge(sdk);
  // 打开两个 tab（含拼多多按需建页）
  await bridge.dispatch("open", { url: "https://www.ozon.ru/product/x-1/" });
  await bridge.dispatch("pdd_source_open", {});
  await bridge.dispatch("pdd_source_navigate", { url: "https://mobile.yangkeduo.com" });
  const beforeClose = calls.filter((c) => c.op === "close").length;
  assert.equal(beforeClose, 0, "finish 前不应关闭 tab");
  const res = await bridge.dispatch("finish_space", {});
  assert.equal(res.finished, true);
  // 应逐个关闭本 driver 的 tab（ozon/pdd），但不能调用 space.finish
  const closed = calls.filter((c) => c.op === "close");
  assert.ok(closed.length >= 1, "应关闭本 driver 创建的 tab");
  assert.ok(!calls.some((c) => c.op === "space.finish"), "不能 finish 整个 space（会误关并发 driver 的 tab）");
});


test("pdd_source_navigate_force 返回 navigated:true（对齐 Electron 契约，否则拼多多货源被判页面异常）", async () => {
  const { sdk } = createMockSdk();
  const bridge = createAptBridge(sdk);
  await bridge.dispatch("pdd_source_open", {});
  const r = await bridge.dispatch("pdd_source_navigate_force", { url: "https://mobile.yangkeduo.com" });
  assert.equal(r.navigated, true, "必须返回 navigated:true，Rust 侧据此判定导航成功");
  assert.equal(r.ok, true);
});


test("ensurePage 在 page budget 满时等待后重试一次", async () => {
  let newPageCalls = 0;
  const mkPage = () => ({ async goto(){}, async evaluate(){ return {}; }, async url(){ return ""; }, async close(){} });
  const sdk = {
    async taskSpace() {
      return {
        async newPage() {
          newPageCalls++;
          if (newPageCalls === 1) throw new Error("Page budget reached (8/8) in space");
          return mkPage();
        },
      };
    },
  };
  const bridge = createAptBridge(sdk);
  // open 会触发 ensurePage("ozon")，第一次失败后应重试成功（不抛错）
  const r = await bridge.dispatch("open", { url: "https://www.ozon.ru/" });
  assert.equal(r.ok, true);
  assert.equal(newPageCalls, 2, " budget 满时应重试一次 newPage");
});


test("finish_space{all:true} 关闭 space 内所有 agent tab（含 restart 后引用丢失的），保护用户 tab", async () => {
  const { sdk, calls } = createMockSdk();
  const bridge = createAptBridge(sdk);
  await bridge.dispatch("open", { url: "https://www.ozon.ru/product/x-1/" });
  // 模拟 restart 后旧 bridge 的 state.pages 丢失：新建一个 bridge 实例（同 space）
  const bridge2 = createAptBridge(sdk);
  // 用 all:true 清理：应通过 space.tabs() 关掉第一个 bridge 创建的 tab（已不在 bridge2.state.pages）
  const res = await bridge2.dispatch("finish_space", { all: true });
  assert.equal(res.finished, true);
  assert.ok(res.closed >= 1, "必须关闭 space 内 agent tab（包括非本 bridge 实例创建的）");
  assert.equal(res.spaceFinished, true, "任务级清理必须 finish 整个 space，让它从「运行中」退出");
  assert.ok(calls.some((c) => c.op === "space.finish"), "必须调用 SDK space.finish({keep:[]})");
  // 用户 tab（openedBy unknown）不关：构造一个 detached 自定义 sdk
  let userClosed = false;
  const userPage = { async close() { userClosed = true; } };
  const sdk2 = {
    async taskSpace() {
      return {
        async tabs() { return [{ label: "pU", page: userPage, openedBy: "unknown", url: "" }]; },
        async newPage() { return userPage; },
      };
    },
  };
  const bridge3 = createAptBridge(sdk2);
  await bridge3.dispatch("finish_space", { all: true });
  assert.equal(userClosed, false, "openedBy=unknown 的用户 tab 必须受保护不被关闭");
});

test("pdd_source_image_search 先下载图片并注入 window.__JZC_PDD_IMAGE_DATA_URL__", async () => {
  const pngBytes = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  const evalScripts = [];
  const page = {
    id: "pPdd",
    async goto() {},
    async evaluate(script) {
      evalScripts.push(String(script));
      return { ok: true };
    },
    async url() { return "https://pifa.pinduoduo.com/search"; },
    async close() {},
  };
  const sdkImg = {
    async taskSpace() {
      return { async newPage() { return page; }, async tabs() { return []; } };
    },
    async fetch() {
      return {
        ok: true,
        headers: { get: (k) => (k === "content-type" ? "image/png" : null) },
        async arrayBuffer() { return pngBytes; },
      };
    },
  };
  const bridge = createAptBridge(sdkImg, {
    probes: { pdd_image_search: "IMAGE_SEARCH_PROBE" },
  });

  await bridge.dispatch("pdd_source_image_search", { imageUrl: "https://cdn/x.png" });

  const injectScript = evalScripts.find((s) => s.includes("__JZC_PDD_IMAGE_DATA_URL__"));
  assert.ok(injectScript, "必须有一条 evaluate 注入 __JZC_PDD_IMAGE_DATA_URL__");
  const expected = "data:image/png;base64," + pngBytes.toString("base64");
  assert.ok(injectScript.includes(JSON.stringify(expected)), "注入的 dataURL 应为 Node 下载的图片 base64");
  assert.ok(evalScripts.includes("IMAGE_SEARCH_PROBE"), "注入后仍须执行图搜探针");
  assert.ok(evalScripts.indexOf(injectScript) < evalScripts.indexOf("IMAGE_SEARCH_PROBE"), "注入必须先于探针执行");
});

test("ensurePage 优先复用 TaskSpace 初始空白页，不再额外 newPage", async () => {
  const gotoCalls = [];
  let newPageCalls = 0;
  let currentUrl = "chrome://newtab/";
  const initPage = {
    id: "init-tab",
    async goto(url) {
      currentUrl = url;
      gotoCalls.push(url);
    },
    async evaluate() { return {}; },
    async url() { return currentUrl; },
    async close() {},
  };
  const sdk = {
    async taskSpace() {
      return {
        async tabs() {
          return [{ label: "init", page: initPage, openedBy: "agent", url: currentUrl }];
        },
        async newPage() {
          newPageCalls += 1;
          return { id: `new-${newPageCalls}`, async goto() {}, async url() { return "about:blank"; } };
        },
      };
    },
  };

  const bridge = createAptBridge(sdk);
  await bridge.dispatch("open", { url: "https://www.ozon.ru/category/1" });
  assert.equal(newPageCalls, 0, "存在可用初始空白页时不应调用 newPage()");
  assert.deepEqual(gotoCalls, ["https://www.ozon.ru/category/1"]);
});

test("ensurePage 兼容 about:blank/空 URL 复用，绝不复用用户 tab、非空白页或已占用槽位", async () => {
  let newPageCalls = 0;
  const created = [];
  const makeNamedPage = (id, initialUrl = "about:blank") => {
    let url = initialUrl;
    return {
      id,
      async goto(nextUrl) { url = nextUrl; },
      async evaluate() { return { id }; },
      async url() { return url; },
      async close() {},
    };
  };
  const userBlank = makeNamedPage("user-blank", "about:blank");
  const busyOzon = makeNamedPage("busy-ozon", "https://www.ozon.ru/category/1");
  const agentBlank = makeNamedPage("agent-blank", "");
  // agentBlank 在 tabs 中故意省略 url 字段，验证回退到 page.url() 检测空 URL 复用，
  // 且被 ozon 占用后不得被 source1688 抢占（哪怕它还是空 URL）
  const tabsList = [
    { label: "u1", page: userBlank, openedBy: "unknown", url: "about:blank" },
    { label: "b1", page: busyOzon, openedBy: "agent", url: "https://www.ozon.ru/category/1" },
    { label: "a1", page: agentBlank, openedBy: "agent" },
  ];
  const sdk = {
    async taskSpace() {
      return {
        async tabs() { return tabsList; },
        async newPage() {
          newPageCalls += 1;
          const p = makeNamedPage(`new-${newPageCalls}`);
          created.push(p);
          return p;
        },
      };
    },
  };

  const bridge = createAptBridge(sdk);
  // 1) ozon 复用 agentBlank（跳过 userBlank 和 busyOzon），不触发 newPage
  const ozonEval = await bridge.dispatch("evaluate", { script: "1" });
  assert.equal(ozonEval.id, "agent-blank");
  assert.equal(newPageCalls, 0);

  // 2) source1688 时，agentBlank 仍为空白 URL 但已被 ozon 占用，绝不可抢占，必须 newPage
  const sEval = await bridge.dispatch("source_evaluate", { script: "2" });
  assert.equal(newPageCalls, 1);
  assert.equal(sEval.id, "new-1");
});

test("货源页懒打开与未建页直接关闭安全不报错", async () => {
  let taskSpaceCalls = 0;
  let newPageCalls = 0;
  const navCalls = [];
  const sdk = {
    async taskSpace() {
      taskSpaceCalls += 1;
      return {
        async tabs() { return []; },
        async newPage() {
          newPageCalls += 1;
          return {
            async goto(url) { navCalls.push(url); },
            async evaluate() { return {}; },
            async url() { return "https://www.1688.com/"; },
            async close() {},
          };
        },
      };
    },
  };

  const bridge = createAptBridge(sdk);
  assert.deepEqual(await bridge.dispatch("source_open"), { ok: true, lazy: true });
  assert.deepEqual(await bridge.dispatch("pdd_source_open"), { ok: true, lazy: true });
  assert.equal(taskSpaceCalls, 0, "仅 open 不应提前初始化 taskSpace");
  assert.equal(newPageCalls, 0, "仅 open 不应提前创建 tab");
  assert.deepEqual(bridge.getState().pages, { ozon: false, source1688: false, pdd: false });

  // 未实际建页时直接关闭应安全返回
  await bridge.dispatch("source_close");
  await bridge.dispatch("pdd_source_close");
  await bridge.dispatch("finish_space", {});

  // 真正触发导航时才懒建页
  await bridge.dispatch("source_navigate", { url: "https://www.1688.com/" });
  assert.equal(taskSpaceCalls, 1);
  assert.equal(newPageCalls, 1);
  assert.deepEqual(navCalls, ["https://www.1688.com/"]);
  assert.equal(bridge.getState().pages.source1688, true);
});

test("剥离 export 后的 bridge 脚本支持在同一上下文重复注入而不报错", async () => {
  const fs = await import("node:fs");
  const vm = await import("node:vm");
  const path = await import("node:path");
  const src = fs.readFileSync(
    path.resolve(import.meta.dirname, "../ego_lite_bridge.mjs"),
    "utf8",
  );
  const transformed = src
    .replaceAll("export const ", "var ")
    .replaceAll("export function ", "function ");
  const sandbox = {
    globalThis: {},
    __APT_SKIP_AUTO_INIT__: true,
    Object,
    Set,
    String,
    Array,
    Boolean,
    Error,
    RegExp,
    Buffer,
    JSON,
    setTimeout,
  };
  sandbox.globalThis = sandbox;
  const ctx = vm.createContext(sandbox);
  vm.runInContext(transformed, ctx);
  vm.runInContext(transformed, ctx);
  assert.equal(typeof sandbox.createAptBridge, "function");
  assert.equal(typeof sandbox.isBlankPageUrl, "function");
});

test("page.evaluate 触发 renderer is probably hung 时自动关闭失效页并清槽位", async () => {
  const closed = [];
  const created = [];
  const hungPage = {
    id: "hung-p11",
    async goto() {},
    async evaluate() {
      throw new Error(
        "page.evaluate on Page p11 timed out after 15000ms and the Page is still unresponsive, even after Page.stopLoading, so its renderer is probably hung.",
      );
    },
    async url() { return "https://www.ozon.ru/highlight/test"; },
    async close() { closed.push("hung-p11"); },
  };
  const freshPage = {
    id: "fresh-p12",
    async goto() {},
    async evaluate() { return { scrolled: true }; },
    async url() { return "https://www.ozon.ru/highlight/test"; },
    async close() { closed.push("fresh-p12"); },
  };
  let nextIdx = 0;
  const pages = [hungPage, freshPage];
  const sdk = {
    async taskSpace() {
      return {
        async tabs() { return []; },
        async newPage() {
          const p = pages[nextIdx++];
          created.push(p.id);
          return p;
        },
      };
    },
  };

  const bridge = createAptBridge(sdk, {
    probes: { stage1_scroll: "SCROLL_PROBE" },
  });
  await assert.rejects(
    () => bridge.dispatch("scroll_once"),
    /renderer is probably hung/,
  );
  assert.deepEqual(closed, ["hung-p11"], "假死页面应被自动关闭");
  assert.equal(bridge.getState().pages.ozon, false, "假死槽位应立即清空");

  const recovered = await bridge.dispatch("scroll_once");
  assert.deepEqual(recovered, { scrolled: true }, "下一次调用应自动新建/恢复页面");
  assert.deepEqual(created, ["hung-p11", "fresh-p12"]);
});

test("reset 后不复用无 evaluate 的 agent tab，避免重启后连续 页面槽位不支持 evaluate", async () => {
  let newPageCalls = 0;
  const invalidTab = {
    id: "stale-tab",
    async goto() {},
    async url() { return "about:blank"; },
    async close() {},
    // 故意不提供 evaluate()：模拟重启后 SDK 返回的 tab 描述对象
  };
  const validPage = {
    id: "fresh-page",
    async goto() {},
    async evaluate() { return { ok: true, id: "fresh-page" }; },
    async url() { return "https://www.ozon.ru/product/1"; },
    async close() {},
  };
  const sdk = {
    async taskSpace() {
      return {
        async tabs() {
          return [{ label: "stale", page: invalidTab, openedBy: "agent", url: "about:blank" }];
        },
        async newPage() {
          newPageCalls += 1;
          return validPage;
        },
      };
    },
  };
  const bridge = createAptBridge(sdk);
  await bridge.dispatch("reset");
  const result = await bridge.dispatch("evaluate", { script: "1+1" });
  assert.equal(result.id, "fresh-page", "必须新建可用页面，不得复用无 evaluate 的 tab");
  assert.equal(newPageCalls, 1);
});

test("scroll_wheel 通过 page.cdp 派发原生 mouseWheel 并返回同构滚动结果", async () => {
  const cdpCalls = [];
  let top = 0;
  const page = {
    async evaluate(script) {
      if (String(script).includes("maxScroll")) {
        return JSON.stringify({ top, maxScroll: 2000, tiles: 8 });
      }
      return { scrolled: true, distance: 0 };
    },
    async cdp(method, params) {
      cdpCalls.push({ method, params });
      top += params.deltaY;
    },
    async url() { return "https://www.ozon.ru/"; },
  };
  const sdk = {
    async taskSpace() {
      return { async newPage() { return page; } };
    },
  };
  const result = await createAptBridge(sdk).dispatch("scroll_wheel", { deltaY: 600 });
  assert.equal(cdpCalls.length, 10, "600px 按 60px 一格应派发 10 次原生滚轮");
  assert.ok(cdpCalls.every((c) => c.method === "Input.dispatchMouseEvent" && c.params.type === "mouseWheel"));
  assert.equal(result.scrolled, true);
  assert.equal(result.distance, 600);
  assert.equal(result.bottom, false);
  assert.equal(result.tag, "mouseWheel");
});

test("scroll_wheel 触底或惯性已达标时提前停止派发，避免步长失控", async () => {
  const cdpCalls = [];
  let top = 0;
  const page = {
    async evaluate(script) {
      if (String(script).includes("maxScroll")) {
        return JSON.stringify({ top, maxScroll: 60, tiles: 8 });
      }
      return { scrolled: true, distance: 0 };
    },
    async cdp(method, params) {
      cdpCalls.push({ method, params });
      top += params.deltaY;
    },
    async url() { return "https://www.ozon.ru/"; },
  };
  const sdk = {
    async taskSpace() {
      return { async newPage() { return page; } };
    },
  };
  const result = await createAptBridge(sdk).dispatch("scroll_wheel", { deltaY: 800 });
  assert.equal(cdpCalls.length, 1, "首格后已触底，只应派发 1 格而非 14 格");
  assert.equal(result.bottom, true);
  assert.equal(result.distance, 60);
});

test("pdp_panel_batch 输出导航诊断字段并识别 url_mismatch", async () => {
  const pages = new Map();
  let seq = 0;
  const sdk = {
    async taskSpace() {
      return {
        async tabs() { return []; },
        async newPage() {
          seq += 1;
          let current = "";
          const page = {
            id: `diag-p${seq}`,
            targetId: `target-${seq}`,
            async goto(url) { current = url; },
            async evaluate() { return { widgets_found: 1, data: {} }; },
            async url() { return current; },
            async close() {},
          };
          pages.set(page.id, page);
          return page;
        },
      };
    },
  };
  const urls = [
    "https://www.ozon.ru/product/a-1/?lang=ru",
    "https://www.ozon.ru/product/b-2/",
    "https://www.ozon.ru/product/c-3/",
  ];
  const items = () => urls.map((url, slot) => ({ slot, url }));
  const bridge = createAptBridge(sdk);

  const normal = await bridge.dispatch("pdp_panel_batch", { items: items() });
  assert.deepEqual(normal.results.map((r) => r.goto_seq), [1, 2, 3]);
  assert.equal(normal.results.every((r) => r.url_mismatch === "false"), true);
  assert.equal(new Set(normal.results.map((r) => r.target_id)).size, 3);
  assert.equal(normal.results.every((r) => typeof r.goto_elapsed_ms === "number"), true);

  // 模拟底层串页：三个槽位最终都停在第一个 URL，应标出另外两条不一致
  for (const page of pages.values()) {
    page.url = async () => urls[0];
  }
  const crossed = await bridge.dispatch("pdp_panel_batch", { items: items() });
  assert.deepEqual(crossed.results.map((r) => r.url_mismatch), ["false", "true", "true"]);
});

test("pdp_panel_batch 按 targetId 去重，避免多槽位认领同一底层 tab", async () => {
  const sharedTarget = "SHARED-TARGET";
  const makeProxy = (id, targetId) => ({
    id,
    targetId,
    async goto() {},
    async evaluate() { return { widgets_found: 1, data: {} }; },
    async url() { return "about:blank"; },
    async close() {},
  });
  // 模拟 SDK 对同一个底层 target 返回不同 Page 代理对象（仅按引用去重会漏判）。
  const blankTabs = [
    { label: "blank-a", openedBy: "agent", url: "about:blank", page: makeProxy("proxy-a", sharedTarget) },
    { label: "blank-b", openedBy: "agent", url: "about:blank", page: makeProxy("proxy-b", sharedTarget) },
  ];
  let seq = 0;
  const sdk = {
    async taskSpace() {
      return {
        async tabs() { return blankTabs; },
        async newPage() {
          seq += 1;
          return makeProxy(`new-${seq}`, `fresh-target-${seq}`);
        },
      };
    },
  };
  const items = [0, 1, 2].map((slot) => ({ slot, url: `https://www.ozon.ru/product/x-${slot}/` }));
  const batch = await createAptBridge(sdk).dispatch("pdp_panel_batch", { items });
  assert.equal(batch.ok, true);
  assert.equal(new Set(batch.results.map((r) => r.target_id)).size, 3, "三槽位应绑定 3 个不同 targetId");
  assert.equal(batch.results[0].target_id, sharedTarget);
  assert.equal(seq, 2, "重复的空白 tab 应被跳过并新建两个独立 tab");
});

test("pdp_panel_batch 串行锁避免共享 active target 并发导航串扰", async () => {
  let activeUrl = "";
  let inFlight = 0;
  let maxInFlight = 0;
  let seq = 0;
  const sdk = {
    async taskSpace() {
      return {
        async tabs() { return []; },
        async newPage() {
          seq += 1;
          return {
            id: `shared-p${seq}`,
            targetId: `target-${seq}`,
            async goto(url) {
              inFlight += 1;
              maxInFlight = Math.max(maxInFlight, inFlight);
              await new Promise((r) => setTimeout(r, 10));
              activeUrl = url;
              inFlight -= 1;
            },
            async evaluate() {
              inFlight += 1;
              maxInFlight = Math.max(maxInFlight, inFlight);
              await new Promise((r) => setTimeout(r, 5));
              inFlight -= 1;
              return { widgets_found: 1, data: {} };
            },
            async url() { return activeUrl; },
            async close() {},
          };
        },
      };
    },
  };
  const urls = [
    "https://www.ozon.ru/product/a-1/",
    "https://www.ozon.ru/product/b-2/",
    "https://www.ozon.ru/product/c-3/",
  ];
  const batch = await createAptBridge(sdk).dispatch("pdp_panel_batch", {
    items: urls.map((url, slot) => ({ slot, url })),
  });
  assert.equal(batch.ok, true);
  assert.equal(maxInFlight, 1, "所有 Page 操作应串行，不应出现并发交叠");
  assert.deepEqual(batch.results.map((r) => r.url_mismatch), ["false", "false", "false"]);
});

test("跟卖只使用当前商品详情属性，不串用其他槽位颜色", async () => {
  const characteristics = [{ name: "Цвет", value: "Светло-зеленый" }];
  const { sdk } = createMockSdk({ pdpPanelHit: true, detail: { ok: true, sku: "3089767016", characteristics } });
  const bridge = createAptBridge(sdk, { probes: { sku_specs: "sku_specs" } });
  const batch = await bridge.dispatch("pdp_panel_batch", { items: [
    { slot: 0, url: "https://www.ozon.ru/product/g7-3089767016/" },
    { slot: 1, url: "https://www.ozon.ru/product/g7-3089767017/" },
  ] });
  assert.deepEqual(batch.results.map(r => r.characteristics), [characteristics, []]);
});

test("列表长请求立即交还 evaluate，分段等结果并清理临时键", async () => {
  const {sdk} = createMockSdk();
  const space = await sdk.taskSpace();
  const page = await space.newPage();
  const browserWindow = {};
  const {runInNewContext} = await import("node:vm");
  page.url = async () => "https://www.ozon.ru/search/";
  page.evaluate = async (fn, k) => {
    const r = runInNewContext(typeof fn === "function" ? "(" + fn + ")(k)" : fn, {window:browserWindow,k});
    assert.equal(typeof r?.then, "undefined");
    return r;
  };
  let waited = false;
  page.waitForFunction = async (fn,k,opts) => {
    waited = true;
    assert.ok(opts.timeout > 35000);
    assert.equal(await page.evaluate(fn,k),true);
  };
  const bridge = createAptBridge(sdk,{probes:{ozon_list_api:'Promise.resolve({ok:true,items:[window.__APT_API_PATH__]})'}});
  const r = await bridge.dispatch("collect_api",{path:"/search/?page=2"});
  assert.ok(waited);
  assert.equal(r.items[0],"/search/?page=2");
  assert.equal(Object.keys(browserWindow).some(k=>k.startsWith("__aptCursor_")),false);
});

test("详情导航超时但已提交正确 SKU 才能继续轮询", async () => {
  const {sdk} = createMockSdk({pdpPanelHit:true});
  const space = await sdk.taskSpace();
  const page = await space.newPage();
  page.goto = async () => { throw new Error("page.goto timed out"); };
  page.url = async () => "https://www.ozon.ru/product/1234567/";
  const old = page.evaluate;
  page.evaluate = async script => typeof script === "function" ? "1234567" : old(script);
  const b = createAptBridge(sdk);
  const r = await b.dispatch("pdp_panel_batch",{items:[{slot:0,url:"https://www.ozon.ru/product/1234567/"}]});
  assert.equal(r.results[0].panel.widgets_found,1);
  const mismatch = await b.dispatch("pdp_panel_batch",{items:[{slot:0,url:"https://www.ozon.ru/product/7654321/"}]});
  assert.equal(mismatch.results[0].ok,false);
});

test("销量先到、跟卖报价后到时继续等待并保留原始报价", async () => {
  let tick = 0;
  const { sdk } = createMockSdk({
    nextPanel: () => ({ widgets_found: 1, data: {
      "5249650090": { 月销量: "217", 跟卖最低价: ++tick === 1 ? "--" : "₽6430.00" }
    }}),
    detail: { ok: true, sku: "5249650090", listingPrice: 4094, characteristics: [] },
  });
  const bridge = createAptBridge(sdk, {
    probes: { maozi_pdp_panel: "window.__APT_MAOZI_PDP_PANEL__()", sku_specs: "sku_specs" },
  });
  const batch = await bridge.dispatch("pdp_panel_batch", {
    items: [{ slot: 0, url: "https://www.ozon.ru/product/5249650090/" }],
  });
  assert.equal(batch.results[0].listingPrice, 4094);
  assert.equal(batch.results[0].panel.data["5249650090"].跟卖最低价, "₽6430.00");
  assert.equal(tick, 2);
});

test("详情面板始终缺价时使用同 SKU 卖家明细，不串用其他 SKU", async () => {
  const original = Date.now;
  let time = original();
  try {
    Date.now = () => (time += 10000);
    for (const sku of ["4156557759", "4156557760"]) {
      const { sdk } = createMockSdk({
        nextPanel: () => ({ widgets_found: 1, data: {
          "4156557759": { 月销量: "63", 跟卖最低价: "--" }
        }}),
        sellers: { ok: true, sku, currency: "RUB", offers: [{ price: 0 }, { price: 2090 }, { price: 2060 }] },
      });
      const bridge = createAptBridge(sdk, {
        probes: { maozi_pdp_panel: "window.__APT_MAOZI_PDP_PANEL__()", pdp_sellers: "pdp_sellers" },
      });
      const batch = await bridge.dispatch("pdp_panel_batch", {
        items: [{ slot: 0, url: "https://www.ozon.ru/product/4156557759/" }],
      });
      const row = batch.results[0].panel.data["4156557759"];
      assert.equal(row.跟卖最低价, sku === "4156557759" ? "₽2060" : "--");
    }
  } finally {
    Date.now = original;
  }
});
