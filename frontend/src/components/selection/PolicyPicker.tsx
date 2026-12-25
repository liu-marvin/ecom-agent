/**
 * 策略包选择器：内置策略卡片（按当前平台动态响应后端列表，Ozon 附带阈值摘要）+ 自定义策略下拉 + 管理入口。
 *
 * 严格 TypeScript：零 any、零非空断言；仅做展示与交互，不做任何利润/佣金/蓝海计算（ADR-0006 瘦前端红线）。
 */
import { useEffect, useState } from 'react';
import { listSelectionPolicies } from '../../clients/selectionClient';
import type { SelectionPolicySummaryDto } from '../../contracts/selection';

export interface PolicyPickerProps {
  /** 当前选中的策略 ID */
  value: string;
  onChange: (policyId: string) => void;
  /** 点击「管理 / 导入导出策略」时触发 */
  onManage?: () => void;
  platform?: string;
  /** 外部策略发生增删改后递增该 key 以刷新列表 */
  refreshKey?: number;
}

interface BuiltinDisplayMeta {
  policyId: string;
  name: string;
  desc: string;
  badge?: string;
  color: string;
}

const OZON_BUILTIN_CARDS: BuiltinDisplayMeta[] = [
  {
    policyId: 'ozon-conservative-v1',
    name: '保守（高毛利蓝海）',
    desc: '高利润安全垫，严控红海跟卖与退货风险',
    color: '#10b981',
  },
  {
    policyId: 'ozon-balanced-v1',
    name: '均衡（默认推荐）',
    desc: '兼顾利润率与市场需求容量，自动拦截低效商品',
    badge: '默认推荐',
    color: '#3b82f6',
  },
  {
    policyId: 'ozon-aggressive-v1',
    name: '激进（走量扩品）',
    desc: '放宽毛利与竞争上限，仍卡死盈亏平衡底线',
    color: '#f97316',
  },
];

const OZON_META_MAP: Record<string, BuiltinDisplayMeta> = Object.fromEntries(
  OZON_BUILTIN_CARDS.map((card) => [card.policyId, card]),
);

function ThresholdRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="policy-card-threshold">
      <span>{label}</span>
      <strong>{value}</strong>
    </div>
  );
}

export default function PolicyPicker({
  value,
  onChange,
  onManage,
  platform = 'ozon',
  refreshKey = 0,
}: PolicyPickerProps) {
  const [builtinPolicies, setBuiltinPolicies] = useState<SelectionPolicySummaryDto[]>([]);
  const [customPolicies, setCustomPolicies] = useState<SelectionPolicySummaryDto[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError('');
    // 读取当前 refreshKey（通过依赖触发最新列表拉取）
    void refreshKey;
    listSelectionPolicies(platform)
      .then((res) => {
        if (cancelled) return;
        setBuiltinPolicies(res.items.filter((item) => item.builtin));
        setCustomPolicies(res.items.filter((item) => !item.builtin));
      })
      .catch((e: unknown) => {
        if (cancelled) return;
        setError(e instanceof Error ? e.message : '策略列表加载失败');
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [platform, refreshKey]);

  const customValue = customPolicies.some((item) => item.policy_id === value) ? value : '';
  const visibleBuiltins: Array<{ summary?: SelectionPolicySummaryDto; meta?: BuiltinDisplayMeta }> =
    builtinPolicies.length > 0
      ? builtinPolicies.map((summary) => ({
          summary,
          meta: OZON_META_MAP[summary.policy_id],
        }))
      : platform === 'ozon'
        ? OZON_BUILTIN_CARDS.map((meta) => ({ meta }))
        : [];

  return (
    <div className="policy-picker">
      {visibleBuiltins.length > 0 ? (
        <div className="policy-picker-cards">
          {visibleBuiltins.map(({ summary, meta }) => {
            const id = summary?.policy_id ?? meta?.policyId ?? '';
            const name = summary?.name ?? meta?.name ?? id;
            const desc = summary?.description || meta?.desc || '';
            const minMarginPct =
              typeof summary?.min_profit_margin === 'number'
                ? summary.min_profit_margin * 100
                : undefined;
            const maxFollowers =
              typeof summary?.max_competition_count === 'number'
                ? summary.max_competition_count
                : undefined;
            const maxReturnPct =
              typeof summary?.max_return_cancel_rate === 'number'
                ? summary.max_return_cancel_rate * 100
                : undefined;
            const minMonthlySales =
              typeof summary?.min_monthly_sales === 'number'
                ? summary.min_monthly_sales
                : undefined;
            const hasThresholds =
              minMarginPct !== undefined &&
              maxFollowers !== undefined &&
              maxReturnPct !== undefined &&
              minMonthlySales !== undefined;
            return (
              <button
                key={id}
                type="button"
                className={`policy-card ${value === id ? 'policy-card--active' : ''}`}
                onClick={() => onChange(id)}
              >
                <span className="policy-card-badge" style={{ color: meta?.color ?? '#3b82f6' }}>
                  {meta?.badge ?? '内置策略'}
                </span>
                <span className="policy-card-name">{name}</span>
                {desc ? <span className="policy-card-desc">{desc}</span> : null}
                {hasThresholds &&
                minMarginPct !== undefined &&
                maxFollowers !== undefined &&
                maxReturnPct !== undefined &&
                minMonthlySales !== undefined ? (
                  <div className="policy-card-thresholds">
                    <ThresholdRow label="最低成交利润率" value={`${minMarginPct.toFixed(0)}%`} />
                    <ThresholdRow label="最大跟卖人数" value={`${maxFollowers} 人`} />
                    <ThresholdRow label="最大退货率" value={`${maxReturnPct.toFixed(0)}%`} />
                    <ThresholdRow label="最低月销量" value={`${minMonthlySales} 件`} />
                  </div>
                ) : summary ? (
                  <div className="policy-card-thresholds">
                    <ThresholdRow label="门禁规则数" value={`${summary.gates_count} 条`} />
                    <ThresholdRow label="评分插件" value={summary.scoring_plugin} />
                  </div>
                ) : null}
              </button>
            );
          })}
        </div>
      ) : !loading && !error ? (
        <span className="policy-picker-hint">该平台暂无内置策略，请选择自定义策略或导入策略包</span>
      ) : null}

      <div className="policy-picker-custom">
        <label className="policy-picker-label" htmlFor="policy-picker-select">
          自定义策略包
        </label>
        <div className="policy-picker-controls">
          {loading ? (
            <span className="policy-picker-hint">策略加载中…</span>
          ) : error ? (
            <span className="policy-picker-error" role="alert">
              {error}
            </span>
          ) : customPolicies.length === 0 ? (
            <span className="policy-picker-hint">暂无自定义策略，可从右侧导入或克隆</span>
          ) : (
            <select
              id="policy-picker-select"
              className="policy-picker-select"
              value={customValue}
              onChange={(event) => onChange(event.target.value)}
            >
              <option value="">请选择自定义策略</option>
              {customPolicies.map((item) => (
                <option key={item.policy_id} value={item.policy_id}>
                  {item.name}
                </option>
              ))}
            </select>
          )}
          {onManage ? (
            <button type="button" className="policy-picker-manage" onClick={onManage}>
              管理 / 导入导出策略
            </button>
          ) : null}
        </div>
      </div>
    </div>
  );
}
