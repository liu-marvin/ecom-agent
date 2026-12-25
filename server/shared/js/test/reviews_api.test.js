// 「评论不跳页」探针（ozon_reviews_api.js）的离线测试：Node + jsdom，注入假 fetcher。
//
// 运行：node server/shared/js/test/reviews_api.test.js
//
// 覆盖：
//   1) 正常两页（有用排序 + 低分排序）合并、按 uuid 去重、字段映射（评分/正文/时间/昵称/视频）；
//   2) 评分是字符串 "5" 或数字 5 都能识别；正文为空时用 positive/negative 兜底；
//   3) 当前页是 /reviews/ 子页时，请求路径仍归一化到 /product/<slug>/reviews/；
//   4) 失败分诊：无 list widget / 有 total 但解析为空 / 真正零评论（ok:true）。
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

const SRC = fs.readFileSync(path.join(__dirname, '..', 'ozon_reviews_api.js'), 'utf8');

let passed = 0;
let failed = 0;

function assert(cond, msg) {
  if (cond) passed++;
  else {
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

function review(o) {
  return {
    uuid: o.uuid || 'u-' + Math.random().toString(36).slice(2),
    createdAt: o.createdAt || 1793210237,
    author: { firstName: o.firstName === undefined ? 'Иван' : o.firstName, lastName: o.lastName || '' },
    content: {
      comment: o.comment || '',
      positive: o.positive || '',
      negative: o.negative || '',
      score: o.score === undefined ? '5' : o.score,
      videos: o.videos || [],
    },
  };
}

// pages: { usefulness_desc: [...reviews], score_asc: [...] }；缺省的 sort 返回 null（模拟 404/空）
function makeFetcher(pages) {
  const calls = [];
  const fetchFn = async (url) => {
    calls.push(url);
    // sort 在 `url=` 参数里被整体编码，先解码再取，否则永远取不到排序值。
    const m = /sort=([^&]+)/.exec(decodeURIComponent(url));
    const sort = m ? decodeURIComponent(m[1]) : '';
    const list = pages[sort];
    if (list === undefined || list === null) return { ok: false };
    return {
      ok: true,
      async json() {
        return {
          widgetStates: {
            'webListReviews-1-default-1': JSON.stringify({
              total: pages.__total === undefined ? list.length : pages.__total,
              reviews: list,
            }),
          },
        };
      },
    };
  };
  return { fetchFn, calls };
}

async function runProbe(pages, pageUrl) {
  const dom = new JSDOM('<!doctype html><html><body></body></html>', {
    runScripts: 'outside-only',
    url: pageUrl || 'https://www.ozon.ru/product/test-2454320458/',
  });
  const { fetchFn, calls } = makeFetcher(pages);
  dom.window.__OZON_REVIEWS_FETCH__ = fetchFn;
  const result = await dom.window.eval(SRC);
  return { result, calls };
}

(async function main() {
  section('正常两页：合并 + 去重 + 字段映射');
  {
    const first = review({
      uuid: 'a1',
      comment: '  Отличные часы,  доставка быстрая ',
      score: '5',
      firstName: 'Анна',
      lastName: 'П.',
      createdAt: 1793210237,
      videos: [{ url: 'https://v-1.ozone.ru/vod/a.mp4', previewUrl: 'https://cdn/c.jpg' }],
    });
    const second = review({ uuid: 'b2', comment: 'Брак, не работает', score: '1', firstName: 'Олег' });
    const third = review({ uuid: 'c3', comment: 'Нормально', score: 3 });
    const pages = {
      usefulness_desc: [first, second],
      score_asc: [second, third], // 与第一页重复的 b2 必须去重
      __total: 2050,              // 接口给的商品总评论数，与单页条数无关
    };
    const { result, calls } = await runProbe(pages);

    assert(result.ok === true, 'ok 应为 true');
    eq(result.source, 'api-page', 'source');
    eq(result.total, 2050, 'total 取接口值（非单页条数）');
    eq(result.reviews.length, 3, '去重后 3 条');
    eq(result.reviews.map((r) => r.rating), [5, 1, 3], '评分按页顺序');
    eq(result.reviews[0].content, 'Отличные часы, доставка быстрая', '正文压缩空白');
    eq(result.reviews[0].nickname, 'Анна П.', '昵称拼接');
    eq(result.reviews[0].time, '2026-10-28', 'createdAt → YYYY-MM-DD');
    eq(
      result.reviews[0].video_url,
      'https://v-1.ozone.ru/vod/a.mp4',
      '视频取 content.videos[0].url'
    );
    assert(
      decodeURIComponent(calls[0]).includes('/product/test-2454320458/reviews/?sort=usefulness_desc'),
      `首个请求应打到商品评论页（实得 ${calls[0]}）`
    );
    assert(
      calls[0].indexOf('/api/entrypoint-api.bx/page/json/v2?url=') === 0,
      '走 composer 代理路径'
    );
  }

  section('正文为空时用 positive/negative 兜底；评分数字/字符串都能识别');
  {
    const pages = {
      usefulness_desc: [
        review({ uuid: 'p1', positive: 'Удобно', negative: 'Тяжело', score: 4 }),
        review({ uuid: 'n1', comment: '', positive: '', negative: '', score: 2 }), // 无正文 → 丢弃
      ],
    };
    const { result } = await runProbe(pages);
    eq(result.reviews.length, 1, '无正文评论被丢弃');
    eq(result.reviews[0].content, 'Удобно Тяжело', 'positive/negative 合并');
    eq(result.reviews[0].rating, 4, '数字评分可识别');
  }

  section('当前页在 /reviews/ 子页时，请求路径仍归一化到商品页');
  {
    const { calls } = await runProbe(
      { usefulness_desc: [review({})] },
      'https://www.ozon.ru/product/some-slug-123456/reviews/?page=2'
    );
    assert(
      calls[0].includes(encodeURIComponent('/product/some-slug-123456/reviews/')),
      `应从子页还原到 /product/<slug>/reviews/（实得 ${calls[0]}）`
    );
    assert(!calls[0].includes('reviews/reviews'), '不得重复拼接 reviews 段');
  }

  section('分诊：widget 缺失 / 有 total 但解析为空 / 真正零评论');
  {
    const noWidget = await runProbe({});
    assert(noWidget.result.ok === false, '无 widget 应 ok:false');
    eq(noWidget.result.reason, 'no-list-widget', 'reason');

    const emptyParse = await runProbe({ usefulness_desc: [], score_asc: [], __total: 2031 });
    assert(emptyParse.result.ok === false, 'total>0 但无解析结果应失败（回退 DOM）');
    eq(emptyParse.result.reason, 'empty-parse', 'reason');

    const zero = await runProbe({ usefulness_desc: [], score_asc: [], __total: 0 });
    assert(zero.result.ok === true, 'total=0 且确实无评论应成功');
    eq(zero.result.total, 0, 'total=0');
    eq(zero.result.reviews.length, 0, '无评论');
  }

  section('总评论数：顶层 total 缺失时回退 paging.total');
  {
    const dom = new JSDOM('<!doctype html><html><body></body></html>', {
      runScripts: 'outside-only',
      url: 'https://www.ozon.ru/product/test-2454320458/',
    });
    dom.window.__OZON_REVIEWS_FETCH__ = async () => ({
      ok: true,
      async json() {
        return {
          widgetStates: {
            'webListReviews-1-default-1': JSON.stringify({
              paging: { total: 2031, page: 1, perPage: 30 },
              reviews: [review({ uuid: 'z1', comment: 'ok', score: '5' })],
            }),
          },
        };
      },
    });
    const result = await dom.window.eval(SRC);
    eq(result.total, 2031, 'total 取 paging.total');
    eq(result.reviews.length, 1, '评论仍正常解析');
  }

  section('非商品页直接拒绝');
  {
    const { result, calls } = await runProbe(
      { usefulness_desc: [review({})] },
      'https://www.ozon.ru/category/dom-i-sad-14500/'
    );
    assert(result.ok === false, '类目页应 ok:false');
    eq(result.reason, 'not-product-page', 'reason');
    eq(calls.length, 0, '不应发出请求');
  }

  console.log(`\n${failed === 0 ? '✅' : '❌'} passed=${passed} failed=${failed}`);
  process.exit(failed === 0 ? 0 : 1);
})();
