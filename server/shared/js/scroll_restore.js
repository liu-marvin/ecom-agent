(() => new Promise((resolve) => {
  // 与 stage1_scroll.js 保持一致的滚动容器定位，确保重启后恢复到同一容器。
  function isScrollable(el) {
    if (!el || el === window) return false;
    if (el.nodeType !== 1) return false;
    const isRoot = el === document.scrollingElement;
    const hasScrollSize = el.scrollHeight > (el.clientHeight + 2);
    if (isRoot) return hasScrollSize;
    const style = window.getComputedStyle(el);
    const overflowY = style.overflowY || style.overflow || 'visible';
    const overflow = style.overflow || 'visible';
    const scrollableStyle = /(auto|scroll|overlay)/.test(overflowY) || /(auto|scroll|overlay)/.test(overflow);
    return scrollableStyle && hasScrollSize;
  }

  function findScroller() {
    const se = document.scrollingElement;
    if (isScrollable(se)) return se;

    const known = document.querySelector('#contentScrollPaginator');
    if (isScrollable(known)) return known;

    const tile = document.querySelector('.tile-root') || document.querySelector('a[href*="/product/"]');
    if (tile) {
      let p = tile.parentElement;
      while (p) {
        if (isScrollable(p)) return p;
        p = p.parentElement;
      }
    }

    let best = null;
    let bestH = 0;
    try {
      const containers = document.querySelectorAll('main, section, div');
      const limit = Math.min(containers.length, 400);
      for (let i = 0; i < limit; i++) {
        const el = containers[i];
        if (isScrollable(el) && el.scrollHeight > bestH) {
          bestH = el.scrollHeight;
          best = el;
        }
      }
    } catch (e) {}
    return best;
  }

  const scroller = findScroller();
  const docEl = document.documentElement;
  const body = document.body;

  function readTop() {
    if (scroller) return scroller.scrollTop || 0;
    return window.pageYOffset || (docEl && docEl.scrollTop) || (body && body.scrollTop) || 0;
  }
  function readClientHeight() {
    if (scroller) return scroller.clientHeight || scroller.offsetHeight || window.innerHeight;
    return window.innerHeight || 900;
  }
  function readScrollHeight() {
    if (scroller) return scroller.scrollHeight || 0;
    return Math.max(docEl ? docEl.scrollHeight : 0, body ? body.scrollHeight : 0);
  }
  function setScrollTop(value) {
    if (!scroller) {
      try { window.scrollTo({ top: value, behavior: 'instant' }); } catch (e) {}
      return;
    }
    try {
      if (typeof scroller.scrollTo === 'function') {
        scroller.scrollTo({ top: value, behavior: 'instant' });
        return;
      }
    } catch (e) {}
    try { scroller.scrollTop = value; } catch (e) {}
  }

  // 会话重启或主动重建后页面回到顶部，但 seen 已记录大量 SKU；若不恢复滚动位置，
  // 重复扫描已采区域会让「连续无新增」误触发停止。逐步滚到底触发懒加载补高页面，
  // 直到回到目标位置或超时/触底（上限 12s，低于 EgoLite 15s evaluate 硬超时）。
  // 每步留 200ms 给 Ozon 懒加载请求与渲染，避免旧版 30ms×6=180ms 过早放弃。
  const target = Number(globalThis.__APT_RESTORE_TARGET__ || 0);
  if (target <= 0) {
    resolve(JSON.stringify({ top: readTop(), maxScroll: Math.max(0, readScrollHeight() - readClientHeight()), reached: false }));
    return;
  }
  const started = Date.now();
  const STEP_INTERVAL_MS = 200;
  const MAX_STAGNANT = 12;
  const MAX_ELAPSED_MS = 12000;
  let stagnant = 0;
  let lastH = readScrollHeight();

  function dispatchScrollEvents() {
    try {
      window.dispatchEvent(new Event('scroll', { bubbles: true }));
      document.dispatchEvent(new Event('scroll', { bubbles: true }));
    } catch (e) {}
  }

  function step() {
    const top = readTop();
    const max = Math.max(0, readScrollHeight() - readClientHeight());
    const reached = top >= target - 10;
    if (reached || Date.now() - started > MAX_ELAPSED_MS || stagnant >= MAX_STAGNANT) {
      resolve(JSON.stringify({
        top,
        target,
        maxScroll: max,
        reached,
        stagnant,
        elapsed: Date.now() - started,
      }));
      return;
    }
    const next = Math.min(target, Math.max(max, top + readClientHeight()));
    setScrollTop(next);
    dispatchScrollEvents();
    const h = readScrollHeight();
    if (h <= lastH + 1) stagnant += 1; else stagnant = 0;
    lastH = h;
    setTimeout(step, STEP_INTERVAL_MS);
  }
  step();
}))()
