import React, { useState, useEffect, useCallback, useMemo, useRef } from 'react';
import Icon, { IconButton } from '../components/Icon.jsx';
import { api, openExternal, proxyImg } from '../api.js';
import { useToast, Drawer, Modal, money, moneyRub, moneyCny, moneyBoth, moneyBoth2, pct } from '../ui.jsx';
import { collectedRichImages, deriveRichContent } from '../utils/richContent.js';
import { BlueOceanBadge } from '../components/selection';
import { formatDealPriceSource, getBlueOceanDetail, isBlueOceanDetail, updateProductPricing } from '../clients';

const STATUS_MAP = {
  pending: { label: '未上架', cls: 'pending' },
  listed: { label: '已上架', cls: 'listed' },
};

const PRICE_BASIS_LABEL = {
  // T2-3: deal_price 置顶为「真实成交价 · 推荐」
  deal_price: '真实成交价 · 推荐',
  collection_price: '按采集价',
  follow_lowest: '主价与跟卖价取低',
  lowest: '跟卖·最低',
  p25: '跟卖·P25',
  p50: '跟卖·P50',
  mean: '跟卖·均值',
};

// 定价统计口径：基于「其他卖家的优惠」弹层里采到的全部跟卖报价。
// 均值会被离群高价污染（实测同一 SKU 均值 1633₽ / P25 601.5₽），默认 P25。
const PRICING_STATS = [
  { value: 'lowest', label: '最低价' },
  { value: 'p25', label: 'P25（推荐）' },
  { value: 'p50', label: 'P50（中位数）' },
  { value: 'mean', label: '均值' },
];
const PRICING_SCOPES = [
  { value: 'cross_border', label: '跨境直邮（✈ 中国发货）' },
  { value: 'local', label: '本地仓（次日达）' },
  { value: 'all', label: '全部报价（不区分时效）' },
];
const PRICING_SCOPE_LABEL = {
  cross_border: '跨境',
  local: '本地',
  all: '全部',
};

// 库里遗留的 collection_price / follow_lowest 仍可从下拉选回来，
// 但打开弹窗时默认切到用户确认的 P25 口径（collection_price 是 DB 默认值，
// 大多数行并非用户主动选过）；已被选品 v2 标为 deal_price 的行保持 deal_price。
function defaultPricingBasis(p) {
  const v = p?.price_basis;
  if (v === 'deal_price') return 'deal_price';
  return PRICING_STATS.some((o) => o.value === v) ? v : 'p25';
}

function parseBlueOceanDetail(raw) {
  if (!raw) return null;
  let parsed = raw;
  if (typeof raw === 'string') {
    const trimmed = raw.trim();
    if (!trimmed || trimmed === '{}') return null;
    try {
      parsed = JSON.parse(trimmed);
    } catch {
      return null;
    }
  }
  return isBlueOceanDetail(parsed) ? parsed : null;
}
// 用户本次手动切换过的口径优先：库里 legacy 值会默认回显 P25，
// 不能把刚选的「按采集价 / 按跟卖价」立刻顶掉，否则看起来像没改。
function pricingBasisOf(p, overrides) {
  return overrides?.[p.id] || defaultPricingBasis(p);
}
function mainBasisTitle(result) {
  if (!result) return '主口径';
  if (result.pricing_basis === 'deal_price') return '主口径 · 真实成交价基准';
  if (result.basis_source === 'offer_distribution') {
    return `主口径 · 跟卖 ${PRICE_BASIS_LABEL[result.pricing_basis] || 'P25'} · ${PRICING_SCOPE_LABEL[result.pricing_scope] || '跨境'}`;
  }
  if (result.basis_source === 'legacy_ceiling') return '主口径 · 旧口径（采集价+跟卖最低价）/ 2';
  return `主口径 · ${PRICE_BASIS_LABEL[result.pricing_basis] || '当前基准'}`;
}
// 旧库该列为空 → 默认「中国跨境直邮」，与用户当前业务一致。
function defaultPricingScope(p) {
  const v = p?.pricing_scope;
  return PRICING_SCOPES.some((o) => o.value === v) ? v : 'cross_border';
}

const PAGE_SIZE_OPTIONS = [10, 20, 50, 100];

// 「调整定价」弹窗里的跟卖报价分布面板：四个统计量并排，点卡片即可切换定价方式。
// 用中性半透明底色/边框，保证浅色与深色主题下都可读。
function OfferStatsPanel({ stats, rate, stat, scope, basisSource, reason, onPick }) {
  const cards = [
    { key: 'lowest', label: '最低', value: stats.lowest },
    { key: 'p25', label: 'P25', value: stats.p25 },
    { key: 'p50', label: 'P50', value: stats.p50 },
    { key: 'mean', label: '均值', value: stats.mean },
  ];
  const hasData = Number(stats.sample) > 0;
  const active = basisSource === 'offer_distribution' ? stat : '';
  return (
    <div
      style={{
        marginTop: 16,
        padding: '10px 12px',
        borderRadius: 8,
        border: '1px solid rgba(128,128,128,.28)',
        background: 'rgba(128,128,128,.06)',
      }}
    >
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline', gap: 8, fontSize: 12 }}>
        <b>跟卖报价分布</b>
        <span className="muted">
          共 {stats.total || 0} 条 · 参与统计 {stats.sample || 0} 条
          （跨境 {stats.cross_border || 0} / 本地 {stats.local || 0} / 未知 {stats.unknown || 0}）
          · 口径 {PRICING_SCOPE_LABEL[stats.scope] || PRICING_SCOPE_LABEL[scope] || '跨境'}
        </span>
      </div>
      {hasData ? (
        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4, 1fr)', gap: 8, marginTop: 10 }}>
          {cards.map((c) => {
            const picked = active === c.key;
            return (
              <button
                key={c.key}
                type="button"
                className="btn ghost"
                onClick={() => onPick(c.key)}
                title={`按${c.label}核价`}
                style={{
                  display: 'block',
                  textAlign: 'center',
                  padding: '8px 4px',
                  border: picked ? '2px solid #0aa5a5' : '1px solid rgba(128,128,128,.28)',
                  background: picked ? 'rgba(10,165,165,.10)' : 'transparent',
                  borderRadius: 6,
                  cursor: 'pointer',
                }}
              >
                <div style={{ fontSize: 11, opacity: 0.72 }}>{c.label}</div>
                <div style={{ fontSize: 13, fontWeight: 700 }}>{moneyRub(c.value, 0)}</div>
                <div style={{ fontSize: 10, opacity: 0.6 }}>
                  {rate > 0 ? moneyCny(c.value * rate) : '—'}
                </div>
              </button>
            );
          })}
        </div>
      ) : (
        <div className="muted" style={{ fontSize: 12, marginTop: 8 }}>
          尚未采到跟卖报价分布。对该商品执行一次「深度采集」后，详情页弹层会补齐全部报价。
        </div>
      )}
      {hasData && Number(stats.max) > 0 && (
        <div className="muted" style={{ fontSize: 11, marginTop: 8 }}>
          最高 {moneyRub(stats.max, 0)}；均值易被离群高价抬高，P25 更适合作为竞争基准。
        </div>
      )}
      {reason ? (
        <div style={{ fontSize: 11, marginTop: 6, color: '#c47f17' }}>{reason}</div>
      ) : null}
    </div>
  );
}

// 后端 images 列存的是 JSON 字符串（如 "[\"url1\",\"url2\"]"），统一解析为数组
function safeImages(p) {
  const v = p && p.images;
  if (Array.isArray(v)) return v;
  if (typeof v === 'string' && v.trim()) {
    try {
      const a = JSON.parse(v);
      return Array.isArray(a) ? a : [];
    } catch {
      return [];
    }
  }
  return [];
}

// ——— 深度采集（PDP）字段的展示辅助 ———
// 后端语义：NULL = 未采到；整数 -1 = 未采到哨兵（区别于真实 0：缺货 / 无跟卖）。
// 两类都必须显示成「—」，不能当成 0 展示，否则会把「没采到」读成「缺货 / 没有跟卖」。
function isMissingValue(v) {
  return v === null || v === undefined || v === '' || v === -1;
}

// 货源运费（1688/拼多多到国内仓）：NULL = 未采到，0 = 包邮，必须区分显示。
// 注意：包邮(0) 时利润计算仍会回退用任务的「国内物流」默认值，详见列头 title。
function sourceFreight(v) {
  return v === null || v === undefined ? '—' : moneyCny(v);
}

// 把后端存的 JSON 字符串列（breadcrumbs / ozon_variants / video_urls …）还原成数组
function safeJsonArr(v) {
  if (Array.isArray(v)) return v;
  if (typeof v === 'string' && v.trim()) {
    try {
      const a = JSON.parse(v);
      return Array.isArray(a) ? a : [];
    } catch {
      return [];
    }
  }
  return [];
}

const CURRENCY_SYMBOL = { RUB: '₽', KZT: '₸', USD: '$', CNY: '¥', UZS: "so'm", BYN: 'Br' };

// 按币种原值展示。价格体系字段可能是 KZT/USD 等，不能一律按卢布处理。
function moneyCur(v, currency) {
  if (isMissingValue(v) || isNaN(v)) return '—';
  const sym = CURRENCY_SYMBOL[String(currency || '').toUpperCase()] || '';
  const num = Number(v).toLocaleString('zh-CN', {
    minimumFractionDigits: 0,
    maximumFractionDigits: 2,
  });
  return sym ? `${sym}${num}` : `${num}${currency ? ' ' + currency : ''}`;
}

// Ozon 转化率 / 折扣的量纲不固定（同一字段有时是 0.05，有时是 5），
// 统一按百分数展示：绝对值 ≤ 1 视为小数比例，否则视为已是百分数。
function pctSmart(v) {
  if (isMissingValue(v) || isNaN(v)) return '—';
  const n = Number(v);
  const p = Math.abs(n) <= 1 ? n * 100 : n;
  return `${p.toFixed(1)}%`;
}

// 月周转动态：语义确定——面板「+204.4%」经 parse_pct 除以100 存为 2.044，
// 即库里永远是「小数比例」，必须无条件 ×100 显示（不能用 pctSmart 的启发式，
// 否则 >100% 的月周转如 2.044 会被误显示成 2.0%）。
function turnoverPct(v) {
  if (isMissingValue(v) || isNaN(v)) return '—';
  return `${(Number(v) * 100).toFixed(1)}%`;
}

// 卢布价折算人民币；非卢布币种只展示原值（汇率只对 RUB 有效）。
function priceCell(v, currency, rate) {
  if (isMissingValue(v) || isNaN(v)) return '—';
  const cur = String(currency || 'RUB').toUpperCase();
  if (cur !== 'RUB' || !rate || rate <= 0) return moneyCur(v, cur);
  return moneyBoth(v, rate);
}

/**
 * 判断图片URL是否为有效的商品图片。
 * 排除 SVG 图标、tps- 占位图、1x1 像素图、data URI 等无效资源。
 * 1688 页面中常见小图标 URL 如 tps-15-8.svg，这些不是真实商品图。
 */
function isValidProductImage(url) {
  if (!url || typeof url !== 'string') return false;
  if (url.endsWith('.svg')) return false;
  if (url.includes('tps-')) return false;
  if (url.includes('1x1') || url.includes('pixel') || url.includes('blank')) return false;
  if (url.startsWith('data:')) return false;
  if (!url.startsWith('http://') && !url.startsWith('https://')) return false;
  return true;
}

