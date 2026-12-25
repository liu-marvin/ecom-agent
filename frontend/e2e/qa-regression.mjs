/**
 * 采集箱列表页回归测试（无第三方测试框架依赖）
 *
 * 覆盖已修复缺陷与界面约束：
 *   Bug 1 —— 表格横向滚动失效（styles.css 中 .table-wrap 被 overflow:hidden 覆盖）
 *   Bug 2 —— 点击「货源」无反应（Collection.jsx openSources 缺少 try/catch）
 *   S1 —— 货源抽屉宽度为视口 95%，且列表含「平台」列（1688 / 拼多多 / 未知）
 *
 * 实现方式：
 *   1. 启动本地桩服务器，托管 `dist/` 构建产物，并对 `/api/*` 返回可控的桩数据；
 *   2. 用系统自带的 Headless Chrome 打开真实应用；
 *   3. 注入驱动脚本执行点击、等待、断言，结果 POST 回 Node 进程。
 *
 * 运行： node e2e/qa-regression.mjs
 * 退出码：0 = 全部通过，1 = 存在失败用例
 */
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const DIST = path.resolve(__dirname, '..', 'dist');
const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.ico': 'image/x-icon',
  '.json': 'application/json; charset=utf-8',
};

// ── 桩数据 ────────────────────────────────────────────────────────────────
const STUB_PRODUCTS = {
  total: 2,
  page: 1,
  page_size: 10,
  exchange_rate: 0.0779,
  items: [1, 2].map((i) => ({
    id: i,
    title: `回归测试商品 ${i} —— 标题需要足够长以撑开固定列宽度`,
    image: '',
    ozon_url: 'https://example.com/p/' + i,
    rating: 4.5,
    monthly_sales: 120 + i,
    delivery_mode: 'FBO',
    ad_fee_rate: 0.08,
    competitor_profit: 12.5,
    my_price: 999 + i,
    collection_price: 888,
    follow_count: 3,
    follow_lowest_price: 850,
    listed_at: '2026-01-01',
    category: '家居 / 收纳',
    weight: 0.5,
    size: '20x10x5',
    source_price: 30,
    intl_logistics: 12,
    category_commission: 0.15,
    last_mile: 5,
    other_fee: 1,
    collected_at: '2026-01-02 10:00:00',
    status: 'pending',
    price_basis: 'collection_price',
    profit_margin: 0.3,
  })),
};

const STUB_SOURCES = [
  { id: 11, spec: '规格 A / 蓝色', price: 30.5, monthly_sales: 500, moq: 2, freight_price: 0, shipping_time: '48小时内', link: 'https://detail.1688.com/offer/1.html', image: '' },
  { id: 12, spec: '规格 B / 红色', price: 33.0, monthly_sales: 220, moq: 1, freight_price: 6, shipping_time: '24小时内', link: 'https://detail.1688.com/offer/2.html', image: '' },
];

// 货源平台列场景：覆盖 1688 链接、拼多多链接、无链接，以及后端直接给 platform 字段四种情况。
const STUB_SOURCES_MIXED = [
  { id: 21, spec: '1688 货源', price: 10, link: 'https://detail.1688.com/offer/21.html', image: '' },
  { id: 22, spec: '拼多多货源', price: 20, link: 'https://pifa.pinduoduo.com/goods/detail/?gid=22', image: '' },
  { id: 23, spec: '无链接货源', price: 30, link: '', image: '' },
  { id: 24, spec: '后端字段优先', price: 40, link: '', platform: 'pdd', image: '' },
];

