// 在 Node + jsdom 下运行 Ozon 探针的 fixture 测试（无需启动浏览器）。
// 通过 dom.window.eval(probeSource) 在页面上下文执行探针（detail 为同步 IIFE，
// reviews 为 async IIFE 返回 Promise），验证图片 / 描述 / 评论的健壮性修复。
//
// 运行：node server/shared/js/test/probe.test.js
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

const DETAIL_SRC = fs.readFileSync(
  path.join(__dirname, '..', 'extract_ozon_detail.js'), 'utf8'
);
const REVIEWS_SRC = fs.readFileSync(
  path.join(__dirname, '..', 'extract_ozon_reviews.js'), 'utf8'
);

let passed = 0;
let failed = 0;
const fails = [];

function assert(cond, msg) {
  if (cond) { passed++; }
  else { failed++; fails.push(msg); console.error('  ✗ ' + msg); }
}
function section(name) { console.log('\n# ' + name); }

function makeDom(html, setup) {
  const dom = new JSDOM(html, { runScripts: 'outside-only', url: 'https://www.ozon.ru/' });
  if (setup) setup(dom.window);
  return dom;
}

async function runDetail(html, setup) {
  const dom = makeDom(html, setup);
  return dom.window.eval(DETAIL_SRC);
}
async function runReviews(html, setup) {
  const dom = makeDom(html, setup);
  return dom.window.eval(REVIEWS_SRC); // async IIFE -> Promise
}