/** 货源行的 images 列是 JSON 字符串（后端 to_value 直接回传原始行）。 */
function parseSourceImages(raw) {
  if (Array.isArray(raw)) return raw;
  if (typeof raw !== 'string' || !raw.trim()) return [];
  try {
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch (e) {
    console.warn('[货源] images 字段不是合法 JSON，忽略', e);
    return [];
  }
}

/** 主图为空或加载前的兜底：详情页多图里挑第一张有效图，不改库、不回填历史数据。 */
function firstValidSourceImage(s) {
  if (isValidProductImage(s.image)) return s.image;
  return parseSourceImages(s.images).find(isValidProductImage) || '';
}

/**
 * 渲染货源 SKU 明细（每个规格的具体采购价与起批数）。
 * 后端 `sku_prices` 为 JSON 字符串（或已解析数组），逐条展示「规格 ¥价格 / N件起批」。
 */
function renderSkuPrices(raw) {
  let list = [];
  if (Array.isArray(raw)) {
    list = raw;
  } else if (typeof raw === 'string' && raw) {
    try {
      list = JSON.parse(raw);
    } catch {
      list = [];
    }
  }
  if (!Array.isArray(list) || list.length === 0) {
    return <span className="muted">—</span>;
  }
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
      {list.map((k, i) => (
        <div key={i} style={{ fontSize: 12, lineHeight: 1.4 }}>
          <span>{k.spec}</span>
          <span className="num"> ¥{Number(k.price || 0).toFixed(2)}</span>
          {k.moq > 0 && <span className="muted"> / {k.moq}件起批</span>}
        </div>
      ))}
    </div>
  );
}

/**
 * 货源平台展示名。
 * 优先取 product_sources.platform；历史行该字段为空（不做数据回填），
 * 仅在展示层回退按链接域名判定，不改动库里的旧数据。
 */
function sourcePlatform(s) {
  const p = String(s?.platform || '').trim().toLowerCase();
  if (p === 'pdd' || p.includes('pinduoduo') || p.includes('yangkeduo')) return '拼多多';
  if (p === '1688' || p.includes('1688')) return '1688';
  const link = String(s?.link || '').toLowerCase();
  if (link.includes('pinduoduo.com') || link.includes('yangkeduo.com')) return '拼多多';
  if (link.includes('1688.com')) return '1688';
  return '—';
}

/**
 * 校验商品 ID 是否有效（用于货源列表请求前的防御性检查）。
 * 后端 Axum 路由使用 Path<i64> 解析，无效 ID 会直接返回 422，
 * 因此必须在前端入口拦截，避免发出无效请求后走入歧途的错误处理。
 * @param {*} pid
 * @returns {boolean}
 */
function isValidPid(pid) {
  if (pid === undefined || pid === null || pid === '') return false;
  const n = Number(pid);
  return Number.isFinite(n) && n > 0;
}

/**
 * 将货源加载过程中产生的异常分类为用户可读的中文提示。
 * @param {*} e  期望携带 kind 字段（来自 api.js 的 ApiError）
 * @returns {string}
 */
function classifySourceError(e) {
  const kind = e && e.kind;
  switch (kind) {
    case 'timeout':
      return '加载超时，请检查网络或稍后重试';
    case 'network':
      return '网络连接异常，请检查网络后重试';
    case 'server':
      return `服务器异常（${e.status ?? ''}），请稍后重试`;
    case 'http':
      return `请求失败（${e.status ?? ''}），请稍后重试`;
    default:
      return e && e.message ? e.message : '网络异常，无法加载货源';
  }
}

function StatusBadge({ status }) {
  const cfg = STATUS_MAP[status] || { label: status || '未知', cls: 'idle' };
  return <span className={`badge ${cfg.cls}`}>{cfg.label}</span>;
}

/** 发货区域徽章：中国跨境 / 俄本土 / 其他境外 / 未知（供人工复核可跟卖性）。 */
function DeliveryScopeBadge({ scope, origin }) {
  const map = {
    cross_border_cn: { label: '中国跨境', cls: 'listed', title: '中国卖家可跨境跟卖' },
    local_ru: { label: '俄本土', cls: 'idle', title: '俄罗斯本土发货，跨境卖家通常无法跟卖' },
    cross_border_other: { label: '其他境外', cls: 'idle', title: '非中国境外发货，跟卖需谨慎' },
    unknown: { label: '未知', cls: 'idle', title: '未能识别发货区域' },
  };
  const cfg = map[scope] || map.unknown;
  return (
    <span className={`badge ${cfg.cls}`} title={cfg.title + (origin ? `（${origin}）` : '')}>
      {cfg.label}
    </span>
  );
}

/**
 * 为可滚动容器添加鼠标拖拽滚动能力，提升桌面端横向滑动体验。
 * 仅当点击空白区域时启用拖拽，避免与按钮/链接/表单元素冲突；
 * 不影响触摸设备原生滑动，也不改变任何点击或业务逻辑。
 */
function useDragScroll(ref) {
  useEffect(() => {
    const el = ref.current;
    if (!el) return;

    let isDown = false;
    let startX = 0;
    let scrollLeft = 0;

    const onMouseDown = (e) => {
      // 仅当点击空白区域时启用拖拽，避免与按钮/链接冲突
      if (e.target.closest('button, a, input, select, textarea')) return;
      isDown = true;
      el.classList.add('dragging');
      startX = e.pageX - el.offsetLeft;
      scrollLeft = el.scrollLeft;
    };

    const onMouseLeave = () => {
      isDown = false;
      el.classList.remove('dragging');
    };

    const onMouseUp = () => {
      isDown = false;
      el.classList.remove('dragging');
    };

    const onMouseMove = (e) => {
      if (!isDown) return;
      e.preventDefault();
      const x = e.pageX - el.offsetLeft;
      const walk = (x - startX) * 1.2;
      el.scrollLeft = scrollLeft - walk;
    };

    el.addEventListener('mousedown', onMouseDown);
    el.addEventListener('mouseleave', onMouseLeave);
    el.addEventListener('mouseup', onMouseUp);
    el.addEventListener('mousemove', onMouseMove);

    return () => {
      el.removeEventListener('mousedown', onMouseDown);
      el.removeEventListener('mouseleave', onMouseLeave);
      el.removeEventListener('mouseup', onMouseUp);
      el.removeEventListener('mousemove', onMouseMove);
    };
  }, [ref]);
}

