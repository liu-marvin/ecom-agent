(() => {
  // 与 stage1_scroll.js 保持一致的滚动容器定位，确保原生滚轮前后采样同一容器。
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
  const top = scroller
    ? (scroller.scrollTop || 0)
    : (window.pageYOffset || (docEl && docEl.scrollTop) || (body && body.scrollTop) || 0);
  const clientH = scroller
    ? (scroller.clientHeight || scroller.offsetHeight || window.innerHeight)
    : (window.innerHeight || 900);
  const scrollH = scroller
    ? (scroller.scrollHeight || 0)
    : Math.max(docEl ? docEl.scrollHeight : 0, body ? body.scrollHeight : 0);

  return JSON.stringify({
    top,
    maxScroll: Math.max(0, scrollH - clientH),
    tiles: document.querySelectorAll('.tile-root').length,
  });
})()
