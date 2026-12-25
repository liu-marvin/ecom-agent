// 列表页毛子 ERP 跟卖报价探针单测：多 SKU 归属 / webSellerList 解析 /
// 官方配送图标分类 / 价格与币种 / 失败隔离 / 去重与缓存。用假 fetch 注入，不触网。
//
// 数据源实证（maozi-plugin-3.0.9/content-scripts/content.js）：
// 插件在列表页 fetch `${location.origin}/api/entrypoint-api.bx/page/json/v2?url=
// /modal/otherOffersFromSellers?product_id=${sku}`，读 widgetStates["webSellerList-*"]
// 的完整 sellers[]，与详情页弹层是同一端点，且带 advantages[].iconKey。
//
// 运行：node server/shared/js/test/maozi_follow_offers.test.js
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

const SRC_PATH = path.join(__dirname, '..', 'maozi_follow_offers.js');

let passed = 0;
let failed = 0;
const fails = [];
function assert(cond, msg) {
  if (cond) passed++;
  else { failed++; fails.push(msg); console.error('  ✗ ' + msg); }
}
function section(name) { console.log('\n# ' + name); }

function widgetHtml(skus) {
  return skus.map(s => `<div data-mz-widget="${s}"><span>类目：爱好/积木</span></div>`).join('');
}

async function run(skus, responder, opts = {}) {
  const dom = new JSDOM(`<!doctype html><html><body>${widgetHtml(skus)}</body></html>`, {
    runScripts: 'outside-only',
    url: opts.url || 'https://www.ozon.ru/search/?text=test',
  });
  const w = dom.window;
  const calls = [];
  w.__MAOZI_FOLLOW_FETCH__ = async (url) => {
    calls.push(url);
    return responder(url, calls.length);
  };
  const src = fs.readFileSync(SRC_PATH, 'utf8');
  const result = await w.eval(src);
  return { result, calls, w };
}

function seller(price, iconKey, name) {
  return {
    name: name,
    sku: '99' + Math.floor(Math.random() * 100000),
    price: { cardPrice: { price: price } },
    advantages: iconKey ? [{ iconKey: iconKey }] : [],
  };
}
function state(sellers, asString) {
  const st = { sellers: sellers, total: sellers.length };
  return {
    widgetStates: {
      'webSellerList-1-default': asString ? JSON.stringify(st) : st,
      'webPrice-0-default': { price: '1 381 ₽' },
    },
  };
}
function ok(body) { return { ok: true, status: 200, json: async () => body }; }

