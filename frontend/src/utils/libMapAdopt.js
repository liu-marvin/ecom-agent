/**
 * 属性库映射采用纯函数：
 * 1. buildAdoptedValues: 将分号分隔的编辑文本恢复为 Ozon values 数组，并保留未改动项的 dictionary_value_id；
 * 2. mergeAdoptedAttributes: 将候选属性按 id 合并进 draft.attributes（同 id 覆盖、新 id 追加）。
 */

/**
 * 根据编辑后的文本和原始候选 values 构造提交用的 values 数组。
 *
 * @param {string} text 分号分隔的属性值文本
 * @param {Array<object>} originalValues 候选属性原本的 values（可能包含 dictionary_value_id）
 * @returns {Array<{value: string, dictionary_value_id?: number}>}
 */
export function buildAdoptedValues(text, originalValues = []) {
  const dictByValue = new Map();
  if (Array.isArray(originalValues)) {
    for (const item of originalValues) {
      const valText = String(item?.value ?? '').trim();
      const dictId = Number(item?.dictionary_value_id);
      if (valText && Number.isInteger(dictId) && dictId > 0 && !dictByValue.has(valText)) {
        dictByValue.set(valText, dictId);
      }
    }
  }

  return String(text ?? '')
    .split(';')
    .map((s) => s.trim())
    .filter(Boolean)
    .map((value) => {
      const dictId = dictByValue.get(value);
      return dictId ? { value, dictionary_value_id: dictId } : { value };
    });
}

/**
 * 将单个或多个候选属性合并进现有 attributes 数组。
 * 同 id 覆盖，新 id 追加，保持原数组不可变。
 *
 * @param {Array<object>} currentAttributes 当前 draft.attributes
 * @param {object|Array<object>} incomingAttributes 待采用的属性或属性数组
 * @returns {Array<object>} 合并后的新属性数组
 */
export function mergeAdoptedAttributes(currentAttributes = [], incomingAttributes = []) {
  const cur = Array.isArray(currentAttributes) ? [...currentAttributes] : [];
  const incoming = Array.isArray(incomingAttributes)
    ? incomingAttributes
    : incomingAttributes
      ? [incomingAttributes]
      : [];

  const byId = new Map();
  cur.forEach((attr, idx) => {
    const id = Number(attr?.id);
    if (!Number.isNaN(id) && !byId.has(id)) {
      byId.set(id, idx);
    }
  });

  for (const cand of incoming) {
    if (!cand) continue;
    const id = Number(cand.id);
    const clean = {
      id,
      complex_id: Number(cand.complex_id || 0),
      values: Array.isArray(cand.values) ? cand.values : [],
    };
    const existingIdx = byId.get(id);
    if (existingIdx !== undefined) {
      cur[existingIdx] = clean;
    } else {
      byId.set(id, cur.length);
      cur.push(clean);
    }
  }

  return cur;
}
