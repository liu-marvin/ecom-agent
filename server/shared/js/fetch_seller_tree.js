/**
 * 卖家后台类目树抓取探针（在 ego-lite 已登录的 seller-ui 页面内执行）。
 *
 * 由 Rust 注入 __COMPANY_ID__ 占位符后经 `driver.evaluate(script)` 执行。
 * 必须是单个 async IIFE 表达式（page.evaluate 等待其 Promise）。
 *
 * 返回：{ ok, status, body|null, err|null }；body 是 seller-tree 原始响应文本。
 */
(async () => {
  const headers = {
    "content-type": "application/json",
    "x-o3-company-id": __COMPANY_ID__,
    "x-o3-app-name": "seller-ui",
    "x-o3-language": "ru",
    "x-o3-page-type": "products-other",
    "x-app-type": "lotmi_sc",
  };
  try {
    const r = await fetch("/api/v1/seller-tree/get-by-company-id", {
      method: "POST",
      headers,
      body: JSON.stringify({ company_id: __COMPANY_ID__ }),
    });
    const t = await r.text();
    return { ok: r.ok, status: r.status, body: r.ok ? t : null, err: r.ok ? null : t.slice(0, 200) };
  } catch (e) {
    return { ok: false, status: 0, body: null, err: String(e) };
  }
})()