async function main() {
  section('两个 SKU 各自归属自己的报价');
  {
    const { result, calls } = await run(['111111', '222222'], (url) => {
      const sku = /product_id=(\d+)/.exec(url)[1];
      if (sku === '111111') return ok(state([seller('1494₽', 'iconOrderPlane', 'A'), seller('1786₽', 'iconOrderCar', 'B')]));
      return ok(state([seller('2458₽', 'iconOrderPlane', 'C')]));
    });
    assert(calls.length === 2, `应请求 2 个 SKU，实际 ${calls.length}`);
    assert(result['111111'] && result['111111'].length === 2, 'sku 111111 应有 2 条报价');
    assert(result['222222'] && result['222222'].length === 1, 'sku 222222 应有 1 条报价');
    assert(result['111111'][0].price === 1494, `首条价格应为 1494，实际 ${result['111111'] && result['111111'][0].price}`);
    assert(result['222222'][0].price === 2458, `sku 222222 价格应为 2458，实际 ${result['222222'] && result['222222'][0].price}`);
    assert(result['111111'][0].scope === 'cross_border', 'iconOrderPlane 应判 cross_border');
    assert(result['111111'][1].scope === 'local', 'iconOrderCar 应判 local');
    assert(result['111111'][0].seller === 'A', '卖家名应保留');
  }

  section('字符串化 widgetStates 与 price.price 回退');
  {
    const s = { name: 'X', price: { price: '601,5 ₽' }, advantages: [{ iconKey: 'iconOrderPlane' }] };
    const { result } = await run(['333333'], () => ok(state([s], true)));
    assert(result['333333'] && result['333333'].length === 1, '字符串化 JSON 也应解析');
    assert(result['333333'] && result['333333'][0].price === 601.5, `逗号小数应解析为 601.5，实际 ${result['333333'] && result['333333'][0].price}`);
  }

  section('价格格式与脏数据过滤');
  {
    const list = [
      seller('1 494 ₽', 'iconOrderPlane', 'A'),
      seller(999, 'iconOrderPlane', 'B'),
      seller('--', 'iconOrderCar', 'C'),
      { name: 'D', price: {}, advantages: [] },
    ];
    const { result } = await run(['444444'], () => ok(state(list)));
    const offers = result['444444'] || [];
    assert(offers.length === 2, `只保留 2 条有效报价，实际 ${offers.length}`);
    assert(offers[0].price === 1494, `"1 494 ₽" 应为 1494，实际 ${offers[0] && offers[0].price}`);
    assert(offers[1].price === 999, `数字 999 应保留，实际 ${offers[1] && offers[1].price}`);
  }

  section('无配送图标判 unknown');
  {
    const { result } = await run(['555555'], () => ok(state([seller('700₽', null, 'U')])));
    assert(result['555555'][0].scope === 'unknown', `无图标应为 unknown，实际 ${result['555555'][0].scope}`);
  }

  section('单 SKU 失败不影响其它 SKU');
  {
    const { result } = await run(['666666', '777777'], (url) => {
      if (url.indexOf('666666') >= 0) return { ok: false, status: 403, json: async () => ({}) };
      return ok(state([seller('800₽', 'iconOrderPlane', 'OK')]));
    });
    assert(!result['666666'], '失败的 SKU 不应出现在结果里');
    assert(result['777777'] && result['777777'].length === 1, '成功的 SKU 仍应返回');
  }

  section('无 webSellerList / 空 sellers');
  {
    const { result } = await run(['888888'], () => ok({ widgetStates: { 'webPrice-0-default': {} } }));
    assert(!result['888888'], '无 webSellerList 的 SKU 不应出现在结果里');
  }

  section('重复 SKU 去重请求');
  {
    const { calls } = await run(['999999', '999999'], () => ok(state([seller('500₽', 'iconOrderPlane', 'A')])));
    assert(calls.length === 1, `重复 SKU 只应请求 1 次，实际 ${calls.length}`);
  }

  section('页面内缓存：同一 window 第二次执行不再触网');
  {
    const dom = new JSDOM(`<!doctype html><html><body>${widgetHtml(['101010'])}</body></html>`, {
      runScripts: 'outside-only', url: 'https://www.ozon.ru/search/?text=t',
    });
    const w = dom.window;
    let n = 0;
    w.__MAOZI_FOLLOW_FETCH__ = async () => { n++; return ok(state([seller('321₽', 'iconOrderPlane', 'A')])); };
    const src = fs.readFileSync(SRC_PATH, 'utf8');
    const r1 = await w.eval(src);
    const r2 = await w.eval(src);
    assert(n === 1, `第二次应命中缓存，总请求数应为 1，实际 ${n}`);
    assert(r1['101010'][0].price === 321 && r2['101010'][0].price === 321, '两次结果一致');
  }

  section('无 widget 时返回空对象且不触网');
  {
    const { result, calls } = await run([], () => ok(state([seller('1₽', 'iconOrderPlane', 'A')])));
    assert(Object.keys(result).length === 0, '无 widget 应返回空对象');
    assert(calls.length === 0, '无 widget 不应发请求');
  }

  console.log(`\n${passed} passed, ${failed} failed`);
  if (failed) { fails.forEach(f => console.error('  - ' + f)); process.exit(1); }
}

main().catch(e => { console.error(e); process.exit(1); });
