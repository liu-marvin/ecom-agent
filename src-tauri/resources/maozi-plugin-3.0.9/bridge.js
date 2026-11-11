/*
 * bridge.js — 毛子ERP 插件 MAIN-world 桥接脚本（增量 T5 / P2-1 前置）
 *
 * 背景（设计文档 §1.1 / PRD P1-1）：
 *   MV3 content script 默认运行在 **isolated world**，其 `window.pb` 对 CDP
 *   `Runtime.evaluate`（main world）不可见。因此采集器（Rust 侧）在 main world
 *   探测 `typeof window.pb === 'function'` 恒为 false，插件主路径被误判为「不可用」。
 *
 * 本脚本以 `"world": "MAIN"` 注入到页面 **main world**，把插件能力桥接给采集器：
 *
 *   1. 若 main world 已存在 `window.pb`（例如插件已自行注入到 main world），直接保留（no-op）。
 *   2. 否则在 main world 定义 `window.pb`，通过 `window.postMessage` 协议把调用转交给
 *      isolated-world 的插件侧（由插件的 content.js / background 监听并回复）。
 *      协议（约定，供插件侧 / 后续版本实现）：
 *        - 请求：window.postMessage({ __mzPb: true, type: 'MAOZI_PB_CALL', requestId, sku }, '*')
 *        - 回复：window.addEventListener('message') 收到
 *                { __mzPb: true, type: 'MAOZI_PB_RESULT', requestId, payload }
 *              payload 即插件 `window.pb(sku)` 的原始返回（含 code / data.data.attributes）。
 *
 * 注意（已知待确认，PRD §5 待确认 1）：
 *   - 本轮 **不强制打通 window.pb**。若插件本身未监听上述桥接协议（当前 minified content.js
 *     未实现），`window.pb` 调用将因收不到回复而 reject（code 未知，由采集器降级到 sku3/详情页）。
 *   - 真实可用化依赖插件 **登录态（maozierp-token + MaoziERP 后端）**。未登录时即便桥接成功，
 *     调用 `code == -1`（采集器据此打「token 缺失未登录」日志并降级）。
 *
 * 该脚本仅做「尽力转发」，失败仅降级，不阻断采集主流程。
 */
(function () {
  'use strict';

  if (typeof window.pb === 'function') {
    // 已被其它脚本在 main world 注入，无需重复桥接。
    return;
  }

  const PENDING = new Map();
  let seq = 0;

  // 监听插件侧（isolated world / background）通过 postMessage 回传的结果。
  window.addEventListener('message', function (ev) {
    const d = ev && ev.data;
    if (!d || d.__mzPb !== true || d.type !== 'MAOZI_PB_RESULT') return;
    const resolver = PENDING.get(d.requestId);
    if (resolver) {
      PENDING.delete(d.requestId);
      resolver(d.payload);
    }
  });

  // 在 main world 暴露 window.pb：调用即通过 postMessage 转发给插件侧。
  window.pb = function (sku) {
    return new Promise(function (resolve, reject) {
      const requestId = ++seq;
      const timer = setTimeout(function () {
        PENDING.delete(requestId);
        // 无回复 → 视为未就绪（采集器映射为 Timeout / 降级）
        reject(new Error('maozi bridge: no response (plugin not bridged or not logged in)'));
      }, 8000);
      PENDING.set(requestId, function (payload) {
        clearTimeout(timer);
        resolve(payload);
      });
      try {
        window.postMessage(
          { __mzPb: true, type: 'MAOZI_PB_CALL', requestId: requestId, sku: sku },
          '*'
        );
      } catch (e) {
        clearTimeout(timer);
        PENDING.delete(requestId);
        reject(e);
      }
    });
  };

  // 标记桥接已安装（供排查）
  window.__mzBridgeInstalled = true;
  console.log('[毛子ERP] MAIN-world bridge.js 已安装（window.pb 桥接就绪，等待插件侧响应）');
})();
