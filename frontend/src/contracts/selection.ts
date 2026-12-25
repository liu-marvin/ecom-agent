/**
 * 选品系统 v2 强类型契约（Phase 2～4 全量覆盖）
 * 严禁 any、严禁非空断言、严禁业务计算公式（利润/佣金/VAT/保本价/蓝海评分等），
 * 仅作交互与展示格式化，所有计算与决策由后端返回（ADR-0006 瘦前端红线）。
 */

import { isRecord } from './common';

// ========== Phase 2：双口径核价 ==========

export type DealPriceSource =
  | 'deal_price'
  | 'fallback_anomaly_high'
  | 'fallback_anomaly_low'
  | 'fallback_cross_border_p25'
  | 'fallback_listing_price'
  | 'unavailable'
  | '';

/** 真实成交价来源展示文案（纯映射表，不含业务逻辑） */
export const DEAL_PRICE_SOURCE_LABELS: Record<DealPriceSource, string> = {
  deal_price: '真实成交价',
  fallback_anomaly_high: '异常高·降级P25',
  fallback_anomaly_low: '异常低·降级P25',
  fallback_cross_border_p25: '跨境P25降级',
  fallback_listing_price: '挂牌价兜底',
  unavailable: '暂无价格',
  '': '—',
};

export function formatDealPriceSource(source: string | null | undefined): string {
  switch (source) {
    case 'deal_price':
      return DEAL_PRICE_SOURCE_LABELS.deal_price;
    case 'fallback_anomaly_high':
      return DEAL_PRICE_SOURCE_LABELS.fallback_anomaly_high;
    case 'fallback_anomaly_low':
      return DEAL_PRICE_SOURCE_LABELS.fallback_anomaly_low;
    case 'fallback_cross_border_p25':
      return DEAL_PRICE_SOURCE_LABELS.fallback_cross_border_p25;
    case 'fallback_listing_price':
      return DEAL_PRICE_SOURCE_LABELS.fallback_listing_price;
    case 'unavailable':
      return DEAL_PRICE_SOURCE_LABELS.unavailable;
    case '':
    case null:
    case undefined:
      return '—';
    default:
      return source;
  }
}

/** /api/products/:id/pricing 响应（双口径核价结果） */
export interface DualBasisPricingResultDto {
  ok: boolean;
  valid: boolean;
  reason: string;
  pricing_basis: string;
  pricing_scope: string;
  pricing_stat: string;
  basis_source: string;
  basis_reason: string;
  offer_stats: {
    sample: number;
    lowest: number;
    p25: number;
    p50: number;
    mean: number;
    fallback: boolean;
    reason: string;
  };
  basis_price: number; // 基准售价（卢布）
  source_price: number; // 货源成本（CNY）
  domestic_logistics: number; // 国内物流（CNY）
  intl_logistics: number; // 国际物流（CNY）
  tail_logistics: number; // 尾程（CNY，旧字段保留兼容）
  agent_fee: number; // 货代费（CNY）
  other_fee: number; // 其他费用（CNY）
  commission_rate: number; // 类目佣金率
  commission_amt: number; // 类目佣金金额（CNY）
  ad_rate: number; // 广告费率
  ad_amt: number; // 广告费金额（CNY）
  my_price: number; // 我的定价（CNY）
  profit_margin: number; // 实际利润率
  competitor_profit: number; // 竞品利润（CNY）
  exchange_rate: number; // 汇率
  collection_price_cny: number; // 采集价（CNY）
  follow_lowest_price_cny: number; // 跟卖最低价（CNY）
  my_price_cny: number; // 我的定价（CNY，同上）
  competitor_profit_cny: number; // 竞品利润（CNY，同上）
  decision:
    | 'market_ceiling'
    | 'market_ceiling_below_target'
    | 'no_ceiling_needs_review'
    | 'below_breakeven';
  warnings: string[];
  breakeven_price: number; // 盈亏平衡价（CNY）
  ceiling_price: number | null; // 天花板价（CNY）
  // 双口径对照字段
  deal_price_rub: number | null; // 真实成交价（卢布）
  deal_price_cny: number | null; // 真实成交价（CNY）
  deal_price_source: DealPriceSource; // 成交价来源标签
  expected_profit_cny: number | null; // 预期利润 @成交价（CNY）
  hypothetical_price_cny: number | null; // 假设售价 @挂牌基准（CNY）
  hypothetical_profit_cny: number | null; // 假设利润 @挂牌基准（CNY）
  hypothetical_margin: number | null; // 假设利润率 @挂牌基准
  deal_premium_pct: number | null; // 溢价百分比（我的定价 vs 真实成交价）
  // 压力测试诊断字段（后端计算下发）
  floor_price_5pct_cny?: number | null;
  price_drop_8pct_margin?: number | null;
  near_shipping_tier_boundary?: boolean;
  next_shipping_tier_margin?: number | null;
  next_shipping_tier_name?: string | null;
}