// ── 驱动脚本（运行在浏览器内）────────────────────────────────────────────
const DRIVER = /* js */ `
(() => {
  const results = [];
  const t = (name, pass, detail) => results.push({ name, pass: !!pass, detail: String(detail ?? '') });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

  async function waitFor(fn, timeout = 6000, step = 50) {
    const end = Date.now() + timeout;
    for (;;) {
      let v;
      try { v = fn(); } catch (e) { v = null; }
      if (v) return v;
      if (Date.now() > end) return null;
      await sleep(step);
    }
  }
  const byText = (sel, text) =>
    Array.from(document.querySelectorAll(sel)).find((e) => (e.textContent || '').includes(text));
  const drawerBody = () => document.querySelector('.drawer.open .d-body');
  const drawerText = () => (drawerBody()?.textContent || '');
  const toastText = () => (document.querySelector('.toast.show')?.textContent || '');
  // 桌面表格的「货源」是文本按钮，移动端卡片才是带 aria-label 的图标按钮，
  // 两种形态都要兼容，否则桌面场景下取不到按钮。
  const sourcesBtn = () =>
    document.querySelector('.table-wrap tbody tr button[aria-label="货源"]') ||
    Array.from(document.querySelectorAll('.table-wrap tbody tr button'))
      .find((b) => (b.textContent || '').trim() === '货源');

  async function gotoCollection() {
    const nav = await waitFor(() => byText('.nav-item', '采集箱'));
    if (!nav) throw new Error('未找到「采集箱」导航项');
    nav.click();
    const row = await waitFor(() => document.querySelector('.table-wrap tbody tr'));
    if (!row) throw new Error('采集箱表格未渲染出数据行');
  }

  // ── Bug 1：横向滚动 ────────────────────────────────────────────────
  function testHorizontalScroll() {
    const wrap = document.querySelector('.table-wrap');
    if (!wrap) return t('B1-00 .table-wrap 存在', false, '未找到 .table-wrap');
    const cs = getComputedStyle(wrap);

    t('B1-01 overflow-x 计算值为 auto（未被 hidden 覆盖）', cs.overflowX === 'auto', 'overflow-x=' + cs.overflowX);
    t('B1-02 overflow-y 计算值为 auto', cs.overflowY === 'auto', 'overflow-y=' + cs.overflowY);
    t('B1-03 position 为 relative（sticky/伪元素定位基准保留）', cs.position === 'relative', 'position=' + cs.position);

    const overflowPx = wrap.scrollWidth - wrap.clientWidth;
    t('B1-04 表格内容确实横向溢出（scrollWidth > clientWidth）', overflowPx > 5,
      'scrollWidth=' + wrap.scrollWidth + ' clientWidth=' + wrap.clientWidth + ' 溢出=' + overflowPx + 'px');

    wrap.scrollLeft = 300;
    const got = Math.round(wrap.scrollLeft);
    t('B1-05 可编程横向滚动（scrollLeft 写入生效）', got > 0, '期望 >0，实际 scrollLeft=' + got);

    // 固定列在滚动后仍吸附在容器两侧
    const wr = wrap.getBoundingClientRect();
    const leftCell = wrap.querySelector('tbody td.col-fixed-left-1');
    const rightCell = wrap.querySelector('tbody td.col-fixed-right');
    if (leftCell) {
      const d = Math.abs(leftCell.getBoundingClientRect().left - wr.left);
      t('B1-06 左固定列滚动后仍吸附左边缘（sticky 生效）', d <= 2, '偏差=' + d.toFixed(1) + 'px');
      t('B1-07 左固定列 position:sticky', getComputedStyle(leftCell).position === 'sticky',
        'position=' + getComputedStyle(leftCell).position);
    } else t('B1-06/07 左固定列', false, '未找到 td.col-fixed-left-1');
    if (rightCell) {
      const d = Math.abs(rightCell.getBoundingClientRect().right - wr.right);
      t('B1-08 右固定列滚动后仍吸附右边缘（sticky 生效）', d <= 20, '偏差=' + d.toFixed(1) + 'px');
    } else t('B1-08 右固定列', false, '未找到 td.col-fixed-right');

    // 回归探测：.table-wrap 变成滚动容器后，悬停扫光伪元素 translateX(140%)
    // 是否会把滚动区撑大、产生右侧空白（transform 会计入 scrollable overflow）
    wrap.scrollLeft = 0;
    const base = wrap.scrollWidth;
    const beforeTf = getComputedStyle(wrap, '::after').transform;
    const st = document.createElement('style');
    st.textContent =
      '.table-wrap.__qa_hover::after{transform:translateX(140%) skewX(-18deg) !important;transition:none !important;}';
    document.head.appendChild(st);
    wrap.classList.add('__qa_hover');
    void wrap.offsetHeight;
    const afterTf = getComputedStyle(wrap, '::after').transform;
    const hovered = wrap.scrollWidth;
    wrap.classList.remove('__qa_hover');
    st.remove();

    // 前置校验：确认模拟 hover 确实改变了伪元素 transform，避免测试假阳性
    t('B1-09a 模拟 :hover 已生效（伪元素 transform 发生变化）', beforeTf !== afterTf && afterTf !== 'none',
      '静止=' + beforeTf + '  模拟hover=' + afterTf);
    const delta = hovered - base;
    t('B1-09b 悬停扫光伪元素不产生额外横向滚动空白', delta <= 2,
      '静止 scrollWidth=' + base + '，模拟 :hover 后=' + hovered + '，多出 ' + delta + 'px 空白滚动区');

    wrap.scrollLeft = 0;
  }

  // ── Bug 3：展开 1688 货源抽屉时，左侧遮罩区出现斜向青色色块 ───────
  // 根因：.btn 没有 position/overflow，玻璃扫光 ::after（position:absolute; inset:0;
  // translateX(-140%) skewX(-18deg)）会锚定到 position:fixed + overflow:visible
  // 的 .drawer 上，光带被推到抽屉左侧遮罩区；抽屉内每个按钮各一条，叠加成
  // 大面积斜向青色光带。用绝对定位探针验证：修复后按钮必须是自身的定位基准
  // 且裁剪溢出，否则伪元素会逃到 fixed 抽屉上。
  function testButtonSweep() {
    const btn = document.querySelector('.btn');
    if (!btn) return t('B3-00 页面内存在 .btn', false, '未找到 .btn');

    const probe = document.createElement('span');
    probe.style.cssText = 'position:absolute;inset:0;pointer-events:none;';
    btn.appendChild(probe);
    const pb = probe.getBoundingClientRect();
    const bb = btn.getBoundingClientRect();
    probe.remove();
    const anchored = Math.abs(pb.width - bb.width) <= 2 && Math.abs(pb.height - bb.height) <= 2;
    t('B3-01 按钮是自身绝对定位内容的基准（扫光伪元素不锚定到 fixed 抽屉）', anchored,
      '按钮=' + Math.round(bb.width) + 'x' + Math.round(bb.height) +
      '，探针=' + Math.round(pb.width) + 'x' + Math.round(pb.height));

    const cs = getComputedStyle(btn);
    t('B3-02 按钮裁剪溢出内容（扫光不外溢到左侧遮罩）',
      cs.overflowX === 'hidden' || cs.overflow === 'hidden', 'overflow=' + cs.overflow);
  }

  // ── 主流程 ────────────────────────────────────────────────────────
  async function main() {
    const scenario = new URL(location.href).searchParams.get('qa') || 'ok';
    await gotoCollection();
    testButtonSweep();

    if (scenario === 'ok') {
      testHorizontalScroll();

      const btn = sourcesBtn();
      t('B2-01 列表行内存在「货源」按钮', !!btn, btn ? 'aria-label=货源' : '未找到按钮');
      // 说明：React 18 的状态提交是异步的，点击后同一同步周期内 DOM 尚未更新，
      // 因此此处等待渲染帧后再断言；「不等待网络就先开抽屉」的乐观打开语义
      // 由 slow 场景的 B2-06 覆盖（1.5s 延迟响应下 120ms 即可见抽屉）。
      const clickAt = performance.now();
      btn.click();
      const opened = await waitFor(() => document.querySelector('.drawer.open'), 500);
      t('B2-02 点击「货源」后抽屉打开', !!opened,
        opened ? '耗时 ' + Math.round(performance.now() - clickAt) + 'ms' : '500ms 内抽屉未出现');

      const ready = await waitFor(() => {
        const rows = document.querySelectorAll('.drawer.open .d-body tbody tr');
        return rows.length ? rows : null;
      }, 6000);
      t('B2-03 成功分支：货源列表正常渲染', ready && ready.length === 2,
        '期望 2 行，实际 ' + (ready ? ready.length : 0) + ' 行');
      t('B2-04 成功分支：不展示错误态', !drawerText().includes('加载失败'), drawerText().slice(0, 60));
      t('B2-05 成功分支：渲染货源规格文本', drawerText().includes('规格 A'), drawerText().slice(0, 80));
    }

    // ── 货源抽屉：95vw 宽度 + 平台列 ─────────────────────────────────
    if (scenario === 'platform') {
      const btn = sourcesBtn();
      t('S1-00 列表行内存在「货源」按钮', !!btn, btn ? '已找到' : '未找到');
      btn && btn.click();
      const rows = await waitFor(() => {
        const r = document.querySelectorAll('.drawer.open .d-body tbody tr');
        return r.length === 4 ? r : null;
      }, 6000);
      t('S1-01 混合平台货源列表渲染 4 行', !!rows, '实际 ' + (rows ? rows.length : 0) + ' 行');

      const drawer = document.querySelector('.drawer.open');
      const expected = Math.round(window.innerWidth * 0.95);
      const actual = drawer ? Math.round(drawer.getBoundingClientRect().width) : 0;
      t('S1-02 抽屉宽度为视口 95%', Math.abs(actual - expected) <= 2,
        '视口=' + window.innerWidth + '，期望≈' + expected + 'px，实际=' + actual + 'px');

      const ths = Array.from(document.querySelectorAll('.drawer.open .d-body thead th'));
      t('S1-03 表头第 2 列为「平台」', !!ths[1] && ths[1].textContent.trim() === '平台',
        '实际=' + (ths[1] ? ths[1].textContent.trim() : '(无)'));
      t('S1-04 每行单元格数与表头列数一致（新增列未漏 td）',
        !!rows && Array.from(rows).every((r) => r.querySelectorAll('td').length === ths.length),
        '表头 ' + ths.length + ' 列');

      const cols = rows ? Array.from(rows).map((r) => r.querySelectorAll('td')[1]?.textContent.trim()) : [];
      t('S1-05 平台列正确识别 1688 / 拼多多 / 未知 / 后端字段',
        JSON.stringify(cols) === JSON.stringify(['1688', '拼多多', '—', '拼多多']),
        '实际=' + JSON.stringify(cols));
    }

    if (scenario === 'slow') {
      sourcesBtn().click();
      await sleep(120);
      const d = drawerText();
      t('B2-06 加载中分支：抽屉打开并显示「加载货源中…」', d.includes('加载货源中'), '抽屉文本=' + d.slice(0, 60));
      const clearBtn = byText('.drawer.open .d-body button', '清除所有货源');
      t('B2-07 加载中分支：「清除所有货源」按钮禁用', !!clearBtn && clearBtn.disabled,
        clearBtn ? 'disabled=' + clearBtn.disabled : '未找到按钮');
      const ready = await waitFor(() => document.querySelectorAll('.drawer.open .d-body tbody tr').length ? true : null, 6000);
      t('B2-08 加载中分支：响应到达后切换为列表态', !!ready && !drawerText().includes('加载货源中'),
        '最终抽屉文本=' + drawerText().slice(0, 60));
    }

    if (scenario === 'fail') {
      sourcesBtn().click();
      const errShown = await waitFor(() => drawerText().includes('加载失败') ? true : null, 6000);
      t('B2-09 失败分支：抽屉保持打开而非「点击无反应」', !!document.querySelector('.drawer.open'),
        document.querySelector('.drawer.open') ? '抽屉存在' : '抽屉不存在');
      t('B2-10 失败分支：抽屉内展示「加载失败」错误态', !!errShown, '抽屉文本=' + drawerText().slice(0, 80));
      t('B2-11 失败分支：不再停留在 loading 态', !drawerText().includes('加载货源中'), drawerText().slice(0, 60));
      const tt = toastText();
      t('B2-12 失败分支：toast 提示「加载货源失败」', tt.includes('加载货源失败'), 'toast=' + (tt || '(空)'));
      const closeBtn = byText('.drawer.open .d-head button', '关闭');
      closeBtn && closeBtn.click();
      await sleep(100);
      t('B2-13 失败分支：可正常关闭抽屉', !document.querySelector('.drawer.open'), '关闭后 .drawer.open 应消失');
    }

    if (scenario === 'slow-close') {
      // 在途请求期间关闭抽屉，响应到达后不得把抽屉重新拉起（sourcesReqRef 竞态防护）
      sourcesBtn().click();
      await sleep(100);
      const closeBtn = byText('.drawer.open .d-head button', '关闭');
      t('B2-14 在途请求期间抽屉可被关闭', !!closeBtn, closeBtn ? '找到关闭按钮' : '未找到关闭按钮');
      closeBtn && closeBtn.click();
      await sleep(60);
      t('B2-15 关闭后抽屉立即消失', !document.querySelector('.drawer.open'), '');
      await sleep(2500); // 等待过期响应返回
      t('B2-16 过期响应到达后抽屉未被重新打开（丢弃在途请求）',
        !document.querySelector('.drawer.open'),
        document.querySelector('.drawer.open') ? '抽屉被过期响应重新打开' : '抽屉保持关闭');
    }

    // ── 第二轮：针对 deleteSource 加固的回归场景 ──────────────────────
    // 打开抽屉 → 点击某行「删除」→ 在确认弹窗点「确认」
    async function openDrawerAndConfirmDelete() {
      sourcesBtn().click();
      const ok = await waitFor(() => document.querySelectorAll('.drawer.open .d-body tbody tr').length ? true : null, 6000);
      if (!ok) throw new Error('货源列表未加载出来，无法测试删除');
      const delBtn = byText('.drawer.open .d-body tbody button', '删除');
      if (!delBtn) throw new Error('未找到「删除」按钮');
      delBtn.click();
      const okBtn = await waitFor(() => byText('.modal button', '确认'), 2000);
      if (!okBtn) throw new Error('未弹出删除确认弹窗');
      okBtn.click();
    }

    if (scenario === 'del-fail') {
      // DELETE 接口传输层失败：不得静默无反馈（与 Bug 2「点击无反应」同类）
      await openDrawerAndConfirmDelete();
      // 实现文案是「删除货源失败：…」，此前断言写成「删除失败」而永远匹配不上。
      const gotToast = await waitFor(() => (toastText().includes('删除货源失败') ? true : null), 5000);
      t('B3-01 删除接口网络失败时给出 toast 反馈（非静默失败）', !!gotToast,
        'toast=' + (toastText() || '(空)'));
      t('B3-02 删除接口网络失败不产生未处理 Promise 拒绝', errs.length === 0,
        errs.join(' | ') || '无');
    }

    if (scenario === 'del-close') {
      // DELETE 在途期间关闭抽屉 → 删除成功后的刷新不得把抽屉重新拉起
      await openDrawerAndConfirmDelete();
      await sleep(150);
      const closeBtn = byText('.drawer.open .d-head button', '关闭');
      t('B3-03 删除请求在途期间抽屉仍可关闭', !!closeBtn,
        closeBtn ? '找到关闭按钮' : '删除在途时抽屉不可交互');
      closeBtn && closeBtn.click();
      await sleep(60);
      t('B3-04 关闭后抽屉立即消失', !document.querySelector('.drawer.open'), '');
      await sleep(3000); // 等待 DELETE(1.5s) + 后续 getSources 刷新返回
      t('B3-05 删除后刷新的过期响应未把抽屉重新拉起',
        !document.querySelector('.drawer.open'),
        document.querySelector('.drawer.open')
          ? '抽屉被删除后的刷新响应重新打开（reqId 捕获时机过晚，守卫失效）'
          : '抽屉保持关闭');
    }
  }

  const errs = [];
  window.addEventListener('error', (e) => errs.push(String(e.message)));
  window.addEventListener('unhandledrejection', (e) => errs.push('unhandledrejection: ' + String(e.reason && e.reason.message || e.reason)));

  main()
    .catch((e) => t('FATAL 驱动脚本异常', false, String(e && e.stack || e)))
    .then(async () => {
      await sleep(200);
      t('X-01 页面无未捕获 JS 异常 / 未处理 Promise 拒绝', errs.length === 0, errs.join(' | ') || '无');
      fetch('/__qa__/report', {
        method: 'POST',
        keepalive: true,
        body: JSON.stringify({
          scenario: new URL(location.href).searchParams.get('qa') || 'ok',
          results,
        }),
      });
    });
})();
`;

