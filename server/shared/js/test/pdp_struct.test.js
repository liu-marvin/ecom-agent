// 「Ozon PDP 结构化补全」探针的 fixture 测试（Node + jsdom，离线可跑）。
//
// 运行：node server/shared/js/test/pdp_struct.test.js
//
// 覆盖两类数据：
//   1) fixtures/ozon_pdp_widgets_sample.json —— 真实 Ozon widgetStates 快照，
//      用于验证「字段路径」没写错（品牌 id、图集、货号）；
//   2) 合成 widget —— 验证规格归一化（重量/尺寸单位换算）、条码、富文本描述解析。
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

const SRC = fs.readFileSync(path.join(__dirname, '..', 'ozon_pdp_struct.js'), 'utf8');
const REAL = JSON.parse(
  fs.readFileSync(path.join(__dirname, 'fixtures', 'ozon_pdp_widgets_sample.json'), 'utf8')
);

let passed = 0;
let failed = 0;

function assert(cond, msg) {
  if (cond) {
    passed++;
  } else {
    failed++;
    console.error('  ✗ ' + msg);
  }
}

function eq(actual, expected, msg) {
  assert(
    JSON.stringify(actual) === JSON.stringify(expected),
    `${msg}（期望 ${JSON.stringify(expected)}，实际 ${JSON.stringify(actual)}）`
  );
}

function section(name) {
  console.log('\n# ' + name);
}

// 把 widgetStates 渲染成探针能读到的 SSR 形态：<script data-state="state-<key>">{...}</script>
function htmlFromStates(states) {
  const parts = Object.keys(states).map((k) => {
    const raw = typeof states[k] === 'string' ? states[k] : JSON.stringify(states[k]);
    return `<script data-state="state-${k}">${raw}</script>`;
  });
  return `<!doctype html><html><body>${parts.join('')}</body></html>`;
}

async function runProbe(html, pageUrl) {
  const dom = new JSDOM(html, {
    runScripts: 'outside-only',
    url: pageUrl || 'https://www.ozon.ru/product/test-2454320458/',
  });
  dom.window.__OZON_PDP_STRUCT_OFFLINE__ = true;
  const result = await dom.window.eval(SRC);
  return { result, api: dom.window.__OZON_PDP_STRUCT__ };
}

