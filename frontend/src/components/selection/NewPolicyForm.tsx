/**
 * 新建策略包表单：基于当前策略文件 Schema（schema_version 1.0）生成新策略。
 *
 * 表单字段覆盖后端 `SelectionPolicy` 的全部声明能力：基础信息、门禁规则（预置
 * 系统支持的全部 metric 与插件）、品牌白/黑名单、评分模型。前端只做结构
 * 组装与格式校验，所有业务语义校验（如插件注册表、阈值合法性、S>A>B）
 * 交由后端 `validation_errors` 返回逐字段中文错误（ADR-0006 瘦前端）。
 *
 * 严格 TypeScript：零 any、零非空断言。
 */
import { useCallback, useEffect, useMemo, useState } from 'react';
import { createSelectionPolicy } from '../../clients/selectionClient';
import type { SelectionPolicyDto } from '../../contracts/selection';

/* ---------------- 内部表单状态 ---------------- */

type BrandMode = 'any' | 'require' | 'forbid' | 'whitelist' | 'blacklist';

interface GateValueState {
  kind: 'int' | 'decimal' | 'bool';
  value: string;
}

interface FormState {
  policyId: string;
  name: string;
  description: string;
  pricingBasisChain: string[];
  gates: Record<string, { enabled: boolean; value: GateValueState }>;
  brandMode: BrandMode;
  whitelistBrands: string[];
  blacklistBrands: string[];
  neutralScore: string;
  gradeS: string;
  gradeA: string;
  gradeB: string;
  dimensions: Record<string, { enabled: boolean; weight: string }>;
}

const INITIAL_GATE_KEYS = [
  {
    id: 'min_sales',
    stage: 'pre_source',
    metric: 'demand.monthly_sales',
    kind: 'int' as const,
    label: '月销量下限',
    placeholder: '例如 20',
    def: '20',
  },
  {
    id: 'min_turnover_pct',
    stage: 'pre_source',
    metric: 'demand.turnover_pct',
    kind: 'decimal' as const,
    label: '月周转率下限',
    placeholder: '例如 0',
    def: '0',
  },
  {
    id: 'red_ocean_sellers',
    stage: 'pre_source',
    metric: 'competition.count',
    kind: 'int' as const,
    label: '跟卖人数上限',
    placeholder: '例如 80',
    def: '80',
  },
  {
    id: 'high_return_rate',
    stage: 'pre_source',
    metric: 'risk.return_cancel_rate',
    kind: 'decimal' as const,
    label: '退货取消率上限',
    placeholder: '例如 0.15',
    def: '0.15',
  },
  {
    id: 'max_weight_g',
    stage: 'pre_source',
    metric: 'fulfillment.weight_g',
    kind: 'int' as const,
    label: '重量上限 (g)',
    placeholder: '例如 5000',
    def: '5000',
  },
  {
    id: 'max_side_mm',
    stage: 'pre_source',
    metric: 'fulfillment.max_side_mm',
    kind: 'int' as const,
    label: '最长边上限 (mm)',
    placeholder: '例如 600',
    def: '600',
  },
  {
    id: 'risk_keyword_block',
    stage: 'pre_source',
    metric: 'risk_keyword_hit',
    kind: 'bool' as const,
    label: '拦截高危禁运词',
    placeholder: '固定 false',
    def: 'false',
  },
  {
    id: 'has_valid_source',
    stage: 'post_source',
    metric: 'post.has_valid_source',
    kind: 'bool' as const,
    label: '要求有效同款货源',
    placeholder: '固定 true',
    def: 'true',
  },
  {
    id: 'above_breakeven',
    stage: 'post_source',
    metric: 'post.above_breakeven',
    kind: 'bool' as const,
    label: '要求高于盈亏平衡价',
    placeholder: '固定 true',
    def: 'true',
  },
  {
    id: 'min_expected_margin',
    stage: 'post_source',
    metric: 'post.expected_margin',
    kind: 'decimal' as const,
    label: '预期毛利率下限',
    placeholder: '例如 0.25',
    def: '0.25',
  },
] as const;