// ── 桩服务器 ──────────────────────────────────────────────────────────────
let scenario = 'ok';
let onReport = () => {};

const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://127.0.0.1');
  const p = url.pathname;

  const json = (obj, code = 200) => {
    res.writeHead(code, { 'Content-Type': 'application/json; charset=utf-8' });
    res.end(JSON.stringify(obj));
  };

  if (p === '/__qa__/report') {
    let body = '';
    req.on('data', (c) => (body += c));
    req.on('end', () => {
      res.writeHead(204).end();
      try { onReport(JSON.parse(body)); } catch (e) { onReport({ error: String(e), raw: body }); }
    });
    return;
  }
  if (p === '/__qa__/driver.js') {
    res.writeHead(200, { 'Content-Type': MIME['.js'] });
    return res.end(DRIVER);
  }

  // 单个货源删除：DELETE /api/products/:id/sources/:sid
  const md = p.match(/^\/api\/products\/(\d+)\/sources\/(\d+)$/);
  if (md && req.method === 'DELETE') {
    if (scenario === 'del-fail') { req.socket.destroy(); return; }  // 传输层失败 → fetch reject
    if (scenario === 'del-close') {
      return setTimeout(() => json({ ok: true, note: '已删除货源' }), 1500);
    }
    return json({ ok: true, note: '已删除货源' });
  }

  // 货源列表接口：按场景返回
  const m = p.match(/^\/api\/products\/(\d+)\/sources$/);
  if (m) {
    if (scenario === 'fail') { req.socket.destroy(); return; }      // 制造网络层失败 → fetch reject
    if (scenario === 'platform') return json(STUB_SOURCES_MIXED);
    if (scenario === 'slow' || scenario === 'slow-close') {
      return setTimeout(() => json(STUB_SOURCES), 1500);
    }
    // del-close：删除后的刷新请求需较快返回，以便验证「过期响应是否重开抽屉」
    return json(STUB_SOURCES);
  }
  if (p === '/api/tasks') return json([]);
  if (p === '/api/shops') return json([{ id: 1, name: '回归测试店铺' }]);
  if (p === '/api/products') return json(STUB_PRODUCTS);
  if (p.startsWith('/api/')) return json({ ok: true });

  // 静态资源
  let file = p === '/' ? '/index.html' : p;
  const abs = path.join(DIST, file);
  if (!abs.startsWith(DIST) || !fs.existsSync(abs) || fs.statSync(abs).isDirectory()) {
    res.writeHead(404).end('not found');
    return;
  }
  let content = fs.readFileSync(abs);
  if (file === '/index.html') {
    content = Buffer.from(
      content.toString('utf8').replace('</body>', '<script src="/__qa__/driver.js"></script></body>')
    );
  }
  res.writeHead(200, { 'Content-Type': MIME[path.extname(abs)] || 'application/octet-stream' });
  res.end(content);
});

