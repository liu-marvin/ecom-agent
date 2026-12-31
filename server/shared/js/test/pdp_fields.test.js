// 在 Node + jsdom 下运行「Ozon PDP 结构化商业字段」探针的 fixture 测试。
// 探针为同步 IIFE，通过 dom.window.eval(probeSource) 在页面上下文执行。
//
// 运行：node server/shared/js/test/pdp_fields.test.js
//
// fixture 形态依据 Ozon 真实 PDP：widget JSON 以
//   <script data-state="state-webPrice">{...}</script>
// 内联，另一部分以 JSON 字符串写在元素的 data-state 属性上，两种都要覆盖。
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

const SRC = fs.readFileSync(
  path.join(__dirname, '..', 'extract_ozon_pdp_fields.js'), 'utf8'
);

// 真实 Ozon widgetStates 样例（从 src-tauri 的 ozon_detail_sample.json 裁剪而来）：
// 用于「真数据结构」回归 —— 合成 fixture 只能验证逻辑，真数据才能验证字段路径。
const REAL_SAMPLE = JSON.parse(
  fs.readFileSync(path.join(__dirname, 'fixtures', 'ozon_pdp_widgets_sample.json'), 'utf8')
);

let passed = 0;
let failed = 0;
const fails = [];

function assert(cond, msg) {
  if (cond) { passed++; }
  else { failed++; fails.push(msg); console.error('  ✗ ' + msg); }
}
function eq(actual, expected, msg) {
  assert(actual === expected, `${msg}（期望 ${JSON.stringify(expected)}，实际 ${JSON.stringify(actual)}）`);
}
function section(name) { console.log('\n# ' + name); }

function run(html, url) {
  const dom = new JSDOM(html, {
    runScripts: 'outside-only',
    url: url || 'https://www.ozon.ru/product/noski-test-1307967622/',
  });
  return dom.window.eval(SRC);
}

// 构造完整 PDP 页面的 fixture
function fullPage() {
  const states = {
    'state-webPrice': {
      price: '12 261 ₽',
      cardPrice: '11 789 ₽',
      originalPrice: '29 789 ₽',
      isAvailable: true,
    },
    'state-webGallery': {
      sku: '1307967622',
      coverImage: 'https://ir.ozone.ru/s3/multimedia-a/wc250/1.jpg',
      images: [
        'https://ir.ozone.ru/s3/multimedia-a/wc250/1.jpg',
        { url: 'https://ir.ozone.ru/s3/multimedia-b/wc250/2.jpg' },
      ],
      videos: [
        { url: 'https://v-1.ozone.ru/vod/video.mp4', previewUrl: 'https://ir.ozone.ru/s3/multimedia-c/wc250/cover.jpg' },
      ],
    },
    'state-webProductHeading': { title: { text: 'Носки Челны Текстиль мужские хлопок 90%' } },
    'state-webCurrentSeller': {
      sellerCell: {
        centerBlock: { title: { text: 'Челны-Текстиль' } },
        common: { action: { link: 'https://www.ozon.ru/seller/chelny-tekstil/' } },
      },
      params: { sellerId: 1437687 },
    },
    'state-webAspects': {
      aspects: [
        {
          aspectName: 'Цвет',
          variants: [
            { sku: '111', link: '/product/a-111/', availability: 'inStock', active: true,
              data: { title: 'Черный', price: '1 200 ₽', cardPrice: '1 100 ₽', originalPrice: '1 500 ₽',
                weight: '1.2 кг', dimensions: '12 x 15 x 11 см',
                coverImage: 'https://ir.ozone.ru/s3/multimedia-x/wc250/c1.jpg', textRs: [{ content: 'Черный' }] } },
            { sku: '222', link: '/product/a-222/', availability: 'outOfStock',
              data: { title: 'Белый', price: '1 300 ₽', coverImage: '', searchableText: 'Белый' } },
          ],
        },
        {
          aspectName: 'Размер',
          variants: [
            { sku: '111', link: '/product/a-111/', availability: 'inStock', active: true,
              data: { title: 'Черный', price: '1 200 ₽', textRs: [{ content: '41-44' }] } },
          ],
        },
      ],
    },
    'state-paginator': {
      detail_info: {
        sold_count: '12 345', sold_sum: '67 890 123', gmv_sum: '89 900 000',
        avg_price: '728', views: '456 789', session_count: '234 567',
        conv_to_cart_pdp: '12.5%', conv_view_to_order: '3.4%', discount: '15%',
        create_date: '15.03.2023', lunch_date: '20.03.2023',
      },
    },
    'state-breadCrumbs': {
      breadcrumbs: [
        { text: 'Главная', link: '/' },
        { text: 'Одежда', link: '/category/odezhda-7500/' },
        { text: 'Носки', link: '/category/noski-36563/' },
      ],
    },
    'state-webAddToCart': { firstButton: { freeRest: '1 741' }, isInCart: false, toCart: {} },
    'state-webBestSeller': { count: '11', modalLink: '/modal/otherOffersFromSellers?product_id=1',
      textRs: [{ content: 'от 9 990 ₽' }] },
    'state-webDescription': {
      richAnnotationJson: JSON.stringify({
        content: [
          { widgetName: 'paragraph', text: 'Описание носков из хлопка 90 процентов' },
          { widgetName: 'list', content: [{ text: 'Состав: хлопок 90%' }] },
        ],
        version: 0.3,
      }),
    },
  };

  let html = '<!DOCTYPE html><html><body>';
  html += '<h1>Носки Челны Текстиль хлопок 90%</h1>';
  html += '<div data-widget="webPrice"><span>12 261 ₽</span><span>11 789 ₽</span></div>';
  html += '<div data-state=\'' + JSON.stringify({ price: '9 999 ₽', cardPrice: '8 888 ₽' }) + '\'></div>';
  html += '<a href="https://www.ozon.ru/hashtag/noski/">#носки</a>';
  html += '<a href="https://www.ozon.ru/hashtag/noski-muzhskie/">#носки_мужские</a>';
  for (const k of Object.keys(states)) {
    html += '<script type="application/json" data-state="' + k + '">'
          + JSON.stringify(states[k]) + '</script>';
  }
  html += '</body></html>';
  return html;
}

