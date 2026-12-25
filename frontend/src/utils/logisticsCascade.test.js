import test from 'node:test';
import assert from 'node:assert/strict';

import {
  AUTO_METHOD_ID,
  supportsAutoMatch,
  getProviderOptions,
  getMethodOptions,
  resolveLogisticsSelection,
} from './logisticsCascade.js';

const SAMPLE_PROVIDERS = [
  {
    id: 'ogl',
    name: 'OGL（Ozon Global Logistics）',
    auto_match: true,
    methods: [
      { id: 'ogl_extra_small', name: 'OGL 特小件' },
      { id: 'ogl_small', name: 'OGL 标准小件' },
    ],
  },
  {
    id: 'manual_carrier',
    name: '固定档位物流商',
    auto_match: false,
    methods: [
      { id: 'air_std', name: '空运标准' },
      { id: 'sea_std', name: '海运标准' },
    ],
  },
  {
    id: 'default_auto_carrier',
    name: '省略 auto_match 物流商',
    methods: [{ id: 'air_std', name: '空运标准' }],
  },
];

test('supportsAutoMatch: 仅显式 auto_match === false 时返回 false', () => {
  assert.equal(supportsAutoMatch(SAMPLE_PROVIDERS[0]), true);
  assert.equal(supportsAutoMatch(SAMPLE_PROVIDERS[1]), false);
  assert.equal(supportsAutoMatch(SAMPLE_PROVIDERS[2]), true);
  assert.equal(supportsAutoMatch(null), false);
});

test('resolveLogisticsSelection: 清空物流商时同步清空运输方式', () => {
  assert.deepEqual(resolveLogisticsSelection(SAMPLE_PROVIDERS, '', 'ogl_small'), {
    provider: '',
    method: '',
  });
});

test('选中支持 auto_match 的物流商时自动联动为 auto 且选项首项为 auto', () => {
  assert.deepEqual(resolveLogisticsSelection(SAMPLE_PROVIDERS, 'ogl', ''), {
    provider: 'ogl',
    method: AUTO_METHOD_ID,
  });
  assert.deepEqual(resolveLogisticsSelection(SAMPLE_PROVIDERS, 'default_auto_carrier', ''), {
    provider: 'default_auto_carrier',
    method: AUTO_METHOD_ID,
  });

  const state = getMethodOptions(SAMPLE_PROVIDERS, 'ogl', AUTO_METHOD_ID);
  assert.equal(state.disabled, false);
  assert.equal(state.supportsAuto, true);
  assert.equal(state.options[0].value, AUTO_METHOD_ID);
  assert.deepEqual(
    state.options.map((o) => o.value),
    ['auto', 'ogl_extra_small', 'ogl_small'],
  );
});

test('选中 auto_match: false 的物流商时不含 auto 且联动选首个具体方式', () => {
  assert.deepEqual(
    resolveLogisticsSelection(SAMPLE_PROVIDERS, 'manual_carrier', AUTO_METHOD_ID),
    {
      provider: 'manual_carrier',
      method: 'air_std',
    },
  );

  const state = getMethodOptions(SAMPLE_PROVIDERS, 'manual_carrier', 'air_std');
  assert.equal(state.disabled, false);
  assert.equal(state.supportsAuto, false);
  assert.deepEqual(
    state.options.map((o) => o.value),
    ['air_std', 'sea_std'],
  );
});

test('切换物流商时：若原方式在新物流商仍有效则保留，无效则切换默认方式', () => {
  // manual_carrier -> default_auto_carrier，二者均有 air_std，应保留 air_std
  assert.deepEqual(
    resolveLogisticsSelection(SAMPLE_PROVIDERS, 'default_auto_carrier', 'air_std'),
    {
      provider: 'default_auto_carrier',
      method: 'air_std',
    },
  );

  // manual_carrier(sea_std) -> ogl，ogl 无 sea_std，应联动切换为 auto
  assert.deepEqual(resolveLogisticsSelection(SAMPLE_PROVIDERS, 'ogl', 'sea_std'), {
    provider: 'ogl',
    method: AUTO_METHOD_ID,
  });
});

test('preferAuto: false（用于运费试算）切换物流商时优先选首个具体运输方式', () => {
  assert.deepEqual(
    resolveLogisticsSelection(SAMPLE_PROVIDERS, 'ogl', '', { preferAuto: false }),
    {
      provider: 'ogl',
      method: 'ogl_extra_small',
    },
  );

  // 即便此前是 auto，在不含 auto 的场景下应切换到新物流商首个具体方式
  assert.deepEqual(
    resolveLogisticsSelection(SAMPLE_PROVIDERS, 'ogl', AUTO_METHOD_ID, { preferAuto: false }),
    {
      provider: 'ogl',
      method: 'ogl_extra_small',
    },
  );
});

test('已保存但不在列表里的历史 provider 或 method 会生成 isLegacy 兜底选项', () => {
  const providerOpts = getProviderOptions(SAMPLE_PROVIDERS, 'cainiao');
  assert.equal(providerOpts.at(-1).value, 'cainiao');
  assert.equal(providerOpts.at(-1).isLegacy, true);

  // 选中的就是历史兜底物流商时，保留原 method，并同时保留 method 兜底选项
  assert.deepEqual(resolveLogisticsSelection(SAMPLE_PROVIDERS, 'cainiao', 'air'), {
    provider: 'cainiao',
    method: 'air',
  });
  const legacyMethodState = getMethodOptions(SAMPLE_PROVIDERS, 'cainiao', 'air');
  assert.equal(legacyMethodState.disabled, false);
  assert.equal(legacyMethodState.options.length, 1);
  assert.equal(legacyMethodState.options[0].value, 'air');
  assert.equal(legacyMethodState.options[0].isLegacy, true);

  // 物流商在列表中，但原运输方式不在其 methods 内（或原本配置了 auto 但该物流商已禁用 auto_match）
  const methodState = getMethodOptions(SAMPLE_PROVIDERS, 'manual_carrier', AUTO_METHOD_ID);
  assert.equal(methodState.options.at(-1).value, AUTO_METHOD_ID);
  assert.equal(methodState.options.at(-1).isLegacy, true);
});

test('异常输入（null/undefined/空数组/空 methods）不抛异常', () => {
  assert.deepEqual(getProviderOptions(null, ''), []);
  assert.deepEqual(getProviderOptions(undefined, 'old_p'), [
    { value: 'old_p', label: 'old_p（当前配置 / 未在物流列表）', isLegacy: true },
  ]);

  assert.deepEqual(getMethodOptions(null, '', ''), {
    disabled: true,
    options: [],
    supportsAuto: false,
  });

  const emptyMethodsProviders = [{ id: 'empty_c', name: '空方式物流商', auto_match: false, methods: [] }];
  assert.deepEqual(
    resolveLogisticsSelection(emptyMethodsProviders, 'empty_c', 'x', { preferAuto: false }),
    { provider: 'empty_c', method: '' },
  );
});
