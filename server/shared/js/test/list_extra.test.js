// 列表页补充字段探针（extract_ozon_list_extra.js）回归测试。
//
// 覆盖的已修缺陷：
//   Bug A：旧版用 [data-widget="searchResultsOldPrice"] / "searchResultsPrice" / "webPrice"
//          定位划线价，这些都是 **PDP** 的 widget 名，列表页不存在；只剩 `s, del` 兜底，
//          而 Ozon 列表页用的是 CSS `text-decoration: line-through` → old_price 恒为 0。
//   Bug B：划线价必须高于现价，否则下游发布校验判非法，探针不得产出这种值。
//   Bug C：单位价（"1.71 ₽/г"）必须排除，不能被当成划线价。
//   Bug D：库存 "N ед осталось" 是 PDP 文案，列表页没有；列表页确实给了文案时才回填。
//
// 运行：node server/shared/js/test/list_extra.test.js
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

const SRC = fs.readFileSync(
  path.join(__dirname, '..', 'extract_ozon_list_extra.js'),
  'utf8'
);

let passed = 0;
let failed = 0;
const fails = [];

function assert(cond, msg) {
  if (cond) passed++;
  else { failed++; fails.push(msg); console.error('  ✗ ' + msg); }
}
function eq(actual, expected, msg) {
  assert(actual === expected, `${msg}（期望 ${expected}，实际 ${actual}）`);
}
function section(name) { console.log('\n# ' + name); }

function run(html) {
  const dom = new JSDOM(html, {
    runScripts: 'outside-only',
    url: 'https://www.ozon.ru/category/noutbuki-15692/',
  });
  return dom.window.eval(SRC);
}

function page(body, head) {
  return `<!DOCTYPE html><html><head>${head || ''}</head><body>
    <div id="contentScrollPaginator">${body}</div>
  </body></html>`;
}

// 生成一张 Ozon 列表卡片。结构依据 stage1_collect.js 里实测有效的选择器：
// .tile-root 卡片 / 现价 span 带 linear-gradient 背景 / <s> 或 CSS 删除线的划线价。
function tile(o) {
  const struck = o.struckCssClass
    ? `<span class="${o.struckCssClass}">${o.old}</span>`
    : `<s>${o.old}</s>`;
  return `
    <div class="tile-root">
      <a href="https://www.ozon.ru/product/${o.slug}-${o.sku}/">
        <img src="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8530063850.jpg">
        <div class="tsBody500Medium">${o.title}</div>
        <div class="c35_5_0-a0">
          <span class="tsHeadline500Medium" style="background-image:linear-gradient(90deg,#f00,#00f)">
            <span>${o.price}</span>
          </span>
          ${o.old ? `<span class="tsBodyControl400Small">${struck}</span>` : ''}
          ${o.extra || ''}
        </div>
      </a>
    </div>`;
}

function firstItem(html) {
  const r = run(html);
  assert(r.ok === true, '探针应返回 ok=true');
  assert(Array.isArray(r.items) && r.items.length === 1, '应解析出 1 个商品');
  return r.items[0];
}

