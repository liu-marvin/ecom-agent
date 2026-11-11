// 新增：评论探针独立单测（覆盖新增卡片选择器 class + detectRating 纯函数 + empty 诊断字段）。
// 通过 dom.window.eval(probeSource) 在页面上下文执行探针（async IIFE 返回 Promise），
// 验证新增选择器能采到评论、detectRating 能正确识别评分、未采到时返回结构化 diag。
//
// 运行：node server/shared/js/test/reviews.test.js
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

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
async function runReviews(html, setup) {
  const dom = makeDom(html, setup);
  return dom.window.eval(REVIEWS_SRC); // async IIFE -> Promise
}

async function main() {
  // -------------------------------------------------------------------------
  section('reviews: 新增卡片选择器 (reviewItem/commentItem/data-widget=reviewItem/article.review) + 仅取 1/2/5');
  {
    const html = `
    <button>Отзывы</button>
    <div id="reviews">
      <div class="reviewItem" data-rating="5">
        <p class="reviewText">Отличный товар, рекомендую!</p>
        <span class="reviewAuthor">Иван</span>
        <time class="reviewDate">2024-03-01</time>
      </div>
      <div class="commentItem" data-rating="1">
        <p class="reviewText">Пришёл сломанным.</p>
        <span class="reviewAuthor">Олег</span>
        <video src="https://ozon-st.cdn.ozon.ru/s3/broken2.mp4"></video>
      </div>
      <article class="review" data-rating="2">
        <p class="reviewText">Среднее качество.</p>
        <span class="reviewAuthor">Пётр</span>
      </article>
      <div data-widget="reviewItem" data-rating="3">
        <p class="reviewText">Нормально, но дорого.</p>
      </div>
    </div>
    <button>Показать ещё отзывы</button>`;
    const r = await runReviews(html);
    assert(r.ok === true, 'reviews.ok true for new selectors, got ' + JSON.stringify(r).slice(0, 200));
    assert(r.reviews.some(x => x.rating === 5), '5-star (reviewItem) collected');
    assert(r.reviews.some(x => x.rating === 1), '1-star (commentItem) collected');
    assert(r.reviews.some(x => x.rating === 2), '2-star (article.review) collected');
    assert(!r.reviews.some(x => x.rating === 3), '3-star (data-widget reviewItem) excluded by filter');
    const five = r.reviews.find(x => x.rating === 5);
    assert(five && /Отличный/.test(five.content), '5-star content parsed from reviewItem, got ' + JSON.stringify(five));
    const one = r.reviews.find(x => x.rating === 1);
    assert(one && /broken2\.mp4/.test(one.video_url || ''), '1-star video_url extracted from commentItem, got ' + JSON.stringify(one));
  }

  // -------------------------------------------------------------------------
  section('reviews: detectRating 纯函数直接断言（各评分识别路径）');
  {
    const html = `
    <div id="reviews">
      <div class="reviewItem" data-rating="5"><p>five</p></div>
      <div class="commentItem"><span class="stars" aria-label="1 из 5"></span><p>one</p></div>
      <div class="review" data-rating="2"><p>two</p></div>
      <article class="review"><span class="stars" aria-label="4 из 5"></span><p>four</p></article>
    </div>`;
    const dom = makeDom(html);
    // 同步 eval 即可触发 window.__ozonReviewsProbe 暴露（曝光在 main 首个 await 之前）。
    dom.window.eval(REVIEWS_SRC);
    const probe = dom.window.__ozonReviewsProbe;
    assert(probe && typeof probe.detectRating === 'function', 'window.__ozonReviewsProbe.detectRating 已暴露');
    const five = dom.window.document.querySelector('.reviewItem');
    assert(probe.detectRating(five) === 5, 'detectRating(reviewItem data-rating=5) === 5, got ' + probe.detectRating(five));
    const one = dom.window.document.querySelector('.commentItem');
    assert(probe.detectRating(one) === 1, 'detectRating(commentItem aria-label "1 из 5") === 1, got ' + probe.detectRating(one));
    const two = dom.window.document.querySelector('.review[data-rating="2"]');
    assert(probe.detectRating(two) === 2, 'detectRating(article.review data-rating=2) === 2, got ' + probe.detectRating(two));
    const four = dom.window.document.querySelector('article.review');
    assert(probe.detectRating(four) === 4, 'detectRating(article aria-label "4 из 5") === 4（中立应被识别为 4，由过滤层排除）, got ' + probe.detectRating(four));
  }

  // -------------------------------------------------------------------------
  section('reviews: 真实 Ozon DOM（[data-widget="webReviews"] + 混淆 class）+ 启发式过滤');
  {
    // 仿真 Ozon 当前真实 DOM：每个 [data-widget="webReviews"] 块都是一张评论卡片，
    // class 名称是混淆的（如 a2k_24r、a3l_24r），不含 review/comment/feedback，
    // 因此单靠 `[class*="review"]` 一定为空。探针须改用 Tier A（精确 webReviews）
    // + 内容启发式（评级/作者/日期）才能采到。
    const html = `
    <div id="section-reviews">
      <div class="b9q_24 tsBody">
        <div data-widget="webReviews" class="a2k_24r">
          <div class="a3l_24r"><span class="a4m_24r">Эдуард Б.</span><span class="a5n_24r">5 декабря 2025</span></div>
          <svg class="a6p_24r star filled" aria-label="5 из 5"></svg>
          <p class="a7q_24r">Отличный цифровой окуляр, отлично видно изображение с микроскопа. Рекомендую к покупке!</p>
        </div>
        <div data-widget="webReviews" class="a2k_24r">
          <div class="a3l_24r"><span class="a4m_24r">Мария П.</span><span class="a5n_24r">3 ноября 2025</span></div>
          <svg class="a6p_24r star filled" aria-label="1 из 5"></svg>
          <p class="a7q_24r">Не включается, вернул обратно.</p>
        </div>
        <div data-widget="webReviews" class="a2k_24r">
          <div class="a3l_24r"><span class="a4m_24r">Игорь В.</span><span class="a5n_24r">12 декабря 2025</span></div>
          <svg class="a6p_24r star filled" aria-label="2 из 5"></svg>
          <p class="a7q_24r">Качество нормальное, но Wi-Fi отваливается каждые 5 минут — для меня критично.</p>
        </div>
      </div>
    </div>`;
    const r = await runReviews(html);
    assert(r.ok === true, 'reviews.ok true for webReviews + obfuscated classes, got ' + JSON.stringify(r).slice(0, 300));
    assert(r.reviews.some(x => x.rating === 5 && /Отличный/.test(x.content)), '5-star webReviews card collected, got: ' + JSON.stringify(r.reviews));
    assert(r.reviews.some(x => x.rating === 1 && /Не включается/.test(x.content)), '1-star webReviews card collected');
    assert(r.reviews.some(x => x.rating === 2 && /Wi-Fi/.test(x.content)), '2-star webReviews card collected');
    const ed = r.reviews.find(x => /Эдуард/.test(x.nickname));
    assert(ed && /5 декабря 2025/.test(ed.time || ''), 'author + time extracted from obfuscated card, got nick="' + (ed && ed.nickname) + '" time="' + (ed && ed.time) + '"');
  }

  // -------------------------------------------------------------------------
  section('reviews: 启发式 helper 暴露 + 空卡片 + 多路计数');
  {
    const html = `
    <div id="section-reviews">
      <div data-widget="webReviews" class="a2k_24r">
        <div class="a3l_24r"><span class="a4m_24r">Анна К.</span><span class="a5n_24r">15 января 2025</span></div>
        <svg class="star" aria-label="5 из 5"></svg>
        <p class="a7q_24r">Спасибо, всё понравилось!</p>
      </div>
    </div>`;
    const dom = makeDom(html);
    dom.window.eval(REVIEWS_SRC);
    const probe = dom.window.__ozonReviewsProbe;
    assert(probe && typeof probe._collectCandidates === 'function', '__ozonReviewsProbe._collectCandidates 已暴露');
    assert(probe && typeof probe._passesContentHeuristic === 'function', '__ozonReviewsProbe._passesContentHeuristic 已暴露');
    const cands = probe._collectCandidates();
    assert(cands.length >= 1, 'collectCandidates 返回至少 1 个候选, got ' + cands.length);
    const webR = cands.find(e => e.matches && e.matches('[data-widget="webReviews" i]'));
    assert(webR, 'collectCandidates 含 [data-widget="webReviews"] 元素');
    assert(probe._passesContentHeuristic(webR), '内容启发式对 webReviews card 通过');
    const empty = dom.window.document.createElement('div');
    dom.window.document.body.appendChild(empty);
    assert(!probe._passesContentHeuristic(empty), '启发式拒绝空 card');
  }

  // -------------------------------------------------------------------------
  section('reviews: 未采到评论时返回 empty + diag 诊断字段');
  {
    const html = `<div id="layoutPage"><p>нет отзывов</p></div>`;
    const r = await runReviews(html);
    assert(r.ok === false, 'reviews.ok false when nothing found, got ' + JSON.stringify(r).slice(0, 120));
    assert(r.reason === 'empty', 'reason should be "empty", got ' + r.reason);
    assert(r.diag && typeof r.diag === 'object', 'diag 对象应存在');
    assert(typeof r.diag.tabCandidates === 'number', 'diag.tabCandidates 应为 number');
    assert(typeof r.diag.sectionFound === 'boolean', 'diag.sectionFound 应为 boolean');
    assert(r.diag.cardCounts && typeof r.diag.cardCounts === 'object', 'diag.cardCounts 应为 object');
    assert(Array.isArray(r.diag.reviewClasses), 'diag.reviewClasses 应为 array');
    assert(r.diag.stateReviews && typeof r.diag.stateReviews === 'object', 'diag.stateReviews 应为 object');
    assert(typeof r.diag.stateReviews.found === 'boolean', 'diag.stateReviews.found 应为 boolean');
    assert(typeof r.diag.stateReviews.length === 'number', 'diag.stateReviews.length 应为 number');
    // 新增字段（2026-07 选择器漂移修复）：tier / heuristic 计数 + heuristicSamples
    assert(typeof r.diag.tierACount === 'number', 'diag.tierACount 应为 number (data-review-uuid)');
    assert(typeof r.diag.tierALegacyCount === 'number', 'diag.tierALegacyCount 应为 number (webReviews)');
    assert(typeof r.diag.tierBCount === 'number', 'diag.tierBCount 应为 number (scope>div>div)');
    assert(typeof r.diag.heuristicPassCount === 'number', 'diag.heuristicPassCount 应为 number');
    assert(Array.isArray(r.diag.heuristicSamples), 'diag.heuristicSamples 应为 array');
  }

  // -------------------------------------------------------------------------
  section('reviews: 真实 Ozon HTML 样本（webListReviews + data-review-uuid）完整采集');
  {
    const realHtml = fs.readFileSync(
      path.join(__dirname, '..', '..', '..', '..', 'reveiws.html'),
      'utf8'
    );
    const r = await runReviews(realHtml);
    assert(r.ok === true, '真实 HTML 应成功采集, got ' + JSON.stringify(r).slice(0, 300));
    assert(r.reviews.length >= 6, '应至少采集 6 条评论, got ' + r.reviews.length);

    // 所有样本评论都是 5 星
    assert(r.reviews.every(x => x.rating === 5), '样本中所有评论评分应为 5');

    // 关键作者应被提取
    const nicks = r.reviews.map(x => x.nickname);
    assert(nicks.some(n => /Михаил Ш\./.test(n)), '应提取到 Михаил Ш., got ' + JSON.stringify(nicks));
    assert(nicks.some(n => /Эдуард Б\./.test(n)), '应提取到 Эдуард Б., got ' + JSON.stringify(nicks));
    assert(nicks.some(n => /Андрей Б\./.test(n)), '应提取到 Андрей Б., got ' + JSON.stringify(nicks));
    assert(nicks.some(n => /Евгения Н\./.test(n)), '应提取到 Евгения Н., got ' + JSON.stringify(nicks));
    assert(nicks.some(n => /Сейяр Б\./.test(n)), '应提取到 Сейяр Б., got ' + JSON.stringify(nicks));
    assert(nicks.some(n => /Дмитрий П\./.test(n)), '应提取到 Дмитрий П., got ' + JSON.stringify(nicks));

    // 关键日期应被提取
    const times = r.reviews.map(x => x.time);
    assert(times.some(t => /27 июля 2026/.test(t)), '应提取到 27 июля 2026, got ' + JSON.stringify(times));
    assert(times.some(t => /22 июня 2026/.test(t)), '应提取到 22 июня 2026, got ' + JSON.stringify(times));
    assert(times.some(t => /27 марта 2026/.test(t)), '应提取到 27 марта 2026, got ' + JSON.stringify(times));

    // 评论正文应干净（不应混入「Да / Нет / Ответить」等操作按钮文本）
    const eduard = r.reviews.find(x => /Эдуард Б\./.test(x.nickname));
    assert(eduard && /Хорошая штуковина/.test(eduard.content), 'Эдуард Б. 的评论正文应干净, got ' + JSON.stringify(eduard));
    assert(eduard && !/Ответить/.test(eduard.content), '评论正文不应包含操作按钮文本');

    // 视频封面应被识别（Эдуард Б. / Андрей Б. / Евгения Н. / Сейяр Б. 都含视频）
    const withVideo = r.reviews.filter(x => x.video_url && /video-\d+/.test(x.video_url));
    assert(withVideo.length >= 4, '应至少识别 4 条视频评论, got ' + withVideo.length);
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