async function main() {
  section('完整 PDP：价格体系');
  {
    const r = run(fullPage());
    assert(r.ok === true, '完整页面应 ok=true');
    eq(r.sku, '1307967622', 'SKU 取自 webGallery / URL');
    eq(r.price.black, 12261, '黑标价 = webPrice.price，千分位空格需剔除');
    eq(r.price.green, 11789, '绿标价 = webPrice.cardPrice');
    eq(r.price.original, 29789, '原价 = webPrice.originalPrice');
    eq(r.price.blackCurrency, 'RUB', '币种按 ₽ 识别为 RUB');
    eq(r.price.greenInferred, false, '黑绿两价都存在时不应推断');
    eq(r.price.isAvailable, true, 'isAvailable 应为 true');
    eq(r.price.wallet, null, '钱包价无源时应为 null 而非 0');
  }

  section('完整 PDP：卖家 / 库存 / 发货模式 / 跟卖');
  {
    const r = run(fullPage());
    eq(r.seller.name, 'Челны-Текстиль', '卖家名取自 sellerCell.centerBlock.title.text');
    eq(r.seller.link, 'https://www.ozon.ru/seller/chelny-tekstil/', '卖家链接取自 common.action.link');
    eq(r.seller.id, 1437687, '卖家 ID 取自 params.sellerId');
    eq(r.stock.freeRest, 1741, '库存取自 webAddToCart.firstButton.freeRest');
    eq(r.follow.count, 11, '跟卖人数');
    eq(r.follow.minPrice, 9990, '跟卖最低价取自 textRs 首个含数字项');
    eq(r.follow.minPriceCurrency, 'RUB', '跟卖最低价币种');
  }

  section('完整 PDP：销售统计（paginator.detail_info）');
  {
    const r = run(fullPage());
    eq(r.sales.soldCount, 12345, '月销量 sold_count');
    eq(r.sales.soldSum, 67890123, '销售额 sold_sum');
    eq(r.sales.gmvSum, 89900000, 'GMV gmv_sum');
    eq(r.sales.avgPrice, 728, '均价 avg_price —— 此前完全缺失');
    eq(r.sales.sessionCount, 234567, '会话数 session_count —— 此前完全缺失');
    eq(r.sales.convToCart, 12.5, '加购转化 conv_to_cart_pdp');
    eq(r.sales.convToOrder, 3.4, '下单转化 conv_view_to_order —— 此前完全缺失');
    eq(r.sales.discount, 15, '折扣 discount');
    eq(r.sales.createDate, '15.03.2023', '首次上架日期 create_date —— 此前完全缺失');
    eq(r.sales.lunchDate, '20.03.2023', '上架日期 lunch_date');
  }

  section('完整 PDP：面包屑 / 标签 / 富文本 / 视频封面');
  {
    const r = run(fullPage());
    eq(r.breadcrumbs.length, 2, '面包屑应剔除 Главная 与 Озон，保留 2 级');
    eq(r.breadcrumbs[0].title, 'Одежда', '面包屑第一级');
    eq(r.breadcrumbs[1].categoryId, 36563, '面包屑类目 ID 从链接尾部解析');
    eq(r.hashtags.length, 2, '主题标签应取到 2 个');
    eq(r.hashtags[0], 'носки', '标签去掉 # 前缀');
    assert(r.rich.blocksJson.length > 0, '富文本 blocksJson 应有内容');
    assert(r.rich.text.indexOf('хлопок 90') >= 0, '富文本纯文本应含原文内容');
    eq(r.videos.length, 1, '视频数量');
    eq(r.videos[0].url, 'https://v-1.ozone.ru/vod/video.mp4', '视频 URL');
    eq(r.videos[0].cover, 'https://ir.ozone.ru/s3/multimedia-c/wc1000/cover.jpg', '视频封面应升级到 wc1000');
  }

  section('变体：按 SKU 跨维度去重并聚合规格值');
  {
    const r = run(fullPage());
    eq(r.variants.length, 2, '同一 SKU 出现在两个维度，应去重为 2 个变体');
    const v1 = r.variants.filter(v => v.sku === '111')[0];
    assert(!!v1, '应存在 SKU 111 的变体');
    eq(v1.price, 1200, '变体价格');
    eq(v1.availability, 'inStock', '变体可用性');
    eq(v1.active, true, '变体激活态');
    eq(v1.coverImage, 'https://ir.ozone.ru/s3/multimedia-x/wc1000/c1.jpg', '变体封面图升级 wc1000');
    eq(v1.aspectValues['Цвет'], 'Черный', '维度一规格值');
    eq(v1.aspectValues['Размер'], '41-44', '维度二规格值应聚合到同一变体');
    eq(v1.link, 'https://www.ozon.ru/product/a-111/', '相对链接应补全为绝对 URL');
    eq(r.variantDimensions.length, 2, '变体维度数');
    eq(v1.blackPrice, 1200, '变体黑标价 = data.price');
    eq(v1.cardPrice, 1100, '变体实际售价(Ozon 卡价) = data.cardPrice');
    eq(v1.originalPrice, 1500, '变体划线价 = data.originalPrice');
    eq(v1.weightG, 1200, '变体重量：1.2 кг → 1200 г');
    eq(v1.lengthMm, 120, '变体长：12 см → 120 мм');
    eq(v1.widthMm, 150, '变体宽：15 см → 150 мм');
    eq(v1.heightMm, 110, '变体高：11 см → 110 мм');
    const v2 = r.variants.filter(v => v.sku === '222')[0];
    eq(v2.cardPrice, null, '未下发卡价的变体应保留 null 而非补 0');
    eq(v2.weightG, null, '未下发重量的变体应保留 null，供子页补采兜底');
  }

  section('降级：缺 webPrice 时从可见价文本推导黑/绿价');
  {
    const html = '<!DOCTYPE html><html><body>'
      + '<div data-widget="webPrice"><span>911 ₽</span><span>820 ₽</span></div>'
      + '<script data-state="state-webGallery">' + JSON.stringify({ sku: '999' }) + '</script>'
      + '</body></html>';
    const r = run(html);
    eq(r.ok, true, '有任一 widget 即 ok');
    eq(r.price.black, 911, '可见价取大值作黑标');
    eq(r.price.green, 820, '可见价取小值作绿标');
    eq(r.price.greenInferred, false, '两价齐全不标记推断');
  }

  section('降级：只有 cardPrice 时用绿价补齐黑价（绿价本身未推断）');
  {
    const html = '<!DOCTYPE html><html><body>'
      + '<script data-state="state-webPrice">' + JSON.stringify({ cardPrice: '1 000 ₽' }) + '</script>'
      + '</body></html>';
    const r = run(html);
    eq(r.price.green, 1000, '绿价取 cardPrice');
    eq(r.price.black, 1000, '无 black 时回落到 green');
    eq(r.price.greenInferred, false, '绿价是真实数据，不应标记推断');
  }

  section('降级：只有黑价时绿价由黑价推断');
  {
    const html = '<!DOCTYPE html><html><body>'
      + '<script data-state="state-webPrice">' + JSON.stringify({ price: '2 300 ₽' }) + '</script>'
      + '</body></html>';
    const r = run(html);
    eq(r.price.black, 2300, '黑标价');
    eq(r.price.green, 2300, '缺绿价时用黑价补齐');
    eq(r.price.greenInferred, true, '应标记绿价为推断值');
  }

  section('降级：绿价高于黑价时修正为黑价并标记推断');
  {
    const html = '<!DOCTYPE html><html><body>'
      + '<script data-state="state-webPrice">'
      + JSON.stringify({ price: '500 ₽', cardPrice: '900 ₽' }) + '</script>'
      + '</body></html>';
    const r = run(html);
    eq(r.price.black, 500, '黑标价');
    eq(r.price.green, 500, '异常绿价应被修正为黑价');
    eq(r.price.greenInferred, true, '修正后标记推断');
  }

  section('降级：data-state 属性自身承载 JSON（无 widget 名）');
  {
    const html = '<!DOCTYPE html><html><body>'
      + '<div data-state=\'' + JSON.stringify({ price: '2 500 ₽', isAvailable: true }) + '\'></div>'
      + '</body></html>';
    const r = run(html);
    eq(r.ok, true, '属性形态也应识别');
    eq(r.price.black, 2500, '从属性 JSON 取到价格');
  }

  section('域名币种兜底：ozon.kz → KZT');
  {
    const html = '<!DOCTYPE html><html><body>'
      + '<script data-state="state-webPrice">' + JSON.stringify({ price: '5 000' }) + '</script>'
      + '</body></html>';
    const r = run(html, 'https://www.ozon.kz/product/test-1/');
    eq(r.price.black, 5000, '无符号价格也能解析');
    eq(r.price.blackCurrency, 'KZT', 'ozon.kz 域名应兜底为 KZT');
  }

  section('发货模式：从全页 state 文本按 FBO > rFBS > FBS 判别');
  {
    const html = '<!DOCTYPE html><html><body>'
      + '<script data-state="state-x">' + JSON.stringify({ deliveryMode: 'rFBS', note: 'доставка FBO завтра' }) + '</script>'
      + '</body></html>';
    const r = run(html);
    eq(r.shippingMode, 'FBO', 'FBO 优先级最高');
  }

  section('空页面：返回 empty 交由调用方重试');
  {
    const r = run('<html><body>no data-state</body></html>');
    eq(r.ok, false, '无 data-state 应判 empty');
    eq(r.reason, 'empty', 'reason 应为 empty');
  }

  section('真实 widgetStates 样例：字段路径与真机一致（MICHELIN 轮胎 SKU 2454320458）');
  {
    const fx = REAL_SAMPLE.widgetStates || {};
    let html = '<!DOCTYPE html><html><body><h1>MICHELIN Motorcycle Tire</h1>';
    for (const k of Object.keys(fx)) {
      const v = typeof fx[k] === 'string' ? fx[k] : JSON.stringify(fx[k]);
      html += '<script type="application/json" data-state="state-' + k + '">' + v + '</script>';
    }
    html += '</body></html>';
    const r = run(html, 'https://www.ozon.ru/product/michelin-road-6-2454320458/');

    assert(r.ok === true, '真实样例应解析成功');
    eq(r.sku, '2454320458', 'SKU 取自 webGallery');
    eq(r.price.black, 12261, '黑标价 = webPrice.price');
    eq(r.price.green, 11789, '绿标价 = webPrice.cardPrice');
    eq(r.price.original, 29789, '原价 = webPrice.originalPrice');
    eq(r.price.greenInferred, false, '真实两价齐全不应推断');
    eq(r.price.isAvailable, true, 'isAvailable');
    // 关键防错：webCurrentSeller.header.title 是「商店」这类 UI 标题，不能当成卖家名。
    eq(r.seller.name, 'YILIAN4', '卖家名应取 webStickyProducts.seller.name（而非「商店」UI 标题）');
    eq(r.seller.link, 'https://www.ozon.ru/seller/yilian4/', '卖家店铺链接');
    // 品牌：Ozon 属性 ID 85，跨类目固定，是轨道 A 唯一可自动提交的属性来源。
    eq(r.brand.name, 'MICHELIN', '品牌名取自 webBrand.content.title');
    eq(r.brand.id, 30315461, '品牌实体 ID 取自 /brand/<slug>-<id>/ 链接');
    // 防错：webBrand.params.title 是「Оригинал」这类 UI 文案，不能当品牌名。
    assert(r.brand.name !== 'Оригинал', '不得把 webBrand.params.title 的 UI 文案当品牌');
    eq(r.follow.count, 93, '跟卖数取自 webBestSeller.count');
    eq(r.follow.minPrice, 10595, '跟卖最低价取自 textRs');
    eq(r.stock.freeRest, 800, '库存取自 webAddToCart.firstButton.freeRest');
    assert(r.breadcrumbs.length >= 3, '面包屑应解析出多级类目');
    eq(r.breadcrumbs[0].title, '中国商品', '面包屑第一级');
    // 该样例不含 webAspects/paginator.detail_info/hashtags，应安全为空而非报错。
    eq(r.variants.length, 0, '样例无 webAspects，变体应为空数组');
    eq(r.sales.soldCount, null, '样例无 detail_info，销售统计应为 null');
  }

  {
    // —— 新增：description / characteristics / type_id / vat / 单位提取 ——
    section('description + characteristics + type_id/vat/单位（补齐缺失字段）');
    const states = {
      'state-webCharacteristics': {
        characteristics: [
          { name: 'Тип', values: [{ text: 'Кружка' }] },
          { name: 'Материал', values: [{ text: 'Керамика' }] },
          { name: 'Вес', values: [{ text: '350 г' }] },
          { name: 'Размеры', values: [{ text: '10 x 10 x 12 см' }] },
          { name: 'Страна производства', values: [{ text: 'Китай' }] },
        ],
      },
      'state-webDescription': { description: 'Керамическая кружка для чая, объём 350 мл.' },
    };
    const html = `<html><body>${Object.entries(states).map(([k, v]) =>
      `<script data-state="${k}">${JSON.stringify(v)}</script>`
    ).join('')}</body></html>`;
    const r = run(html, 'https://www.ozon.ru/product/kruzhka-123456/');
    assert(r.ok === true, '特性样例应解析成功');
    assert(r.description.length > 10, 'description 应取自 webDescription.description');
    assert(Array.isArray(r.characteristics) && r.characteristics.length >= 5, 'characteristics 应解析出 >=5 条');
    const material = r.characteristics.find(c => /Материал/i.test(c.name));
    assert(material && /Керамика/i.test(material.value), '特性「材料」应解析出值');
    assert(r.weightUnit === 'g', '重量单位应从「350 г」识别为 g');
    assert(r.dimensionUnit === 'cm', '尺寸单位应从「см」识别为 cm');
  }

  {
    // —— JSON-LD description 兜底 ——
    section('JSON-LD Product.description 兜底');
    const ld = {
      '@context': 'https://schema.org',
      '@type': 'Product',
      'sku': '999',
      'name': 'Test',
      'description': 'Это длинное описание товара на русском языке, которое должно быть извлечено как резервный источник описания.',
      'offers': { '@type': 'Offer', 'url': 'https://www.ozon.ru/product/test-999/' },
    };
    const html = `<html><body><script type="application/ld+json">${JSON.stringify(ld)}</script></body></html>`;
    const r = run(html, 'https://www.ozon.ru/product/test-999/');
    assert(r.ok === true, 'JSON-LD 样例应解析成功');
    assert(/описание товара/i.test(r.description), 'description 应回退到 JSON-LD Product.description');
  }

  console.log('\n----------------------------------------');
  console.log(`通过 ${passed} 项，失败 ${failed} 项`);
  if (failed > 0) {
    fails.forEach(f => console.log('  - ' + f));
    process.exit(1);
  }
}

main();