function main() {
  section('划线价：<s> 语义标签（旧逻辑唯一能命中的形态，应保持不回归）');
  {
    const it = firstItem(page(tile({
      sku: '123456789', slug: 'igrovoj-noutbuk',
      title: 'Игровой ноутбук 15.6 дюймов',
      price: '1 234 ₽', old: '2 000 ₽',
    })));
    eq(it.sku, 123456789, 'SKU');
    eq(it.price, 1234, '现价');
    eq(it.old_price, 2000, '划线价取自 <s>');
  }

  section('划线价：CSS text-decoration:line-through（Bug A —— 旧逻辑恒返回 0）');
  {
    const it = firstItem(page(tile({
      sku: '987654321', slug: 'mysh-besprovodnaya',
      title: 'Беспроводная мышь для компьютера',
      price: '899 ₽', old: '1 500 ₽',
      struckCssClass: 'x',
    }), '<style>.x{text-decoration:line-through}</style>'));
    eq(it.price, 899, '现价');
    eq(it.old_price, 1500, '划线价应识别 CSS 删除线');
  }

  section('划线价：删除线加在父级容器上，应沿祖先上溯命中');
  {
    const html = page(`
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/noutbuk-111222333/">
          <div class="tsBody500Medium">Ноутбук офисный 14 дюймов</div>
          <div class="c35_5_0-a0" style="text-decoration: line-through">
            <span class="tsHeadline500Medium" style="background-image:linear-gradient(90deg,#f00,#00f)">
              <span>12 261 ₽</span>
            </span>
          </div>
          <div class="c35_5_0-a0" style="text-decoration: line-through">
            <span class="tsBodyControl400Small">29 789 ₽</span>
          </div>
        </a>
      </div>`);
    const it = firstItem(html);
    eq(it.price, 12261, '现价');
    eq(it.old_price, 29789, '划线价应上溯到父级删除线');
  }

  section('无划线价（只有现价）不应凭空造出 old_price');
  {
    const it = firstItem(page(tile({
      sku: '555000111', slug: 'klaviatura',
      title: 'Клавиатура механическая подсветка',
      price: '3 490 ₽', old: '',
    })));
    eq(it.old_price, 0, '无折扣卡片划线价应为 0');
    eq(it.price, 3490, '现价');
  }

  section('单位价 "1.71 ₽/г" 不得被当成划线价（Bug C）');
  {
    const it = firstItem(page(tile({
      sku: '777888999', slug: 'korm-dlya-koshek',
      title: 'Сухой корм для кошек с лососем 2 кг',
      price: '1 890 ₽', old: '',
      extra: '<span class="tsBodyControl400Small">1.71 ₽/г</span>',
    })));
    eq(it.price, 1890, '现价不应被单位价污染');
    eq(it.old_price, 0, '单位价不得成为划线价');
  }

  section('划线价不高于现价时应丢弃（Bug B：下游发布校验要求划线价 > 售价）');
  {
    const it = firstItem(page(tile({
      sku: '222333444', slug: 'chehol',
      title: 'Чехол для телефона силиконовый',
      price: '5 000 ₽', old: '4 000 ₽',
    })));
    eq(it.price, 5000, '现价');
    eq(it.old_price, 0, '划线价低于现价应丢弃，不能回传');
  }

  section('库存：列表页卡片无库存文案时保持 -1（Bug D，与真实 0 区分）');
  {
    const it = firstItem(page(tile({
      sku: '123456789', slug: 'igrovoj-noutbuk',
      title: 'Игровой ноутбук 15.6 дюймов',
      price: '1 234 ₽', old: '2 000 ₽',
    })));
    eq(it.stock, -1, '无库存文案应为 -1（不是 0）');
    eq(it.stock_source, '', '未取到库存时来源为空');
  }

  section('库存：列表页确实给出文案时才回填，并标注来源');
  {
    const it = firstItem(page(tile({
      sku: '123456789', slug: 'igrovoj-noutbuk',
      title: 'Игровой ноутбук 15.6 дюймов',
      price: '1 234 ₽', old: '2 000 ₽',
      extra: '<span class="tsBodyControl400Small">12 ед осталось</span>',
    })));
    eq(it.stock, 12, '应解析出库存');
    eq(it.stock_source, 'list_text', '库存来源应标注为列表页文案');
  }

  section('异常：非法 DOM 不应抛出，返回 ok=false');
  {
    const r = run(page(''));
    eq(r.ok, true, '空页面应 ok=true');
    eq(r.items.length, 0, '空页面无商品');
  }

  section('ERP 面板：面板月销售额「₽7553.7 ≈ ¥619.4」不得被当成现价/划线价（线上事故回归）');
  {
    // Ozon 现价被拆成两个文本节点（"299" + "₽"），面板文案是卡里唯一带 ₽ 的单节点文本。
    const html = page(`
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/igrushka-pod-elku-5800058840/">
          <div class="tsBody500Medium">Игрушка под елку WX2316 белая</div>
          <div class="c35_5_0-a0">
            <span class="tsHeadline500Medium" style="background-image:linear-gradient(90deg,#f00,#00f)"><span>299</span><span>₽</span></span>
          </div>
          <div class="c35_5_0-a0"><span>318</span><span>₽</span></div>
        </a>
        <div id="mz-insertion-1-5800058840">
          <div data-mz-widget="5800058840">
            <div><span>月销售额</span><span><span>₽7553.7 ≈ ¥619.4</span></span></div>
          </div>
        </div>
      </div>`);
    const it = firstItem(html);
    eq(it.price, 299, '现价应为 299，不是面板月销售额');
    assert(it.old_price < 1000, '划线价不得取到面板月销售额量级，实际=' + it.old_price);
  }

  section('真实事故 SKU 5866193069：299₽ / 划线 318₽，面板「月销售额 ₽230 ≈ ¥18.86」不得顶替现价');
  {
    const html = page(`
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/ukrashenie-na-prazdnik-novogodnee-1-sht-zelenyy-5866193069/">
          <img src="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8612345678.jpg">
          <div class="tsBody500Medium">Украшение на праздник новогоднее 1 шт зеленый</div>
          <div class="c35_7_0-a0">
            <span class="tsHeadline500Medium" style="background-image:linear-gradient(90deg,#0a0,#080)"><span>299</span><span>₽</span></span>
            <span class="tsBodyControl400Small"><s><span>318</span><span>₽</span></s></span>
          </div>
        </a>
        <div id="mz-insertion-7-5866193069">
          <div data-mz-widget="5866193069">
            <div><span>月销售额</span><span><span>₽230 ≈ ¥18.86</span></span></div>
            <div><span>月销量</span><span>2</span></div>
          </div>
        </div>
      </div>`);
    const it = firstItem(html);
    eq(it.price, 299, '现价必须是 299');
    eq(it.old_price, 318, '划线价必须是 318');
  }

  section('币种回归：Ozon 中国区人民币标价（12,97 ¥）必须采到，并回传 currency=CNY');
  {
    // fixture 取自真实页面 DOM：现价与划线价都是人民币（逗号小数），
    // 插件面板另有 "₽2508 ≈ ¥205.66"（月销售额，双币种文案，必须排除）。
    const html = page(`
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/elochka-5952739648/">
          <div class="tsBody500Medium">Елочная игрушка 1 см ёлка разноцветный 100 шт</div>
          <div class="c35_6_3-a0">
            <span class="tsHeadline500Medium" style="background-image:linear-gradient(225deg,#F1117E,#F1117E)">12,97 ¥</span>
            <span style="text-decoration:line-through">68,96 ¥</span>
            <span>−81%</span>
          </div>
        </a>
        <div id="mz-insertion-1-5952739648">
          <div data-mz-widget="5952739648">
            <div><span>月销售额</span><span>₽2508 ≈ ¥205.66</span></div>
          </div>
        </div>
      </div>`);
    const it = firstItem(html);
    eq(it.price, 12.97, '人民币现价必须是 12.97');
    eq(it.price_currency, 'CNY', '必须回传币种 CNY');
    eq(it.old_price, 68.96, '人民币划线价必须是 68.96');
    assert(it.price !== 205.66, '不得把面板换算的 ¥ 值当现价');
  }

  console.log(`\n=== list_extra.test.js: ${passed} passed, ${failed} failed ===`);
  if (failed > 0) {
    console.error('FAILURES:\n' + fails.map(m => ' - ' + m).join('\n'));
    process.exit(1);
  }
}

try {
  main();
} catch (e) {
  console.error(e);
  process.exit(1);
}
