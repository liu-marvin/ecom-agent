(() => { return new Promise((resolve) => {
  // 判断元素是否在 Y 轴方向真正可滚动。
  // document.scrollingElement 比较特殊：即使 computed overflow 为 visible，只要高度超出也可滚动。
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

  // 三级策略定位真实滚动容器：
  //   1) document.scrollingElement；
  //   2) Ozon 已知容器 #contentScrollPaginator；
  //   3) 从商品卡片/商品链接向上找最近的可滚动祖先；
  //   4) 全局搜索滚动高度最大的可滚动容器；
  //   5) 都未找到则回退到整页（null 表示使用 window/documentElement）。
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
      const all = document.querySelectorAll('*');
      for (const el of all) {
        if (isScrollable(el) && el.scrollHeight > bestH) {
          bestH = el.scrollHeight;
          best = el;
        }
      }
    } catch (e) {}
    return best;
  }

  function scrollerTag(el) {
    if (!el) return 'window';
    if (el.id) return `${el.tagName}#${el.id}`;
    const cls = typeof el.className === 'string' ? el.className.trim().split(/\s+/)[0] : '';
    if (cls) return `${el.tagName}.${cls}`;
    return el.tagName;
  }

  const scroller = findScroller();
  const tag = scrollerTag(scroller);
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
      try { window.scrollTo(0, value); } catch (e) {}
      try { if (docEl) docEl.scrollTop = value; } catch (e) {}
      try { if (body) body.scrollTop = value; } catch (e) {}
    } else {
      try {
        if (typeof scroller.scrollTo === 'function') {
          scroller.scrollTo({ top: value, behavior: 'auto' });
          return;
        }
      } catch (e) {}
      try { scroller.scrollTop = value; } catch (e) {}
    }
  }

  // 检测毛子 ERP 插件等固定/大幅面覆盖层占用的视口高度。
  // 插件面板会压缩商品列表实际可见区域，若仍按完整 viewport 滚动，
  // 会导致滚动距离不足、反复加载同一屏商品。此处把覆盖层高度从有效视口扣除，
  // 并确保每次滚动至少翻过「有效视口 + 覆盖层高度」的一整屏，从而真正触发懒加载。
  function detectOverlayHeight() {
    // 优先检测毛子 ERP 相关元素，再兜底所有 fixed/sticky/覆盖层元素
    const selectors = [
      '[id^="mz-"]',
      '[class*="mz-"]',
      '[data-mz-widget]',
      '[data-mz]',
      '[class*="maozi"]',
      '[id*="maozi"]'
    ];
    const candidates = [];
    for (const sel of selectors) {
      try { candidates.push(...Array.from(document.querySelectorAll(sel))); } catch (e) {}
    }
    // 兜底：全局 fixed / sticky 元素
    try {
      candidates.push(...Array.from(document.querySelectorAll('*')).filter(el => {
        const style = window.getComputedStyle(el);
        return style.position === 'fixed' || style.position === 'sticky';
      }));
    } catch (e) {}

    let totalHeight = 0;
    const seen = new Set();
    const vh = window.innerHeight || document.documentElement.clientHeight || 900;
    for (const el of candidates) {
      if (seen.has(el)) continue;
      seen.add(el);
      const style = window.getComputedStyle(el);
      const position = style.position;
      const rect = el.getBoundingClientRect();
      // 只统计在视口内有显著高度，且为 fixed/sticky 或横向占比较大的覆盖层
      if (rect.height > 50 && rect.top >= 0 && rect.top < vh) {
        if (position === 'fixed' || position === 'sticky' || rect.width > vh * 0.3) {
          totalHeight += rect.height;
        }
      }
    }
    return totalHeight;
  }

  const maxScroll = Math.max(0, readScrollHeight() - readClientHeight());
  const startTop = readTop();
  const viewportH = readClientHeight();
  const pluginH = detectOverlayHeight();
  const effectiveViewportH = Math.max(viewportH - pluginH, 400);
  // 关键修正：滚动距离 = 有效视口高度 + 插件高度，保证越过一整屏有效内容。
  // 同时设置最小值 800px，避免小视口下滚不动。
  const scrollStep = Math.max(
    Math.floor(effectiveViewportH) + pluginH,
    Math.floor(viewportH * 0.8),
    800
  );
  const targetTop = Math.min(startTop + scrollStep, maxScroll);
  const deltaY = targetTop - startTop;

  // 记录滚动前后商品数量，供 Rust 侧判断滚动是否真正触发懒加载
  const countTiles = () => document.querySelectorAll('.tile-root').length;
  const countLinks = () => document.querySelectorAll('a[href*="/product/"]').length;
  const beforeTiles = countTiles();
  const beforeLinks = countLinks();

  if (maxScroll <= 0 || startTop >= maxScroll - 10) {
    resolve({
      scrolled: false,
      bottom: true,
      beforeTiles,
      beforeLinks,
      afterTiles: beforeTiles,
      afterLinks: beforeLinks,
      tag,
      startTop,
      targetTop,
      actualTop: startTop,
      distance: 0,
      maxScroll,
      moved: false,
      pluginH,
      scrollStep,
      reason: 'already bottom or not scrollable'
    });
    return;
  }

  // 主动派发 scroll / wheel 事件，触发依赖真实用户滚动事件的懒加载库。
  function dispatchScrollEvents(dy) {
    try {
      window.dispatchEvent(new Event('scroll', { bubbles: true }));
      document.dispatchEvent(new Event('scroll', { bubbles: true }));
      if (scroller) scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
    } catch (e) {}
    try {
      const wheelOpts = { deltaY: dy, deltaMode: 0, bubbles: true, cancelable: true, view: window };
      window.dispatchEvent(new WheelEvent('wheel', wheelOpts));
      document.dispatchEvent(new WheelEvent('wheel', wheelOpts));
      if (scroller) scroller.dispatchEvent(new WheelEvent('wheel', wheelOpts));
    } catch (e) {}
  }

  // 真实滚动：使用 behavior: 'instant' / 'auto'，避免 smooth 动画在 Electron 中未完成导致 distance=0。
  function doScroll() {
    if (!scroller) {
      if (typeof window.scrollTo === 'function') {
        window.scrollTo({ top: targetTop, behavior: 'instant' });
        return true;
      }
      if (typeof window.scroll === 'function') {
        window.scroll(0, targetTop);
        return true;
      }
    } else {
      if (typeof scroller.scrollTo === 'function') {
        scroller.scrollTo({ top: targetTop, behavior: 'instant' });
        return true;
      }
      if (typeof scroller.scroll === 'function') {
        scroller.scroll(0, targetTop);
        return true;
      }
      try { scroller.scrollTop = targetTop; return true; } catch (e) {}
    }
    return false;
  }

  function finish() {
    const currentTop = readTop();
    // 兜底：若滚动未到位，直接设置 scrollTop 确保到达目标位置。
    if (Math.abs(currentTop - targetTop) > 10) {
      setScrollTop(targetTop);
    }
    dispatchScrollEvents(targetTop - currentTop);

    setTimeout(() => {
      const finalTop = readTop();
      const finalMoved = Math.abs(finalTop - startTop) > 10;
      const reached = finalTop >= maxScroll - 10;
      resolve({
        scrolled: finalMoved,
        bottom: reached,
        beforeTiles,
        beforeLinks,
        afterTiles: countTiles(),
        afterLinks: countLinks(),
        tag,
        startTop,
        targetTop,
        actualTop: finalTop,
        distance: Math.max(0, finalTop - startTop),
        maxScroll,
        moved: finalMoved,
        pluginH,
        scrollStep
      });
    }, 350);
  }

  // 先派发 wheel 事件，触发依赖 wheel 的虚拟滚动库；再执行真实滚动。
  dispatchScrollEvents(deltaY);
  doScroll();

  // 真实滚动后稍作等待，让懒加载有时间请求并渲染新内容。
  const startTime = Date.now();
  const timeout = 1200;
  const interval = 80;

  function poll() {
    const now = Date.now();
    const currentTop = readTop();
    if (Math.abs(currentTop - targetTop) <= 10 || now - startTime > timeout) {
      finish();
    } else {
      setTimeout(poll, interval);
    }
  }

  setTimeout(poll, interval);
}); })()
