// 「其他卖家的优惠」弹层探针单测：webSellerList 解析 / 发货时效分类 / 价格与币种 /
// 去重 / 失败诊断。用假 fetch 注入 widgetStates，不触网。
//
// 运行：node server/shared/js/test/seller_offers.test.js
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

const SRC = fs.readFileSync(path.join(__dirname, '..', 'ozon_seller_offers.js'), 'utf8');

let passed = 0;
let failed = 0;
const fails = [];
function assert(cond, msg) {
  if (cond) passed++;
  else { failed++; fails.push(msg); console.error('  ✗ ' + msg); }
}
function section(name) { console.log('\n# ' + name); }

async function run(fakeResponse, opts = {}) {
  const dom = new JSDOM('<!doctype html><html><body></body></html>', {
    runScripts: 'outside-only',
    url: opts.url || 'https://www.ozon.ru/product/test-3740778074/',
  });
  const w = dom.window;
  const calls = [];
  w.__OZON_SELLER_FETCH__ = async (url, init) => {
    calls.push(url);
    if (opts.timeoutAt === calls.length) throw Object.assign(new Error(), { name: 'TimeoutError' });
    if (fakeResponse === null) return { ok: false, status: 403 };
    return { ok: true, status: 200, json: async () => Array.isArray(fakeResponse) ? fakeResponse[calls.length-1] : fakeResponse };
  };
  if (opts.sku) w.__OZON_SELLER_SKU__ = opts.sku;
  const result = await w.eval(SRC);
  return { result, calls, w };
}

function widget(sellers, asString) {
  const state = { sellers, total: sellers.length };
  return {
    widgetStates: {
      'webSellerList-123-default': asString ? JSON.stringify(state) : state,
      'webPrice-0-default': { price: '1 381 ₽' },
    },
  };
}
function seller(price, iconKey, name) {
  return {
    name: name,
    price: { cardPrice: { price: price } },
    advantages: [{ iconKey: iconKey, contentRs: { headRs: [{ content: '12 ноября' }] } }],
  };
}

