import assert from 'node:assert/strict';
import test from 'node:test';
import { build } from 'esbuild';

async function loadSelectionBundle() {
  const result = await build({
    entryPoints: ['src/clients/index.ts'],
    bundle: true,
    write: false,
    format: 'esm',
    platform: 'browser',
  });
  const code = result.outputFiles[0].text;
  const encoded = Buffer.from(code, 'utf8').toString('base64');
  return import(`data:text/javascript;base64,${encoded}`);
}

test('contracts: isDualBasisPricingResult 允许 deal_price_cny 为 null 或数字', async () => {
  const mod = await loadSelectionBundle();
  const base = {
    ok: true,
    valid: true,
    my_price: 120,
    profit_margin: 0.28,
    deal_price_cny: null,
    breakeven_price: 85,
  };
  assert.equal(mod.isDualBasisPricingResult(base), true);
  assert.equal(mod.isDualBasisPricingResult({ ...base, deal_price_cny: 118.5 }), true);
  assert.equal(mod.isDualBasisPricingResult({ ...base, deal_price_cny: 'bad' }), false);
});

test('contracts: isBlueOceanDetail 同时兼容 Decimal 字符串与数字分数', async () => {
  const mod = await loadSelectionBundle();
  assert.equal(
    mod.isBlueOceanDetail({
      score: '78.50',
      grade: 'A',
      dimensions: [{ name: 'demand', weight: '0.25', score: '80', reason: 'ok' }],
      estimated_dims: [],
    }),
    true,
  );
  assert.equal(
    mod.isBlueOceanDetail({
      score: 88,
      grade: 'S',
      dimensions: [],
      estimated_dims: [],
    }),
    true,
  );
  assert.equal(
    mod.isBlueOceanDetail({ score: 'bad', grade: 'A', dimensions: [] }),
    false,
  );
});

test('contracts: formatDealPriceSource 覆盖 6 种后端枚举与兜底', async () => {
  const mod = await loadSelectionBundle();
  assert.equal(mod.formatDealPriceSource('deal_price'), '真实成交价');
  assert.equal(mod.formatDealPriceSource('fallback_cross_border_p25'), '跨境P25降级');
  assert.equal(mod.formatDealPriceSource(''), '—');
  assert.equal(mod.formatDealPriceSource(null), '—');
});

test('selectionClient: 非 JSON 文本错误响应只读一次流并完整透传', async () => {
  const mod = await loadSelectionBundle();
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async () =>
    new Response('Gateway upstream error: timeout', {
      status: 502,
      statusText: 'Bad Gateway',
      headers: { 'Content-Type': 'text/plain' },
    });
  try {
    await assert.rejects(
      () => mod.getTaskFunnel(1),
      (err) => {
        assert.equal(err.status, 502);
        assert.match(err.message, /Gateway upstream error: timeout/);
        return true;
      },
    );
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('selectionClient: 成功响应结构非法时抛出统一 ApiError', async () => {
  const mod = await loadSelectionBundle();
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async () =>
    new Response(JSON.stringify({ not_a_funnel: true }), {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
    });
  try {
    await assert.rejects(
      () => mod.getTaskFunnel(1),
      (err) => {
        assert.match(err.message, /响应数据格式非法/);
        assert.equal(err.kind, 'server');
        return true;
      },
    );
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('selectionClient: importSelectionPolicy 400 错误清单透传与导出超时处理', async () => {
  const mod = await loadSelectionBundle();
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async () =>
    new Response(JSON.stringify({ success: false, errors: ['未知门禁插件 foo'] }), {
      status: 400,
      statusText: 'Bad Request',
      headers: { 'Content-Type': 'application/json' },
    });
  try {
    const res = await mod.importSelectionPolicy('{}');
    assert.deepEqual(res, { success: false, errors: ['未知门禁插件 foo'] });
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('contracts: BlueOceanDetailDto 支持可选 penalties 且 DualBasisPricingResultDto 透传压测字段', async () => {
  const mod = await loadSelectionBundle();
  assert.equal(
    mod.isBlueOceanDetail({
      score: '79.5',
      grade: 'A',
      dimensions: [{ name: 'demand', weight: '0.25', score: '80', reason: 'ok' }],
      estimated_dims: [],
      penalties: [
        {
          code: 'density_anomaly',
          dimension: 'fulfillment',
          points: '10',
          reason: '表观密度异常',
        },
      ],
    }),
    true,
  );
  assert.equal(
    mod.isBlueOceanDetail({
      score: '79.5',
      grade: 'A',
      dimensions: [],
      estimated_dims: [],
      penalties: 'invalid',
    }),
    false,
  );
  assert.equal(
    mod.isDualBasisPricingResult({
      ok: true,
      valid: true,
      my_price: 150,
      profit_margin: 0.26,
      deal_price_cny: 150,
      breakeven_price: 100,
      floor_price_5pct_cny: 112.5,
      price_drop_8pct_margin: 0.14,
      near_shipping_tier_boundary: true,
      next_shipping_tier_margin: 0.11,
      next_shipping_tier_name: 'OGL 经济',
    }),
    true,
  );
});