const PLUGIN_GATES = [
  {
    id: 'zero_source_floor',
    plugin: 'zero_source_breakeven_floor',
    label: '零采购保本底线',
    stage: 'pre_source' as const,
    defEnabled: true,
  },
  {
    id: 'cross_border_followable',
    plugin: 'cross_border_followable_gate',
    label: '跨境可跟卖',
    stage: 'pre_source' as const,
    defEnabled: false,
  },
  {
    id: 'red_ocean_squeeze',
    plugin: 'red_ocean_price_squeeze',
    label: '红海价格挤压',
    stage: 'post_source' as const,
    defEnabled: true,
  },
] as const;

const DIMENSION_KEYS = [
  { key: 'demand', label: '需求', def: '25' },
  { key: 'price_space', label: '价格空间', def: '30' },
  { key: 'competition', label: '竞争', def: '25' },
  { key: 'fulfillment', label: '履约', def: '10' },
  { key: 'risk_health', label: '风险健康', def: '10' },
] as const;

const INITIAL_STATE: FormState = {
  policyId: '',
  name: '',
  description: '',
  pricingBasisChain: ['deal_price', 'cross_border_p25', 'listing_price'],
  gates: Object.fromEntries(
    INITIAL_GATE_KEYS.map((g) => [g.id, { enabled: true, value: { kind: g.kind, value: g.def } }]),
  ) as Record<string, { enabled: boolean; value: GateValueState }>,
  brandMode: 'any',
  whitelistBrands: [],
  blacklistBrands: [],
  neutralScore: '50',
  gradeS: '80',
  gradeA: '65',
  gradeB: '50',
  dimensions: Object.fromEntries(
    DIMENSION_KEYS.map((d) => [d.key, { enabled: true, weight: d.def }]),
  ) as Record<string, { enabled: boolean; weight: string }>,
};

/* ---------------- 辅助 ---------------- */

function nonEmpty(s: string): boolean {
  return s.trim().length > 0;
}

function isNonNegativeInt(s: string): boolean {
  return /^\d+$/.test(s.trim());
}

function isPositiveInt(s: string): boolean {
  return /^\d+$/.test(s.trim()) && Number(s) > 0;
}

function parseDecimalOrZero(s: string): number {
  const n = Number(s.trim());
  return Number.isFinite(n) ? n : 0;
}

function metricValueJson(kind: GateValueState['kind'], raw: string): Record<string, unknown> {
  if (kind === 'int') {
    const v = Number(raw.trim());
    return { type: 'int', value: Number.isFinite(v) ? v : 0 };
  }
  if (kind === 'decimal') {
    return { type: 'decimal', value: raw.trim() };
  }
  return { type: 'bool', value: raw.trim() === 'true' };
}

/* ---------------- 组件 ---------------- */

export interface NewPolicyFormProps {
  open: boolean;
  onClose: () => void;
  /** 新建成功后通知父级刷新列表 */
  onCreated?: () => void;
  platform?: string;
  /** 内嵌在策略包管理弹窗 Tab 中时隐藏重复头部 */
  embedded?: boolean;
}

