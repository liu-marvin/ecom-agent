import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import vm from "node:vm";
import path from "node:path";
import { fileURLToPath } from "node:url";

const dir = path.dirname(fileURLToPath(import.meta.url));
const PROBE = fs.readFileSync(path.join(dir, "..", "ozon_list_api.js"), "utf8");

function runProbe(pathValue, payload, extraGlobals = {}) {
  const win = {
    __APT_API_PATH__: pathValue,
    fetch: async (url) => {
      win.lastFetchUrl = url;
      return { ok: true, status: 200, json: async () => payload };
    },
  };
  return vm.runInNewContext(PROBE, { window: win, ...extraGlobals })
    .then((r) => ({ ...r, fetchUrl: win.lastFetchUrl }));
}

const tile = {
  sku: 1573049234,
  action: { link: "/product/kontsentrator-xreal-hub-adapter-pitaniya-i-vosproizvedeniya-1573049234/" },
  tileImage: { items: [{ image: { link: "https://img/1.jpg" } }] },
  mainState: [
    { type: "textDS", id: "name", textDS: { text: "Концентратор XREAL,HUB" } },
    { type: "priceV2", priceV2: { price: [{ text: "1 018 ₽", textStyle: "PRICE" }, { text: "2 999 ₽", textStyle: "ORIGINAL_PRICE" }] } },
    { type: "labelListV2", labelListV2: { testInfo: { automatizationId: "tile-list-rating" }, items: [
      { type: "text", text: { text: "4.9" } },
      { type: "text", text: { text: "1 244 отзыва" } },
    ] } },
  ],
};

test("游标探针解析商品字段并从顶层 nextPage 取下一页游标", async () => {
  const payload = {
    widgetStates: {
      "tileGridDesktop-3669724-default-1": JSON.stringify({ items: [tile] }),
      "infiniteVirtualPaginator-3618992-default-1": JSON.stringify({ nextPage: "/highlight/x/?layout_page_index=2" }),
    },
    nextPage: "/highlight/x/?layout_page_index=3&paginator_token=3635012",
  };
  const r = await runProbe("/highlight/x/?sorting=score", payload);
  assert.equal(r.ok, true);
  assert.equal(r.nextPage, "/highlight/x/?layout_page_index=3&paginator_token=3635012");
  assert.equal(r.items.length, 1);
  assert.equal(r.items[0].sku, 1573049234);
  assert.equal(r.items[0].title, "Концентратор XREAL,HUB");
  assert.equal(r.items[0].price, 1018);
  assert.equal(r.items[0].old_price, 2999);
  assert.equal(r.items[0].price_currency, "RUB");
  assert.equal(r.items[0].rating, 4.9);
  assert.equal(r.items[0].review_count, 1244);
  assert.ok(r.fetchUrl.includes("entrypoint-api.bx/page/json/v2?url="));
});

test("首屏响应无顶层 nextPage 时回退 infiniteVirtualPaginator.nextPage", async () => {
  const payload = {
    widgetStates: {
      "tileGridDesktop-3669724-default-1": JSON.stringify({ items: [tile] }),
      "infiniteVirtualPaginator-3618992-default-1": JSON.stringify({ nextPage: "/highlight/x/?layout_page_index=2" }),
    },
  };
  const r = await runProbe("/highlight/x/", payload);
  assert.equal(r.nextPage, "/highlight/x/?layout_page_index=2");
});

test("缺少路径时返回明确错误而非静默空结果", async () => {
  const r = await runProbe("", { widgetStates: {} });
  assert.equal(r.ok, false);
  assert.match(r.error, /未提供列表游标路径/);
});

test("列表接口 fetch 挂起时按 AbortController 超时返回明确错误", async () => {
  let activeController = null;
  let fetchSignal = null;
  const win = {
    __APT_API_PATH__: "/highlight/x/",
    fetch: (_url, opts) => new Promise((_resolve, reject) => {
      fetchSignal = opts.signal;
      activeController.onAbort = () => reject(new Error("This operation was aborted"));
    }),
  };
  let onTimeout = null;
  const globals = {
    window: win,
    AbortController: class {
      constructor() {
        this.signal = { aborted: false };
        this.onAbort = null;
        activeController = this;
      }
      abort() {
        this.signal.aborted = true;
        if (this.onAbort) this.onAbort();
      }
    },
    setTimeout: (fn) => { onTimeout = fn; return 1; },
    clearTimeout: () => {},
  };
  const resultPromise = vm.runInNewContext(PROBE, globals);
  onTimeout();
  const r = await resultPromise;
  assert.equal(r.ok, false);
  assert.match(r.error, /列表接口请求超时（10000ms）/);
  assert.ok(fetchSignal, "fetch 应收到 AbortSignal");
});