(async function main() {
  section('真实 widgetStates：品牌 / 图集 / 货号');
  {
    const { result } = await runProbe(htmlFromStates(REAL.widgetStates));
    assert(result.ok === true, '探针应返回 ok');
    eq(result.brand.name, 'MICHELIN', '品牌名取 webBrand.content.title');
    eq(result.brand.id, 30315461, '品牌实体 ID 从 /brand/<slug>-<id>/ 解析');
    eq(result.sku, '2454320458', 'sku 取 webGallery.sku');
    eq(result.article, '2454320458', '货号取 webDetailSKU.copyText');
    assert(
      result.images.length >= 7,
      `图集应整体收集（实得 ${result.images.length} 张）`
    );
    assert(
      result.images[0] === 'https://ir-20.ozonstatic.cn/s3/multimedia-1-n/8479103567.jpg',
      'coverImage 应作为首图'
    );
    eq(result.title, 'MICHELIN Motorcycle Tire摩托车轮胎120/70 R17 58 W Front', '标题取 webProductHeading');
    // 该样例商品无描述/特性 → 必须如实标记缺失，而不是伪造内容
    assert(result.diag.missing.includes('description'), '缺描述应写入 diag.missing');
    assert(result.diag.missing.includes('characteristics'), '缺特性应写入 diag.missing');
  }

  section('合成 widget：规格归一化 + 条码');
  {
    const chars = {
      characteristics: [
        { name: 'Вес товара, г', value: '120' },
        { name: 'Размер упаковки', value: '12 x 15 x 11 см' },
        { name: 'Штрихкод', value: '4601234567890' },
        { name: 'Материал', value: 'пластик' },
      ],
    };
    const states = {
      'webCharacteristics-1-default-1': JSON.stringify(chars),
      'webGallery-1-default-1': JSON.stringify({
        sku: '111',
        coverImage: 'https://cdn/a.jpg',
        images: [{ src: 'https://cdn/a.jpg' }, { src: 'https://cdn/b.jpg' }],
      }),
      'webBrand-1-default-1': JSON.stringify({
        content: { title: { text: [{ content: 'NoName' }] }, description: { content: '品牌' } },
        link: '/brand/noname-777/?x=1',
      }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    eq(result.specs.weightG, 120, '重量 г 原样保留');
    eq(result.specs.lengthMm, 120, '12 см → 120 mm');
    eq(result.specs.widthMm, 150, '15 см → 150 mm');
    eq(result.specs.heightMm, 110, '11 см → 110 mm');
    eq(result.barcode, '4601234567890', '条码取特性里的 Штрихкод');
    eq(result.brand.id, 777, '品牌 id 解析');
    eq(result.images.length, 2, '图集去重（cover 与 images[0] 同图）');
    assert(
      result.characteristics.some((c) => c.name === 'Материал' && c.value === 'пластик'),
      '特性应完整保留（材料）'
    );
  }

  section('品牌校验：webBrand 被复用成「Оригинал」时不得当成品牌');
  {
    const states = {
      'webBrand-1-default-1': JSON.stringify({
        content: { title: { text: [{ content: 'Оригинал' }] }, description: { content: { text: [{ content: 'Оригинальный товар' }] } } },
        link: '/brand/x-1/',
      }),
      'webGallery-1-default-1': JSON.stringify({ sku: '1', images: [{ src: 'https://cdn/a.jpg' }] }),
      'webCharacteristics-1-default-1': JSON.stringify({
        characteristics: [{ name: 'Бренд', value: 'Acme' }],
      }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    eq(result.brand.name, 'Acme', 'description 不含「品牌」时回落到特性 Бренд');
  }

  section('富文本描述：richAnnotationJson 文本 + 图片');
  {
    const rich = { content: [{ type: 'text', content: 'Проектор 100 ml' }, { type: 'image', src: 'https://cdn/d.jpg' }] };
    const states = {
      'webDescription-1-default-1': JSON.stringify({ richAnnotationJson: JSON.stringify(rich) }),
      'webGallery-1-default-1': JSON.stringify({ sku: '2', images: [{ src: 'https://cdn/a.jpg' }] }),
      'webCharacteristics-1-default-1': JSON.stringify({ characteristics: [{ name: 'Тип', value: 'Проектор' }] }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    assert(result.description.includes('Проектор 100 ml'), `描述文本应解析出来（实得 "${result.description}"）`);
    assert(result.descriptionHtml.includes('<img src="https://cdn/d.jpg"'), '富内容图片应进 HTML');
    assert(result.richJson.includes('richAnnotationJson') === false && result.richJson.length > 0, 'richJson 应为内层 JSON');
  }

  section('富文本描述：roll/raShowcase 轮播块不得混入描述文本');
  {
    // 真实事故（2026-11-04）：富内容块的 widgetName='raShowcase'、align/color 等配置值
    // 被兜底遍历当成正文，导致每段正文之间都插了一行 raShowcase。
    // 真实结构：{blocks:[{img, imgLink, text:{align,color,content[]}}], type:'roll', widgetName:'raShowcase'}
    const rich = {
      content: [
        { blocks: [{ img: { alt: '', src: 'https://cdn/banner.jpg' }, imgLink: '' }], type: 'roll', widgetName: 'raShowcase' },
        {
          blocks: [{ img: { src: 'https://cdn/pic.jpg' }, imgLink: '', reverse: false,
            text: { align: 'left', color: 'color1', content: ['Созданы по уникальной технологии'] } }],
          type: 'roll', widgetName: 'raShowcase',
        },
      ],
    };
    const states = {
      'webDescription-1-default-1': JSON.stringify({ richAnnotationJson: JSON.stringify(rich) }),
      'webGallery-1-default-1': JSON.stringify({ sku: '2', images: [{ src: 'https://cdn/a.jpg' }] }),
      'webCharacteristics-1-default-1': JSON.stringify({ characteristics: [{ name: 'Тип', value: 'Проектор' }] }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    assert(result.description.includes('Созданы по уникальной технологии'), 'roll 块内的正文应保留');
    for (const junk of ['raShowcase', 'roll', 'left', 'color1']) {
      assert(!result.description.includes(junk), `描述不得混入配置值「${junk}」（实得 "${result.description}"）`);
    }
    assert(result.descriptionHtml.includes('https://cdn/banner.jpg'), 'roll 块内图片应进 HTML');
    assert(!result.descriptionHtml.includes('raShowcase'), 'HTML 不得混入配置值');
  }

  section('标签：webHashtags 真实结构是 badges[].text，不是 tags[]');
  {
    // 真实事故：Ozon 的 webHashtags 下发 {"badges":[{"text":"#новогоднийчехол",...}]}，
    // 早期按 tags/hashtags/items 找键，导致标签恒为空。
    const states = {
      'webGallery-1-default-1': JSON.stringify({ sku: '1', images: [{ src: 'https://cdn/a.jpg' }] }),
      'webHashtags-1-pdpPage2column-2': JSON.stringify({
        badges: [
          { text: '#новогоднийчехол', size: 'SIZE_600', common: { action: { link: '/search/?text=%23новогоднийчехол' } } },
          { text: '#чехолнастул', size: 'SIZE_600' },
          { text: '#чехолнастул', size: 'SIZE_600' },
        ],
      }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    eq(result.hashtags.length, 2, '重复标签去重');
    eq(result.hashtags[0], 'новогоднийчехол', '去掉 # 前缀');
    assert(result.hashtags.includes('чехолнастул'), '标签内容完整');
  }

  section('类目：面包屑取最深一级 + 品牌筛选段不算类目层级');
  {
    const states = {
      'webGallery-1-default-1': JSON.stringify({ sku: '1', images: [{ src: 'https://cdn/a.jpg' }] }),
      'breadCrumbs-1-default-1': JSON.stringify({
        breadcrumbs: [
          { text: '住宅和花园', link: '/category/dom-i-sad-14500/' },
          { text: '餐具和厨房用具', link: '/category/posuda-i-kuhonnye-prinadlezhnosti-14501/' },
          { text: '厨具', link: '/category/kuhonnye-prinadlezhnosti-30711/' },
          { text: '刨丝器和切碎器', link: '/category/terki-i-izmelchiteli-19010/' },
          // 品牌筛选段：同一类目下追加 /molti-77520534/，不能当成新的类目层级
          { text: 'molti', link: '/category/terki-i-izmelchiteli-19010/molti-77520534/' },
        ],
      }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    eq(result.category.name, '刨丝器和切碎器', '类目名取最深一级（非筛选）');
    eq(result.category.siteCategoryId, 19010, '站点类目 id 取最深一级');
    eq(result.category.pathNames.length, 4, '品牌筛选段不进类目链');
    eq(result.category.crumbs[4].refine, true, '品牌筛选段应标记 refine');
  }

  section('纯图型描述：文字为空但图片必须收进 descriptionImages');
  {
    // 真实事故（Apple Watch）：webDescription 同时下发两个 widget，
    // 第一个是「去特性」指针块，第二个才是真富内容；且正文只有图片没有文字。
    const rich = {
      content: [
        { type: 'image', src: 'https://cdn/desc1.jpg' },
        { type: 'image', src: 'https://cdn/desc2.jpg' },
        { type: 'roll', widgetName: 'raShowcase', blocks: [{ img: 'https://cdn/desc3.jpg' }] },
      ],
    };
    const states = {
      'webGallery-1-default-1': JSON.stringify({ sku: '1', images: [{ src: 'https://cdn/a.jpg' }] }),
      // 指针块（先出现，不能选中它）
      'webDescription-1-pdpPage2column-2': JSON.stringify({
        characteristics: [{ title: 'Комплектация', content: 'кабель' }],
        params: { descriptionMode: 'characteristics' },
      }),
      // 真富内容（纯图片）
      'webDescription-2-pdpPage2column-2': JSON.stringify({
        richAnnotationJson: JSON.stringify(rich),
      }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    eq(result.description, '', '纯图型描述不应有文字');
    eq(result.descriptionImages.length, 3, '三张描述图都要收到');
    assert(result.descriptionImages.includes('https://cdn/desc3.jpg'), 'roll 块里的 img 也要收');
    assert(result.richJson.length > 0, '富内容 JSON 应保留');
  }

  section('变体：aspect 维度拆成 color_name / size 列');
  {
    const states = {
      'webGallery-1-default-1': JSON.stringify({ sku: '1', images: [{ src: 'https://cdn/a.jpg' }] }),
      'webCharacteristics-1-default-1': JSON.stringify({ characteristics: [{ name: 'Тип', value: 'Часы' }] }),
      'webAspects-1-default-1': JSON.stringify({
        aspects: [
          { aspectName: 'Цвет', variants: [{ sku: '101', data: { searchableText: 'чёрный', coverImage: 'https://cdn/c.jpg' } }] },
          { aspectName: 'Размер циферблата', variants: [{ sku: '102', data: { searchableText: '40mm' } }] },
        ],
      }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    eq(result.variants.length, 2);
    eq(result.variants[0].color_name, 'чёрный', 'Цвет → color_name');
    eq(result.variants[1].size, '40mm', 'Размер → size');
    eq(result.variants[0].name, 'Цвет: чёрный', '原始组合名保留');
  }

  section('变体：新版 PDP 用 webAspects 选择器下发子 SKU');
  {
    const states = {
      'webGallery-1-default-1': JSON.stringify({ sku: '100', images: [{ src: 'https://cdn/a.jpg' }] }),
      'webCharacteristics-1-default-1': JSON.stringify({ characteristics: [{ name: 'Тип', value: 'Картина' }] }),
      'webAspects-1-default-1': JSON.stringify({
        aspects: [{
          aspectName: 'Длина, см',
          aspectKey: 'Length',
          variants: [
            { sku: '200', data: { searchableText: '15', coverImage: 'https://cdn/v15.jpg' } },
            { sku: '201', data: { searchableText: '20', coverImage: 'https://cdn/v20.jpg' } },
          ],
        }],
      }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    eq(result.variants.length, 2, '应从 webAspects 取出 2 个变体');
    eq(result.variants[0].sku, '200', '变体 sku 取 variants[].sku');
    eq(result.variants[0].name, 'Длина, см: 15', '变体名 = 维度名 + 取值');
    eq(result.variants[1].image, 'https://cdn/v20.jpg', '变体图取 data.coverImage');
  }

  section('六个变体按货号独立取价，不串用主商品、卡价或相邻行');
  {
    const states = {
      webGallery: { sku: '101', images: [{src:'a'}] },
      webPrice: {price:'1 352,23 ₽', originalPrice:'1 550 ₽', cardPrice:'990 ₽'},
      webVariant: {variants: [{sku:'101'}, {sku:'102', price:'910 ₽'}, {sku:'103'}]},
      webAspects: {aspects:[{variants:[
        {sku: '103', data:{price:{units:880,nanos:500000000},originalPrice:'980 ₽'}},
        {sku: '102', data:{oldPrice:1200}},
        {data:{sku:'104',price:'1 099 ₽',originalPrice:900}},
        {sku:'105',data:{price:750}},
        {sku:'106',data:{price:'¥50',cardPrice:899}}
      ]}]}
    };
    const {result} = await runProbe(htmlFromStates(states));
    eq(result.variants.map(v=>[v.sku,v.price,v.old_price]),[
      ['101',1352.23,1550], ['102',910,1200], ['103',880.5,980],
      ['104',1099,null], ['105',750,null], ['106',null,null]
    ], '合并不同组件中同一 SKU 的价格');
  }

  section('缺价单独补采：拒绝跳转到其他商品的价格');
  {
    const states = {
      webGallery:{sku:'100',images:[{src:'a'}]}, webCharacteristics:{}, webBrand:{},
      webPrice:{price:999}, webVariant:{variants:[{sku:'201'},{sku:'202'}]}
    };
    const dom = new JSDOM(htmlFromStates(states), {runScripts:'outside-only',url:'https://www.ozon.ru/product/test-100/'});
    dom.window.fetch = async url => ({
      ok:true, json: async () => ({widgetStates:{
        webGallery:{sku:decodeURIComponent(url).includes('/201/')?'201':'100'},
        webPrice:{price:300, originalPrice:450}
      }})
    });
    const result=await dom.window.eval(SRC);
    eq(result.variants.map(v=>[v.price,v.old_price]),[[300,450],[null,null]],'只接受同一 SKU');
    dom.window.close();
  }

  section('完整特性：characteristics[0].short/long 双层结构');
  {
    const full = {
      totalCount: 12,
      characteristics: [{
        short: [
          { key: 'Type', name: 'Тип', values: [{ text: 'Декоративная табличка' }] },
          { key: 'Weight', name: 'Вес товара, г', values: [{ text: '124' }] },
        ],
        long: [
          { key: 'Material', name: 'Материал', values: [{ text: 'Бакелит' }] },
          { key: 'Country', name: 'Страна-изготовитель', values: [{ text: 'Россия' }] },
          { key: 'PurposeFurniture', name: 'Назначение (помещение)', values: [{ text: 'Для дома' }, { text: 'Для офиса' }] },
        ],
      }],
    };
    const states = {
      'webGallery-1-default-1': JSON.stringify({ sku: '1', images: [{ src: 'https://cdn/a.jpg' }] }),
      'webCharacteristics-1-pdpPage2column-2': JSON.stringify(full),
    };
    const { result } = await runProbe(htmlFromStates(states));
    eq(result.characteristics.length, 5, 'short + long 全部收起');
    assert(
      result.characteristics.some((c) => c.name === 'Материал' && c.value === 'Бакелит'),
      'long 段特性（材料）必须收进来'
    );
    eq(
      result.characteristics.find((c) => c.name === 'Назначение (помещение)').value,
      'Для дома, Для офиса',
      '多值特性用逗号连接'
    );
    eq(result.specs.weightG, 124, '重量从完整特性解析');
  }

  section('无描述商品：webDescription 只是「去特性」指针块，必须判空');
  {
    const states = {
      'webGallery-1-default-1': JSON.stringify({ sku: '1', images: [{ src: 'https://cdn/a.jpg' }] }),
      'webCharacteristics-1-default-1': JSON.stringify({ characteristics: [{ short: [{ name: 'Тип', values: [{ text: 'Картина' }] }] }] }),
      'webDescription-1-pdpPage2column-2': JSON.stringify({
        characteristics: [{ title: 'Комплектация', content: 'Тонкий джутовый шнур' }],
        lexemes: { externalDescriptionText: 'Читать далее' },
        params: { descriptionMode: 'characteristics', anchor: 'section-description' },
      }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    eq(result.description, '', '指针块不得写进商品描述');
    assert(result.diag.missing.includes('description'), '应标记描述缺失');
  }

  section('无 widget 状态');
  {
    const { result } = await runProbe('<!doctype html><html><body></body></html>');
    eq(result.ok, false, '无数据必须 ok:false');
    eq(result.reason, 'no-widget-state', 'reason 标明原因，便于日志分诊');
  }

  section('URL 归一化：从 /reviews/ 等 PDP 子页也能还原出商品主路径');
  {
    // 评论采集会把窗口导航到 /reviews/，此时拿 location.pathname 直接请求 composer
    // 会拿到评论页的 widgetStates（无 webGallery/webCharacteristics）→ PDP 字段全空。
    const cases = [
      ['https://www.ozon.ru/product/apple-watch-1147962750/reviews/', '/product/apple-watch-1147962750/'],
      ['https://www.ozon.ru/product/apple-watch-1147962750/reviews/?page=2', '/product/apple-watch-1147962750/'],
      ['https://www.ozon.ru/product/apple-watch-1147962750/questions/', '/product/apple-watch-1147962750/'],
      ['https://www.ozon.ru/product/1147962750/', '/product/1147962750/'],
      ['https://www.ozon.ru/product/1147962750', '/product/1147962750/'],
    ];
    for (const [pageUrl, expected] of cases) {
      const { api } = await runProbe('<!doctype html><html><body></body></html>', pageUrl);
      eq(api.productPath(), expected, `productPath(${pageUrl})`);
    }
  }

  section('descriptionMode=characteristics：多行配置清单应作为描述采集（单行指针仍判空）');
  {
    // 用户实测商品（аккумуляторный кусторез 6496316288）：Ozon 把详情正文放进
    // webDescription.characteristics[].content（多行「– 1 шт」清单），无 richAnnotationJson。
    // 此前整段丢失 → 编辑器「采集描述」/「JSON 富内容」恒空。
    const multi = 'Секатор садовый аккумуляторный – 1 шт\nПила цепная – 1 шт\nАккумулятор 21 V – 2 шт.';
    const states = {
      'webGallery-1-default-1': JSON.stringify({ sku: '1', images: [{ src: 'https://cdn/a.jpg' }] }),
      'webDescription-1-pdpPage2column-2': JSON.stringify({
        characteristics: [{ title: '配套', content: multi }],
        params: { descriptionMode: 'characteristics' },
      }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    assert(result.description.includes('Секатор садовый'), '多行配置清单应写入描述');
    assert(result.description.includes('Аккумулятор 21 V'), '清单末行也要保留');
    assert(result.descriptionHtml.includes('<br/>'), '多行应以 <br/> 保留换行');
  }
  {
    // 回归：单行短文案仍是指针块，不得写进描述（沿用既有判空语义）。
    const states = {
      'webGallery-1-default-1': JSON.stringify({ sku: '1', images: [{ src: 'https://cdn/a.jpg' }] }),
      'webDescription-1-pdpPage2column-2': JSON.stringify({
        characteristics: [{ title: 'Комплектация', content: 'Тонкий джутовый шнур' }],
        params: { descriptionMode: 'characteristics' },
      }),
    };
    const { result } = await runProbe(htmlFromStates(states));
    eq(result.description, '', '单行指针仍判空，不得污染描述');
  }

  console.log(`\n${failed === 0 ? '✅' : '❌'} passed=${passed} failed=${failed}`);
  process.exit(failed === 0 ? 0 : 1);
})();