async function main() {
  // -------------------------------------------------------------------------
  section('标准 webSellerList：4 条报价 + 跨境/本地/未知分类');
  {
    const s = [
      seller('534 ₽', 'iconOrderPlane', 'Seller A'),
      seller('1 242 ₽', 'iconOrderCar', 'Seller B'),
      seller('601,5 ₽', 'iconOrderPlane', 'Seller C'),
      seller(999, 'iconOrderCar', 'Seller D'),
    ];
    const { result, calls } = await run(widget(s));
    assert(result.ok === true, 'ok=true, got ' + JSON.stringify(result).slice(0, 200));
    assert(result.sku === '3740778074', 'SKU 从 URL 解析: ' + result.sku);
    assert(result.count === 4, '4 条报价, got ' + result.count);
    assert(result.currency === 'RUB', '币种识别为 RUB, got ' + result.currency);
    assert(result.offers[0].price === 534, '价格 "534 ₽" → 534');
    assert(result.offers[1].price === 1242, '价格 "1 242 ₽" → 1242');
    assert(Math.abs(result.offers[2].price - 601.5) < 1e-9, '逗号小数 "601,5 ₽" → 601.5');
    assert(result.offers[3].price === 999, '数字价格 999');
    assert(result.offers[0].scope === 'cross_border', 'iconOrderPlane → cross_border');
    assert(result.offers[1].scope === 'local', 'iconOrderCar → local');
    assert(result.offers[0].seller === 'Seller A', '卖家名保留');
    assert(result.offers[0].delivery.indexOf('12 ноября') >= 0, '交货日期文案');
    assert(calls[0].indexOf('otherOffersFromSellers') >= 0, '请求了弹层端点');
    assert(
      calls[0].indexOf('product_id%3D3740778074') >= 0 || calls[0].indexOf('product_id=3740778074') >= 0,
      '内层参数带 SKU（encodeURIComponent 后 = 会变成 %3D）'
    );
    assert(calls[0].indexOf('sort%3Dprice') >= 0 || calls[0].indexOf('sort=price') >= 0, '按价格排序');
  }

  section('字符串化 JSON 的 widget 值也能解析');
  {
    const s = [seller('700 ₽', 'iconOrderPlane', 'A')];
    const { result } = await run(widget(s, true));
    assert(result.ok === true && result.count === 1, '字符串化 state 解析成功');
    assert(result.offers[0].price === 700, '价格 700');
  }

  section('同一卖家重复出现时按 价格+卖家+分类 去重');
  {
    const s = [
      seller('534 ₽', 'iconOrderPlane', 'A'),
      seller('534 ₽', 'iconOrderPlane', 'A'),
    ];
    const { result } = await run(widget(s));
    assert(result.count === 1, '去重后 1 条, got ' + result.count);
  }

  section('无 webSellerList widget → 明确失败原因，回传 rawSample 诊断');
  {
    const { result } = await run({ widgetStates: { 'webPrice-0': {} } });
    assert(result.ok === false, 'ok=false');
    assert(result.reason === 'no-seller-widget', 'reason=no-seller-widget, got ' + result.reason);
  }

  section('只有排序控件时继续查第二个端点，两个空壳不等于零元');
  {
    const shell = { widgetStates: { 'webSellersSortSwitcher-123': {} } };
    const retry = await run([shell, widget([seller('456 ₽','iconOrderPlane','A')])]);
    assert(retry.calls.length === 2 && retry.result.offers[0].price === 456, '另一个端点有报价');
    const empty = await run(shell);
    assert(!empty.result.ok && empty.result.reason === 'empty-offer-shells', '标记空弹层');
  }

  section('两种排序必须同一 SKU 且都返回完整空壳，超时不能算无卖家');
  {
    const shell = (active, id = '3740778074') => ({ widgetStates: {
      'webSellersSortSwitcher-123': JSON.stringify({ tabs: ['price','date'].map(sort => ({
        deeplink: '/modal/otherOffersFromSellers?product_id=' + id + '&sort=' + sort, isActive: sort === active
      })) })
    } });
    const rows = [shell('price'), shell('price'), shell('date')];
    const empty = await run(rows);
    assert(empty.result.reason === 'verified-empty-sorts' && empty.calls.length === 3, '双排序交叉核对');
    assert(decodeURIComponent(empty.calls[2]).endsWith('sort=date'), '仅跟随页面提供的配送排序');
    const timed = await run(rows, {timeoutAt:3});
    assert(timed.result.reason === 'fetch-timeout', '超时与无报价区分');
    const mismatch = await run([shell('price','9999999')]);
    assert(mismatch.result.reason === 'unexpected-offer-target', '异 SKU 排序链接拒收');
    const ok = await run([shell('price'), shell('price'), widget([seller('980 ₽','iconOrderPlane','B')])]);
    assert(ok.result.ok && ok.result.offers[0].price === 980, '配送页发现的真实报价可补齐');
  }

  section('HTTP 403 → 停止查询并报告原因');
  {
    const { result, calls } = await run(null);
    assert(result.ok === false, 'ok=false');
    assert(calls.length === 1 && result.reason === 'http-403', '权限不足不能继续请求其他端点');
  }

  section('有卖家但价格全解析不出 → empty-parse + rawSample');
  {
    const bad = [{ name: 'A', advantages: [] }];
    const { result } = await run(widget(bad));
    assert(result.ok === false, 'ok=false');
    assert(result.reason === 'empty-parse', 'reason=empty-parse, got ' + result.reason);
    assert(Array.isArray(result.rawSample) && result.rawSample.length === 1, '回传原始节点样本');
  }

  section('SKU 显式注入优先于 URL');
  {
    const { result, calls } = await run(widget([seller('100 ₽', 'iconOrderPlane', 'A')]), { sku: '999888777' });
    assert(result.sku === '999888777', '注入 SKU 生效');
    assert(calls[0].indexOf('999888777') >= 0, '端点使用注入的 SKU');
  }

  section('纯函数：money / skuFromHref / scopeOf');
  {
    const { w } = await run(widget([]));
    const api = w.__OZON_SELLER_OFFERS__;
    assert(api.money('12,97 ¥') === 12.97, 'money 逗号小数');
    assert(api.money('1 242 ₽') === 1242, 'money 千分位空格');
    assert(api.money('abc') === null, 'money 无数字返回 null');
    assert(api.skuFromHref('/product/name-3740778074/') === '3740778074', 'skuFromHref 常规商品页');
    assert(api.scopeOf({ advantages: [{ iconKey: 'iconOrderPlane' }] }) === 'cross_border', 'scopeOf plane');
    assert(api.scopeOf({ advantages: [{ iconKey: 'iconOrderCar' }] }) === 'local', 'scopeOf car');
    assert(api.scopeOf({}) === 'unknown', 'scopeOf 无图标');
  }

  console.log(`\n${passed} passed, ${failed} failed`);
  if (failed) {
    console.error('\n失败项:\n - ' + fails.join('\n - '));
    process.exit(1);
  }
}

main().catch((e) => { console.error(e); process.exit(1); });
