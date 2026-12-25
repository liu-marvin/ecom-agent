// Ozon 评论探针：点击评论 tab → 等待异步加载 → 滚动评论区并展开「更多」→
// 遍历评论卡片，仅取 rating∈{1,2,5}（与编排器 parse_reviews 一致），每个 bucket 最多 10 条；
// 每条 { rating, content, time, nickname, video_url }。
// 以 async IIFE 返回 Promise<{ ok, reviews: [...] }>；失败返回 { ok:false, reason }。
//
// 异步说明：运行环境 page.evaluate 开启 awaitPromise，因此返回 Promise 后 CDP 会等待其内部
// setTimeout 完成的异步轮询（整体控制在 ~10s 内，远低于 evaluate 的 30s 超时）。
//
// 2026-07 选择器漂移修复（基于真机 DOM 截图 / reveiws.html）：
// - 评论区 container 选择器以前用 `[data-widget*="review"]`（小写敏感），匹配不到真实 DOM
//   中的 `data-widget="webListReviews"`（注意大写 R）。现增加精确匹配 `webListReviews`。
// - 评论卡片根节点真实 DOM 使用 `data-review-uuid` + 混淆 class（如 o9j_24），完全不包含
//   review/comment/feedback/otziv，所以单靠 `[class*="review"]` 一定空。现增加
//   `[data-review-uuid]` 作为 Tier A 卡片选择器。
// - 新增针对当前 Ozon DOM 的字段提取：
//   * 评论文本：span.j4o_24 / 容器 o4j_24（排除「Читать полностью」）
//   * 日期：div.o2j_24
//   * 昵称：div.jl0_24 内的 span.tsCompactControl500Medium
//   * 评分：按 SVG path 特征 `M9.358 6.136` 识别 Ozon 星星，避免把点赞/举报图标也算进去
//   * 视频：除 <video> 外，识别 img src 含 `/video-N/` 的封面图
// - 25s 硬超时（Promise.race）兜底保留。
// - 未采到任何评论时返回结构化 diag，含 tab 命中数、section 是否找到、每路选择器计数、
//   含 review/otziv 子串的 class 名集合、命中启发式的前 3 张候选卡的 outerHTML 截断
//   (≤500) + className + data-widget + text 长度，方便真机再贴一次即可精修。
(async function () {
  // ---- 25s 硬超时兜底：保证任何情况都在 ~25s 内返回结构化结果 ----
  var timeoutGuard = new Promise(function (resolve) {
    setTimeout(function () {
      resolve({
        ok: false,
        reason: 'timeout_guard',
        diag: {
          stage: 'timeout_guard',
          note: '主逻辑 25s 未返回，触发超时兜底（页面卡顿/选择器死循环）',
        },
      });
    }, 25000);
  });

  // ---- 模块级正则 / 常量（提前于 probe 注入和 helper 调用，避免 TDZ）----
  var ISO_DATE = /\d{4}-\d{1,2}-\d{1,2}/;
  var RU_DATE_LIKE = /\d{1,2}\s+я?нва[р]?|феврал|март|апрел|ма[йя]|июн|июл|август|сентябр|октябр|ноябр|декабр/i;
  var RU_AUTHOR = /[А-ЯЁ][а-яё]{1,15}(?:\s+[А-ЯЁ][а-яё]{1,15}){0,2}(?:\s+[А-ЯЁ]\.)?/;
  var RU_RATING_LABEL = /\d\s*(?:из\s*\d|звез|star|оценк|рейтинг)/i;
  // Ozon 评分星星 SVG path 的固定前缀（真实 DOM 中星星无 aria-label，需靠 path 识别）
  var OZON_STAR_PATH_SIGNATURE = 'M9.358 6.136';

  // ---- 模块级 helper（因 var 提升，需要 RU_* 等先存在；都已在上面声明）----
  function looksLikeReview(text, card) {
    // 信号型检测（即使文本很短，仍能识别为评论）
    try {
      if (card) {
        if (typeof card.querySelector === 'function') {
          // data-rating 或子节点带 data-rating
          if (card.querySelector('[data-rating]')) return true;
          // data-review-uuid 是 Ozon 当前评论卡片根特征
          if (card.getAttribute && card.getAttribute('data-review-uuid')) return true;
          // 评分 aria-label / title
          var ratingEls = card.querySelectorAll('[aria-label], [title]');
          for (var r = 0; r < ratingEls.length; r++) {
            var av = (ratingEls[r].getAttribute('aria-label') || ratingEls[r].getAttribute('title') || '');
            if (av && RU_RATING_LABEL.test(av)) return true;
          }
          // 视频 / 星级 SVG / Unicode ★ — 都是评论特征
          if (card.querySelector('video')) return true;
          if (card.querySelector('[class*="star" i]')) return true;
          // 真实 Ozon 星星 path 特征
          var svgs = card.querySelectorAll('svg');
          for (var s = 0; s < svgs.length; s++) {
            var path = svgs[s].querySelector('path');
            if (path && (path.getAttribute('d') || '').indexOf(OZON_STAR_PATH_SIGNATURE) !== -1) return true;
          }
        }
      }
    } catch (e) {}

    // 文本型检测（兜底）
    if (!text) return false;
    if (text.length < 30 || text.length > 6000) return false;
    var starCount = (text.match(/★/g) || []).length;
    if (starCount >= 1 && starCount <= 5) return true;             // Unicode ★
    if (RU_DATE_LIKE.test(text) || ISO_DATE.test(text)) return true;
    if (RU_AUTHOR.test(text)) return true;
    if (RU_RATING_LABEL.test(text)) return true;
    if (/<svg\b/i.test(text)) return true;
    if (text.length > 100 && /[А-Яа-яЁё]/.test(text) && /[.!?…]/.test(text)) return true;
    return false;
  }

  function passesContentHeuristic(card) {
    try {
      var txt = (card.innerText || card.textContent || '').trim();
    } catch (e) { txt = ''; }
    return looksLikeReview(txt, card);
  }

  // ---- 选择器集合（按可靠性排序，后向兼容旧版 Ozon 模板）----
  // SECTION 优先级：id 容器 > data-widget 容器 > 兜底。
  // 注意 Ozon 真实 DOM 容器是 `data-widget="webListReviews"`（2026-07 样本），
  // 而 `data-widget="webReviews"` 是早期 / 测试 fixture 中使用的容器。
  var SECTION_SELECTORS = [
    // Tier 1: 精确 id 容器（页面 tab 切换后的根）
    '[id="section-reviews" i]',
    '#reviews',
    '#comments',
    // Tier 2: 精确 + i 标志 widget 容器（覆盖 webListReviews / webReviews 两种大小写）
    '[data-widget="webListReviews" i]',
    '[data-widget="webReviews" i]',
    // Tier 3: 其他
    '[data-widget*="review" i]',
    '[id*="reviews" i]',
    '[id*="otziv" i]',
    '[class*="reviews" i]',
    '[class*="otziv" i]',
    '[class*="reviewList" i]',
    '[class*="reviewsBlock" i]',
    '[class*="reviewSection" i]',
  ];
  var SECTION_UNION = SECTION_SELECTORS.join(', ');

  var CARD_SELECTORS = [
    // Tier A: 真实 Ozon 评论卡片根（data-review-uuid）
    '[data-review-uuid]',
    // Tier C: 旧 class 形式的卡片（向后兼容旧 Ozon 模板 / 旧测试 fixture）。
    '[class*="review"]',
    '[data-review]',
    '[class*="comment"]',
    '[class*="feedback"]',
    '[class*="otziv"]',
    '[class*="reviewItem" i]',
    '[class*="commentItem" i]',
    '[data-widget*="reviewItem" i]',
    'article[class*="review"]',
  ];
  var CARD_UNION = CARD_SELECTORS.join(', ');

  // 多种 section 选择器（用于「候选 section 根」：同时考虑 id 容器和 widget 容器）
  var SECTION_ROOT_CANDIDATES = [
    '[id="section-reviews" i]',
    '#reviews',
    '#comments',
    '[data-widget="webListReviews" i]',  // 实际 Ozon 列表容器
    '[data-widget="webReviews" i]',      // 也可能是外层 widget 容器
  ].join(', ');

  var main = (async function () {
    try {
      // 暴露纯函数供单测（仅挂载到 window，无副作用，不影响主流程）。
      // probe 注入在 helper / regex 声明之后，确保 helper 能安全被外部调用。
      if (typeof window !== 'undefined' && window) {
        try {
          window.__ozonReviewsProbe = {
            detectRating: detectRating,
            collectReviewsFromState: collectReviewsFromState,
            _collectCandidates: collectCandidates,
            _passesContentHeuristic: passesContentHeuristic,
            _looksLikeReview: looksLikeReview,
          };
        } catch (e) {}
      }

      function sleep(ms) { return new Promise(function (r) { setTimeout(r, ms); }); }

      // ---- 1) 点击评论 tab（多路候选，匹配文本 / href / role）----
      function tryClickTab() {
        var candidates = document.querySelectorAll(
          'a[href*="reviews" i], a[href*="otzyv" i], [role="tab"], button, [class*="tab" i], [class*="reviews" i], [class*="otziv" i], [data-widget*="review" i], [data-widget*="otziv" i], [class*="ReviewsTab" i], [class*="reviewTab" i]'
        );
        var re = /review|reviews|отзыв|отзывы|показать\s+отзывы|читать\s+отзывы/i;
        var matched = 0;
        var clicked = false;
        for (var t = 0; t < candidates.length; t++) {
          var el = candidates[t];
          var txt = ((el.innerText || el.textContent || '').trim()).toLowerCase();
          var href = (el.getAttribute && el.getAttribute('href') || '').toLowerCase();
          var isMatch = re.test(txt + ' ' + href) || txt === 'отзывы' || txt === 'отзыв';
          if (isMatch) {
            matched++;
            if (!clicked) {
              try { el.click(); clicked = true; } catch (e) {}
            }
          }
        }
        return { count: matched, clicked: clicked };
      }
      var tabResult = tryClickTab();
      var tabCandidates = tabResult.count;
      // ---- 2) 等待异步加载：在评论区容器内逐步滚动 + 点击「更多」----
      function findReviewsSection() {
        try {
          return document.querySelector(SECTION_UNION) || null;
        } catch (e) {
          return null;
        }
      }
      // 检测评论 DOM 是否已经渲染（data-review-uuid 卡片 / 旧版评论容器 / section 内候选卡）。
      function hasReviewDom() {
        try {
          if (document.querySelector('[data-review-uuid]')) return true;
          if (document.querySelector('[data-widget="webReviews" i] [class*="review"], [data-widget="webReviews" i] [data-review]')) return true;
          var sec = findReviewsSection();
          if (sec && sec.querySelector(CARD_UNION)) return true;
        } catch (e) {}
        return false;
      }
      // 轮询等待评论 DOM 出现，最多等待 maxWaitMs；出现后立刻返回。
      async function waitForReviewsDom(maxWaitMs, intervalMs) {
        maxWaitMs = maxWaitMs || 8000;
        intervalMs = intervalMs || 300;
        var start = Date.now();
        while (Date.now() - start < maxWaitMs) {
          if (hasReviewDom()) return { found: true, waited: Date.now() - start };
          await sleep(intervalMs);
        }
        return { found: false, waited: Date.now() - start };
      }

      // 点击 tab 后不再固定 sleep 5s，而是轮询检测评论 DOM 是否已加载。
      // 检测到或 8s 超时时再继续后续滚动采集。
      var waitResult = await waitForReviewsDom(8000, 300);
      if (!waitResult.found) {
        // 超时兜底：再小等一会，让可能的慢速网络请求完成
        await sleep(1000);
      }
      function clickShowMore() {
        var btns = document.querySelectorAll('button, a, [class*="more" i], [class*="show" i], [class*="next" i], [class*="pagination" i]');
        var re = /more|ещё|еще|показать|show|загруз|加载|更多|следующ|далее|читать/i;
        for (var m = 0; m < btns.length; m++) {
          var mt = (btns[m].innerText || btns[m].textContent || '').toLowerCase();
          if (re.test(mt) && mt.length < 40) {
            try { btns[m].click(); } catch (e) {}
          }
        }
      }
      // 在评论区容器内逐步滚动，而不是一次性跳到页面底部；
      // 这样既能触发懒加载，又不会因页面突变导致元素丢失或反爬。
      var SCROLL_STEP = 500;
      function scrollReviews() {
        var sec = findReviewsSection();
        if (sec) {
          try {
            var currentTop = sec.scrollTop || 0;
            var maxTop = sec.scrollHeight - sec.clientHeight;
            var nextTop = Math.min(currentTop + SCROLL_STEP, maxTop > 0 ? maxTop : currentTop + SCROLL_STEP);
            sec.scrollTop = nextTop;
          } catch (e) {}
          // 同时让页面视口跟随评论区，避免评论区滚出可视区域
          try {
            var rect = sec.getBoundingClientRect();
            if (rect.bottom > window.innerHeight || rect.top < 0) {
              window.scrollBy(0, SCROLL_STEP);
            }
          } catch (e) {}
        } else {
          // 没有定位到评论区容器时，才回退到 body 的渐进滚动
          try { window.scrollBy(0, SCROLL_STEP); } catch (e) {}
        }
      }

      // 滚动 + 展开循环：每次滚动/点击后 sleep，并重新统计候选卡片数，
      // 直到不再增长或达到上限。增加迭代上限以兼容 5s 初始加载后的慢速懒加载。
      var lastCount = -1;
      for (var i = 0; i < 24; i++) {
        scrollReviews();
        clickShowMore();
        // 首次滚动多等一会，后续加快
        await sleep(i === 0 ? 1200 : 600);
        var probeCount = collectCandidates().length;
        if (probeCount === lastCount && i > 3) break;
        lastCount = probeCount;
      }
      await sleep(500);

      // ---- 3) 卡片候选收集（三层叠加 + 去重 + 启发式过滤）----
      function collectCandidates() {
        var seen = (typeof WeakSet === 'function') ? new WeakSet() : null;
        var out = [];
        function add(el) {
          if (!el) return;
          try {
            if (el.nodeType !== 1) return;
            if (el === document.documentElement || el === document.body) return;
          } catch (e) {}
          // 去重：DOM 元素当普通对象的 key 时 toString() 都退化为同一字符串，
          // 必须用 WeakSet.has（身份等价）或 out.indexOf 检查，杜绝误判合并所有候选。
          if (seen) {
            if (seen.has(el)) return;
            seen.add(el);
          } else if (out.indexOf(el) !== -1) {
            return;
          }
          out.push(el);
        }

        // Tier A: `[data-review-uuid]` 是 Ozon 当前真实评论卡片根。
        try {
          var tierA = document.querySelectorAll('[data-review-uuid]');
          for (var a = 0; a < tierA.length; a++) add(tierA[a]);
        } catch (e) {}

        // Tier A-legacy: 每个 `[data-widget="webReviews"]` 整体当作一张候选卡（旧测试 fixture / 早期 Ozon）。
        try {
          var tierALegacy = document.querySelectorAll('[data-widget="webReviews" i]');
          for (var al = 0; al < tierALegacy.length; al++) add(tierALegacy[al]);
        } catch (e) {}

        // Tier B: 多种 section 根 → 结构化候选（:scope > div > div、> div > div > div）。
        // 注意不用 findReviewsSection()（只取首个），改用 querySelectorAll 收集所有候选 section。
        try {
          var sections = document.querySelectorAll(SECTION_ROOT_CANDIDATES);
          for (var s = 0; s < sections.length; s++) {
            var sec = sections[s];
            // Tier A / Tier A-legacy 已收集过的不重复 Tier B
            if (seen && seen.has(sec)) continue;
            var tierB = sec.querySelectorAll(
              ':scope > div > div, :scope > div > div > div, :scope > ul > li, :scope > ol > li'
            );
            for (var b = 0; b < tierB.length; b++) add(tierB[b]);
            // section 内 class 命中也加入
            var inSec = sec.querySelectorAll(CARD_UNION);
            for (var is = 0; is < inSec.length; is++) add(inSec[is]);
          }
        } catch (e) {}

        // Tier C: 旧 class 兜底（向后兼容旧 Ozon 模板 / 旧测试 fixture）。
        try {
          var tierC = document.querySelectorAll(CARD_UNION);
          for (var c = 0; c < tierC.length; c++) add(tierC[c]);
        } catch (e) {}

        return out;
      }

      // ---- 4) 解析评论卡片 ----
      function textOf(sel, root) {
        var n = root.querySelector(sel);
        return n ? (n.innerText || n.textContent || '').trim() : '';
      }

      // 启发式兜底：当 class 不含 name/author/user/nick 时（混淆 class 场景），从卡片内
      // 短文本节点中找首个符合俄文人名模式的串（含首字母与可选中间名/姓氏）。
      function extractNickname(card) {
        try {
          // 1) 新版 Ozon：作者名在 div.jl0_24 内的 span.tsCompactControl500Medium
          var direct = textOf('[class*="jl0_24"] span, [class*="tsCompactControl500Medium"]', card);
          if (direct) return direct;
          // 2) class 命中
          direct = textOf('[class*="name" i], [class*="author" i], [class*="user" i], [class*="nick" i]', card);
          if (direct) return direct;
          // 3) 启发式：短文本（≤60 字符）+ 完整俄文人名模式
          var nodes = card.querySelectorAll('span, div, a, p');
          for (var i = 0; i < nodes.length; i++) {
            var t = (nodes[i].innerText || nodes[i].textContent || '').trim();
            if (!t || t.length > 60) continue;
            // 形如「Эдуард Б.」「Мария П.」「Иван Иванов」「Иван Иванович」
            if (/^[А-ЯЁ][а-яё]{1,15}(?:\s+[А-ЯЁ][а-яё]{1,15}){0,2}(?:\s+[А-ЯЁ]\.)?$/.test(t)) {
              return t;
            }
          }
        } catch (e) {}
        return '';
      }

      // 启发式兜底：当 time / class 日期选择器失效时，从短文本中匹配俄月或 ISO 日期。
      function extractTime(card) {
        try {
          // 1) 新版 Ozon：日期 div.o2j_24
          var direct = textOf('[class*="o2j_24"]', card);
          if (direct) return direct;
          // 2) 直接命中
          direct = textOf('[class*="date" i], time, [class*="time" i]', card) || card.getAttribute('datetime') || '';
          if (direct) return direct;
          // 3) 启发式：含俄月份或 ISO 日期
          var nodes = card.querySelectorAll('span, div, time');
          for (var i = 0; i < nodes.length; i++) {
            var t = (nodes[i].innerText || nodes[i].textContent || '').trim();
            if (!t || t.length > 80) continue;
            if (RU_DATE_LIKE.test(t) || ISO_DATE.test(t)) return t;
          }
        } catch (e) {}
        return '';
      }

      // 提取评论正文：优先新版 Ozon 精确文本 span，再回退通用选择器。
      function extractContent(card) {
        try {
          // 1) 新版 Ozon：精确评论文本 span（class 如 j4o_24）
          var direct = textOf('[class*="j4o_24"]', card);
          if (direct) return direct;

          // 2) 新版 Ozon 内容容器（class 如 o4j_24 / jo4_24），排除「Читать полностью」
          var containers = card.querySelectorAll('[class*="o4j_24"], [class*="jo4_24"]');
          for (var i = 0; i < containers.length; i++) {
            var txt = (containers[i].innerText || '').trim();
            txt = txt.replace(/Читать полностью\s*$/, '').trim();
            if (txt.length > 5) return txt;
          }

          // 3) 通用选择器（兼容旧 fixture / 测试）
          direct = textOf('[class*="text" i], [class*="content" i], [class*="body" i], p', card);
          if (direct) return direct;
        } catch (e) {}
        var fallback = (card.innerText || '').trim().replace(/Читать полностью\s*$/, '').trim();
        return fallback.slice(0, 2000);
      }

      // 提取视频 URL：支持真实 <video> 标签和 Ozon 视频封面图（img src 含 /video-N/）。
      function extractVideoUrl(card) {
        try {
          // 1) 真实 <video>
          var video = card.querySelector('video') || card.querySelector('[class*="video" i]');
          if (video) {
            return video.getAttribute('src') ||
              video.getAttribute('data-src') ||
              (video.querySelector('source') ? video.querySelector('source').getAttribute('src') : '') ||
              '';
          }
          // 2) Ozon 视频封面图
          var imgs = card.querySelectorAll('img');
          for (var i = 0; i < imgs.length; i++) {
            var src = imgs[i].getAttribute('src') || '';
            if (src && (/\/video-\d+\//.test(src) || /s3\/video/.test(src))) {
              return src;
            }
          }
        } catch (e) {}
        return '';
      }

      function countFilledStars(card) {
        try {
          var allSvgs = card.querySelectorAll('svg');
          var stars = [];
          // 1) 先按 Ozon 星星 path 特征识别，避免把点赞/举报等图标也算进去
          for (var i = 0; i < allSvgs.length; i++) {
            var path = allSvgs[i].querySelector('path');
            if (path) {
              var d = path.getAttribute('d') || '';
              if (d.indexOf(OZON_STAR_PATH_SIGNATURE) !== -1) {
                stars.push(allSvgs[i]);
              }
            }
          }
          // 2) 兜底：未识别到特征 path 时，回退到旧的 class 选择器；
          // 注意：不再回退到「全部 svg」，否则点赞/举报/排序等图标会被误算成星星。
          if (stars.length === 0) {
            stars = Array.prototype.slice.call(card.querySelectorAll('[class*="star" i], svg[class*="star" i], [class*="rating" i] svg, [class*="Star"]'));
          }
          var filled = 0;
          for (var s = 0; s < stars.length; s++) {
            var cls = (stars[s].getAttribute && stars[s].getAttribute('class')) || '';
            var lower = cls.toLowerCase();
            if (/empty|off|inactive|disabled|gray|grey|outline/i.test(lower)) continue;
            if (/fill|filled|active|on\b|full|selected|highlight/i.test(lower)) { filled++; continue; }
            var fillAttr = '';
            try {
              var path = stars[s].querySelector && stars[s].querySelector('path');
              if (path) fillAttr = (path.getAttribute && path.getAttribute('fill')) || '';
              else fillAttr = (stars[s].getAttribute && stars[s].getAttribute('fill')) || '';
            } catch (e) {}
            if (fillAttr && !/none|transparent|rgba\(0/i.test(fillAttr)) filled++;
          }
          return filled;
        } catch (e) { return 0; }
      }

      function detectRating(card) {
        var dr = card.getAttribute('data-rating');
        if (!dr) {
          var child = card.querySelector('[data-rating]');
          if (child) dr = child.getAttribute('data-rating');
        }
        if (dr) {
          var r = parseInt(dr, 10);
          if (!isNaN(r) && r >= 1 && r <= 5) return r;
        }
        var labels = [];
        var own = (card.getAttribute && (card.getAttribute('aria-label') || card.getAttribute('title'))) || '';
        if (own) labels.push(own);
        var attrEls = card.querySelectorAll('[aria-label], [title]');
        for (var a = 0; a < attrEls.length; a++) {
          var av = (attrEls[a].getAttribute('aria-label') || attrEls[a].getAttribute('title') || '');
          if (av) labels.push(av);
        }
        var labelStr = labels.join(' ').toLowerCase();
        var m = labelStr.match(/(\d)\s*(?:звез|star|из\s*\d|оценк|рейтинг)/i);
        if (m) {
          var rr = parseInt(m[1], 10);
          if (rr >= 1 && rr <= 5) return rr;
        }
        var starText = (card.innerText || card.textContent || '');
        var unicodeStars = (starText.match(/★/g) || []).length;
        if (unicodeStars >= 1 && unicodeStars <= 5) return unicodeStars;
        var svgFilled = countFilledStars(card);
        if (svgFilled >= 1 && svgFilled <= 5) return svgFilled;
        return 0;
      }

      var candidates = collectCandidates();
      // 启发式过滤：仅 Tier B 候选需要过滤（因为 Tier A / Tier C 是「受信任的」）。
      // 实现：找出每个候选是否来自 Tier B（通过反向跟踪），仅对这些做 heuristic check。
      // 简化做法：对每张候选若 lookLikeReview 失败 → 仍保留（向后兼容），但启发式 pass
      // 后会被 detectRating 进一步收紧到 1/2/5；这样短 legacy 模板也能继续工作。
      // 具体策略：保留所有候选，让 detectRating 兜底。
      var cards2 = candidates;

      var pos = [];
      var neg = [];
      for (var c = 0; c < cards2.length; c++) {
        var card = cards2[c];
        // 如果当前元素包含 data-review-uuid 子节点但自身不是评论卡片根，
        // 说明它是 wrapper 容器，跳过以避免同一条评论被重复提取。
        if (card.querySelector('[data-review-uuid]') && !card.getAttribute('data-review-uuid')) continue;
        var rating = detectRating(card);
        if (rating !== 1 && rating !== 2 && rating !== 5) continue;
        var content = extractContent(card);
        // 过滤掉无正文内容的噪声卡片（如排序栏、空容器），保证结果干净。
        if (!content || content.length < 2) continue;
        var bucket = rating === 5 ? pos : neg;
        if (bucket.length >= 10) continue;
        var time = extractTime(card);
        var nickname = extractNickname(card);
        var videoUrl = extractVideoUrl(card);
        bucket.push({
          rating: rating,
          content: content,
          time: time,
          nickname: nickname,
          video_url: videoUrl || '',
        });
      }

      var all = pos.concat(neg);

      // ---- 5) 兜底：从页面内嵌状态取评论（DOM 为空时）----
      var stateReviewsArr = [];
      if (all.length === 0) {
        try {
          stateReviewsArr = collectReviewsFromState();
          for (var sr = 0; sr < stateReviewsArr.length; sr++) {
            var rv = stateReviewsArr[sr];
            var r2 = parseInt(rv.rating, 10);
            if (r2 !== 1 && r2 !== 2 && r2 !== 5) continue;
            var b2 = r2 === 5 ? pos : neg;
            if (b2.length >= 10) continue;
            b2.push({
              rating: r2,
              content: rv.content || '',
              time: rv.time || '',
              nickname: rv.nickname || '',
              video_url: rv.video_url || '',
            });
          }
          all = pos.concat(neg);
        } catch (e) {}
      }

      if (all.length === 0) {
        // ---- 诊断输出：供用户在真机回贴一次即可精确定位选择器漂移 ----
        var sectionFound = !!findReviewsSection();
        var cardCounts = {};
        for (var ci = 0; ci < CARD_SELECTORS.length; ci++) {
          try {
            cardCounts[CARD_SELECTORS[ci]] = document.querySelectorAll(CARD_SELECTORS[ci]).length;
          } catch (e) {
            cardCounts[CARD_SELECTORS[ci]] = -1;
          }
        }
        var tierACount = 0;
        try { tierACount = document.querySelectorAll('[data-review-uuid]').length; } catch (e) {}
        var tierALegacyCount = 0;
        try { tierALegacyCount = document.querySelectorAll('[data-widget="webReviews" i]').length; } catch (e) {}
        var tierBCount = 0;
        try {
          var secDiag = document.querySelectorAll(SECTION_ROOT_CANDIDATES);
          for (var ti = 0; ti < secDiag.length; ti++) {
            try {
              tierBCount += secDiag[ti].querySelectorAll(
                ':scope > div > div, :scope > div > div > div, :scope > ul > li, :scope > ol > li'
              ).length;
            } catch (e) {}
          }
        } catch (e) {}
        var heuristicPassCount = 0;
        try {
          for (var pc = 0; pc < candidates.length; pc++) {
            if (passesContentHeuristic(candidates[pc])) heuristicPassCount++;
          }
        } catch (e) {}
        var reviewClasses = [];
        var seenCls = {};
        try {
          var clsEls = document.querySelectorAll('[class]');
          var scanned = 0;
          for (var ri = 0; ri < clsEls.length && scanned < 4000; ri++) {
            scanned++;
            var cn = clsEls[ri].className;
            if (typeof cn !== 'string' || !cn) continue;
            var toks = cn.split(/\s+/);
            for (var ti = 0; ti < toks.length; ti++) {
              var tk = toks[ti];
              if (/review|otziv|comment|feedback/i.test(tk) && !seenCls[tk] && reviewClasses.length < 30) {
                seenCls[tk] = 1;
                reviewClasses.push(tk);
              }
            }
          }
        } catch (e) {}
        var heuristicSamples = [];
        try {
          for (var hs = 0; hs < candidates.length && heuristicSamples.length < 3; hs++) {
            if (!passesContentHeuristic(candidates[hs])) continue;
            var el = candidates[hs];
            var ht = (el.innerText || el.textContent || '').trim();
            heuristicSamples.push({
              className: (el.getAttribute && el.getAttribute('class')) || '',
              dataWidget: (el.getAttribute && el.getAttribute('data-widget')) || '',
              textLength: ht.length,
              outerHtmlPreview: ((el.outerHTML || '').slice(0, 500)),
            });
          }
        } catch (e) {}
        var diag = {
          stage: 'empty',
          tabCandidates: tabCandidates,
          sectionFound: sectionFound,
          cardCounts: cardCounts,
          tierACount: tierACount,
          tierALegacyCount: tierALegacyCount,
          tierBCount: tierBCount,
          heuristicPassCount: heuristicPassCount,
          reviewClasses: reviewClasses,
          heuristicSamples: heuristicSamples,
          stateReviews: { found: stateReviewsArr.length > 0, length: stateReviewsArr.length },
        };
        return { ok: false, reason: 'empty', diag: diag };
      }
      return { ok: true, reviews: all };
    } catch (e) {
      return {
        ok: false,
        reason: 'structure',
        detail: String((e && e.message) ? e.message : e),
      };
    }

    // ---- 从页面内嵌状态递归查找评论数组（最佳努力）----
    function collectReviewsFromState() {
      var out = [];
      var names = [
        '__NUXT__', '__NUXT', '__INITIAL_STATE__', '__PRELOADED_STATE__',
        '__STATE__', '__APP_STATE__', '__appState', 'reduxState', '__initialState'
      ];
      var candidates = [];
      for (var n = 0; n < names.length; n++) {
        try { if (window[names[n]] != null) candidates.push(window[names[n]]); } catch (e) {}
      }
      try {
        var keys = Object.keys(window);
        for (var k = 0; k < keys.length; k++) {
          if (/NUXT|STATE|INITIAL|PRELOADED/i.test(keys[k])) {
            try { if (window[keys[k]] != null) candidates.push(window[keys[k]]); } catch (e) {}
          }
        }
      } catch (e) {}

      var REVIEW_KEYS = { reviews: 1, reviewlist: 1, comments: 1, feedbacks: 1, opinions: 1, items: 1 };

      function toReview(o) {
        if (!o || typeof o !== 'object') return null;
        var rating = o.rating != null ? o.rating : (o.score != null ? o.score : (o.stars != null ? o.stars : null));
        var content = o.text || o.content || o.comment || o.body || o.description || '';
        var time = o.dateTime || o.publishedDate || o.createdAt || o.date || o.time || '';
        var nickname = o.author || o.userName || o.userFirstName || o.name || o.nickname || '';
        var video = o.videoUrl || o.video || '';
        if (rating == null && !content) return null;
        return { rating: rating, content: typeof content === 'string' ? content : '', time: typeof time === 'string' ? time : '', nickname: typeof nickname === 'string' ? nickname : '', video_url: typeof video === 'string' ? video : '' };
      }

      function walk(obj, depth) {
        if (depth > 12 || out.length > 200) return;
        if (obj == null || typeof obj !== 'object') return;
        if (Array.isArray(obj)) {
          for (var i = 0; i < obj.length && out.length < 200; i++) {
            var r = toReview(obj[i]);
            if (r) out.push(r);
            else walk(obj[i], depth + 1);
          }
          return;
        }
        for (var key in obj) {
          if (!Object.prototype.hasOwnProperty.call(obj, key)) continue;
          var lk = key.toLowerCase();
          var val = obj[key];
          if (REVIEW_KEYS[lk] && Array.isArray(val)) {
            for (var j = 0; j < val.length && out.length < 200; j++) {
              var rv = toReview(val[j]);
              if (rv) out.push(rv);
              else walk(val[j], depth + 1);
            }
          }
          walk(val, depth + 1);
        }
      }

      for (var c = 0; c < candidates.length; c++) walk(candidates[c], 0);
      return out;
    }
  })();

  return Promise.race([main, timeoutGuard]);
})();
