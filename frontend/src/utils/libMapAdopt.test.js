import test from 'node:test';
import assert from 'node:assert/strict';

import { buildAdoptedValues, mergeAdoptedAttributes } from './libMapAdopt.js';

test('buildAdoptedValues: 未修改的文本保留原始 dictionary_value_id', () => {
  const original = [{ value: 'Нож канцелярский', dictionary_value_id: 93303 }];
  const result = buildAdoptedValues('Нож канцелярский', original);
  assert.deepEqual(result, [{ value: 'Нож канцелярский', dictionary_value_id: 93303 }]);
});

test('buildAdoptedValues: 修改文本后不沿用旧 dictionary_value_id', () => {
  const original = [{ value: 'Нож канцелярский', dictionary_value_id: 93303 }];
  const result = buildAdoptedValues('Скальпель канцелярский', original);
  assert.deepEqual(result, [{ value: 'Скальпель канцелярский' }]);
});

test('buildAdoptedValues: 空白文本返回空数组且支持分号多值', () => {
  assert.deepEqual(buildAdoptedValues('   ;  ', [{ value: 'Китай', dictionary_value_id: 90296 }]), []);
  const multi = buildAdoptedValues('Китай; Россия', [
    { value: 'Китай', dictionary_value_id: 90296 },
    { value: 'США', dictionary_value_id: 123 },
  ]);
  assert.deepEqual(multi, [
    { value: 'Китай', dictionary_value_id: 90296 },
    { value: 'Россия' },
  ]);
});

test('mergeAdoptedAttributes: 同 id 覆盖且追加新 id，不修改入参和无关属性', () => {
  const current = [
    { id: 10096, complex_id: 0, values: [{ value: 'черный', dictionary_value_id: 61574 }] },
    { id: 85, complex_id: 0, values: [{ value: 'OldBrand' }] },
  ];
  const currentSnapshot = structuredClone(current);
  const incoming = [
    { id: 85, complex_id: 0, values: [{ value: 'Нет бренда' }], _source: 'rule' },
    { id: 8229, complex_id: 0, values: [{ value: 'Нож канцелярский', dictionary_value_id: 93303 }], _source: 'ai' },
  ];

  const merged = mergeAdoptedAttributes(current, incoming);
  assert.deepEqual(current, currentSnapshot);
  assert.deepEqual(merged, [
    { id: 10096, complex_id: 0, values: [{ value: 'черный', dictionary_value_id: 61574 }] },
    { id: 85, complex_id: 0, values: [{ value: 'Нет бренда' }] },
    { id: 8229, complex_id: 0, values: [{ value: 'Нож канцелярский', dictionary_value_id: 93303 }] },
  ]);
});
