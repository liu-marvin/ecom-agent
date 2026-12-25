/**
 * 卖家后台类目属性批量抓取探针（在 ego-lite 已登录的 seller-ui 页面内执行）。
 *
 * 由 Rust 注入占位符后经 `driver.evaluate(script)` 执行 —— 桥接器 `case "evaluate"`
 * 走 `page.evaluate(script)`，因此本文件必须是**单个 async IIFE 表达式**，
 * 顶层 await 由 page.evaluate 负责等待（不能用 Node fs / taskSpace —— 那是独立 CLI 的用法）。
 *
 * 占位符（Rust replace）：
 *   __BATCH__       JSON 数组：待抓取的 cid 字符串数组
 *   __COMPANY_ID__  卖家后台 x-o3-company-id
 *   __DICT_LIMIT__  字典值拉取上限字符串（如 "100"）
 *
 * 返回：数组，每项 {cid, ok, status, body|null, err|null}；body 是原始响应文本。
 */
(async () => {
  const batch = __BATCH__;
  const headers = {
    "content-type": "application/json",
    "x-o3-company-id": __COMPANY_ID__,
    "x-o3-app-name": "seller-ui",
    "x-o3-language": "ru",
    "x-o3-page-type": "products-other",
    "x-app-type": "lotmi_sc",
  };
  const DICT_LIMIT = __DICT_LIMIT__;
  const out = [];
  const CONC = 4;
  let idx = 0;
  async function worker() {
    while (idx < batch.length) {
      const c = batch[idx++];
      try {
        const r = await fetch("/api/v1/get-item-attribute-model", {
          method: "POST",
          headers,
          body: JSON.stringify({
            dictionary_values_limit: DICT_LIMIT,
            is_show_at_creation: true,
            description_category_id: c,
          }),
        });
        const t = await r.text();
        out.push({
          cid: c,
          ok: r.ok,
          status: r.status,
          body: r.ok ? t : null,
          err: r.ok ? null : t.slice(0, 200),
        });
      } catch (e) {
        out.push({ cid: c, ok: false, status: 0, body: null, err: String(e) });
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(CONC, batch.length) }, worker));
  return out;
})()