function runScenario(name, port) {
  scenario = name;
  return new Promise((resolve) => {
    const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'qa-chrome-'));
    let done = false;
    const finish = (payload) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      try { chrome.kill('SIGKILL'); } catch {}
      fs.rmSync(profile, { recursive: true, force: true });
      resolve(payload);
    };
    onReport = finish;
    const chrome = spawn(CHROME, [
      '--headless=new',
      // 运行在受限沙箱环境中时 Chrome 自带沙箱无法初始化，会导致 network service 反复崩溃
      '--no-sandbox',
      '--disable-setuid-sandbox',
      '--disable-gpu',
      '--disable-dev-shm-usage',
      '--no-first-run',
      '--no-default-browser-check',
      '--window-size=1280,900',
      '--user-data-dir=' + profile,
      `http://127.0.0.1:${port}/?qa=${name}`,
    ], { stdio: 'ignore' });
    const timer = setTimeout(
      () => finish({ scenario: name, results: [{ name: `[${name}] 场景超时`, pass: false, detail: '20s 内未收到浏览器回报' }] }),
      20000
    );
  });
}

// ── 主流程 ────────────────────────────────────────────────────────────────
if (!fs.existsSync(DIST)) {
  console.error('未找到 dist/，请先执行 npx vite build');
  process.exit(1);
}
if (!fs.existsSync(CHROME)) {
  console.error('未找到 Google Chrome，无法运行 headless 回归测试');
  process.exit(1);
}

await new Promise((r) => server.listen(0, '127.0.0.1', r));
const port = server.address().port;

const all = [];
// 可用 QA_SCENARIOS=ok,fail 只跑部分场景（资源受限环境下分批执行）
const SCENARIOS = (process.env.QA_SCENARIOS || 'ok,platform,slow,fail,slow-close,del-fail,del-close')
  .split(',')
  .filter(Boolean);
for (const s of SCENARIOS) {
  const rep = await runScenario(s, port);
  (rep.results || []).forEach((r) => all.push({ ...r, scenario: s }));
}
server.close();

let pass = 0, fail = 0;
console.log('\n================ 采集箱回归测试结果 ================\n');
for (const r of all) {
  const ok = r.pass;
  ok ? pass++ : fail++;
  console.log(`${ok ? '  PASS' : '× FAIL'}  [${r.scenario}] ${r.name}`);
  if (!ok || /B1-04|B1-09/.test(r.name)) console.log(`          ↳ ${r.detail}`);
}
console.log(`\n合计 ${all.length} 项：通过 ${pass}，失败 ${fail}\n`);
process.exit(fail ? 1 : 0);