async function main() {
  // -------------------------------------------------------------------------
  section('detail: gallery 专用结构优先，排除 UI 图标/logo');
  {
    const html = `
    <header>
      <img src="https://www.ozon.ru/assets/logo.svg" alt="logo">
      <img src="https://ozon-st.cdn.ozon.ru/s3/icon-cart.png" class="icon">
    </header>
    <div data-widget="webProductGallery">
      <img src="https://ozon-st.cdn.ozon.ru/s3/multimedia-1-c/aa11.jpg" class="gallery-img">
      <img src="https://ozon-st.cdn.ozon.ru/s3/multimedia-1-c/bb22.jpg">
      <img src="https://ozon-st.cdn.ozon.ru/s3/multimedia-1-c/cc33.jpg">
      <img src="https://ozon-st.cdn.ozon.ru/s3/multimedia-1-c/dd44.jpg" data-src="https://ozon-st.cdn.ozon.ru/s3/multimedia-1-c/dd44-hd.jpg">
    </div>
    <div id="description">
      <p>Аккумулятор для Garmin Alpha 100.</p>
      <p>Совместим с TT15, T5, TT10.</p>
      <ul><li>Емкость 3650 мАч</li><li>Литий-ионный</li></ul>
    </div>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok should be true, got ' + JSON.stringify(r));
    assert(r.images.length >= 4, 'should collect >=4 gallery images, got ' + (r.images ? r.images.length : 0));
    assert(r.images.every(u => !/logo\.svg/.test(u)), 'logo.svg must be excluded');
    assert(r.images.every(u => !/icon-cart/.test(u)), 'cart icon must be excluded');
    assert(/Аккумулятор/.test(r.description || ''), 'description should contain first paragraph');
    assert(/Емкость/.test(r.description || ''), 'description should contain list item');
    assert((r.description || '').includes('\n'), 'description should preserve line breaks');
  }

  // -----------------------------------------------------------------------
  section('detail: 描述区块 HTML→Markdown（标题/列表/加粗/链接/图片）');
  {
    const html = `
    <div data-widget="webDescription">
      <h2>Описание товара</h2>
      <p>Это <strong>качественный</strong> аккумулятор для Garmin.</p>
      <ul>
        <li>Емкость 3650 мАч</li>
        <li>Литий-ионный</li>
      </ul>
      <p>Подробнее на <a href="https://www.ozon.ru/">сайте</a>.</p>
      <p><img src="https://ozon-st.cdn.ozon.ru/s3/desc1.jpg" alt="фото"></p>
    </div>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok true for markdown fixture, got ' + JSON.stringify(r).slice(0, 120));
    assert((r.description || '').indexOf('- ') >= 0, 'markdown should render "- " list items, got: ' + r.description);
    assert(/\*\*качественный\*\*/.test(r.description || ''), 'markdown should bold via **, got: ' + r.description);
    assert(/# /.test(r.description || ''), 'markdown should render heading "# ", got: ' + r.description);
    assert(/]\(https:\/\/www\.ozon\.ru\/\)/.test(r.description || ''), 'markdown should render link, got: ' + r.description);
    assert(/!\[/.test(r.description || ''), 'markdown should render image, got: ' + r.description);
    assert(/Описание товара/.test(r.description || ''), 'markdown should keep heading text, got: ' + r.description);
    assert(r.images.some(u => /desc1\.jpg/.test(u)), 'description image should also be collected into images');
  }

  // -----------------------------------------------------------------------
  section('detail: 页面内嵌状态(window.__NUXT__)兜底取图片+描述');
  {
    const html = `<div id="layoutPage"><p>fallback only</p></div>`;
    const r = await runDetail(html, (w) => {
      w.__NUXT__ = {
        state: {
          product: {
            images: [
              'https://ozon-st.cdn.ozon.ru/s3/multimedia-1-c/state1.jpg',
              'https://ozon-st.cdn.ozon.ru/s3/multimedia-1-c/state2.jpg?at=sign&w=720',
            ],
            description: 'Описание из состояния страницы про аккумулятор.',
          },
        },
      };
    });
    assert(r.ok === true, 'detail.ok true from state, got ' + JSON.stringify(r));
    assert(r.images.some(u => /state1\.jpg/.test(u)), 'state image1 collected');
    assert(r.images.some(u => /state2\.jpg/.test(u)), 'state image2 collected');
    assert(/Описание из состояния/.test(r.description || ''), 'state description collected');
  }

  // -----------------------------------------------------------------------
  section('detail: JSON-LD 兜底取图片');
  {
    const html = `
    <script type="application/ld+json">
    {"@context":"https://schema.org","@type":"Product",
     "image":["https://ozon-st.cdn.ozon.ru/s3/ld1.jpg","https://ozon-st.cdn.ozon.ru/s3/ld2.jpg"],
     "description":"JSON-LD описание."}
    </script>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok true from jsonld, got ' + JSON.stringify(r));
    assert(r.images.some(u => /ld1\.jpg/.test(u)), 'jsonld image1 collected');
    assert(r.images.some(u => /ld2\.jpg/.test(u)), 'jsonld image2 collected');
  }

  // -----------------------------------------------------------------------
  section('detail: normalize 不应一刀切去掉 query（保留签名/尺寸）');
  {
    const html = `<div data-widget="webProductGallery">
      <img src="https://ozon-st.cdn.ozon.ru/s3/x.jpg?at=abc123&w=1440">
    </div>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok true');
    assert(r.images.some(u => /x\.jpg\?w=1440$/.test(u)), 'should keep ?w=1440, got ' + JSON.stringify(r.images));
    assert(r.images.every(u => !/[?&]at=/.test(u)), 'tracking param at= must be stripped');
  }

  // -----------------------------------------------------------------------
  section('reviews: 多路 rating 识别 + 仅取 1/2/5 + 视频 + 排除中立');
  {
    const html = `
    <button>Отзывы</button>
    <div id="reviews">
      <div class="reviewCard" data-rating="5">
        <p class="reviewText">Отличный аккумулятор, держит долго!</p>
        <span class="reviewAuthor">Иван</span>
        <time class="reviewDate">2024-01-10</time>
      </div>
      <div class="reviewCard">
        <span class="stars" aria-label="2 из 5"></span>
        <p class="reviewText">Быстро сел, ожидал большего.</p>
        <span class="reviewAuthor">Пётр</span>
      </div>
      <div class="reviewCard">
        <svg class="star filled"></svg><svg class="star filled"></svg><svg class="star filled"></svg><svg class="star filled"></svg><svg class="star filled"></svg>
        <p class="reviewText">Супер, рекомендую всем!</p>
        <span class="reviewAuthor">Анна</span>
      </div>
      <div class="reviewCard">
        <span class="stars" aria-label="3 из 5"></span>
        <p class="reviewText">Нормально, но дорого.</p>
      </div>
      <div class="reviewCard">
        <span class="stars" aria-label="4 из 5"></span>
        <p class="reviewText">Хорошо в целом.</p>
      </div>
      <div class="reviewCard" data-rating="1">
        <p class="reviewText">Пришёл мёртвый, не включается.</p>
        <video src="https://ozon-st.cdn.ozon.ru/s3/broken.mp4"></video>
        <span class="reviewAuthor">Олег</span>
      </div>
    </div>
    <button>Показать ещё отзывы</button>`;
    const r = await runReviews(html);
    assert(r.ok === true, 'reviews.ok true, got ' + JSON.stringify(r).slice(0, 200));
    const ratings = r.reviews.map(x => x.rating).sort();
    assert(r.reviews.filter(x => x.rating === 5).length >= 2, 'should collect 2 five-star reviews (data-rating + svg), got ' + JSON.stringify(r.reviews.map(x => x.rating)));
    assert(r.reviews.some(x => x.rating === 2), 'should collect the 2-star (aria-label) review');
    assert(r.reviews.some(x => x.rating === 1), 'should collect the 1-star review');
    assert(!r.reviews.some(x => x.rating === 3 || x.rating === 4), 'neutral 3/4 star reviews must be excluded');
    const video = r.reviews.find(x => x.rating === 1);
    assert(video && /broken\.mp4/.test(video.video_url || ''), 'video_url should be extracted from <video>');
    const five = r.reviews.find(x => x.rating === 5 && /Супер/.test(x.content));
    assert(five && five.content.indexOf('Супер') >= 0, 'svg-star review content extracted');
  }

  // -----------------------------------------------------------------------
  section('reviews: DOM 为空时从 window.__NUXT__ 状态兜底');
  {
    const html = `<div id="reviews"><p>нет карточек</p></div>`;
    const r = await runReviews(html, (w) => {
      w.__NUXT__ = {
        state: {
          reviews: [
            { rating: 5, text: 'Классный товар!', author: 'Маша', dateTime: '2024-02-01' },
            { rating: 2, text: 'Не понравилось.', author: 'Дима' },
            { rating: 4, text: 'Нормально.', author: 'Катя' },
          ],
        },
      };
    });
    assert(r.ok === true, 'reviews.ok true from state, got ' + JSON.stringify(r).slice(0, 200));
    assert(r.reviews.some(x => x.rating === 5), 'state 5-star collected');
    assert(r.reviews.some(x => x.rating === 2), 'state 2-star collected');
    assert(!r.reviews.some(x => x.rating === 4), 'state 4-star excluded by filter');
    const five = r.reviews.find(x => x.rating === 5);
    assert(five && /Классный/.test(five.content), 'state review content mapped');
  }

  // -------------------------------------------------------------------------
  section('detail: 从页面内嵌状态提取 characteristics（Ozon widgetStates 格式）');
  {
    const html = `<div data-widget="webProductGallery">
      <img src="https://ozon-st.cdn.ozon.ru/s3/g1.jpg">
    </div>`;
    const r = await runDetail(html, (w) => {
      w.__NUXT__ = {
        state: {
          widgetStates: {
            'webShortCharacteristics-123': JSON.stringify({
              characteristics: [
                { title: { textRs: [{ content: 'Страна-изготовитель' }] }, values: [{ text: 'Китай' }] },
                { title: { textRs: [{ content: 'Гарантия' }] }, values: [{ text: '1 год' }] },
                { title: { textRs: [{ content: 'Цвет' }] }, values: [{ text: 'Белый' }] },
              ],
            }),
          },
        },
      };
    });
    assert(r.ok === true, 'detail.ok true for state characteristics, got ' + JSON.stringify(r).slice(0, 200));
    assert(r.characteristics && typeof r.characteristics === 'object', 'characteristics should be an object');
    assert(r.characteristics['Страна-изготовитель'] === 'Китай', 'should extract country of origin, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['Гарантия'] === '1 год', 'should extract warranty, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['Цвет'] === 'Белый', 'should extract color, got ' + JSON.stringify(r.characteristics));
  }

  // -------------------------------------------------------------------------
  section('detail: 从 DOM 提取 characteristics（dl/dt/dd + div.row 结构）');
  {
    const html = `
    <div data-widget="webProductGallery">
      <img src="https://ozon-st.cdn.ozon.ru/s3/g1.jpg">
    </div>
    <div data-widget="webShortCharacteristics">
      <h2>Характеристики</h2>
      <dl>
        <dt>Артикул</dt><dd>3570442891</dd>
        <dt>Тип</dt><dd>Аксессуар для телескопа</dd>
        <dt>Гарантия</dt><dd>1 год</dd>
      </dl>
      <div class="row"><div>Страна-изготовитель</div><div>Китай</div></div>
      <div class="row"><div>Цвет</div><div>Белый</div></div>
    </div>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok true for DOM characteristics, got ' + JSON.stringify(r).slice(0, 200));
    assert(r.characteristics && typeof r.characteristics === 'object', 'characteristics should be an object');
    assert(r.characteristics['Артикул'] === '3570442891', 'should extract артикул, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['Тип'] === 'Аксессуар для телескопа', 'should extract тип, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['Гарантия'] === '1 год', 'should extract гарантия from dl, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['Страна-изготовитель'] === 'Китай', 'should extract country from row, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['Цвет'] === 'Белый', 'should extract color from row, got ' + JSON.stringify(r.characteristics));
  }

  // -------------------------------------------------------------------------
  section('detail: 从 JSON-LD additionalProperty 提取 characteristics');
  {
    const html = `
    <div data-widget="webProductGallery">
      <img src="https://ozon-st.cdn.ozon.ru/s3/g1.jpg">
    </div>
    <script type="application/ld+json">
    {"@context":"https://schema.org","@type":"Product",
     "image":["https://ozon-st.cdn.ozon.ru/s3/ld1.jpg"],
     "additionalProperty":[
       {"name":"Гарантия","value":"2 года"},
       {"name":"Материал","value":"Пластик"}
     ]}
    </script>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok true for JSON-LD characteristics, got ' + JSON.stringify(r).slice(0, 200));
    assert(r.characteristics && r.characteristics['Гарантия'] === '2 года', 'JSON-LD warranty extracted, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['Материал'] === 'Пластик', 'JSON-LD material extracted, got ' + JSON.stringify(r.characteristics));
  }

  // -------------------------------------------------------------------------
  section('detail: 从 <script data-state="state-webCharacteristics"> 内联 JSON 提取 characteristics（Ozon 新版 PDP）');
  {
    // Ozon 新版 PDP 把 widget 状态内联在 <script data-state="state-xxx">{...}</script>，
    // 而非 window.__NUXT__。验证探针能通过 [data-state] 扫描命中该形态。
    const html = `
    <div data-widget="webProductGallery">
      <img src="https://ozon-st.cdn.ozon.ru/s3/g1.jpg">
    </div>
    <script data-state="state-webShortCharacteristics" type="application/json">
    {"characteristics":[
      {"title":{"textRs":[{"content":"Страна-изготовитель"}]},"values":[{"text":"Китай"}]},
      {"title":{"textRs":[{"content":"Материал"}]},"values":[{"text":"Хлопок"}]},
      {"title":{"textRs":[{"content":"Размер"}]},"values":[{"text":"45x45 см"}]}
    ]}
    </script>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok true for data-state characteristics, got ' + JSON.stringify(r).slice(0, 200));
    assert(r.characteristics && typeof r.characteristics === 'object', 'characteristics should be object');
    assert(r.characteristics['Страна-изготовитель'] === 'Китай', 'data-state country extracted, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['Материал'] === 'Хлопок', 'data-state material extracted, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['Размер'] === '45x45 см', 'data-state size extracted, got ' + JSON.stringify(r.characteristics));
  }

  // -------------------------------------------------------------------------
  section('detail: 真实 Ozon DOM（[data-widget="webProductGallery" i] + [id="section-description"]）大小写兼容');
  {
    // 真机截图复刻：精确 `[data-widget="webProductGallery"]` + `[data-widget="webDescription"]` +
    // `[id="section-description"]` + `[data-widget="webReviews"]` 共存；image src 与 href 都来自
    // cdn1.ozone.ru / ozon-st.cdn.ozon.ru，验证 isOzonImg 同时接受两个 host。
    const html = `
    <header>
      <img src="https://cdn1.ozone.ru/assets/logo.svg" alt="logo">
    </header>
    <div data-widget="webProductGallery">
      <img src="https://cdn1.ozone.ru/s3/multimedia-1-c/g1.jpg">
      <img src="https://cdn1.ozone.ru/s3/multimedia-1-c/g2.jpg">
      <img src="https://cdn1.ozone.ru/s3/multimedia-1-c/g3.jpg">
      <a href="https://cdn1.ozone.ru/s3/multimedia-1-c/g4.jpg"><img data-src="https://cdn1.ozone.ru/s3/multimedia-1-c/g4.jpg"></a>
    </div>
    <div data-widget="webDescription" id="section-description">
      <h2>Характеристики</h2>
      <p>Цифровой окуляр <strong>Skymart DE-2</strong> для телескопа и микроскопа.</p>
      <ul>
        <li>Wi-Fi передача данных</li>
        <li>Поддержка USB-C зарядки</li>
      </ul>
      <p><img src="https://ozon-st.cdn.ozon.ru/s3/desc-img1.jpg" alt="характеристики"></p>
    </div>
    <div id="section-reviews">
      <div data-widget="webReviews"></div>
    </div>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok should be true for real-DOM fixture, got ' + JSON.stringify(r).slice(0, 300));
    assert(r.images.length >= 4, 'must collect >=4 images (3 direct + 1 from <a><img>), got ' + r.images.length);
    assert(r.images.every(u => !/logo\.svg/.test(u)), 'logo.svg must be excluded');
    assert(r.images.some(u => /g1\.jpg/.test(u)), 'g1.jpg collected from webProductGallery');
    assert(r.images.some(u => /g4\.jpg/.test(u)), 'g4.jpg collected from a>img inside gallery');
    assert(r.images.some(u => /desc-img1\.jpg/.test(u)), 'description image also collected into images[]');
    assert(r.images.some(u => /cdn1\.ozone\.ru/.test(u)), 'cdn1.ozone.ru images collected via isOzonImg');
    assert(r.images.some(u => /ozon-st\.cdn\.ozon\.ru/.test(u)), 'ozon-st.cdn.ozon.ru images collected via isOzonImg');
    assert(/Характеристики/.test(r.description || ''), 'description should include heading text');
    assert(/- Wi-Fi передача данных/.test(r.description || ''), 'description should render list items as "- "');
    assert(/\*\*Skymart DE-2\*\*/.test(r.description || ''), 'description should bold via **');
  }

  // -------------------------------------------------------------------------
  section('detail: 新版 Ozon 描述区（#section-description + 翻译按钮 + RA-a1）');
  {
    const html = `
    <div data-widget="webProductGallery">
      <img src="https://cdn1.ozone.ru/s3/multimedia-1-c/g1.jpg">
    </div>
    <div id="section-description">
      <div class="pdp_ap7">
        <h2 class="pdp_a6p">描述</h2>
        <div class="pdp_pa7">
          <button data-widget="webTranslateButton">
            <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><path d="M0 0h16v16H0z"/></svg>
            <div>翻译</div>
          </button>
        </div>
      </div>
      <div>
        <div class="pdp_pa3" style="max-height: 512px;">
          <div class="RA-a1">Батарейки аа - это универсальные пальчиковые батарейки.<br><br>Щелочные батарейки gp идут наравне с super.</div>
        </div>
      </div>
    </div>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok true for RA-a1 description, got ' + JSON.stringify(r).slice(0, 200));
    assert(/Батарейки аа/.test(r.description || ''), 'description should contain RA-a1 text, got: ' + r.description);
    assert(!/翻译/.test(r.description || ''), 'description should not contain translate button text, got: ' + r.description);
    assert(/## 描述/.test(r.description || ''), 'description should keep heading, got: ' + r.description);
  }

  // -------------------------------------------------------------------------
  section('detail: 新版 Ozon 特性区（pdp_i* 哈希类 + 多条 dl）兜底');
  {
    const html = `
    <div data-widget="webProductGallery">
      <img src="https://cdn1.ozone.ru/s3/multimedia-1-c/g1.jpg">
    </div>
    <div class="pdp_i5a">
      <div style="width: calc(50%);">
        <dl class="pdp_i9a"><dt class="pdp_i8a"><span>货号</span></dt><dd class="pdp_ai9"><span>1727822737</span></dd></dl>
        <dl class="pdp_i9a"><dt class="pdp_i8a"><span>类型</span></dt><dd class="pdp_ai9">电池</dd></dl>
        <dl class="pdp_i9a"><dt class="pdp_i8a"><span>输出电压</span></dt><dd class="pdp_ai9">1.5 V</dd></dl>
      </div>
      <div style="width: calc(50%);">
        <dl class="pdp_i9a"><dt class="pdp_i8a"><span>品牌</span></dt><dd class="pdp_ai9">GP</dd></dl>
        <dl class="pdp_i9a"><dt class="pdp_i8a"><span>颜色</span></dt><dd class="pdp_ai9">黄色</dd></dl>
        <dl class="pdp_i9a"><dt class="pdp_i8a"><span>商品重量，克</span></dt><dd class="pdp_ai9">24</dd></dl>
      </div>
    </div>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok true for pdp_i characteristics, got ' + JSON.stringify(r).slice(0, 200));
    assert(r.characteristics && r.characteristics['货号'] === '1727822737', 'should extract 货号 from pdp_i dl, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['品牌'] === 'GP', 'should extract 品牌 from pdp_i dl, got ' + JSON.stringify(r.characteristics));
    assert(r.characteristics['商品重量，克'] === '24', 'should extract weight from pdp_i dl, got ' + JSON.stringify(r.characteristics));
  }

  // -------------------------------------------------------------------------
  section('detail: 新版 Ozon 画廊 DOM（.pdp_a3s + srcset）与 video-player 视频');
  {
    const html = `
    <div class="pdp_a3s">
      <div data-index="0" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-n/wc50/8106477899.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-n/wc100/8106477899.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="1" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-n/wc50/7735782947.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-n/wc100/7735782947.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="2" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-q/wc50/7735782914.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-q/wc100/7735782914.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="3" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-3/wc50/7735783071.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-3/wc100/7735783071.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="4" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-z/wc50/7736201999.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-z/wc100/7736201999.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="5" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-f/wc50/7736633295.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-f/wc100/7736633295.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="6" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-r/wc50/7736633307.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-r/wc100/7736633307.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="7" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-9/wc50/7735783221.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-9/wc100/7735783221.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="8" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-r/wc50/7285433679.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-r/wc100/7285433679.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="9" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-x/wc50/7285480773.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-x/wc100/7285480773.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="10" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc50/7285480526.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc100/7285480526.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="11" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-3/wc50/7285481787.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-3/wc100/7285481787.jpg 2x" class="pdp_x5"></div></div></div></div>
      <div data-index="12" class="pdp_sa pdp_w8 pdp_x4"><div class="pdp_x"><div class="pdp_a5e"><div class="pdp_ea5"><img loading="lazy" src="https://ir-20.ozonstatic.cn/s3/multimedia-1-4/wc50/7715595784.jpg" srcset="https://ir-20.ozonstatic.cn/s3/multimedia-1-4/wc100/7715595784.jpg 2x" class="pdp_x5"></div></div></div></div>
    </div>
    <video-player src="https://vp-1.ozone.ru/vod/video-57/01JAAA4D0YG6G7457R2B6RBNCN/asset_3_h264.mp4?type=pdp" initial_muted="true"></video-player>`;
    const r = await runDetail(html);
    assert(r.ok === true, 'detail.ok true for new gallery DOM, got ' + JSON.stringify(r).slice(0, 200));
    assert(r.images.length === 13, 'should collect all 13 gallery images, got ' + r.images.length);
    assert(r.images.every(u => !/\/wc\d+\//.test(u)), 'should strip /wcNN/ size suffix, got ' + JSON.stringify(r.images));
    assert(r.images.some(u => /8106477899\.jpg/.test(u)), 'first image collected');
    assert(r.images.some(u => /7715595784\.jpg/.test(u)), 'last image collected');
    assert(Array.isArray(r.videos), 'videos should be an array');
    assert(r.videos.length === 1, 'should collect 1 product video, got ' + (r.videos ? r.videos.length : 0));
    assert(r.videos[0].indexOf('01JAAA4D0YG6G7457R2B6RBNCN') >= 0, 'video URL should contain identifier, got ' + r.videos[0]);
    assert(r.videos[0].indexOf('type=pdp') >= 0, 'video query type=pdp should be preserved');
  }

  // -------------------------------------------------------------------------
  section('detail: empty 兜底返回结构化 diag（roots 计数 + first5Srcs + stateImages）');
  {
    const html = `
    <div id="layoutPage">
      <img src="https://example.com/foo.jpg">
      <img src="https://cdn1.ozone.ru/assets/banner.jpg" alt="banner">
    </div>`;
    const r = await runDetail(html);
    assert(r.ok === false, 'detail.ok false when no images collected, got ' + JSON.stringify(r).slice(0, 200));
    assert(r.reason === 'empty', 'detail.reason "empty", got ' + r.reason);
    assert(r.diag && typeof r.diag === 'object', 'detail.diag 对象应存在');
    assert(typeof r.diag.foundGalleryRoots === 'number', 'diag.foundGalleryRoots 应为 number');
    assert(typeof r.diag.foundDescRoots === 'number', 'diag.foundDescRoots 应为 number');
    assert(typeof r.diag.contentRootImgs === 'number', 'diag.contentRootImgs 应为 number');
    assert(Array.isArray(r.diag.first5Srcs), 'diag.first5Srcs 应为 array');
    assert(typeof r.diag.stateImagesCount === 'number', 'diag.stateImagesCount 应为 number');
    assert(typeof r.diag.jsonLdFound === 'boolean', 'diag.jsonLdFound 应为 boolean');
    assert(typeof r.diag.hasDescription === 'boolean', 'diag.hasDescription 应为 boolean');
    assert(r.diag.first5Srcs.length <= 5, 'diag.first5Srcs 最多 5 条');
    assert(r.diag.first5Srcs.every(s => typeof s === 'string' && s.length <= 200), 'first5Srcs 每条 ≤200 字符');
    // banner.jpg 应被 UI_JUNK 过滤，不计入 images
    assert(!r.diag.first5Srcs.some(s => /banner\.jpg/.test(s)), 'banner.jpg 被 UI_JUNK 过滤，first5Srcs 不含它');
  }

  // -------------------------------------------------------------------------
  section('contract: 失败返回明确 reason');
  {
    const html = `<div id="layoutPage"></div>`; // 无图无描述
    const r = await runDetail(html);
    assert(r.ok === false, 'detail.ok false when nothing found');
    assert(r.reason === 'empty', 'reason should be "empty", got ' + r.reason);
  }
}

main().then(() => {
  console.log('\n========================================');
  console.log(`PASSED: ${passed}  FAILED: ${failed}`);
  if (failed > 0) {
    console.log('失败用例:');
    fails.forEach(f => console.log(' - ' + f));
    process.exit(1);
  } else {
    console.log('全部通过 ✅');
    process.exit(0);
  }
}).catch((e) => {
  console.error('测试运行异常:', e);
  process.exit(1);
});