export default function NewPolicyForm({
  open,
  onClose,
  onCreated,
  platform = 'ozon',
  embedded = false,
}: NewPolicyFormProps) {
  const [form, setForm] = useState<FormState>(INITIAL_STATE);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState('');
  const [showPreview, setShowPreview] = useState(false);

  // 打开时重置表单，关闭时清空错误
  useEffect(() => {
    if (open) {
      setForm(INITIAL_STATE);
      setSubmitError('');
      setShowPreview(false);
    } else {
      setSubmitError('');
    }
  }, [open]);

  const setFormField = useCallback((key: keyof FormState, value: unknown) => {
    setForm((prev) => ({ ...prev, [key]: value }) as unknown as FormState);
  }, []);

  const setGateEnabled = useCallback((id: string, enabled: boolean) => {
    setForm((prev) => {
      const cur = prev.gates[id];
      if (!cur) return prev;
      return { ...prev, gates: { ...prev.gates, [id]: { ...cur, enabled } } };
    });
  }, []);

  const setGateValue = useCallback((id: string, value: string) => {
    setForm((prev) => {
      const cur = prev.gates[id];
      if (!cur) return prev;
      return {
        ...prev,
        gates: {
          ...prev.gates,
          [id]: { ...cur, value: { ...cur.value, value } },
        },
      };
    });
  }, []);

  const setDimension = useCallback(
    (key: string, field: 'enabled' | 'weight', value: boolean | string) => {
      setForm((prev) => {
        const cur = prev.dimensions[key];
        if (!cur) return prev;
        return {
          ...prev,
          dimensions: { ...prev.dimensions, [key]: { ...cur, [field]: value } },
        };
      });
    },
    [],
  );

  const toggleChip = useCallback((basis: string) => {
    setForm((prev) => {
      const next = prev.pricingBasisChain.includes(basis)
        ? prev.pricingBasisChain.filter((x) => x !== basis)
        : [...prev.pricingBasisChain, basis];
      return { ...prev, pricingBasisChain: next };
    });
  }, []);

  const toggleBrandMode = useCallback((mode: BrandMode) => {
    setForm((prev) => ({ ...prev, brandMode: mode }));
  }, []);

  const updateBrandList = useCallback((list: 'whitelist' | 'blacklist', raw: string) => {
    const brands = raw
      .split(',')
      .map((b) => b.trim())
      .filter(nonEmpty);
    setForm((prev) => ({
      ...prev,
      [list === 'whitelist' ? 'whitelistBrands' : 'blacklistBrands']: brands,
    }));
  }, []);

  const buildPolicy = useCallback((): SelectionPolicyDto | null => {
    if (!nonEmpty(form.policyId)) {
      setSubmitError('策略 ID 不能为空');
      return null;
    }
    if (!/^[a-z0-9_-]+$/.test(form.policyId)) {
      setSubmitError('策略 ID 仅支持小写字母、数字、下划线与连字符');
      return null;
    }
    if (!nonEmpty(form.name)) {
      setSubmitError('策略名称不能为空');
      return null;
    }
    if (!isNonNegativeInt(form.neutralScore)) {
      setSubmitError('缺省分须为非负整数');
      return null;
    }
    const s = parseDecimalOrZero(form.gradeS);
    const a = parseDecimalOrZero(form.gradeA);
    const b = parseDecimalOrZero(form.gradeB);
    if (!(s > a && a > b && b > 0)) {
      setSubmitError('评分等级须满足 S > A > B > 0');
      return null;
    }
    const enabledWeights = Object.values(form.dimensions).filter((d) => d.enabled);
    if (enabledWeights.length === 0) {
      setSubmitError('至少启用一项评分维度');
      return null;
    }

    const gates: SelectionPolicyDto['gates'] = [];
    for (const tmpl of INITIAL_GATE_KEYS) {
      const state = form.gates[tmpl.id] as {
        enabled: boolean;
        value: GateValueState;
      };
      if (!state) continue;
      gates.push({
        id: tmpl.id,
        stage: tmpl.stage,
        enabled: state.enabled,
        metric: tmpl.metric,
        op: state.value.kind === 'bool' ? 'eq' : 'gte',
        value: state.enabled ? metricValueJson(state.value.kind, state.value.value) : null,
        plugin: null,
        params: {},
        reject_code: tmpl.id,
        reason_template: `${tmpl.label}未达标`,
      });
    }
    for (const tmpl of PLUGIN_GATES) {
      const state = form.gates[tmpl.id] as {
        enabled: boolean;
        value: GateValueState;
      };
      if (!state) continue;
      let params: Record<string, unknown> = {};
      if (tmpl.id === 'red_ocean_squeeze') {
        params = {
          min_sellers: { type: 'int', value: 40 },
          breakeven_mult: { type: 'decimal', value: '1.20' },
        };
      }
      gates.push({
        id: tmpl.id,
        stage: tmpl.stage,
        enabled: state.enabled,
        metric: null,
        op: null,
        value: null,
        plugin: tmpl.plugin,
        params,
        reject_code: tmpl.id,
        reason_template: `${tmpl.label}未达标`,
      });
    }

    // 品牌规则：任意/有品牌/无品牌/白名单/黑名单
    if (form.brandMode === 'require') {
      gates.push({
        id: 'brand_require',
        stage: 'pre_source',
        enabled: true,
        metric: 'brand',
        op: 'neq',
        value: { type: 'text', value: '' },
        plugin: null,
        params: {},
        reject_code: 'brand_required',
        reason_template: '品牌为空，不符合“有品牌”要求',
      });
    } else if (form.brandMode === 'forbid') {
      gates.push({
        id: 'brand_forbid',
        stage: 'pre_source',
        enabled: true,
        metric: 'brand',
        op: 'eq',
        value: { type: 'text', value: '' },
        plugin: null,
        params: {},
        reject_code: 'brand_forbidden',
        reason_template: '品牌不为空，不符合“无品牌”要求',
      });
    } else if (form.brandMode === 'whitelist') {
      const brands = form.whitelistBrands.filter(nonEmpty);
      gates.push({
        id: 'brand_whitelist',
        stage: 'pre_source',
        enabled: brands.length > 0,
        metric: 'brand',
        op: 'in',
        value: brands.length > 0 ? { type: 'string_list', value: brands } : null,
        plugin: null,
        params: {},
        reject_code: 'brand_not_allowed',
        reason_template: '品牌不在白名单',
      });
    } else if (form.brandMode === 'blacklist') {
      for (const brand of form.blacklistBrands.filter(nonEmpty)) {
        gates.push({
          id: `brand_blacklist_${brand.replace(/[^a-z0-9_-]/gi, '_')}`,
          stage: 'pre_source',
          enabled: true,
          metric: 'brand',
          op: 'neq',
          value: { type: 'text', value: brand },
          plugin: null,
          params: {},
          reject_code: 'brand_blacklisted',
          reason_template: `品牌在黑名单：${brand}`,
        });
      }
    }

    const dimensions = Object.entries(form.dimensions).map(([key, d]) => ({
      key,
      weight: isPositiveInt(d.weight) ? Number(d.weight) : 0,
      enabled: d.enabled,
    }));

    return {
      schema_version: '1.0',
      policy_id: form.policyId,
      name: form.name,
      platform,
      builtin: false,
      description: form.description,
      pricing_basis_chain: form.pricingBasisChain,
      gates,
      scoring: {
        plugin: 'blue_ocean_v1',
        missing_data_neutral_score: parseDecimalOrZero(form.neutralScore),
        grade_thresholds: { s: s, a: a, b: b },
        dimensions,
      },
    };
  }, [form, platform]);

  const handleSubmit = useCallback(async () => {
    const policy = buildPolicy();
    if (!policy) return;
    setSubmitting(true);
    setSubmitError('');
    try {
      await createSelectionPolicy(policy);
      setSubmitError('');
      onCreated?.();
      onClose();
    } catch (e: unknown) {
      const message = e instanceof Error ? e.message : '新建策略失败';
      setSubmitError(message);
    } finally {
      setSubmitting(false);
    }
  }, [buildPolicy, onCreated, onClose]);

  const previewJson = useMemo(() => {
    const policy = buildPolicy();
    return policy ? JSON.stringify(policy, null, 2) : '';
  }, [buildPolicy]);

  if (!open) return null;

  return (
    <section className={`new-policy-form ${embedded ? 'new-policy-form--embedded' : ''}`}>
      {!embedded && (
        <div className="new-policy-head">
          <h3>新建策略包</h3>
          <button type="button" className="new-policy-close" onClick={onClose} aria-label="关闭">
            ×
          </button>
        </div>
      )}

      {submitError ? (
        <p className="new-policy-error" role="alert">
          {submitError}
        </p>
      ) : null}

      <div className="new-policy-grid">
        <div className="new-policy-col new-policy-col-full">
          <h4>基础信息</h4>
          <div className="new-policy-fields-3">
            <div className="form-row">
              <label htmlFor="np-policy-id">
                策略 ID <span className="form-req">*</span>
              </label>
              <input
                id="np-policy-id"
                className="form-input"
                value={form.policyId}
                onChange={(e) => setFormField('policyId', e.target.value)}
                placeholder="例如 ozon-my-policy-v1"
              />
              <p className="form-hint">仅小写字母、数字、下划线、连字符；不可重复</p>
            </div>
            <div className="form-row">
              <label htmlFor="np-name">
                策略名称 <span className="form-req">*</span>
              </label>
              <input
                id="np-name"
                className="form-input"
                value={form.name}
                onChange={(e) => setFormField('name', e.target.value)}
                placeholder="例如 均衡（自定义）"
              />
            </div>
            <div className="form-row">
              <label htmlFor="np-platform">平台</label>
              <select
                id="np-platform"
                className="form-select"
                value={platform}
                onChange={() => {}}
                disabled
              >
                <option value={platform}>{platform}</option>
              </select>
              <p className="form-hint">策略当前仅面向 Ozon 平台</p>
            </div>
          </div>
          <div className="new-policy-fields-2">
            <div className="form-row">
              <label htmlFor="np-description">描述</label>
              <textarea
                id="np-description"
                className="form-input form-textarea"
                value={form.description}
                onChange={(e) => setFormField('description', e.target.value)}
                rows={2}
                placeholder="本策略适用的场景与选品思路…"
              />
            </div>
            <div className="form-row">
              <span className="form-field-title">定价基准链</span>
              <div className="chip-group">
                {['deal_price', 'cross_border_p25', 'listing_price'].map((basis) => {
                  const active = form.pricingBasisChain.includes(basis);
                  return (
                    <button
                      key={basis}
                      type="button"
                      className={`chip ${active ? 'chip-active' : ''}`}
                      onClick={() => toggleChip(basis)}
                    >
                      {basis}
                    </button>
                  );
                })}
              </div>
              <p className="form-hint">点击增删基准，顺序即优先级</p>
            </div>
          </div>
        </div>

        <div className="new-policy-col">
          <h4>搜前门禁（pre_source）</h4>
          <div className="gate-list">
            {INITIAL_GATE_KEYS.filter((g) => g.stage === 'pre_source').map((tmpl) => {
              const state = form.gates[tmpl.id] as {
                enabled: boolean;
                value: GateValueState;
              };
              if (!state) return null;
              return (
                <div key={tmpl.id} className={`gate-row ${state.enabled ? '' : 'gate-row--off'}`}>
                  <label className="gate-label" htmlFor={`np-gate-${tmpl.id}`}>
                    <input
                      id={`np-gate-${tmpl.id}`}
                      type="checkbox"
                      checked={state.enabled}
                      onChange={(e) => setGateEnabled(tmpl.id, e.target.checked)}
                    />
                    <span>{tmpl.label}</span>
                  </label>
                  <div className="gate-control">
                    {tmpl.kind === 'bool' ? (
                      <select
                        id={`np-gate-${tmpl.id}-value`}
                        className="form-select"
                        disabled={!state.enabled}
                        value={state.value.value}
                        onChange={(e) => setGateValue(tmpl.id, e.target.value)}
                      >
                        <option value="true">true</option>
                        <option value="false">false</option>
                      </select>
                    ) : (
                      <input
                        id={`np-gate-${tmpl.id}-value`}
                        className="form-input"
                        disabled={!state.enabled}
                        value={state.value.value}
                        onChange={(e) => setGateValue(tmpl.id, e.target.value)}
                        placeholder={tmpl.placeholder}
                      />
                    )}
                  </div>
                </div>
              );
            })}
            {PLUGIN_GATES.filter((g) => g.stage === 'pre_source').map((tmpl) => {
              const state = form.gates[tmpl.id] as {
                enabled: boolean;
                value: GateValueState;
              };
              if (!state) return null;
              return (
                <div key={tmpl.id} className={`gate-row ${state.enabled ? '' : 'gate-row--off'}`}>
                  <label className="gate-label" htmlFor={`np-gate-${tmpl.id}`}>
                    <input
                      id={`np-gate-${tmpl.id}`}
                      type="checkbox"
                      checked={state.enabled}
                      onChange={(e) => setGateEnabled(tmpl.id, e.target.checked)}
                    />
                    <span className="gate-label-text">
                      <span>{tmpl.label}</span>
                      <span className="gate-sub">{tmpl.plugin}</span>
                    </span>
                  </label>
                  <span className="gate-badge">内置插件</span>
                </div>
              );
            })}
          </div>
        </div>

        <div className="new-policy-col">
          <h4>搜后门禁（post_source）</h4>
          <div className="gate-list">
            {INITIAL_GATE_KEYS.filter((g) => g.stage === 'post_source').map((tmpl) => {
              const state = form.gates[tmpl.id] as {
                enabled: boolean;
                value: GateValueState;
              };
              if (!state) return null;
              return (
                <div key={tmpl.id} className={`gate-row ${state.enabled ? '' : 'gate-row--off'}`}>
                  <label className="gate-label" htmlFor={`np-gate-${tmpl.id}`}>
                    <input
                      id={`np-gate-${tmpl.id}`}
                      type="checkbox"
                      checked={state.enabled}
                      onChange={(e) => setGateEnabled(tmpl.id, e.target.checked)}
                    />
                    <span>{tmpl.label}</span>
                  </label>
                  <div className="gate-control">
                    {tmpl.kind === 'bool' ? (
                      <select
                        id={`np-gate-${tmpl.id}-value`}
                        className="form-select"
                        disabled={!state.enabled}
                        value={state.value.value}
                        onChange={(e) => setGateValue(tmpl.id, e.target.value)}
                      >
                        <option value="true">true</option>
                        <option value="false">false</option>
                      </select>
                    ) : (
                      <input
                        id={`np-gate-${tmpl.id}-value`}
                        className="form-input"
                        disabled={!state.enabled}
                        value={state.value.value}
                        onChange={(e) => setGateValue(tmpl.id, e.target.value)}
                        placeholder={tmpl.placeholder}
                      />
                    )}
                  </div>
                </div>
              );
            })}
            {PLUGIN_GATES.filter((g) => g.stage === 'post_source').map((tmpl) => {
              const state = form.gates[tmpl.id] as {
                enabled: boolean;
                value: GateValueState;
              };
              if (!state) return null;
              const extra =
                tmpl.id === 'red_ocean_squeeze' ? '最小跟卖 40 人 × 保本价 1.20 倍' : '参数固定';
              return (
                <div key={tmpl.id} className={`gate-row ${state.enabled ? '' : 'gate-row--off'}`}>
                  <label className="gate-label" htmlFor={`np-gate-${tmpl.id}`}>
                    <input
                      id={`np-gate-${tmpl.id}`}
                      type="checkbox"
                      checked={state.enabled}
                      onChange={(e) => setGateEnabled(tmpl.id, e.target.checked)}
                    />
                    <span className="gate-label-text">
                      <span>{tmpl.label}</span>
                      <span className="gate-sub">
                        {tmpl.plugin} · {extra}
                      </span>
                    </span>
                  </label>
                  <span className="gate-badge">内置插件</span>
                </div>
              );
            })}
          </div>
          <div className="brand-section">
            <span className="form-field-title">品牌选项</span>
            <div className="brand-group">
              {[
                { mode: 'any' as BrandMode, label: '任意' },
                { mode: 'require' as BrandMode, label: '有品牌' },
                { mode: 'forbid' as BrandMode, label: '无品牌' },
                { mode: 'whitelist' as BrandMode, label: '品牌白名单' },
                { mode: 'blacklist' as BrandMode, label: '品牌黑名单' },
              ].map((item) => (
                <button
                  key={item.mode}
                  type="button"
                  className={`chip ${form.brandMode === item.mode ? 'chip-active' : ''}`}
                  onClick={() => toggleBrandMode(item.mode)}
                >
                  {item.label}
                </button>
              ))}
            </div>
            {form.brandMode === 'whitelist' && (
              <div className="form-row brand-list-row">
                <label htmlFor="np-brand-whitelist">白名单品牌</label>
                <input
                  id="np-brand-whitelist"
                  className="form-input"
                  value={form.whitelistBrands.join(', ')}
                  onChange={(e) => updateBrandList('whitelist', e.target.value)}
                  placeholder="Bosch, Makita（逗号分隔）"
                />
                <p className="form-hint">仅允许列表内品牌通过</p>
              </div>
            )}
            {form.brandMode === 'blacklist' && (
              <div className="form-row brand-list-row">
                <label htmlFor="np-brand-blacklist">黑名单品牌</label>
                <input
                  id="np-brand-blacklist"
                  className="form-input"
                  value={form.blacklistBrands.join(', ')}
                  onChange={(e) => updateBrandList('blacklist', e.target.value)}
                  placeholder="输入品牌名，逗号分隔"
                />
                <p className="form-hint">列表内品牌直接拒绝</p>
              </div>
            )}
          </div>
        </div>

        <div className="new-policy-col new-policy-col-full">
          <h4>蓝海评分模型</h4>
          <div className="new-policy-score-top">
            <div className="form-row">
              <label htmlFor="np-neutral-score">缺省分（数据缺失时）</label>
              <input
                id="np-neutral-score"
                className="form-input"
                value={form.neutralScore}
                onChange={(e) => setFormField('neutralScore', e.target.value)}
                placeholder="50"
              />
              <p className="form-hint">0~100，指标缺失时按此分计分</p>
            </div>
            <div className="form-row">
              <span className="form-field-title">等级阈值</span>
              <div className="grade-inputs">
                <span>S ≥</span>
                <input
                  id="np-grade-s"
                  className="form-input grade-input"
                  value={form.gradeS}
                  onChange={(e) => setFormField('gradeS', e.target.value)}
                  placeholder="80"
                />
                <span>A ≥</span>
                <input
                  id="np-grade-a"
                  className="form-input grade-input"
                  value={form.gradeA}
                  onChange={(e) => setFormField('gradeA', e.target.value)}
                  placeholder="65"
                />
                <span>B ≥</span>
                <input
                  id="np-grade-b"
                  className="form-input grade-input"
                  value={form.gradeB}
                  onChange={(e) => setFormField('gradeB', e.target.value)}
                  placeholder="50"
                />
              </div>
              <p className="form-hint">须满足 S &gt; A &gt; B &gt; 0</p>
            </div>
          </div>
          <div className="form-field-title">维度权重</div>
          <div className="dimension-group">
            {DIMENSION_KEYS.map((d) => {
              const state = form.dimensions[d.key] as {
                enabled: boolean;
                weight: string;
              };
              if (!state) return null;
              return (
                <div
                  key={d.key}
                  className={`dimension-row ${state.enabled ? '' : 'dimension-row--off'}`}
                >
                  <label className="dimension-label" htmlFor={`np-dim-${d.key}`}>
                    <input
                      id={`np-dim-${d.key}`}
                      type="checkbox"
                      checked={state.enabled}
                      onChange={(e) => setDimension(d.key, 'enabled', e.target.checked)}
                    />
                    <span>{d.label}</span>
                  </label>
                  <input
                    className="form-input dimension-weight"
                    disabled={!state.enabled}
                    value={state.weight}
                    onChange={(e) => setDimension(d.key, 'weight', e.target.value)}
                    placeholder={d.def}
                  />
                </div>
              );
            })}
          </div>
        </div>
      </div>

      <div className="new-policy-preview">
        <button
          type="button"
          className="new-policy-preview-btn"
          onClick={() => setShowPreview((p) => !p)}
        >
          {showPreview ? '收起 JSON 预览' : '查看将提交的策略 JSON'}
        </button>
        {showPreview && (
          <div className="new-policy-preview-panel">
            <pre>{previewJson}</pre>
          </div>
        )}
      </div>

      <div className="new-policy-actions">
        <button type="button" className="new-policy-cancel" onClick={onClose}>
          取消
        </button>
        <button
          type="button"
          className="new-policy-submit"
          disabled={submitting}
          onClick={handleSubmit}
        >
          {submitting ? '创建中…' : '创建策略包'}
        </button>
      </div>
    </section>
  );
}
