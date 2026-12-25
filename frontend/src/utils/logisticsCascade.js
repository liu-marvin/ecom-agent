/**
 * 物流商 → 运输方式二级联动选择纯工具函数。
 * 仅处理后端 `/api/logistics/providers` 返回列表的选项组装与联动状态解析，
 * 不包含任何运费或利润公式计算。
 */

export const AUTO_METHOD_ID = 'auto';

/**
 * 判断物流商是否支持「自动匹配最优档位」。
 * 与后端 `logistics_auto::auto_match_disabled` 保持一致：仅当显式设置 `auto_match === false` 时禁用。
 */
export function supportsAutoMatch(carrier) {
  return Boolean(carrier && carrier.auto_match !== false);
}

/**
 * 构建物流商下拉选项列表；若当前已保存的物流商不在后端列表中，追加兜底保留项。
 */
export function getProviderOptions(providers, currentProvider = '') {
  const list = Array.isArray(providers) ? providers : [];
  const options = [];
  const seen = new Set();

  for (const carrier of list) {
    if (!carrier || !carrier.id || seen.has(carrier.id)) continue;
    seen.add(carrier.id);
    options.push({
      value: carrier.id,
      label: carrier.name || carrier.id,
      isLegacy: false,
    });
  }

  if (currentProvider && !seen.has(currentProvider)) {
    options.push({
      value: currentProvider,
      label: `${currentProvider}（当前配置 / 未在物流列表）`,
      isLegacy: true,
    });
  }

  return options;
}

/**
 * 根据已选物流商构建运输方式下拉选项列表与禁用状态；
 * 若当前已保存的运输方式不在该物流商选项中，追加兜底保留项避免丢失已有配置。
 */
export function getMethodOptions(
  providers,
  providerId,
  currentMethod = '',
  { includeAuto = true } = {},
) {
  if (!providerId) {
    return { disabled: true, options: [], supportsAuto: false };
  }

  const list = Array.isArray(providers) ? providers : [];
  const carrier = list.find((c) => c && c.id === providerId);
  const autoEnabled = Boolean(includeAuto && carrier && supportsAutoMatch(carrier));
  const options = [];
  const seen = new Set();

  if (autoEnabled) {
    seen.add(AUTO_METHOD_ID);
    options.push({
      value: AUTO_METHOD_ID,
      label: '自动匹配最优档位 (auto)',
      isLegacy: false,
    });
  }

  const methods = Array.isArray(carrier?.methods) ? carrier.methods : [];
  for (const method of methods) {
    if (!method || !method.id || seen.has(method.id)) continue;
    seen.add(method.id);
    options.push({
      value: method.id,
      label: method.name || method.id,
      isLegacy: false,
    });
  }

  if (currentMethod && !seen.has(currentMethod)) {
    options.push({
      value: currentMethod,
      label: `${currentMethod}（当前配置 / 未在当前物流商列表）`,
      isLegacy: true,
    });
  }

  return {
    disabled: false,
    options,
    supportsAuto: autoEnabled,
  };
}

/**
 * 切换物流商时联动解析新的 `(provider, method)`：
 * - 清空物流商时同步清空运输方式；
 * - 若当前运输方式对新物流商仍合法则保留，否则切换为新物流商默认推荐档位。
 */
export function resolveLogisticsSelection(
  providers,
  nextProvider,
  currentMethod = '',
  { preferAuto = true } = {},
) {
  if (!nextProvider) {
    return { provider: '', method: '' };
  }

  const list = Array.isArray(providers) ? providers : [];
  const carrier = list.find((c) => c && c.id === nextProvider);
  if (!carrier) {
    return { provider: nextProvider, method: currentMethod || '' };
  }

  const methods = Array.isArray(carrier.methods) ? carrier.methods : [];
  const autoSupported = supportsAutoMatch(carrier);
  const isCurrentValid =
    Boolean(currentMethod) &&
    (methods.some((m) => m && m.id === currentMethod) ||
      (preferAuto && currentMethod === AUTO_METHOD_ID && autoSupported));

  if (isCurrentValid) {
    return { provider: nextProvider, method: currentMethod };
  }

  if (preferAuto && autoSupported) {
    return { provider: nextProvider, method: AUTO_METHOD_ID };
  }

  const firstMethodId = methods.find((m) => m && m.id)?.id || '';
  return { provider: nextProvider, method: firstMethodId };
}