export default function Collection({ onEdit, onOpenDrafts }) {
  const toast = useToast();
  const tableWrapRef = useRef(null);
  useDragScroll(tableWrapRef);

  // 货源抽屉请求标识：用于在用户关闭抽屉或切换到其它商品时，
  // 丢弃仍在途的过期请求结果，避免抽屉被重新打开。
  const sourcesReqRef = useRef(0);
  // 调整定价弹窗有 4 个实时联动控件，请求可能乱序返回；只认最后一次请求的结果。
  const pricingReqRef = useRef(0);

  const [tasks, setTasks] = useState([]);
  const [shops, setShops] = useState([]);
  const [shopId, setShopId] = useState(null);

  // 筛选
  const [filters, setFilters] = useState({
    keyword: '',
    task_id: '',
    status: '',
    date_from: '',
    date_to: '',
  });
  const [pendingFilters, setPendingFilters] = useState(filters);

  // 数据
  const [data, setData] = useState({ total: 0, items: [], page: 1, page_size: 10 });
  const [loading, setLoading] = useState(false);
  const [sort, setSort] = useState({ field: 'id', order: 'desc' });

  // 弹窗/抽屉
  const [sources, setSources] = useState(null);
  const [pricing, setPricing] = useState(null);
  // 本轮手动切换的核价方式（按商品 id）；列表重载后仍保持用户所选口径。
  const [basisOverrides, setBasisOverrides] = useState({});
  const [confirm, setConfirm] = useState(null);
  const [detail, setDetail] = useState(null);
  const [exchangeRate, setExchangeRate] = useState(0);
  // 图片放大预览状态
  const [previewImage, setPreviewImage] = useState(null);
  // 添加货源弹窗
  const [addSourceModal, setAddSourceModal] = useState(null);
  const [newSource, setNewSource] = useState({ link: '' });
  const [addSourceBusy, setAddSourceBusy] = useState(false);
  // 蓝海评分按需加载明细缓存（兼容历史老商品无内联 detail 的场景）
  const [blueOceanDetails, setBlueOceanDetails] = useState({});
  const [blueOceanLoading, setBlueOceanLoading] = useState({});
  const [blueOceanErrors, setBlueOceanErrors] = useState({});

  const loadBlueOceanDetail = useCallback(async (pid) => {
    if (blueOceanDetails[pid] || blueOceanLoading[pid]) return;
    setBlueOceanLoading((m) => ({ ...m, [pid]: true }));
    setBlueOceanErrors((m) => ({ ...m, [pid]: '' }));
    try {
      const detailRes = await getBlueOceanDetail(pid);
      setBlueOceanDetails((m) => ({ ...m, [pid]: detailRes }));
    } catch (e) {
      setBlueOceanErrors((m) => ({ ...m, [pid]: e?.message || '评分明细加载失败' }));
    } finally {
      setBlueOceanLoading((m) => ({ ...m, [pid]: false }));
    }
  }, [blueOceanDetails, blueOceanLoading]);

  const loadTasks = useCallback(async () => {
    const t = await api.listTasks();
    const arr = Array.isArray(t) ? t : [];
    setTasks(arr);
  }, []);

  const loadShops = useCallback(async () => {
    const s = await api.listShops();
    const arr = Array.isArray(s) ? s : [];
    setShops(arr);
    if (!shopId && arr.length) setShopId(arr[0].id);
  }, [shopId]);

  const loadProducts = useCallback(async () => {
    setLoading(true);
    const params = {
      ...filters,
      page: data.page,
      page_size: data.page_size,
      sort_field: sort.field,
      sort_order: sort.order,
    };
    const res = await api.listProducts(params);
    setData({
      total: res?.total || 0,
      items: Array.isArray(res?.items) ? res.items : [],
      page: res?.page || 1,
      page_size: res?.page_size || 10,
    });
    setExchangeRate(res?.exchange_rate || 0);
    setLoading(false);
  }, [filters, data.page, data.page_size, sort.field, sort.order]);

  useEffect(() => {
    loadTasks();
    loadShops();
  }, []);

  useEffect(() => {
    loadProducts();
  }, [loadProducts]);

  const applyFilters = () => {
    setFilters(pendingFilters);
    setData((d) => ({ ...d, page: 1 }));
  };

  const resetFilters = () => {
    const empty = { keyword: '', task_id: '', status: '', date_from: '', date_to: '' };
    setPendingFilters(empty);
    setFilters(empty);
    setData((d) => ({ ...d, page: 1 }));
  };

  async function refreshExchangeRate() {
    const r = await api.refreshExchangeRate();
    if (r?.ok) {
      setExchangeRate(r.rate || 0);
      toast('汇率已刷新：1₽ ≈ ¥' + (r.rate || 0).toFixed(4));
      loadProducts();
    } else {
      toast('汇率刷新失败：' + (r?.error || ''));
    }
  }

  const totalPages = useMemo(
    () => Math.max(1, Math.ceil(data.total / data.page_size)),
    [data.total, data.page_size]
  );

  const goPage = (p) => {
    if (p < 1 || p > totalPages) return;
    setData((d) => ({ ...d, page: p }));
  };

  const setPageSize = (size) => {
    setData((d) => ({ ...d, page_size: Number(size), page: 1 }));
  };

  const handleSort = (field) => {
    setSort((s) => ({
      field,
      order: s.field === field && s.order === 'desc' ? 'asc' : 'desc',
    }));
  };

  const sortIcon = (field) => {
    if (sort.field !== field) return <Icon name="moreHorizontal" size={14} style={{ color: 'var(--text-3)' }} />;
    return sort.order === 'desc' ? <Icon name="arrowLeft" size={14} style={{ transform: 'rotate(-90deg)' }} /> : <Icon name="arrowLeft" size={14} style={{ transform: 'rotate(90deg)' }} />;
  };

  const requestConfirm = (title, content, onOk) => {
    setConfirm({ title, content, onOk });
  };

  async function openSources(pid) {
    const reqId = ++sourcesReqRef.current;
    // 根因 2：入口校验 pid 有效性，避免拼出 /api/products/undefined/sources 之类的无效请求
    if (!isValidPid(pid)) {
      setSources({ pid, list: [], loading: false, error: '商品 ID 无效，无法加载货源' });
      return;
    }
    // 乐观打开抽屉并进入加载态：即使后续请求失败，抽屉也已打开，用户能看到状态/提示，
    // 不会出现「点击无反应」的情况（req 在网络错误时会抛异常）。
    setSources({ pid, list: [], loading: true, error: '' });
    try {
      const list = await api.getSources(pid);
      if (sourcesReqRef.current !== reqId) return; // 已关闭或切换到其它商品，丢弃过期结果
      setSources({ pid, list: Array.isArray(list) ? list : [], loading: false, error: '' });
    } catch (e) {
      if (sourcesReqRef.current !== reqId) return;
      // 根因 1/3：区分超时 / 网络 / 服务器 / 参数错误，给出针对性提示，
      // 保证终态始终是 { pid, list: [], loading: false, error }
      const msg = classifySourceError(e);
      setSources({ pid, list: [], loading: false, error: msg });
      toast('加载货源失败：' + msg);
    }
  }
  async function chooseSource(pid, sid) {
    try {
      const r = await api.selectSource(pid, sid);
      if (r?.ok) toast('已选择货源，重新测算定价');
      else toast('选择失败：' + (r?.error || ''));
    } catch (e) {
      toast('选择失败：' + (e?.message || '网络异常'));
    }
    setSources(null);
    loadProducts();
  }
  async function deleteSource(pid, sid) {
    requestConfirm('删除货源', '确定要删除这个货源吗？', async () => {
      setConfirm(null); // 关闭确认弹窗
      // 竞态守卫：必须在此处（发起任何请求之前）自增 reqId。
      // 若写在 deleteSource/getSources 完成之后，用户在请求在途时关闭抽屉，
      // onClose 里的自增会被这里的再次自增吞掉，导致过期响应无法作废、抽屉被重新拉起。
      const reqId = ++sourcesReqRef.current;
      try {
        // 主删除请求：包进 try，网络异常（fetch 抛错）不再静默拒绝、无任何反馈。
        const r = await api.deleteSource(pid, sid);
        if (r?.ok) {
          toast(r.note || '已删除货源');
        } else {
          toast('删除失败：' + (r?.error || ''));
        }
        // 刷新货源列表：用 reqRef 守卫，避免抽屉已关闭/切换时过期响应把抽屉重新拉起；
        // 同时捕获网络异常，避免未处理 Promise 拒绝且无反馈。
        const list = await api.getSources(pid);
        if (sourcesReqRef.current !== reqId) return; // 抽屉已关闭/切换，丢弃过期结果
        setSources({ pid, list: Array.isArray(list) ? list : [], loading: false, error: '' });
      } catch (e) {
        // 删除或刷新请求发生网络异常：给出 toast 提示，避免 Promise 拒绝无反馈。
        const msg = e?.message || '网络异常，无法刷新货源';
        if (sourcesReqRef.current !== reqId) return; // 抽屉已关闭/切换，丢弃过期结果
        setSources({ pid, list: [], loading: false, error: msg });
        toast('删除货源失败：' + msg);
      }
      loadProducts(); // 始终刷新商品表（即使关闭抽屉也刷新）
    });
  }
  async function clearAllSources(pid) {
    requestConfirm('清除所有货源', '确定要清除该商品的所有货源吗？此操作不可恢复。', async () => {
      setConfirm(null); // 关闭确认弹窗
      try {
        const r = await api.clearSources(pid);
        if (r?.ok) {
          toast('已清除所有货源');
          setSources(null);
          loadProducts();
        } else {
          toast('清除失败：' + (r?.error || ''));
        }
      } catch (e) {
        toast('清除失败：' + (e?.message || '网络异常'));
      }
    });
  }
  function openAddSourceModal(pid) {
    setAddSourceModal(pid);
    setNewSource({ link: '' });
  }
  async function submitAddSource() {
    const link = (newSource.link || '').trim();
    if (!link) return toast('请输入货源链接');
    if (!link.includes('1688.com')) return toast('仅支持 1688.com 链接');
    setAddSourceBusy(true);
    // 竞态守卫：前置到 addSource 之前，避免遮罩层级变化后 onClose 自增被此处再次自增吞掉，
    // 导致抽屉期间过期响应无法作废（抽屉被重新拉起）。其余逻辑保持不变。
    const reqId = ++sourcesReqRef.current;
    try {
      const r = await api.addSource(addSourceModal, { link });
      if (r?.ok) {
        toast('已添加货源：' + (r.source?.spec || link));
        setAddSourceModal(null);
        setNewSource({ link: '' });
        // 刷新货源列表：用 reqRef 守卫，避免抽屉已关闭/切换时过期响应把抽屉重新拉起；
        // 同时捕获网络异常，避免未处理 Promise 拒绝且无反馈。
        try {
          const list = await api.getSources(addSourceModal);
          if (sourcesReqRef.current !== reqId) return; // 抽屉已关闭/切换，丢弃过期结果
          setSources({ pid: addSourceModal, list: Array.isArray(list) ? list : [], loading: false, error: '' });
        } catch (e) {
          if (sourcesReqRef.current !== reqId) return;
          const msg = e?.message || '刷新货源失败';
          setSources({ pid: addSourceModal, list: [], loading: false, error: msg });
          toast('刷新货源失败：' + msg);
        }
      } else {
        toast('添加失败：' + (r?.error || ''));
      }
    } catch (e) {
      toast('添加失败：' + (e.message || '网络异常'));
    } finally {
      setAddSourceBusy(false);
    }
  }
  // 目标利润率取任务配置的「最低利润率」；库里的 profit_margin 是实际毛利率，
  // 把它当目标值回传会让成本反推公式变成恒等式（换核价方式时价格永远不变）。
  function taskMarginOf(p) {
    const t = tasks.find((x) => String(x.id) === String(p.task_id));
    return t?.min_profit_margin ?? 0.3;
  }
  async function openPricing(p) {
    const basis = pricingBasisOf(p, basisOverrides);
    const scope = defaultPricingScope(p);
    setPricing({
      pid: p.id,
      pricing_basis: basis,
      pricing_scope: scope,
      margin: taskMarginOf(p),
      source_price: p.source_price || 0,
      result: null,
      error: '',
      busy: true,
      suggest_busy: false,
      suggest_result: null,
    });
    const reqId = ++pricingReqRef.current;
    try {
      const r = await updateProductPricing(p.id, {
        pricing_basis: basis,
        pricing_scope: scope,
        target_margin: taskMarginOf(p),
        source_price: p.source_price || 0,
      });
      if (pricingReqRef.current !== reqId) return;
      setPricing((prev) =>
        prev && prev.pid === p.id ? { ...prev, result: r, error: '', busy: false } : prev,
      );
    } catch (e) {
      if (pricingReqRef.current !== reqId) return;
      const msg = e?.message || '核价请求失败';
      toast(msg);
      setPricing((prev) =>
        prev && prev.pid === p.id ? { ...prev, result: null, error: msg, busy: false } : prev,
      );
    }
  }
  // 列表内实时核价：修改核价方式/目标利润率/货源成本，实时联动重新测算并入库
  function applyReprice(patch) {
    if (patch.pricing_basis && pricing) {
      setBasisOverrides((m) => ({ ...m, [pricing.pid]: patch.pricing_basis }));
    }
    setPricing((prev) => {
      const next = { ...prev, ...patch, error: '', busy: true };
      const reqId = ++pricingReqRef.current;
      updateProductPricing(next.pid, {
        pricing_basis: next.pricing_basis,
        pricing_scope: next.pricing_scope,
        target_margin: next.margin,
        source_price: next.source_price,
      })
        .then((r) => {
          if (pricingReqRef.current !== reqId) return;
          setPricing((p2) =>
            p2 && p2.pid === next.pid ? { ...p2, result: r, error: '', busy: false } : p2,
          );
        })
        .catch((e) => {
          if (pricingReqRef.current !== reqId) return;
          const msg = e?.message || '核价请求失败';
          toast(msg);
          setPricing((p2) =>
            p2 && p2.pid === next.pid ? { ...p2, error: msg, busy: false } : p2,
          );
        });
      return next;
    });
  }
  // 按目标净利率反推建议售价（纯计算，含进口 VAT 18.03%，仅供参考）
  async function handleSuggest() {
    const r = pricing?.result || {};
    setPricing((p) => ({ ...p, suggest_busy: true, suggest_result: null }));
    try {
      const res = await api.suggestPricing({
        cost_cny: pricing.source_price || 0,
        freight_cny: Number(r.intl_logistics || 0),
        commission_rate: Number(r.commission_rate || 0),
        target_margin: pricing.margin,
        loss_rate: 0,
      });
      setPricing((p) => ({ ...p, suggest_result: res, suggest_busy: false }));
    } catch (e) {
      setPricing((p) => ({
        ...p,
        suggest_result: { ok: false, error: e?.message || '网络异常' },
        suggest_busy: false,
      }));
    }
  }
  // 表格「核价方式」列内联直接修改（沿用该商品已选的配送分类）
  async function reprice(p, basis) {
    setBasisOverrides((m) => ({ ...m, [p.id]: basis }));
    let r;
    try {
      r = await updateProductPricing(p.id, {
        pricing_basis: basis,
        pricing_scope: defaultPricingScope(p),
        target_margin: taskMarginOf(p),
      });
    } catch (e) {
      r = { ok: false, error: e?.message || '网络异常' };
    }
    if (r?.ok && r?.valid !== false) {
      const noOffers = r.basis_source === 'legacy_ceiling';
      toast(noOffers
        ? '已更新核价方式；未采到跟卖报价分布，四种统计口径暂用同一回退基准，价格可能不变'
        : '已更新核价方式，重新测算');
    } else {
      setBasisOverrides((m) => {
        const next = { ...m };
        delete next[p.id];
        return next;
      });
      toast('更新失败：' + (r?.error || r?.reason || '无法定价'));
    }
    loadProducts();
  }
  function savePricing() {
    setPricing(null);
    loadProducts();
  }
  async function listOne(p) {
    if (!shopId) return toast('请先在「店铺配置」添加 Ozon 店铺并选择');
    const r = await api.listProduct(p.id, shopId, {});
    if (r?.success) toast(`「${(p.title || '').slice(0, 20)}」已提交上架`);
    else toast('上架失败：' + (r?.error || JSON.stringify(r?.ozon_response || r)));
    loadProducts();
  }
  async function batchList() {
    if (!shopId) return toast('请先选择店铺');
    const ids = data.items.filter((p) => p.listing_status === 'pending').map((p) => p.id);
    if (!ids.length) return toast('没有待上架商品');
    requestConfirm(
      '批量上架',
      `确认将 ${ids.length} 个待上架商品批量上架到所选店铺？`,
      async () => {
        setConfirm(null);
        const r = await api.batchList(ids, shopId);
        toast(r?.ok ? `批量上架完成：成功 ${r.listed} 个` : '批量上架失败');
        loadProducts();
      }
    );
  }

  // 按需深度采集：逐个打开商品详情页，补齐列表页拿不到的商业字段。
  // 走 Electron 真实浏览器，单商品约 5–15 秒（含页面加载与重试），需用户确认后执行。
  async function deepCollect() {
    const ids = (data?.items || []).map((p) => p.id).filter(Boolean);
    if (!ids.length) return toast('当前没有可采集的商品');
    requestConfirm(
      '深度采集',
      `将为 ${ids.length} 个商品逐个打开详情页，补齐价格体系（黑标价/绿标价/钱包价）、卖家、可售库存、发货模式、跟卖、销售统计、变体、主题标签、富文本描述等列表页拿不到的字段。\n耗时随数量线性增长（单商品约 5–15 秒），期间请勿关闭应用。`,
      async () => {
        setConfirm(null);
        setLoading(true);
        try {
          const r = await api.deepCollect(ids);
          if (r?.ok) {
            const d = r.data || {};
            const failedList = d.failed || [];
            if (failedList.length) {
              toast(
                `深度采集完成：成功 ${d.succeeded}/${d.total} 个，失败 ${failedList.length} 个（首个原因：${failedList[0]?.reason || '未知'}）`
              );
            } else {
              toast(`深度采集完成：${d.succeeded}/${d.total} 个商品已补齐详情字段`);
            }
          } else {
            toast('深度采集失败：' + (r?.error || '未知错误'));
          }
          loadProducts();
        } catch (e) {
          toast('深度采集失败：' + (e?.message || String(e)));
        } finally {
          setLoading(false);
        }
      }
    );
  }

  async function generateDraftForProduct(p) {
    if (!shopId) return toast('请先选择店铺');
    setLoading(true);
    try {
      const r = await api.generateDrafts([p.id], shopId);
      if (r?.ok && r.draft_ids?.length) {
        toast(`已为「${(p.title || '').slice(0, 20)}」生成上架草稿`);
      } else {
        toast('生成草稿失败：' + (r?.error || '未知错误'));
      }
    } catch (e) {
      toast('生成草稿失败：' + (e.message || '网络异常'));
    } finally {
      setLoading(false);
    }
  }
  async function clearData() {
    const tid = filters.task_id;
    requestConfirm(
      '清空数据',
      tid
        ? `确认清空当前任务的所有采集商品？此操作不可恢复。`
        : `确认清空所有采集商品？此操作不可恢复。`,
      async () => {
        setConfirm(null);
        await api.clearProducts(tid || undefined);
        toast('已清空数据');
        loadProducts();
      }
    );
  }
  function exportData() {
    api.exportProducts(filters);
  }
  async function del(p) {
    requestConfirm('删除商品', `确认删除「${(p.title || '').slice(0, 20)}」？`, async () => {
      setConfirm(null);
      await api.deleteProduct(p.id);
      toast('已删除');
      loadProducts();
    });
  }

  const renderFilterBar = () => (
    <div className="collection-filter page-filter">
      <div className="filter-row">
        <div className="filter-group grow">
          <input
            type="text"
            placeholder="请输入SKU / 关键词"
            value={pendingFilters.keyword}
            onChange={(e) => setPendingFilters((f) => ({ ...f, keyword: e.target.value }))}
            onKeyDown={(e) => e.key === 'Enter' && applyFilters()}
          />
        </div>
        <div className="filter-group shop-select-sm">
          <select value={shopId || ''} onChange={(e) => setShopId(Number(e.target.value))}>
            <option value="">选择店铺</option>
            {shops.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}
                {s.has_key ? '（已配置）' : '（未配密钥）'}
              </option>
            ))}
          </select>
        </div>
        <div className="filter-group">
          <select
            value={pendingFilters.task_id}
            onChange={(e) => setPendingFilters((f) => ({ ...f, task_id: e.target.value }))}
          >
            <option value="">请选择采集任务</option>
            {tasks.map((t) => (
              <option key={t.id} value={t.id}>
                {t.name}
              </option>
            ))}
          </select>
        </div>
        <div className="filter-group">
          <select
            value={pendingFilters.status}
            onChange={(e) => setPendingFilters((f) => ({ ...f, status: e.target.value }))}
          >
            <option value="">全部状态</option>
            <option value="pending">未上架</option>
            <option value="listed">已上架</option>
          </select>
        </div>
        <div className="filter-group date-range">
          <input
            type="date"
            value={pendingFilters.date_from}
            onChange={(e) => setPendingFilters((f) => ({ ...f, date_from: e.target.value }))}
          />
          <span className="date-sep">至</span>
          <input
            type="date"
            value={pendingFilters.date_to}
            onChange={(e) => setPendingFilters((f) => ({ ...f, date_to: e.target.value }))}
          />
        </div>
        <button className="btn primary" onClick={applyFilters}>
          查询
        </button>
        <button className="btn ghost" onClick={resetFilters}>
          重置
        </button>
      </div>
      <div className="rate-bar">
        <span>
          汇率：1₽ ≈ {exchangeRate ? `¥${exchangeRate.toFixed(4)}` : '—'}
        </span>
        <button className="btn xs ghost" onClick={refreshExchangeRate}>
          刷新汇率
        </button>
      </div>
      <div className="filter-actions">
        <button className="btn" onClick={deepCollect}>
          深度采集
        </button>
        <button className="btn" onClick={batchList}>
          手动上架
        </button>
        <button className="btn" onClick={onOpenDrafts}>
          上架草稿
        </button>
        <button className="btn" onClick={loadProducts}>
          查看数据
        </button>
        <button className="btn danger" onClick={clearData}>
          清空数据
        </button>
        <button className="btn" onClick={exportData}>
          导出
        </button>
      </div>
    </div>
  );

  const renderTable = () => (
    <div className="table-wrap" ref={tableWrapRef}>
      <table className="collection-table">
        <thead>
          <tr>
            <th className="th-thumb col-fixed-left col-fixed-left-1">商品图片</th>
            <th className="col-fixed-left col-fixed-left-2">商品标题</th>
            <th className="sortable" onClick={() => handleSort('rating')}>
              评分 {sortIcon('rating')}
            </th>
            <th>月销量</th>
            <th>月周转动态</th>
            <th>发货模式</th>
            <th className="sortable" onClick={() => handleSort('ad_fee_rate')}>
              广告费占比 {sortIcon('ad_fee_rate')}
            </th>
            {/* T2-3: 新增 6 列 - 真实成交价、盈亏平衡价、预期利润@成交价、假设利润@挂牌基准、蓝海评分占位 */}
            <th className="sortable" onClick={() => handleSort('deal_price_cny')}>
              真实成交价 {sortIcon('deal_price_cny')}
            </th>
            <th className="sortable" onClick={() => handleSort('breakeven_price')}>
              盈亏平衡价 {sortIcon('breakeven_price')}
            </th>
            <th>预期利润(@成交价)</th>
            <th className="sortable" onClick={() => handleSort('hypothetical_profit_cny')}>
              假设利润(@挂牌基准) {sortIcon('hypothetical_profit_cny')}
            </th>
            <th className="sortable" onClick={() => handleSort('blue_ocean_score')}>
              蓝海评分 {sortIcon('blue_ocean_score')}
            </th>
            <th className="sortable" onClick={() => handleSort('my_price')}>
              我的定价 {sortIcon('my_price')}
            </th>
            <th>预期利润</th>
            <th className="sortable" onClick={() => handleSort('collection_price')}>
              采集价 {sortIcon('collection_price')}
            </th>
            <th>跟卖人数</th>
            <th className="sortable" onClick={() => handleSort('follow_lowest_price')}>
              跟卖最低价 {sortIcon('follow_lowest_price')}
            </th>
            <th>上架时间</th>
            <th>类目</th>
            <th>重量(kg)</th>
            <th>尺寸(cm)</th>
            <th className="sortable" onClick={() => handleSort('source_price')}>
              货源价 {sortIcon('source_price')}
            </th>
            <th title="货源（1688/拼多多）到国内仓的运费：¥0.00 表示包邮，— 表示未采到。计入成本时作为「国内物流」；包邮(0)或缺省时仍会回退使用任务配置的国内物流默认值">货源运费</th>
            <th>国际物流</th>
            <th>类目佣金</th>
            <th>其他费用</th>
            <th className="sortable" onClick={() => handleSort('collected_at')}>
              采集时间 {sortIcon('collected_at')}
            </th>
            <th>上架状态</th>
            <th>核价方式</th>
            <th className="th-actions col-fixed-right">操作</th>
          </tr>
        </thead>
        <tbody>
          {data.items.map((p) => {
            const validImg = isValidProductImage(p.image) ? p.image : '';
            return (
            <tr key={p.id}>
              <td className="col-fixed-left col-fixed-left-1">
                <div
                  className="thumb thumb-clickable"
                  onClick={() => validImg && setPreviewImage(validImg)}
                  title={validImg ? '点击放大图片' : '暂无商品图片'}
                >
                  {validImg ? (
                    <img src={validImg} alt="" loading="lazy" />
                  ) : (
                    '图'
                  )}
                </div>
              </td>
              <td className="td-title col-fixed-left col-fixed-left-2">
                <a
                  href={p.ozon_url || '#'}
                  target="_blank"
                  rel="noopener noreferrer"
                  title={p.title}
                  onClick={(e) => { e.preventDefault(); openExternal(p.ozon_url); }}
                >
                  {p.title}
                </a>
              </td>
              <td className="num">
                {p.rating ? (
                  <span className="rating-cell" title={`${p.review_count || 0} 条评价`}>
                    <span className="star">★</span> {Number(p.rating).toFixed(1)}
                    <span className="muted"> ({p.review_count || 0})</span>
                  </span>
                ) : (
                  '—'
                )}
              </td>
              {/* 月销量 */}
              <td className="num">
                {p.monthly_sales ? (
                  <span className="monthly-sales">{p.monthly_sales.toLocaleString()}</span>
                ) : (
                  '—'
                )}
              </td>
              {/* 月周转动态：DB 存小数比例（如 0.173 = 17.3%），显示需 ×100；
                  颜色阈值用百分点比较，不能用小数和 30/10 比（否则永远红色）。 */}
              <td className="num">
                {p.monthly_turnover_pct ? (
                  <span className={`turnover-pct ${Number(p.monthly_turnover_pct) * 100 >= 30 ? 'pos' : Number(p.monthly_turnover_pct) * 100 >= 10 ? '' : 'neg'}`}>
                    {turnoverPct(p.monthly_turnover_pct)}
                  </span>
                ) : (
                  '—'
                )}
              </td>
              {/* 发货模式 + 发货区域徽章 */}
              <td>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 3, alignItems: 'flex-start' }}>
                  {p.shipping_mode ? (
                    <span className={`badge ${p.shipping_mode === 'FBP' ? 'listed' : 'idle'}`}>
                      {p.shipping_mode}
                    </span>
                  ) : (
                    '—'
                  )}
                  <DeliveryScopeBadge scope={p.delivery_scope} origin={p.origin_country} />
                </div>
              </td>
              {/* 广告费占比 */}
              <td className="num">{pct(p.ad_fee_rate)}</td>
              {/* T2-3: 新增 6 列 - 真实成交价、盈亏平衡价、预期利润@成交价、假设利润@挂牌基准、蓝海评分占位 */}
              {/* 真实成交价：deal_price_cny + deal_price_rub + 来源徽章 */}
              <td className="num">
                {p.deal_price_cny != null ? (
                  <>
                    {moneyCny(p.deal_price_cny)}
                    {p.deal_price_rub != null && (
                      <div style={{ fontSize: 11, color: 'var(--text-3)' }}>
                        {moneyRub(p.deal_price_rub)}
                      </div>
                    )}
                    {p.deal_price_source && (
                      <span className="badge-deal-source" title={`成交价来源：${p.deal_price_source}`}>
                        {formatDealPriceSource(p.deal_price_source)}
                      </span>
                    )}
                  </>
                ) : (
                  '—'
                )}
              </td>
              {/* 盈亏平衡价 */}
              <td className="num">
                {p.breakeven_price != null ? moneyCny(p.breakeven_price) : '—'}
              </td>
              {/* 预期利润(@成交价) */}
              <td className={`num ${(p.expected_profit_cny || 0) >= 0 ? 'pos' : 'neg'}`}>
                {p.expected_profit_cny != null ? moneyCny(p.expected_profit_cny) : '—'}
              </td>
              {/* 假设利润(@挂牌基准) */}
              <td className={`num ${(p.hypothetical_profit_cny || 0) >= 0 ? 'pos' : 'neg'}`}>
                {p.hypothetical_profit_cny != null ? moneyCny(p.hypothetical_profit_cny) : '—'}
              </td>
              {/* 蓝海评分（T4-3：点击查看 5 维拆解） */}
              <td className="num">
                {(() => {
                  const inlineDetail = blueOceanDetails[p.id] || parseBlueOceanDetail(p.blue_ocean_detail);
                  return (
                    <BlueOceanBadge
                      score={p.blue_ocean_score}
                      grade={p.blue_ocean_grade}
                      detail={inlineDetail}
                      loading={Boolean(blueOceanLoading[p.id])}
                      error={blueOceanErrors[p.id] || ''}
                      onLoadDetail={() => {
                        if (!inlineDetail) loadBlueOceanDetail(p.id);
                      }}
                      isManualOverride={p.is_manual_override === 1}
                      overrideReason={p.manual_override_reason || ''}
                    />
                  );
                })()}
              </td>
              {/* 我的定价 */}
              <td className="num strong">{p.pricing_pending ? '待核价' : moneyBoth2(p.my_price, exchangeRate,p.profit_margin)}</td>
              {/* 预期利润 */}
              <td className="num">{p.pricing_pending ? '—' : pct(p.profit_margin)}</td>
              {/* 采集价：列表卡片挂牌价；详情页绿价/黑价（若已深采）放在 title 里，便于解释口径差异 */}
              <td
                className="num"
                title={
                  p.green_price > 0 || p.black_price > 0
                    ? `采集价=列表卡片挂牌价；详情页绿价（С банками）${p.green_price || '-'} ₽ / 黑价（С другими банками）${p.black_price || '-'} ₽`
                    : '采集价=列表卡片挂牌价（不含 Ozon 卡 / 银行支付折扣，可能高于你在自己账号里看到的成交价）'
                }
              >
                {moneyBoth(p.collection_price, exchangeRate)}
              </td>
              {/* 跟卖人数：0 与「未采集」都显示 —，避免把「没采到」当成「0 人跟卖」 */}
              <td className="num" title="跟卖人数来自商品详情页；列表页采集阶段拿不到，需等待素材增强/深度采集补齐">
                {p.follow_seller_count > 0 ? p.follow_seller_count : '—'}
              </td>
              {/* 跟卖最低价 */}
              <td className="num" title="跟卖最低价来自商品详情页（同款其他卖家的最低报价）">
                {p.follow_lowest_price > 0 ? moneyBoth(p.follow_lowest_price, exchangeRate) : '—'}
              </td>
              {/* 上架时间 */}
              <td>
                {p.shelf_time ? p.shelf_time.slice(0, 10) : '—'}
              </td>
              <td className="cat-cell" title={p.category_name}>
                {p.category_name || '—'}
              </td>
              <td className="num">{p.weight_kg ? Number(p.weight_kg).toFixed(2) : '—'}</td>
              <td className="num">
                {p.length_cm && p.width_cm && p.height_cm
                  ? `${Number(p.length_cm).toFixed(0)}×${Number(p.width_cm).toFixed(0)}×${Number(p.height_cm).toFixed(0)}`
                  : '—'}
              </td>
              <td className="num">{p.pricing_decision === 'pending_follow' ? '待核实' : moneyCny(p.source_price)}</td>
              <td className="num" title={p.source_freight_price == null ? '未采到货源运费' : p.source_freight_price === 0 ? '包邮（利润计算仍按任务默认国内物流费计入）' : '货源运费，计入成本中的国内物流'}>
                {sourceFreight(p.source_freight_price)}
              </td>
              <td className="num">{moneyCny(p.intl_logistics)}</td>
              <td className="num">{pct(p.category_commission_rate)}</td>
              <td className="num">{moneyCny(p.other_fee)}</td>
              <td>{p.collected_at ? p.collected_at.slice(0, 16) : '-'}</td>
              <td>
                <StatusBadge status={p.listing_status} />
              </td>
              <td>
                <select
                  className="basis-select"
                  value={pricingBasisOf(p, basisOverrides)}
                  onChange={(e) => reprice(p, e.target.value)}
                  title="定价方式：真实成交价、跟卖报价的最低 / P25 / P50 / 均值，或旧口径按采集价 / 跟卖最低价"
                >
                  <optgroup label="真实成交价（推荐）">
                    <option value="deal_price">真实成交价 · 推荐</option>
                  </optgroup>
                  <optgroup label="跟卖报价分布">
                    {PRICING_STATS.map((o) => (
                      <option key={o.value} value={o.value}>{o.label}</option>
                    ))}
                  </optgroup>
                  <optgroup label="传统口径">
                    <option value="collection_price">按采集价</option>
                    <option value="follow_lowest">主价与跟卖价取低</option>
                  </optgroup>
                </select>
              </td>
              <td className="col-fixed-right">
                {/* 操作栏全部图标化：悬停显示 title，保留完整 aria-label 与禁用态 */}
                <div className="collection-actions">
                  <button className="icon-btn ghost" onClick={() => setDetail(p)} title="查看详情" aria-label="查看详情">
                    <Icon name="eye" size={15} />
                  </button>
                  <button className="icon-btn ghost" onClick={() => openSources(p.id)} title="查看货源" aria-label="查看货源">
                    <Icon name="package" size={15} />
                  </button>
                  <button className="icon-btn ghost" onClick={() => openPricing(p)} title="重新定价" aria-label="重新定价">
                    <Icon name="dollar-sign" size={15} />
                  </button>
                  <button className="icon-btn ghost" onClick={() => onEdit?.(p.id)} title="编辑 / 上架准备" aria-label="编辑">
                    <Icon name="edit-2" size={15} />
                  </button>
                  <button
                    className="icon-btn ghost"
                    onClick={() => generateDraftForProduct(p)}
                    disabled={p.listing_status === 'listed'}
                    title="生成上架草稿"
                    aria-label="生成草稿"
                  >
                    <Icon name="file-text" size={15} />
                  </button>
                  <button
                    className="icon-btn primary"
                    onClick={() => listOne(p)}
                    disabled={p.listing_status === 'listed'}
                    title="上架"
                    aria-label="上架"
                  >
                    <Icon name="check-circle" size={15} />
                  </button>
                  <button className="icon-btn ghost danger" onClick={() => del(p)} title="删除" aria-label="删除">
                    <Icon name="trash-2" size={15} />
                  </button>
                </div>
              </td>
            </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );

  const renderMobileCards = () => (
    <div className="collection-cards">
      {data.items.map((p) => {
        const validImg = isValidProductImage(p.image) ? p.image : '';
        return (
        <div className="collection-card" key={p.id}>
          <div className="card-head">
            <div
              className="thumb thumb-clickable"
              onClick={() => validImg && setPreviewImage(validImg)}
              title={validImg ? '点击放大图片' : '暂无商品图片'}
            >
              {validImg ? <img src={validImg} alt="" loading="lazy" /> : '图'}
            </div>
            <div className="card-title">
              <a href={p.ozon_url || '#'} target="_blank" rel="noopener noreferrer" title={p.title}
                onClick={(e) => { e.preventDefault(); openExternal(p.ozon_url); }}>
                {p.title}
              </a>
              <div className="card-meta">
                <StatusBadge status={p.listing_status} />
                <span>{p.task_name}</span>
                <span className="card-cat" title={p.category_name}>{p.category_name || '—'}</span>
              </div>
            </div>
          </div>
          <div className="card-body">
            <div className="kv">
              <span>核价方式</span>
              <select
                className="basis-select"
                value={pricingBasisOf(p, basisOverrides)}
                onChange={(e) => reprice(p, e.target.value)}
              >
                <optgroup label="跟卖报价分布">
                  {PRICING_STATS.map((o) => (
                    <option key={o.value} value={o.value}>{o.label}</option>
                  ))}
                </optgroup>
                <optgroup label="传统口径">
                  <option value="collection_price">按采集价</option>
                  <option value="follow_lowest">主价与跟卖价取低</option>
                </optgroup>
              </select>
            </div>
            <div className="kv">
              <span>采集价</span>
              <b>{moneyBoth(p.collection_price, exchangeRate)}</b>
            </div>
            <div className="kv">
              <span>跟卖最低</span>
              <b>{moneyBoth(p.follow_lowest_price, exchangeRate)}</b>
            </div>
            <div className="kv">
              <span>重量</span>
              <b>{p.weight_kg ? `${Number(p.weight_kg).toFixed(2)} kg` : '—'}</b>
            </div>
            <div className="kv">
              <span>尺寸</span>
              <b>
                {p.length_cm && p.width_cm && p.height_cm
                  ? `${Number(p.length_cm).toFixed(0)}×${Number(p.width_cm).toFixed(0)}×${Number(p.height_cm).toFixed(0)} cm`
                  : '—'}
              </b>
            </div>
            <div className="kv">
              <span>评分</span>
              <b>{p.rating ? `★ ${Number(p.rating).toFixed(1)} (${p.review_count || 0})` : '—'}</b>
            </div>
            <div className="kv">
              <span>月销量</span>
              <b>{p.monthly_sales ? p.monthly_sales.toLocaleString() : '—'}</b>
            </div>
            <div className="kv">
              <span>月周转</span>
              <b>{turnoverPct(p.monthly_turnover_pct)}</b>
            </div>
            <div className="kv">
              <span>发货模式</span>
              <b>{p.shipping_mode || '—'}</b>
            </div>
            <div className="kv">
              <span>上架时间</span>
              <b>{p.shelf_time ? p.shelf_time.slice(0, 10) : '—'}</b>
            </div>
            <div className="kv">
              <span>货源价</span>
              <b>{moneyCny(p.source_price)}</b>
            </div>
            <div className="kv">
              <span>货源运费</span>
              <b>{sourceFreight(p.source_freight_price)}</b>
            </div>
            <div className="kv">
              <span>国际物流</span>
              <b>{moneyCny(p.intl_logistics)}</b>
            </div>
            <div className="kv">
              <span>我的定价</span>
              <b className="strong">{moneyCny(p.my_price)}</b>
            </div>
            <div className="kv">
              <span>广告费占比</span>
              <b>{pct(p.ad_fee_rate)}</b>
            </div>
            <div className="kv">
              <span>预期利润</span>
              <b>{pct(p.profit_margin)}</b>
            </div>
          </div>
          <div className="card-foot">
            <IconButton icon="eye" label="详情" onClick={() => setDetail(p)} />
            <IconButton icon="link" label="货源" onClick={() => openSources(p.id)} />
            <IconButton icon="tag" label="定价" onClick={() => openPricing(p)} />
            <IconButton icon="edit" label="编辑" onClick={() => onEdit?.(p.id)} />
            <IconButton
              icon="filePlus"
              label="生成草稿"
              onClick={() => generateDraftForProduct(p)}
              disabled={p.listing_status === 'listed'}
            />
            <IconButton
              icon="upload"
              label="上架"
              className="primary"
              onClick={() => listOne(p)}
              disabled={p.listing_status === 'listed'}
            />
            <IconButton icon="trash" label="删除" className="danger" onClick={() => del(p)} />
          </div>
        </div>
        );
      })}
    </div>
  );

  const renderPagination = () => {
    const pages = [];
    const start = Math.max(1, data.page - 2);
    const end = Math.min(totalPages, data.page + 2);
    for (let i = start; i <= end; i++) pages.push(i);
    return (
      <div className="pagination">
        <button className="btn xs" disabled={data.page <= 1} onClick={() => goPage(data.page - 1)}>
          上一页
        </button>
        {pages.map((p) => (
          <button
            key={p}
            className={`btn xs ${p === data.page ? 'primary' : ''}`}
            onClick={() => goPage(p)}
          >
            {p}
          </button>
        ))}
        <button
          className="btn xs"
          disabled={data.page >= totalPages}
          onClick={() => goPage(data.page + 1)}
        >
          下一页
        </button>
        <span className="page-info">
          共 {data.total} 条 / {totalPages} 页
        </span>
        <select value={data.page_size} onChange={(e) => setPageSize(e.target.value)}>
          {PAGE_SIZE_OPTIONS.map((s) => (
            <option key={s} value={s}>
              {s}条/页
            </option>
          ))}
        </select>
      </div>
    );
  };

  return (
    <div className="collection-page list-page">
      <header className="page-header">
        <h2 className="page-title">采集箱</h2>
      </header>

      {renderFilterBar()}

      <div className="card">
        {loading && data.items.length === 0 ? (
          <div className="empty">加载中…</div>
        ) : data.items.length === 0 ? (
          <div className="empty">暂无采集商品，请先在「选品任务」运行采集。</div>
        ) : (
          <>
            <div className="desktop-only">{renderTable()}</div>
            <div className="mobile-only">{renderMobileCards()}</div>
            {renderPagination()}
          </>
        )}
      </div>

      <Drawer
        open={!!sources}
        title="商品 货源"
        onClose={() => {
          // 关闭时使在途请求失效，避免加载完成后抽屉被重新打开
          sourcesReqRef.current++;
          setSources(null);
        }}
        width="95vw"
      >
        {sources && (
          <>
            {/* 操作栏：添加货源 + 清除所有货源 */}
            <div style={{ display: 'flex', gap: '8px', marginBottom: '12px', justifyContent: 'flex-end' }}>
              <button className="btn sm" onClick={() => openAddSourceModal(sources.pid)}>
                + 添加货源
              </button>
              <button
                className="btn sm danger"
                onClick={() => clearAllSources(sources.pid)}
                disabled={sources.loading || !!sources.error || sources.list.length === 0}
              >
                清除所有货源
              </button>
            </div>
            {sources.loading ? (
              <div className="empty">加载货源中…</div>
            ) : sources.error ? (
              <div className="empty" style={{ color: 'var(--danger)' }}>
                加载失败：{sources.error}
              </div>
            ) : sources.list.length === 0 ? (
              <div className="empty">未解析到货源（1688 页面结构变化或未配置 Cookie）</div>
            ) : (
              <table>
                <thead>
                  <tr>
                    <th className="th-thumb">商品图片</th>
                    <th>平台</th>
                    <th>规格</th>
                    <th className="num">价格</th>
                    <th className="num">月销</th>
                    <th className="num">MOQ</th>
                    <th className="num">运费</th>
                    <th style={{ minWidth: 160 }}>SKU 价格/起批</th>
                    <th>发货时间</th>
                    <th>货源链接</th>
                    <th>操作</th>
                  </tr>
                </thead>
                <tbody>
                  {sources.list.map((s) => {
                    const validImg = firstValidSourceImage(s);
                    const platform = sourcePlatform(s);
                    return (
                    <tr key={s.id}>
                      <td>
                        <div
                          className="thumb thumb-clickable"
                          onClick={() => validImg && setPreviewImage(validImg)}
                          title={validImg ? '点击放大图片' : '暂无商品图片'}
                        >
                          {validImg ? (
                            <>
                              <img
                                src={proxyImg(validImg)}
                                alt=""
                                loading="lazy"
                                onError={(e) => {
                                  e.currentTarget.style.display = 'none';
                                  const sib = e.currentTarget.nextSibling;
                                  if (sib) sib.style.display = 'block';
                                }}
                              />
                              <span className="muted" style={{ display: 'none' }}>—</span>
                            </>
                          ) : (
                            <span className="muted">—</span>
                          )}
                        </div>
                      </td>
                      <td>
                        {platform === '—' ? <span className="muted">—</span> : platform}
                      </td>
                      <td style={{ whiteSpace: 'normal' }}>{s.spec}</td>
                      <td className="num">{money(s.price)}</td>
                      <td className="num">{s.monthly_sales || '—'}</td>
                      <td className="num">{s.moq ? `${s.moq}件起批` : '—'}</td>
                      <td className="num">
                        {s.freight_price !== null && s.freight_price !== undefined && s.freight_price > 0
                          ? `¥${Number(s.freight_price).toFixed(2)}`
                          : s.freight_price === 0
                            ? '包邮'
                            : '—'}
                      </td>
                      <td style={{ whiteSpace: 'normal' }}>{renderSkuPrices(s.sku_prices)}</td>
                      <td>{s.shipping_time || '—'}</td>
                      <td>
                        {s.link ? (
                          <a href={s.link} target="_blank" rel="noreferrer" className="link"
                            onClick={(e) => { e.preventDefault(); openExternal(s.link); }}>
                            打开 
                          </a>
                        ) : (
                          <span className="muted">—</span>
                        )}
                      </td>
                      <td>
                        <div style={{ display: 'flex', gap: '4px' }}>
                          <button className="btn sm primary" onClick={() => chooseSource(sources.pid, s.id)}>
                            选用
                          </button>
                          <button className="btn sm danger" onClick={() => deleteSource(sources.pid, s.id)}>
                            删除
                          </button>
                        </div>
                      </td>
                    </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
          </>
        )}
      </Drawer>

      {/* 添加货源弹窗：仅输入 1688 链接，后台自动抓取详情 */}
      <Modal
        open={!!addSourceModal}
        title="添加 1688 货源"
        onClose={() => {
          if (addSourceBusy) return;
          setAddSourceModal(null);
          setNewSource({ link: '' });
        }}
        footer={
          <>
            <button
              className="btn ghost"
              onClick={() => {
                if (addSourceBusy) return;
                setAddSourceModal(null);
                setNewSource({ link: '' });
              }}
              disabled={addSourceBusy}
            >
              取消
            </button>
            <button
              className="btn primary"
              onClick={submitAddSource}
              disabled={addSourceBusy || !(newSource.link || '').trim().includes('1688.com')}
            >
              {addSourceBusy ? '抓取中…' : '提交'}
            </button>
          </>
        }
      >
        <div style={{ minWidth: 360 }}>
          <label className="fld">
            1688 货源链接
            <input
              type="text"
              value={newSource.link || ''}
              placeholder="https://detail.1688.com/offer/xxxx.html"
              disabled={addSourceBusy}
              onChange={(e) => setNewSource({ link: e.target.value })}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !addSourceBusy) submitAddSource();
              }}
            />
          </label>
          {addSourceBusy && (
            <div className="muted" style={{ marginTop: 8 }}>
              正在后台抓取货源信息，请稍候…
            </div>
          )}
        </div>
      </Modal>

      <Modal
        open={!!pricing}
        title="调整定价"
        size="wide"
        onClose={() => setPricing(null)}
        footer={
          <>
            <button className="btn ghost" onClick={() => setPricing(null)}>
              取消
            </button>
            <button className="btn primary" onClick={savePricing}>
              保存
            </button>
          </>
        }
      >
        {pricing && (
          <div>
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 12 }}>
              <label className="fld">
                定价方式
                <select
                  value={pricing.pricing_basis}
                  onChange={(e) => applyReprice({ pricing_basis: e.target.value })}
                >
                  <optgroup label="真实成交价（推荐）">
                    <option value="deal_price">真实成交价 · 推荐</option>
                  </optgroup>
                  <optgroup label="跟卖报价分布">
                    {PRICING_STATS.map((o) => (
                      <option key={o.value} value={o.value}>{o.label}</option>
                    ))}
                  </optgroup>
                  <optgroup label="传统口径">
                    <option value="collection_price">按采集价（Ozon 主售价）</option>
                    <option value="follow_lowest">主价与跟卖价取低</option>
                  </optgroup>
                </select>
              </label>
              <label className="fld">
                配送分类
                <select
                  value={pricing.pricing_scope}
                  onChange={(e) => applyReprice({ pricing_scope: e.target.value })}
                >
                  {PRICING_SCOPES.map((o) => (
                    <option key={o.value} value={o.value}>{o.label}</option>
                  ))}
                </select>
              </label>
            </div>
            <div className="muted" style={{ fontSize: 12, lineHeight: 1.5, marginTop: 6 }}>
              基准售价取「{PRICE_BASIS_LABEL[pricing.pricing_basis] || '跟卖·P25'}」在
              「{PRICING_SCOPES.find((o) => o.value === pricing.pricing_scope)?.label || '跨境直邮'}」
              同类跟卖报价中的统计值；当前业务为中国跨境直邮，只与同发货时效的卖家比价。
              列表页拿不到报价分布时会自动去商品详情页弹层补采。
            </div>
            <div className="muted" style={{ fontSize: 12, lineHeight: 1.5, marginTop: 4 }}>
              「我的定价」按上方定价方式对应的基准售价计算；目标利润率只作利润率准入线，不再反推售价。
            </div>
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 12, marginTop: 12 }}>
              <label className="fld">
                目标利润率(%)
                <input
                  type="number"
                  step={0.1}
                  value={Math.round(pricing.margin * 1000) / 10}
                  onChange={(e) => applyReprice({ margin: Number(e.target.value) / 100 })}
                />
              </label>
              <label className="fld">
                货源成本(¥)
                <input
                  type="number"
                  step={0.1}
                  value={pricing.source_price}
                  onChange={(e) => applyReprice({ source_price: Number(e.target.value) })}
                />
              </label>
            </div>

            <div className="reprice-result" style={{ marginTop: 12, padding: 12 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                <b style={{ fontSize: 13 }}>按目标净利率反推建议售价</b>
                <button className="btn xs primary" onClick={handleSuggest}
                  disabled={pricing.suggest_busy || pricing.busy}>
                  {pricing.suggest_busy ? '测算中…' : '计算建议售价'}
                </button>
                <span className="muted" style={{ fontSize: 12 }}>
                  含进口 VAT 18.03%，仅供参考，不自动覆盖「我的定价」
                </span>
              </div>
              {pricing.suggest_result?.ok && (
                <>
                  <div className="kv"><span>建议售价</span><b className="strong">{moneyCny(pricing.suggest_result.suggested_price)}</b></div>
                  <div className="kv"><span>卢布参考</span><b>₽{Number(pricing.suggest_result.suggested_price_rub).toFixed(2)}</b></div>
                  <div className="kv"><span>服务费区间</span><b>{pricing.suggest_result.band} · {pricing.suggest_result.service_fee_mode}（{moneyCny(pricing.suggest_result.service_fee_cny)}）</b></div>
                  <div className="kv"><span>校验净利率</span><b>{pct(pricing.suggest_result.self_check.achieved_margin)}（目标 {pct(pricing.suggest_result.self_check.target_margin)}）</b></div>
                </>
              )}
              {pricing.suggest_result && !pricing.suggest_result.ok && (
                <div style={{ color: '#c0392b', fontSize: 13, marginTop: 6 }}>
                  {pricing.suggest_result.error}
                </div>
              )}
            </div>

            {pricing.busy && <div className="empty" style={{ marginTop: 12 }}>测算中…</div>}
            {pricing.error && !pricing.busy && (
              <div style={{ color: '#c0392b', fontSize: 13, marginTop: 12 }}>{pricing.error}</div>
            )}
            {pricing.result && !pricing.busy && pricing.result.offer_stats && (
              <OfferStatsPanel
                stats={pricing.result.offer_stats}
                rate={pricing.result.exchange_rate}
                stat={pricing.result.pricing_stat}
                scope={pricing.result.pricing_scope}
                basisSource={pricing.result.basis_source}
                reason={pricing.result.basis_reason}
                onPick={(key) => applyReprice({ pricing_basis: key })}
              />
            )}
            {pricing.result && !pricing.busy && (
              <div className="reprice-result" style={{ marginTop: 16 }}>
                {!pricing.result.valid && (
                  <div style={{ color: '#c0392b', fontSize: 13, marginBottom: 8 }}>
                    {pricing.result.reason}
                  </div>
                )}
                <div className="kv"><span>汇率</span><b>{pricing.result.exchange_rate ? `1₽ ≈ ¥${Number(pricing.result.exchange_rate).toFixed(4)}` : '—'}</b></div>
                <div className="kv"><span>基准售价</span><b>{moneyBoth(pricing.result.basis_price, pricing.result.exchange_rate)}</b></div>
                <div className="kv">
                  <span>基准口径</span>
                  <b style={{ fontSize: 12 }}>
                    {pricing.result.pricing_basis === 'deal_price'
                      ? `真实成交价（${formatDealPriceSource(pricing.result.deal_price_source)}）`
                      : pricing.result.basis_source === 'offer_distribution'
                        ? `跟卖 ${PRICE_BASIS_LABEL[pricing.result.pricing_basis] || 'P25'} · ${PRICING_SCOPE_LABEL[pricing.result.pricing_scope] || '跨境'}`
                        : pricing.result.basis_source === 'legacy_ceiling'
                          ? '旧口径：(采集价 + 跟卖最低价) / 2'
                          : '旧口径：' + (PRICE_BASIS_LABEL[pricing.result.pricing_basis] || '按采集价')}
                  </b>
                </div>
                <div className="kv"><span>佣金率</span><b>{pct(pricing.result.commission_rate)}</b></div>
                <div className="kv"><span>佣金金额</span><b>{moneyCny(pricing.result.commission_amt)}</b></div>
                <div className="kv"><span>广告费</span><b>{moneyCny(pricing.result.ad_amt)}</b></div>
                <div className="kv"><span>国际物流</span><b>{moneyCny(pricing.result.intl_logistics)}</b></div>
                <div className="kv"><span>其他费用</span><b>{moneyCny(pricing.result.other_fee)}</b></div>
                <div className="kv"><span>货源成本</span><b>{moneyCny(pricing.result.source_price)}</b></div>

                {/* T2-3: 双口径对比区 */}
                <div style={{ marginTop: 16, paddingTop: 12, borderTop: '1px solid var(--border)' }}>
                  <div style={{ fontWeight: 600, marginBottom: 8, color: 'var(--text)' }}>
                    双口径利润对比
                  </div>
                  <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 16 }}>
                    {/* 主口径：真实成交价或当前选中基准 */}
                    <div style={{ padding: 12, background: 'var(--bg-elevated)', borderRadius: 8 }}>
                      <div style={{ fontWeight: 600, marginBottom: 8, color: '#16a34a' }}>
                        {mainBasisTitle(pricing.result)}
                      </div>
                      {pricing.result.pricing_basis === 'deal_price' ? (
                        <div className="kv"><span>真实成交价</span><b>{pricing.result.deal_price_cny != null ? moneyCny(pricing.result.deal_price_cny) : '—'}</b></div>
                      ) : (
                        <div className="kv"><span>当前基准售价</span><b>{moneyBoth(pricing.result.basis_price, pricing.result.exchange_rate)}</b></div>
                      )}
                      <div className="kv"><span>盈亏平衡价</span><b>{pricing.result.breakeven_price != null ? moneyCny(pricing.result.breakeven_price) : '—'}</b></div>
                      <div className="kv"><span>{pricing.result.pricing_basis === 'deal_price' ? '预期利润(@成交价)' : '预期利润(@当前基准)'}</span><b className={(pricing.result.expected_profit_cny || 0) >= 0 ? 'pos' : 'neg'}>{pricing.result.expected_profit_cny != null ? moneyCny(pricing.result.expected_profit_cny) : '—'}</b></div>
                      <div className="kv"><span>预期利润率</span><b>{pct(pricing.result.profit_margin)}</b></div>
                    </div>
                    {/* 假设对照口径：挂牌基准 */}
                    <div style={{ padding: 12, background: 'var(--bg-elevated)', borderRadius: 8 }}>
                      <div style={{ fontWeight: 600, marginBottom: 8, color: '#2563eb' }}>
                        假设对照 · 挂牌基准口径
                      </div>
                      <div className="kv"><span>假设售价</span><b>{pricing.result.hypothetical_price_cny != null ? moneyCny(pricing.result.hypothetical_price_cny) : moneyBoth(pricing.result.basis_price, pricing.result.exchange_rate)}</b></div>
                      <div className="kv"><span>假设利润(@挂牌基准)</span><b className={(pricing.result.hypothetical_profit_cny || 0) >= 0 ? 'pos' : 'neg'}>{pricing.result.hypothetical_profit_cny != null ? moneyCny(pricing.result.hypothetical_profit_cny) : '—'}</b></div>
                      <div className="kv"><span>假设利润率</span><b>{pricing.result.hypothetical_margin != null ? pct(pricing.result.hypothetical_margin) : '—'}</b></div>
                    </div>
                  </div>
                </div>

                <div className="kv"><span>我的定价</span><b className="strong">{moneyCny(pricing.result.my_price)}</b></div>
                <div className="kv"><span>我的利润率</span><b>{pct(pricing.result.profit_margin)}</b></div>
                {typeof pricing.result.deal_premium_pct === 'number' && pricing.result.deal_premium_pct > 0.15 && (
                  <div style={{ color: '#c0392b', fontSize: 13, marginTop: 8 }}>
                    当前定价高于真实成交价 15% 以上（溢价 {pct(pricing.result.deal_premium_pct)}），存在动销滞缓风险
                  </div>
                )}
                {pricing.result.profit_margin < pricing.margin && (
                  <div style={{ color: '#c0392b', fontSize: 13, marginTop: 8 }}>
                    实际利润率 {pct(pricing.result.profit_margin)} 低于目标 {pct(pricing.margin)}，可切换核价基准或降低货源成本
                  </div>
                )}
              </div>
            )}
          </div>
        )}
      </Modal>

      <Modal
        open={!!confirm}
        title={confirm?.title}
        onClose={() => setConfirm(null)}
        footer={
          <>
            <button className="btn ghost" onClick={() => setConfirm(null)}>
              取消
            </button>
            <button className="btn primary" onClick={() => confirm?.onOk()}>
              确认
            </button>
          </>
        }
      >
        <p>{confirm?.content}</p>
      </Modal>

      <Modal
        open={!!detail}
        title="商品详情"
        size="wide"
        onClose={() => setDetail(null)}
        // footer={
        //   <button className="btn ghost" onClick={() => setDetail(null)}>
        //     关闭
        //   </button>
        // }
      >
        {detail && (() => {
          const detailImg = isValidProductImage(detail.image) ? detail.image : '';
          // 深度采集结果：落库时是 JSON 字符串，展示前统一还原
          const pdpVariants = safeJsonArr(detail.ozon_variants);
          const pdpDims = safeJsonArr(detail.variant_dimensions);
          const pdpCrumbs = safeJsonArr(detail.breadcrumbs);
          const pdpTags = safeJsonArr(detail.hashtags);
          const pdpVideoCovers = safeJsonArr(detail.video_covers);
          const pdpVideos = safeJsonArr(detail.video_urls).map((u, i) => ({
            url: u,
            cover: pdpVideoCovers[i] || '',
          }));
          // 富文本描述：原生富块 / 纯图兜底统一解析，供「内容」区块展示。
          const pdpRichText = deriveRichContent(detail);
          const pdpRichImages = collectedRichImages(detail.rich_description || detail.description_images);
          // 三个关键字段全空 => 这个商品基本没跑过深度采集，给一句明确提示，
          // 避免用户把「没采集」误读成「这个商品没有卖家 / 没有库存」。
          const neverDeepCollected =
            isMissingValue(detail.black_price) &&
            !detail.seller_name &&
            isMissingValue(detail.available_stock);
          return (
          <div className="detail-v2">
            {/* 顶部：大图 + 标题信息 */}
            <div className="detail-header">
              <div className="detail-main-img-wrap">
                {detailImg ? (
                  <div className="detail-main-img-link" onClick={() => setPreviewImage(detailImg)}>
                    <img src={detailImg} alt="" className="detail-main-img" />
                  </div>
                ) : (
                  <div className="detail-main-img placeholder">无图片</div>
                )}
              </div>
              <div className="detail-title-area">
                <div className="detail-title">{detail.title}</div>
                <div className="detail-meta-row">
                  <StatusBadge status={detail.listing_status} />
                  {detail.rating ? <span className="detail-rating">★ {Number(detail.rating).toFixed(1)}</span> : null}
                  {detail.review_count != null && detail.review_count > 0 && (
                    <span className="detail-review-count">{detail.review_count} 条评价</span>
                  )}
                </div>
                <div className="detail-meta-grid">
                  <div className="detail-meta-item">
                    <span className="detail-meta-label">SKU</span>
                    <span className="detail-meta-value">{detail.sku || '—'}</span>
                  </div>
                  <div className="detail-meta-item">
                    <span className="detail-meta-label">任务</span>
                    <span className="detail-meta-value">{detail.task_name}</span>
                  </div>
                  <div className="detail-meta-item">
                    <span className="detail-meta-label">ID</span>
                    <span className="detail-meta-value">{detail.id}</span>
                  </div>
                </div>
              </div>
            </div>

            {/* 价格信息区块 */}
            <div className="detail-section">
              <div className="detail-section-title">
                <span className="section-bar price-bar" />
                价格信息
              </div>
              <div className="detail-kv-grid">
                <div className="detail-kv-item">
                  <span className="kv-label">采集价</span>
                  <span className="kv-value">{moneyBoth(detail.collection_price, exchangeRate)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">货源价</span>
                  <span className="kv-value">{moneyCny(detail.source_price)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">货源运费</span>
                  <span className="kv-value">{sourceFreight(detail.source_freight_price)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">跟卖最低</span>
                  <span className="kv-value">{moneyBoth(detail.follow_lowest_price, exchangeRate)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">跟卖人数</span>
                  <span className="kv-value">{detail.follow_seller_count ?? 0} 人</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">我的定价</span>
                  <span className="kv-value kv-highlight">{moneyCny(detail.my_price)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">预期利润</span>
                  <span className="kv-value kv-profit">{pct(detail.profit_margin)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">广告费占比</span>
                  <span className="kv-value">{pct(detail.ad_fee_rate)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">原价</span>
                  <span className="kv-value">{detail.old_price ? moneyBoth(detail.old_price, exchangeRate) : '—'}</span>
                </div>
                {/* 黑标/绿标/钱包价只在详情页可见，需先「深度采集」才有值 */}
                <div className="detail-kv-item">
                  <span className="kv-label">黑标价（到手价）</span>
                  <span className="kv-value kv-highlight">{priceCell(detail.black_price, detail.price_currency, exchangeRate)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">
                    绿标价（Ozon 卡价）
                    {detail.green_price_inferred === 1 ? (
                      <span className="kv-note" title="页面未直接给出绿标价，由黑标价补齐/修正">推断</span>
                    ) : null}
                  </span>
                  <span className="kv-value">{priceCell(detail.green_price, detail.price_currency, exchangeRate)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">钱包价</span>
                  <span className="kv-value">{priceCell(detail.wallet_price, detail.price_currency, exchangeRate)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">折扣力度</span>
                  <span className="kv-value">{pctSmart(detail.pdp_discount)}</span>
                </div>
              </div>
            </div>

            {/* 卖家与库存区块：字段全部来自深度采集 */}
            <div className="detail-section">
              <div className="detail-section-title">
                <span className="section-bar seller-bar" />
                卖家与库存
              </div>
              <div className="detail-kv-grid">
                <div className="detail-kv-item">
                  <span className="kv-label" title="Ozon 属性 ID 85，跨类目固定；上架时作为可提交的真属性写入">品牌</span>
                  <span className="kv-value">
                    {detail.brand ? (
                      detail.brand_link ? (
                        <a href={detail.brand_link} target="_blank" rel="noreferrer" className="detail-link"
                          onClick={(e) => { e.preventDefault(); openExternal(detail.brand_link); }}>
                          {detail.brand} ↗
                        </a>
                      ) : (
                        detail.brand
                      )
                    ) : (
                      '—'
                    )}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">卖家</span>
                  <span className="kv-value">
                    {detail.seller_name ? (
                      detail.seller_link ? (
                        <a href={detail.seller_link} target="_blank" rel="noreferrer" className="detail-link"
                          onClick={(e) => { e.preventDefault(); openExternal(detail.seller_link); }}>
                          {detail.seller_name} ↗
                        </a>
                      ) : (
                        detail.seller_name
                      )
                    ) : (
                      '—'
                    )}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">卖家 ID</span>
                  <span className="kv-value">{isMissingValue(detail.seller_id) ? '—' : detail.seller_id}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label" title="-1 = 未采集，0 = 真实缺货">可售库存</span>
                  <span className="kv-value">
                    {isMissingValue(detail.available_stock) ? '—' : detail.available_stock.toLocaleString('zh-CN')}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">在售状态</span>
                  <span className="kv-value">
                    {detail.is_available === 1 ? (
                      <span className="badge listed">在售</span>
                    ) : detail.is_available === 0 ? (
                      <span className="badge pending">不可售</span>
                    ) : (
                      '—'
                    )}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">发货模式</span>
                  <span className="kv-value">
                    {detail.shipping_mode ? (
                      <span className={`badge ${detail.shipping_mode === 'FBP' ? 'listed' : 'idle'}`}>
                        {detail.shipping_mode}
                      </span>
                    ) : (
                      '—'
                    )}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">跟卖数 / 最低价</span>
                  <span className="kv-value">
                    {isMissingValue(detail.follow_count) && isMissingValue(detail.follow_min_price)
                      ? '—'
                      : `${isMissingValue(detail.follow_count) ? '—' : detail.follow_count} 家 / ${
                          isMissingValue(detail.follow_min_price)
                            ? '—'
                            : moneyCur(detail.follow_min_price, detail.price_currency)
                        }`}
                  </span>
                </div>
              </div>
            </div>

            {/* 物流与规格区块 */}
            <div className="detail-section">
              <div className="detail-section-title">
                <span className="section-bar logistics-bar" />
                物流与规格
              </div>
              <div className="detail-kv-grid">
                <div className="detail-kv-item">
                  <span className="kv-label">重量</span>
                  <span className="kv-value">{detail.weight_kg ? `${Number(detail.weight_kg).toFixed(2)} kg` : '—'}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">尺寸(cm)</span>
                  <span className="kv-value">
                    {detail.length_cm && detail.width_cm && detail.height_cm
                      ? `${Number(detail.length_cm).toFixed(0)}×${Number(detail.width_cm).toFixed(0)}×${Number(detail.height_cm).toFixed(0)}`
                      : '—'}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">国际物流</span>
                  <span className="kv-value">{moneyCny(detail.intl_logistics)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">类目佣金</span>
                  <span className="kv-value">{pct(detail.category_commission_rate)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">列表轮播</span>
                  <span className="kv-value">{detail.has_list_carousel ? '是' : '否'}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">评价数</span>
                  <span className="kv-value">{detail.review_count || 0}</span>
                </div>
              </div>
            </div>

            {/* 提示：尚未深度采集 */}
            {neverDeepCollected && (
              <div className="detail-hint">
                该商品尚未深度采集，价格体系 / 卖家 / 库存 / 销售统计等详情字段为空。
                可在列表页选中后点「深度采集」补齐。
              </div>
            )}

            {/* 销售统计区块（PDP 口径，来自详情页） */}
            <div className="detail-section">
              <div className="detail-section-title">
                <span className="section-bar sales-bar" />
                销售统计（详情页）
              </div>
              <div className="detail-kv-grid">
                <div className="detail-kv-item">
                  <span className="kv-label">销量</span>
                  <span className="kv-value">
                    {isMissingValue(detail.pdp_sold_count) ? '—' : Number(detail.pdp_sold_count).toLocaleString('zh-CN')}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">销售额</span>
                  <span className="kv-value">{moneyCur(detail.pdp_sold_sum, detail.price_currency)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">GMV</span>
                  <span className="kv-value">{moneyCur(detail.pdp_gmv_sum, detail.price_currency)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">均价</span>
                  <span className="kv-value">{moneyCur(detail.pdp_avg_price, detail.price_currency)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">浏览量</span>
                  <span className="kv-value">
                    {isMissingValue(detail.pdp_views) ? '—' : Number(detail.pdp_views).toLocaleString('zh-CN')}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">会话数</span>
                  <span className="kv-value">
                    {isMissingValue(detail.pdp_session_count) ? '—' : Number(detail.pdp_session_count).toLocaleString('zh-CN')}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">加购转化</span>
                  <span className="kv-value">{pctSmart(detail.pdp_conv_to_cart)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">下单转化</span>
                  <span className="kv-value">{pctSmart(detail.pdp_conv_to_order)}</span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">首次上架</span>
                  <span className="kv-value">{detail.first_list_date || '—'}</span>
                </div>
              </div>
            </div>

            {/* 变体区块 */}
            {pdpVariants.length > 0 && (
              <div className="detail-section">
                <div className="detail-section-title">
                  <span className="section-bar variant-bar" />
                  变体（{pdpVariants.length}
                  {isMissingValue(detail.declared_variant_total) ? '' : ` / 声明 ${detail.declared_variant_total}`}）
                </div>
                {pdpDims.length > 0 && (
                  <div className="detail-dim-row">
                    {pdpDims.map((d, i) => (
                      <span className="detail-dim" key={i}>
                        <span className="dim-name">{d.name}</span>
                        <span className="dim-values">{safeJsonArr(d.values).join(' / ')}</span>
                      </span>
                    ))}
                  </div>
                )}
                <div className="variant-table-wrap">
                  <table className="variant-table">
                    <thead>
                      <tr>
                        <th>SKU</th>
                        <th>变体名</th>
                        {pdpDims.map((d, i) => (
                          <th key={i}>{d.name}</th>
                        ))}
                        <th>划线价</th>
                        <th>黑标价</th>
                        <th>实际售价</th>
                        <th>长×宽×高</th>
                        <th>重量(g)</th>
                        <th>可售性</th>
                      </tr>
                    </thead>
                    <tbody>
                      {pdpVariants.map((v, i) => {
                        const cur = detail.price_currency;
                        const hasDims = [v.lengthMm, v.widthMm, v.heightMm].every((x) => Number(x) > 0);
                        return (
                          <tr key={v.sku || i} className={v.active ? 'active' : ''}>
                            <td className="mono">{v.sku || '—'}</td>
                            <td title={v.name}>{v.name || '—'}</td>
                            {pdpDims.map((d, di) => (
                              <td key={di}>{(v.aspectValues || {})[d.name] || '—'}</td>
                            ))}
                            <td className="num">
                              {moneyCur(v.originalPrice ?? v.old_price, cur)}
                            </td>
                            <td className="num">
                              {moneyCur(v.blackPrice ?? v.price, cur)}
                            </td>
                            <td className="num">
                              {moneyCur(v.cardPrice ?? v.greenPrice, cur)}
                            </td>
                            <td className="num">
                              {hasDims ? `${v.lengthMm}×${v.widthMm}×${v.heightMm} mm` : '—'}
                            </td>
                            <td className="num">
                              {Number(v.weightG) > 0 ? v.weightG : '—'}
                            </td>
                            <td>{v.availability || (v.active ? '当前选中' : '—')}</td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              </div>
            )}

            {/* 内容区块：富文本 / 面包屑 / 主题标签 / 视频 */}
            {(pdpRichText || pdpRichImages.length > 0 || pdpCrumbs.length > 0 || pdpTags.length > 0 || pdpVideos.length > 0) && (
              <div className="detail-section">
                <div className="detail-section-title">
                  <span className="section-bar content-bar" />
                  内容
                </div>
                {(pdpRichText || pdpRichImages.length > 0) && (
                  <div className="detail-block">
                    <div className="detail-block-label">
                      富文本内容（JSON{pdpRichImages.length ? ` · ${pdpRichImages.length} 张图` : ''}）
                    </div>
                    {pdpRichImages.length > 0 && (
                      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                        {pdpRichImages.slice(0, 6).map((url) => (
                          <img
                            key={url}
                            src={url}
                            alt=""
                            loading="lazy"
                            title={url}
                            style={{ width: 72, height: 72, objectFit: 'cover', borderRadius: 6, cursor: 'zoom-in' }}
                            onClick={() => setPreviewImage(url)}
                          />
                        ))}
                      </div>
                    )}
                    {pdpRichText && (
                      <details style={{ marginTop: 8 }}>
                        <summary style={{ cursor: 'pointer' }}>查看 JSON 富内容</summary>
                        <pre style={{ maxHeight: 200, overflow: 'auto', whiteSpace: 'pre-wrap', wordBreak: 'break-all' }}>
                          {pdpRichText}
                        </pre>
                      </details>
                    )}
                  </div>
                )}
                {pdpCrumbs.length > 0 && (
                  <div className="detail-block">
                    <div className="detail-block-label">类目路径</div>
                    <div className="detail-crumbs">
                      {pdpCrumbs.map((c, i) => (
                        <span key={i} className="crumb">
                          {i > 0 && <span className="crumb-sep">›</span>}
                          {c.title || '—'}
                        </span>
                      ))}
                    </div>
                  </div>
                )}
                {pdpTags.length > 0 && (
                  <div className="detail-block">
                    <div className="detail-block-label">主题标签</div>
                    <div className="detail-tag-row">
                      {pdpTags.map((t, i) => (
                        <span className="detail-tag" key={i}>
                          {t}
                        </span>
                      ))}
                    </div>
                  </div>
                )}
                {pdpVideos.length > 0 && (
                  <div className="detail-block">
                    <div className="detail-block-label">视频（{pdpVideos.length}）</div>
                    <div className="detail-video-row">
                      {pdpVideos.map((v, i) => (
                        <a
                          key={i}
                          className="detail-video"
                          href={v.url}
                          target="_blank"
                          rel="noreferrer"
                          onClick={(e) => { e.preventDefault(); openExternal(v.url); }}
                          title={v.url}
                        >
                          {isValidProductImage(v.cover) ? (
                            <img src={v.cover} alt={`视频 ${i + 1}`} loading="lazy" />
                          ) : (
                            <span className="video-placeholder">▶</span>
                          )}
                        </a>
                      ))}
                    </div>
                  </div>
                )}
              </div>
            )}

            {/* 链接区块 */}
            <div className="detail-section">
              <div className="detail-section-title">
                <span className="section-bar link-bar" />
                链接与时间
              </div>
              <div className="detail-kv-grid">
                <div className="detail-kv-item">
                  <span className="kv-label">Ozon 链接</span>
                  <span className="kv-value">
                    {detail.ozon_url ? (
                      <a href={detail.ozon_url} target="_blank" rel="noreferrer" className="detail-link"
                        onClick={(e) => { e.preventDefault(); openExternal(detail.ozon_url); }}>
                        打开商品页 ↗
                      </a>
                    ) : (
                      '—'
                    )}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">SEO 链接</span>
                  <span className="kv-value">
                    {detail.seo_url ? (
                      <a href={detail.seo_url} target="_blank" rel="noreferrer" className="detail-link"
                        onClick={(e) => { e.preventDefault(); openExternal(detail.seo_url); }}>
                        打开 ↗
                      </a>
                    ) : (
                      '—'
                    )}
                  </span>
                </div>
                <div className="detail-kv-item">
                  <span className="kv-label">采集时间</span>
                  <span className="kv-value">{detail.collected_at}</span>
                </div>
              </div>
            </div>

            {/* 底部缩略图 */}
            {safeImages(detail).filter(src => isValidProductImage(src)).length > 0 && (
              <div className="detail-gallery">
                <div className="gallery-label">商品图片</div>
                <div className="gallery-scroll">
                  {safeImages(detail)
                    .filter(src => isValidProductImage(src))
                    .map((src, i) => (
                      <div
                        key={i}
                        className="g-item"
                        onClick={() => setPreviewImage(src)}
                        title={`图 ${i + 1}`}
                      >
                        <img src={src} alt={`图 ${i + 1}`} loading="lazy" onError={(e) => e.target.style.display = 'none'} />
                      </div>
                    ))}
                </div>
              </div>
            )}
          </div>
          );
        })()}
      </Modal>

      {/* 图片放大预览弹窗 */}
      {previewImage && (
        <div
          className="image-preview-overlay"
          onClick={() => setPreviewImage(null)}
        >
          <div className="image-preview-content" onClick={(e) => e.stopPropagation()}>
            <button
              className="image-preview-close"
              onClick={() => setPreviewImage(null)}
            >
              ×
            </button>
            <img src={proxyImg(previewImage)} alt="商品大图" className="image-preview-img" />
          </div>
        </div>
      )}
    </div>
  );
}