/** 核价更新请求体 */
export interface PricingUpdateRequestDto {
  pricing_basis?: string;
  pricing_scope?: string;
  target_margin?: number;
  source_price?: number;
}

// ========== Phase 3：策略包 CRUD 与导入导出 ==========
// 以下结构与后端 selection-core::SelectionPolicy / selection_policy_handlers 严格对齐。

/** 任务级策略覆盖项（前端仅透传，字段与后端 PolicyOverrides 一致） */
export interface PolicyOverridesDto {
  min_profit_margin?: number;
  max_competition_count?: number;
  max_return_cancel_rate?: number;
  min_monthly_sales?: number;
  min_deal_price_cny?: number;
  max_deal_price_cny?: number;
  max_weight_g?: number;
  require_cross_border_followable?: boolean;
}

/** 后端门禁规则（扁平结构：metric 表达式或 plugin 插件二选一） */
export interface PolicyGateRuleDto {
  id: string;
  stage: 'pre_source' | 'post_source';
  enabled: boolean;
  metric: string | null;
  op: 'gt' | 'gte' | 'lt' | 'lte' | 'eq' | 'neq' | 'between' | 'in' | 'exists' | null;
  value: Record<string, unknown> | null;
  plugin: string | null;
  params: Record<string, unknown>;
  reject_code: string;
  reason_template: string;
}

/** 后端 SelectionPolicy 聚合（与策略 CRUD 请求体一致） */
export interface SelectionPolicyDto {
  schema_version: '1.0';
  policy_id: string;
  name: string;
  platform: string;
  builtin: boolean;
  description: string;
  pricing_basis_chain: string[];
  gates: PolicyGateRuleDto[];
  scoring: {
    plugin: string;
    missing_data_neutral_score: number;
    grade_thresholds: { s: number; a: number; b: number };
    dimensions: { key: string; weight: number; enabled: boolean }[];
  };
}

/** 列表接口单项：后端仅下发摘要，门禁明细需经详情/导出接口获取 */
export interface SelectionPolicySummaryDto {
  policy_id: string;
  name: string;
  platform: string;
  builtin: boolean;
  description: string;
  pricing_basis_chain: string[];
  gates_count: number;
  scoring_plugin: string;
  /** 后端从门禁规则提取的阈值摘要，避免前端硬编码与模板漂移 */
  min_profit_margin?: number | null;
  max_competition_count?: number | null;
  max_return_cancel_rate?: number | null;
  min_monthly_sales?: number | null;
  created_at: string;
  updated_at: string;
}

/** GET /api/selection/policies 响应 */
export interface SelectionPolicyListResponseDto {
  items: SelectionPolicySummaryDto[];
}

/** 后端 SelectionPolicyRecord（导入响应体） */
export interface SelectionPolicyRecordDto {
  tenant_id: string;
  workspace_id: string;
  policy: SelectionPolicyDto;
  created_by: string;
  created_at: string;
  updated_at: string;
}

/** 导入响应：失败时 errors 为后端逐字段中文错误清单 */
export interface ImportPolicyResponseDto {
  success: boolean;
  policy?: SelectionPolicyRecordDto;
  errors?: string[];
}

/** 导入校验错误响应（与后端 400 响应体一致） */
export interface PolicyValidationErrorResponseDto {
  success: false;
  errors: string[];
}

/** 导入请求体：JSON 字符串或结构化对象 */
export type PolicyImportRequestDto = string | SelectionPolicyDto;

/** 新建/更新策略的响应体 */
export interface PolicyMutationResponseDto {
  policy_id: string;
  name: string;
  builtin: boolean;
}

// ========== Phase 4：拦截池与蓝海评分 ==========

/** 任务漏斗汇总 */
export interface TaskFunnelSummaryDto {
  seen: number;
  zero_sales: number;
  pre_rejected: number;
  post_rejected: number;
  inserted: number;
  overridden: number;
  by_code: Record<string, number>;
}

/** 拦截记录（与后端 RejectionItemDto 严格一一对应） */
export interface RejectionRecordDto {
  id: number;
  tenant_id: string;
  workspace_id: string;
  platform: string;
  currency: string;
  task_id: number;
  task_name: string;
  item_id: string;
  title: string;
  image: string;
  item_url: string;
  category_name: string;
  stage: 'pre_source' | 'post_source';
  reject_code: string;
  reject_reason: string;
  listing_price_amount: string;
  deal_price_amount: string | null;
  deal_price_cny: string | null;
  deal_price_source: string;
  breakeven_price_cny: string | null;
  expected_margin_at_deal: string | null;
  hypothetical_margin: string | null;
  monthly_sales: number;
  competition_count: number;
  return_cancel_rate: string | null;
  weight_g: number | null;
  blue_ocean_score: string | null;
  blue_ocean_grade: string;
  blue_ocean_detail_json: string;
  snapshot_json: string;
  best_source_json: string;
  redesign_candidate?: boolean;
  overridden: boolean;
  override_reason: string;
  overridden_by: string;
  overridden_at: string;
  rescued_product_id: number;
  created_at: string;
}

