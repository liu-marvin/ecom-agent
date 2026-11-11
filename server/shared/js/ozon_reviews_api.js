// Ozon 评论「不跳页」采集探针。
//
// 背景：旧探针 `extract_ozon_reviews.js` 靠点击「Отзывы」tab 采评论，而现网该 tab 是
// `/product/<slug>/reviews/` 的整页链接 —— 点击会把采集窗口导航到评论页，界面上看到的是
// 「Отзывы о товаре」而不是商品页。评论页内容同样由 composer 下发，因此可以在商品页内
// 直接 fetch 它的 widgetStates，零导航拿到同样的评论（还能按 sort 精确取低分页）。
//
// 数据源：/api/entrypoint-api.bx/page/json/v2?url=/product/<slug>/reviews/?sort=<sort>
//   webListReviews = {
//     total, paging, sortings:[{value:'usefulness_desc'|'score_desc'|'score_asc'}],
//     reviews: [{ uuid, createdAt(秒), author:{firstName,lastName},
//                 content:{ comment, positive, negative, score:'5',
//                           videos:[{url, previewUrl}] } }]
//   }
//
// 返回 `{ ok, source:'api-page', total, reviews:[{rating,content,time,nickname,video_url}] }`；
// 失败返回 `{ ok:false, reason }` —— 调用方据此回退到旧的点击式 DOM 探针。
//
// 测试钩子：
//   window.__OZON_REVIEWS_FETCH__ = async (url, init) => ({ ok, json() })  // 注入假 fetcher
//   window.__OZON_REVIEWS_DEBUG__ = true                                   // 回传 diag 细节
(async function () {
  // 一页 30 条；取两个排序页（默认「有用」+ 最低分），足以覆盖好/差评两个 bucket。
  var SORTS = ['usefulness_desc', 'score_asc'];

  function debugMode() {
    try {
      return !!(typeof window !== 'undefined' && window.__OZON_REVIEWS_DEBUG__);
    } catch (e) {
      return false;
    }
  }

  // 多段 JSON 解析：widget 值可能是字符串化的 JSON，也可能已被解析过。
  function parseLoose(v) {
    if (v === null || v === undefined) return null;
    if (typeof v === 'object') return v;
    if (typeof v !== 'string') return null;
    var s = v.trim();
    if (!s) return null;
    try {
      return JSON.parse(s);
    } catch (e) {}
    try {
      return JSON.parse(s.replace(/&quot;/g, '"').replace(/\\"/g, '"'));
    } catch (e) {}
    return null;
  }

  // PDP 有多个子页（/reviews/、/questions/ …），这里一律截到 /product/<slug>/。
  function productPath() {
    try {
      var p = String((typeof location !== 'undefined' && location.pathname) || '');
      var m = p.match(/^\/product\/[^\/]+\/?/);
      if (m) return m[0].replace(/\/+$/, '') + '/';
      return '';
    } catch (e) {
      return '';
    }
  }

  function pickKey(states, prefix) {
    if (!states) return '';
    for (var k in states) {
      if (Object.prototype.hasOwnProperty.call(states, k) && k.indexOf(prefix) === 0) return k;
    }
    return '';
  }

  function fetcher() {
    try {
      if (typeof window !== 'undefined' && typeof window.__OZON_REVIEWS_FETCH__ === 'function') {
        return window.__OZON_REVIEWS_FETCH__;
      }
    } catch (e) {}
    return typeof fetch === 'function' ? fetch : null;
  }

  // 拉一个排序页的 widgetStates；任何失败都返回 null（由调用方决定是否回退 DOM）。
  async function loadStates(path, sort, doFetch) {
    var target = path + 'reviews/?sort=' + encodeURIComponent(sort);
    var api = '/api/entrypoint-api.bx/page/json/v2?url=' + encodeURIComponent(target);
    var resp = await doFetch(api, {
      credentials: 'include',
      headers: { accept: 'application/json', 'x-o3-app-name': 'dweb_client' },
    });
    if (!resp || !resp.ok) return null;
    var json = await resp.json();
    return json && json.widgetStates ? json.widgetStates : null;
  }

  function fmtTime(ts) {
    var n = Number(ts);
    if (!n || n < 0) return '';
    try {
      return new Date(n * 1000).toISOString().slice(0, 10);
    } catch (e) {
      return '';
    }
  }

  // 单条评论归一化；评分非法或无正文的丢弃（与 dom_parse::parse_reviews 口径一致）。
  function mapReview(r) {
    if (!r || typeof r !== 'object') return null;
    var c = r.content && typeof r.content === 'object' ? r.content : {};
    var rawScore = c.score !== undefined && c.score !== null ? c.score : r.score;
    var rating = parseInt(rawScore, 10);
    if (!(rating >= 1 && rating <= 5)) return null;
    var text = String(c.comment || '').replace(/\s+/g, ' ').trim();
    if (!text) {
      text = [c.positive, c.negative]
        .filter(function (x) { return !!x; })
        .join(' ')
        .replace(/\s+/g, ' ')
        .trim();
    }
    if (!text) return null;
    var a = r.author && typeof r.author === 'object' ? r.author : {};
    var nick = [a.firstName, a.lastName]
      .filter(function (x) { return !!x; })
      .join(' ')
      .trim();
    var videos = Array.isArray(c.videos) ? c.videos : [];
    var video = videos.length
      ? String(videos[0].url || videos[0].previewUrl || '')
      : '';
    return {
      rating: rating,
      content: text,
      time: fmtTime(r.createdAt),
      nickname: nick,
      video_url: video,
      uuid: String(r.uuid || ''),
    };
  }

  async function main() {
    var path = productPath();
    if (!path) return { ok: false, reason: 'not-product-page' };
    var doFetch = fetcher();
    if (!doFetch) return { ok: false, reason: 'no-fetch' };

    var diag = { pages: [] };
    var seen = {};
    var out = [];
    var total = 0;
    var listFound = false;

    for (var s = 0; s < SORTS.length; s++) {
      var states = null;
      try {
        states = await loadStates(path, SORTS[s], doFetch);
      } catch (e) {
        diag.pages.push({ sort: SORTS[s], error: String((e && e.message) || e) });
        continue;
      }
      if (!states) {
        diag.pages.push({ sort: SORTS[s], error: 'no-states' });
        continue;
      }
      var key = pickKey(states, 'webListReviews');
      if (!key) {
        diag.pages.push({ sort: SORTS[s], error: 'no-list-widget' });
        continue;
      }
      listFound = true;
      var list = parseLoose(states[key]);
      if (!list || typeof list !== 'object') {
        diag.pages.push({ sort: SORTS[s], error: 'bad-widget' });
        continue;
      }
      // 总评论数在 `paging.total`（`total` 顶层字段并非所有版本都有）。
      var t = Number(list.total || (list.paging && list.paging.total) || 0);
      if (t > total) total = t;
      var arr = Array.isArray(list.reviews) ? list.reviews : [];
      var added = 0;
      for (var i = 0; i < arr.length; i++) {
        var rv = mapReview(arr[i]);
        if (!rv) continue;
        var dedupe = rv.uuid || rv.rating + '|' + rv.content.slice(0, 80);
        if (seen[dedupe]) continue;
        seen[dedupe] = 1;
        out.push(rv);
        added++;
      }
      diag.pages.push({ sort: SORTS[s], got: arr.length, added: added });
      if (out.length >= 40) break;
    }

    // 一个 list widget 都没拿到 → 交给旧的点击式 DOM 探针（可能是页面结构/接口变了）。
    if (!listFound) return { ok: false, reason: 'no-list-widget', diag: diag };
    // 接口说「有评论」却一条没解析出来 → 视为解析/响应异常，回退 DOM 再试。
    if (total > 0 && out.length === 0) {
      return { ok: false, reason: 'empty-parse', total: total, diag: diag };
    }
    var result = { ok: true, source: 'api-page', total: total, reviews: out };
    if (debugMode()) result.diag = diag;
    return result;
  }

  try {
    if (typeof window !== 'undefined' && window) {
      window.__OZON_REVIEWS_API__ = { mapReview: mapReview, productPath: productPath };
    }
  } catch (e) {}

  return main();
})();