/** 拦截列表查询参数 */
export interface RejectionListQueryDto {
  stage?: 'pre_source' | 'post_source';
  reject_code?: string;
  overridden?: boolean;
  redesign_only?: boolean;
  sort_by?: 'blue_ocean_score' | 'created_at' | 'monthly_sales' | 'deal_price';
  sort_order?: 'asc' | 'desc';
  page?: number;
  page_size?: number;
}

/** 拦截列表分页响应 */
export interface RejectionListPageDto {
  items: RejectionRecordDto[];
  total: number;
  page: number;
  page_size: number;
}

/** 人工捞回请求体 */
export interface ManualOverrideRequestDto {
  reason: string;
  fetch_sources?: boolean;
}

/** 人工捞回响应体 */
export interface ManualOverrideResponseDto {
  ok: boolean;
  rescued_product_id: number;
  source_fetch_triggered?: boolean;
}

/** 蓝海评分单维度明细（Decimal 经 serde-with-str 下发字符串，兼容数字） */
export interface BlueOceanDimensionDto {
  name: 'demand' | 'price_space' | 'competition' | 'fulfillment' | 'risk_health' | string;
  weight: number | string;
  score: number | string;
  reason: string;
  estimated?: boolean;
}

/** 连续梯度评分扣分项（后端计算下发，仅展示理由） */
export interface BlueOceanPenaltyDto {
  code: string;
  dimension: string;
  points: number | string;
  reason: string;
}

/** 蓝海评分完整报告 */
export interface BlueOceanDetailDto {
  score: number | string;
  grade: 'S' | 'A' | 'B' | 'C';
  dimensions: BlueOceanDimensionDto[];
  estimated_dims: string[];
  penalties?: BlueOceanPenaltyDto[];
}

// ========== 类型守卫函数 ==========

function isFiniteNumberOrNumericString(value: unknown): value is number | string {
  if (typeof value === 'number') return Number.isFinite(value);
  if (typeof value === 'string') {
    const trimmed = value.trim();
    return trimmed !== '' && Number.isFinite(Number(trimmed));
  }
  return false;
}

export function isDualBasisPricingResult(value: unknown): value is DualBasisPricingResultDto {
  if (!isRecord(value)) return false;
  return (
    typeof value.ok === 'boolean' &&
    typeof value.valid === 'boolean' &&
    typeof value.my_price === 'number' &&
    typeof value.profit_margin === 'number' &&
    (value.deal_price_cny === null || typeof value.deal_price_cny === 'number') &&
    typeof value.breakeven_price === 'number'
  );
}

export function isSelectionPolicyDto(value: unknown): value is SelectionPolicyDto {
  if (!isRecord(value)) return false;
  const scoring = value.scoring;
  return (
    typeof value.policy_id === 'string' &&
    typeof value.name === 'string' &&
    typeof value.platform === 'string' &&
    typeof value.builtin === 'boolean' &&
    Array.isArray(value.gates) &&
    isRecord(scoring) &&
    Array.isArray(scoring.dimensions)
  );
}

export function isSelectionPolicyRecord(value: unknown): value is SelectionPolicyRecordDto {
  if (!isRecord(value)) return false;
  return isSelectionPolicyDto(value.policy) && typeof value.tenant_id === 'string';
}

export function isSelectionPolicyListResponse(
  value: unknown,
): value is SelectionPolicyListResponseDto {
  if (!isRecord(value)) return false;
  return Array.isArray(value.items);
}

export function isImportPolicyResponse(value: unknown): value is ImportPolicyResponseDto {
  if (!isRecord(value)) return false;
  return typeof value.success === 'boolean';
}

export function isRejectionListPage(value: unknown): value is RejectionListPageDto {
  if (!isRecord(value)) return false;
  return (
    Array.isArray(value.items) &&
    typeof value.total === 'number' &&
    typeof value.page === 'number' &&
    typeof value.page_size === 'number'
  );
}

export function isTaskFunnelSummary(value: unknown): value is TaskFunnelSummaryDto {
  if (!isRecord(value)) return false;
  return (
    typeof value.seen === 'number' &&
    typeof value.zero_sales === 'number' &&
    typeof value.pre_rejected === 'number' &&
    typeof value.post_rejected === 'number' &&
    typeof value.inserted === 'number' &&
    typeof value.overridden === 'number' &&
    isRecord(value.by_code)
  );
}

export function isBlueOceanDetail(value: unknown): value is BlueOceanDetailDto {
  if (!isRecord(value)) return false;
  const grade = value.grade;
  const penaltiesValid = value.penalties === undefined || Array.isArray(value.penalties);
  return (
    isFiniteNumberOrNumericString(value.score) &&
    typeof grade === 'string' &&
    (grade === 'S' || grade === 'A' || grade === 'B' || grade === 'C') &&
    Array.isArray(value.dimensions) &&
    penaltiesValid
  );
}
