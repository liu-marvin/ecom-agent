import { useState, useEffect, useCallback, useRef } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { createPortal } from 'react-dom';
import { api, proxyImg, openExternal } from '../api.js';
import { useToast, SafeImage, moneyCny, pct } from '../ui.jsx';
import EnrichmentPanel from '../components/EnrichmentPanel.jsx';
import Icon from '../components/Icon.jsx';
import CategoryTreeSelector from '../components/CategoryTreeSelector.jsx';
// 富描述解析（原生富块 / 纯图兜底）统一放在无 JSX 的纯函数模块，便于复用与单测。
import { auditRichContentText, collectedRichImages, deriveRichContent } from '../utils/richContent.js';
import { buildAdoptedValues, mergeAdoptedAttributes } from '../utils/libMapAdopt.js';
import './ProductEditor.css';

/** 价格标签/展示随币种联动（中国主体店铺为 CNY=¥，不再写死 ₽）。 */
const currencySymbol = (code) =>
  ({ RUB: '₽', CNY: '¥', USD: '$', KZT: '₸', EUR: '€' })[String(code || 'RUB').toUpperCase()] ||
  String(code || '₽');

/**
 * 安全解析后端 JSON 字符串或数组字段。
 * 后端 images / reference_image_urls 可能存字符串化的 JSON。
 */
function safeJsonArray(v) {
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

/**
 * 安全解析后端 JSON 字符串或对象字段。
 * 后端 characteristics 可能存字符串化的 JSON 对象。
 */
function safeJsonObject(v) {
  if (v && typeof v === 'object' && !Array.isArray(v)) return v;
  if (typeof v === 'string' && v.trim()) {
    try {
      const o = JSON.parse(v);
      return o && typeof o === 'object' && !Array.isArray(o) ? o : {};
    } catch {
      return {};
    }
  }
  return {};
}

function safeDimensions(v) {
  if (v && typeof v === 'object' && !Array.isArray(v)) return v;
  if (typeof v === 'string' && v.trim()) {
    try {
      const o = JSON.parse(v);
      return o && typeof o === 'object' && !Array.isArray(o) ? o : {};
    } catch {
      return {};
    }
  }
  return {};
}

function safeNumber(v) {
  if (v === '' || v === null || v === undefined) return '';
  const n = Number(v);
  return Number.isFinite(n) ? n : '';
}

/**
 * 单 SKU 实时利润/毛利率：与后端 profit_at_price 同口径（退货准备金/汇损按售价比例流失，
 * 包材费计入固定成本）。缺费率/无售价时返回 null 表示「无法测算」，不写死假数据。
 */
function computeVariantProfit(variant, product) {
  const price = Number(variant.price);
  if (!Number.isFinite(price) || price <= 0) return null;
  const num = (x) => (Number.isFinite(Number(x)) ? Number(x) : 0);
  const costFixed =
    num(variant.purchase_price) +
    num(product.intl_logistics) +
    num(product.tail_logistics) +
    num(product.packaging_fee);
  const rate =
    num(product.category_commission_rate) +
    num(product.ad_fee_rate) +
    num(product.withdrawal_fee_rate) +
    num(product.return_reserve_rate) +
    num(product.fx_buffer_rate);
  const profit = price - costFixed - price * rate;
  const margin = price > 0 ? profit / price : 0;
  return { profit, margin };
}

/**
 * 安全转文本：description 等文本字段在「前端自动保存 → 后端整包落库 → 读回」
 * 往返中可能被写成 JSON 对象（listing_drafts.description 列存的是原样 JSON，
 * 读回时被解析回对象），任何 .trim() / <textarea value> 收到对象都会崩。
 * 对象统一序列化为可读 JSON 字符串（用户能在输入框里看到并修正），其余转 String。
 */
function asText(v) {
  if (typeof v === 'string') return v;
  if (v === null || v === undefined) return '';
  if (typeof v === 'object') {
    try {
      return JSON.stringify(v, null, 2);
    } catch {
      return '';
    }
  }
  return String(v);
}

/**
 * 计算 Ozon /v3/product/import 必填项完成度。
 * 用于右侧 rail 的进度条与缺失提示。
 */
function computeRequiredProgress(draft) {
  if (!draft) return { done: 0, total: 0, pct: 0, missing: [] };
  const dims = safeDimensions(draft.dimensions);
  const checks = [
    { key: 'name', label: '商品名称', ok: Boolean((draft.name || '').trim()) },
    { key: 'offer_id', label: '商家 SKU', ok: Boolean((draft.offer_id || '').trim()) },
    { key: 'description_category_id', label: '类目 ID', ok: Number(draft.description_category_id) > 0 },
    { key: 'type_id', label: '类型 ID', ok: Number(draft.type_id) > 0 },
    { key: 'price', label: '售价', ok: safeNumber(draft.price) !== '' && Number(draft.price) > 0 },
    { key: 'vat', label: 'VAT', ok: safeNumber(draft.vat) !== '' },
    { key: 'images', label: '商品图片', ok: safeJsonArray(draft.images).length > 0 },
    {
      key: 'attributes',
      label: 'Ozon 属性',
      // 至少要有一条绑定了真实 Ozon 属性 ID 的属性。
      // AI 降级模式（无 schema）生成的属性 id 为负数占位，不能算作「已完成」，
      // 否则用户会看到满格进度、却在提交时被 Ozon 拒绝。
      ok: safeJsonArray(draft.attributes).some((a) => Number(a?.id) > 0),
    },
    { key: 'length_mm', label: '长度', ok: safeNumber(dims.length_mm) !== '' },
    { key: 'width_mm', label: '宽度', ok: safeNumber(dims.width_mm) !== '' },
    { key: 'height_mm', label: '高度', ok: safeNumber(dims.height_mm) !== '' },
    { key: 'weight_g', label: '重量', ok: safeNumber(dims.weight_g) !== '' },
  ];
  const done = checks.filter((c) => c.ok).length;
  return {
    done,
    total: checks.length,
    pct: Math.round((done / checks.length) * 100),
    missing: checks.filter((c) => !c.ok).map((c) => c.label),
  };
}

/**
 * 渲染属性值，支持对象 / 数组 / 字符串。
 */
function formatAttributeValue(v) {
  if (v == null) return '—';
  if (typeof v === 'string' || typeof v === 'number') return String(v);
  if (Array.isArray(v)) return v.map(formatAttributeValue).join('，');
  if (typeof v === 'object') {
    const entries = Object.entries(v)
      .filter(([, val]) => val != null && val !== '')
      .map(([k, val]) => `${k}: ${formatAttributeValue(val)}`);
    return entries.length ? entries.join('；') : '—';
  }
  return String(v);
}

/**
 * 将 cm/kg 值转换为 mm/g，并处理空值/非数字。
 */
function cmToMm(v) {
  const n = safeNumber(v);
  return n === '' ? '' : Math.round(n * 10);
}
function kgToG(v) {
  const n = safeNumber(v);
  return n === '' ? '' : Math.round(n * 1000);
}

/**
 * 生成符合 EAN-13 校验规则的条形码。
 * 前 3 位固定使用 200（内部编码前缀），后接 9 位随机数字，最后一位为校验位。
 * Ozon /v3/product/import 接受纯数字条码；生成的条码可直接填入草稿并保存到数据库。
 */
function generateEan13(prefix = '200') {
  const pad = 12 - prefix.length;
  if (pad < 0) throw new Error('EAN-13 前缀长度不能超过 12 位');
  const body = Math.random()
    .toString()
    .slice(2, 2 + pad)
    .padEnd(pad, '0');
  const digits12 = prefix + body;
  let sum = 0;
  for (let i = 0; i < 12; i++) {
    sum += parseInt(digits12[i], 10) * (i % 2 === 0 ? 1 : 3);
  }
  const check = (10 - (sum % 10)) % 10;
  return digits12 + check;
}

/**
 * 从采集商品预填草稿字段。
 * 采集箱里已有的信息（标题、类目、尺寸、重量、图片等）直接映射到表单，
 * 无需等待用户点击「生成上架草稿」。
 *
 * 尺寸/重量统一使用 mm/g，与 Ozon /v3/product/import 兼容（API 同时接受 mm/g 与 cm/kg）。
 *
 * @param {object} product - 采集箱商品对象
 * @param {object|null} enrichmentJob - 素材增强任务（Ozon 详情/评论探针结果），可选
 * @param {object|null} selectedSource - 当前选中的货源（product_sources 表中 selected=1），可选
 */
function buildInitialDraft(product, enrichmentJob = null, selectedSource = null) {
  if (!product) return null;
  const dims = safeDimensions(product.dimensions);
  const pkgDims = safeDimensions(product.package_dimensions);
  // 从 Ozon 采集特性（Характеристики）映射后的字段，用于回填「属性参数」。
  const chars = safeJsonObject(product.characteristics);

  // 采集图片优先使用 Ozon 详情探针抓取的 enrichment 图片；若 enrichment 未运行/无图，回退到商品自身图片。
  // 这样「草稿图片库」打开即自动加载全部「采集图片」，无需用户逐张手动加入。
  const enrichmentImages = safeJsonArray(enrichmentJob?.images_json);
  const collectedImages = enrichmentImages.length ? enrichmentImages : safeJsonArray(product.images);

  // 货源地址优先使用当前选中的货源链接（product_sources.selected=1），回退到商品原有 source_url/source_address。
  const sourceAddress = selectedSource?.link || product.source_url || product.source_address || '';

  // 优先读取明确存储的 mm/g 字段；否则将 collected_products 的 cm/kg 转换为 mm/g。
  const length_mm = pkgDims.length_mm
    ?? dims.length_mm
    ?? cmToMm(product.length_cm)
    ?? '';
  const width_mm = pkgDims.width_mm
    ?? dims.width_mm
    ?? cmToMm(product.width_cm)
    ?? '';
  const height_mm = pkgDims.height_mm
    ?? dims.height_mm
    ?? cmToMm(product.height_cm)
    ?? '';
  const weight_g = pkgDims.weight_g
    ?? dims.weight_g
    ?? kgToG(product.weight_kg)
    ?? '';

  // 统一后的物流尺寸（Ozon API 真实体积/重量）
  const unifiedDimensions = {
    length_mm,
    width_mm,
    height_mm,
    weight_g,
  };

  // 变体：采集侧给的是 sku/名称/图/货号（+ 颜色/尺寸）。价格、采购价这些商业字段
  // Ozon 竞品页不下发，先把商品级售价/划线价作为默认值填进去，避免整列空白，
  // 再用表格里的「同步首个」按钮统一调价。
  // 变体来源优先级：variants（旧路径，snake_case）> ozon_variants（深度采集写入，camelCase）> skus（兜底）。
  // 深度采集把每个 SKU 的真实三价/尺寸/重量写入 ozon_variants，必须优先读取，否则编辑器看不到。
  const rawVariants = safeJsonArray(product.variants).length
    ? safeJsonArray(product.variants)
    : safeJsonArray(product.ozon_variants).length
      ? safeJsonArray(product.ozon_variants)
      : safeJsonArray(product.skus);
  const defaultVariantPrice = product.price_rub ?? product.my_price ?? product.price ?? '';
  const defaultVariantOldPrice = product.collection_price ?? product.old_price ?? '';
  // 采购价来自货源（1688）侧，商品级已采到时给 SKU 默认值，避免整列空白。
  const defaultVariantCost = product.source_price ?? '';
  // 变体尺寸默认加载采集到的商品级尺寸（长×宽×高 mm）：
  // Ozon 竞品页通常只给商品级尺寸、不下发每个 SKU 的独立尺寸，故用其作为各变体默认值，
  // 用户可在表格里逐行改写。collected_products 的尺寸列是 length_cm/width_cm/height_cm（厘米），×10 转 mm。
  const dimMm = (cmKey, mmKey) => {
    const mm = safeNumber(product[mmKey]);
    if (mm !== '' && Number(mm) > 0) return mm;
    const cm = safeNumber(product[cmKey]);
    return cm !== '' ? Number(cm) * 10 : '';
  };
  const productDims = {
    length_mm: dimMm('length_cm', 'length_mm'),
    width_mm: dimMm('width_cm', 'width_mm'),
    height_mm: dimMm('height_cm', 'height_mm'),
  };
  const variants = rawVariants.map((v) => {
    const vDims = safeDimensions(v.dimensions);
    return {
      ...v,
      sku_name: v.sku_name || v.name || '',
      offer_id: v.offer_id || v.articul || '',
      purchase_price: v.purchase_price ?? defaultVariantCost,
      // 售价/划线价：变体自有值（深度采集已补全各 SKU 各自黑标/卡价/划线价）优先，
      // 缺省再回落到商品级值，避免整列被迫填成同一个数。
      price: v.price ?? v.blackPrice ?? defaultVariantPrice,
      old_price: v.old_price ?? v.originalPrice ?? defaultVariantOldPrice,
      // 重量：各 SKU 各自采集值，未采到留空（前端呈现为空白，供人工补填）。
      weight_g: v.weight_g ?? v.weightG ?? '',
      // 尺寸：变体自有值 > 探针平铺值 > 采集的商品级值
      length_mm: v.length_mm ?? v.lengthMm ?? vDims.length_mm ?? productDims.length_mm ?? '',
      width_mm: v.width_mm ?? v.widthMm ?? vDims.width_mm ?? productDims.width_mm ?? '',
      height_mm: v.height_mm ?? v.heightMm ?? vDims.height_mm ?? productDims.height_mm ?? '',
    };
  });

  return {
    name: product.title || '',
    description: product.description || '',
    brand: product.brand || '',
    category_name: product.category_name || '',
    images: collectedImages,
    primary_image: product.primary_image || collectedImages[0] || '',
    sku: product.sku || '',

    // Ozon /v3/product/import 必填/常用字段
    offer_id: product.offer_id || (product.sku ? String(product.sku) : ''),
    vat: product.vat ?? '0',
    // 划线价使用 Ozon 采集价（collection_price），与「我的定价」区分。
    old_price: product.collection_price ?? product.old_price ?? '',
    barcode: product.barcode || '',
    attributes: safeJsonArray(product.attributes),
    complex_attributes: safeJsonArray(product.complex_attributes),

    // 包装重量 / 尺寸（统一为 mm/g，同时向后端 dimensions 字段同步）
    package_weight_g: weight_g,
    package_dimensions: { ...unifiedDimensions },
    dimensions: { ...unifiedDimensions },

    // 产品属性
    // 型号名称：采集侧没有 model_name 列，回落到 Ozon 货号（product.sku，
    // 1432504525 这类数字）—— 与后端 derive_model_name 同一口径，否则字段恒为空，
    // 运营只看到 placeholder 会误以为已经填过。
    model_name:
      product.model_name ||
      (product.sku !== null && product.sku !== undefined && product.sku !== ''
        ? String(product.sku)
        : ''),
    // 主题标签：collected_products 没有 subject_tags 列，直接读恒为空；
    // 回落使用采集到的 Ozon 主题标签（collected_products.hashtags，探针取自
    // webHashtags 标签 chips，值为俄文小写词，与主题标签格式一致）。
    // 后续仍可由「AI 一键填充」(theme_tags) 覆盖或手工增删。
    subject_tags: safeJsonArray(product.subject_tags).length
      ? safeJsonArray(product.subject_tags)
      : safeJsonArray(product.hashtags),
    // 「JSON 富内容」：collected_products 没有 rich_content 列，只读 product.rich_content
    // 恒为空（sku 5668052528 事故）。后端 get_one 会注入派生值；旧后端未部署时，
    // 前端直接从 rich_description 兜底派生，两种口径都覆盖。
    // 裸数字 / 布尔值等非法类型在 deriveRichContent 内归并为空串，避免提交非法载荷。
    rich_content: deriveRichContent(product),

    // 属性参数：优先使用 product 顶层字段，缺失时回退到 Ozon 采集特性（characteristics）映射值。
    seller_code: product.seller_code || chars.seller_code || '',
    target_audience: product.target_audience || chars.target_audience || '',
    shelf_life_days: product.shelf_life_days ?? chars.shelf_life_days ?? '',
    configuration: product.configuration || chars.configuration || '',
    warranty_period: product.warranty_period || chars.warranty_period || '',
    ozon_video: product.ozon_video || chars.ozon_video || '',
    pdf_file_name: product.pdf_file_name || chars.pdf_file_name || '',
    tnved_code: product.tnved_code || chars.tnved_code || '',
    product_weight_g: product.product_weight_g ?? chars.product_weight_g ?? '',
    items_per_package: product.items_per_package ?? chars.items_per_package ?? '',
    original_factory_quantity: product.original_factory_quantity ?? chars.original_factory_quantity ?? '',
    uei_quantity: product.uei_quantity ?? chars.uei_quantity ?? '',
    group_name: product.group_name || chars.group_name || '',
    material: product.material || chars.material || '',
    uv_feature: product.uv_feature || chars.uv_feature || '',
    child_max_age: product.child_max_age ?? chars.child_max_age ?? '',
    child_min_age: product.child_min_age ?? chars.child_min_age ?? '',
    country_of_origin: product.country_of_origin || chars.country_of_origin || '',
    pdf_file: product.pdf_file || chars.pdf_file || '',
    dangerous_goods_class: product.dangerous_goods_class || chars.dangerous_goods_class || '',

    // 变体
    variants,

    // 其它
    source_address: sourceAddress,
    source_notes: product.source_notes || '',

    // 价格/类目（后端 draft 正式字段）
    // my_price 为人民币目标价，前端售价需展示卢布价（price_rub）。
    price: product.price_rub ?? product.my_price ?? product.price ?? '',
    currency_code: product.currency_code || 'RUB',
    description_category_id: product.description_category_id ?? 0,
    type_id: product.type_id ?? 0,
  };
}

/**
 * 商品编辑 / 上架准备页。
 *
 * 流程：
 * 1. 加载采集商品详情；
 * 2. 用采集箱数据预填左侧表单（主要信息 / 产品属性 / 属性参数 / 变体 / 其它）；
 * 3. 选择店铺后点击「生成上架草稿」，后端生成/复用 listing_draft；
 * 4. 右侧 AI 工具栏可优化标题/描述、生成/翻译/替换图片；
 * 5. 「素材数据」区域展示由 Ozon 详情探针与评论探针回写的描述、属性、图片、评论统计；
 * 6. 底部「保存草稿」与「提交到 Ozon」。
 */

/**
 * 左侧 AI 图片工具面板：固定于左侧目录下方，参考“表单分区”样式。
 * 用户自选 3 张参考图，使用系统内置提示词执行生成/替换背景/翻译文字。
 *
 * 提取为独立组件，避免在 ProductEditor render 内重新定义导致滚动时子树重新挂载、图片闪烁。
 */
function AiToolsPanel({
  allAvailableImages,
  selectedRefImages,
  onToggleRefImage,
  generatedImages,
  aiBusy,
  onEditImage,
  onPreview,
  onAddGenerated,
}) {
  return (
    <div className="pe-ai-panel">
      <div className="pe-ai-panel-head">
        <span className="pe-ai-panel-ico"><Icon name="palette" size={18} /></span>
        <div>
          <h4>AI 图片工具</h4>
          <p>选择 3 张参考图，系统自动生成优化图片</p>
        </div>
      </div>
      <div className="pe-ai-panel-body">
        {allAvailableImages.length === 0 ? (
          <p className="pe-muted">暂无可用参考图</p>
        ) : (
          <>
            <p className="pe-hint">
              已选 {selectedRefImages.length}/3 张参考图
              {selectedRefImages.length === 3 && <span className="pe-ai-ready"><Icon name="check" size={12} /></span>}
            </p>
            <div className="pe-image-selector">
              {allAvailableImages.map((url, idx) => {
                const selected = selectedRefImages.includes(url);
                const order = selected ? selectedRefImages.indexOf(url) + 1 : 0;
                return (
                  <div
                    key={url + idx}
                    className={`pe-image-select-item ${selected ? 'selected' : ''}`}
                    onClick={() => onToggleRefImage(url)}
                    title={selected ? '点击取消选择' : '点击选择'}
                  >
                    <SafeImage src={url} alt="" />
                    {selected && <span className="pe-selected-order">{order}</span>}
                  </div>
                );
              })}
            </div>
          </>
        )}
        <div className="pe-ai-actions compact">
          <button type="button"
            className="btn primary"
            onClick={() => onEditImage('generate')}
            disabled={aiBusy || selectedRefImages.length !== 3}
          >
            {aiBusy ? '生成中…' : 'AI 生成图片'}
          </button>
          <button type="button"
            className="btn"
            onClick={() => onEditImage('replace')}
            disabled={aiBusy || selectedRefImages.length !== 3}
          >
            替换主体背景
          </button>
          <button type="button"
            className="btn"
            onClick={() => onEditImage('translate')}
            disabled={aiBusy || selectedRefImages.length !== 3}
          >
            翻译图片文字
          </button>
        </div>
        {generatedImages.length > 0 && (
          <div className="ai-generated">
            <h5>生成结果 <span className="pe-count">{generatedImages.length}</span></h5>
            <div className="pe-image-grid">
              {generatedImages.map((url, idx) => (
                <div key={url + idx} className="pe-image-card">
                  <SafeImage src={url} alt="" onClick={() => onPreview(url)} />
                  <div className="pe-image-hover">
                    <button type="button" className="btn xs primary" onClick={() => onAddGenerated(url)}>
                      加入草稿
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

function Section({ title, id, icon, desc, reqCount, extra, collapsed, onToggle, children }) {
  return (
    <section className="pe-section" id={id}>
      <div className="pe-section-head" onClick={onToggle}>
        <div className="pe-section-ico" aria-hidden="true">
          {icon || <Icon name="layers" size={18} />}
        </div>
        <div className="pe-section-title-wrap">
          <h3>{title}</h3>
          {desc && <p>{desc}</p>}
        </div>
        {reqCount ? <span className="pe-section-req">{reqCount}</span> : null}
        {extra}
        <span className="pe-section-toggle">
          <Icon name={collapsed ? 'chevronRight' : 'chevronDown'} size={14} />
        </span>
      </div>
      {!collapsed && <div className="pe-section-body">{children}</div>}
    </section>
  );
}

// 属性库映射候选行：本地维护可编辑值，避免用 DOM query 回读输入框。
function LibMapRow({ attr, onAdopt, onIgnore }) {
  const src = attr._source || '';
  const badgeCls = src === 'rule' || src === 'exact' ? 'ok' : 'warn';
  const initial = safeJsonArray(attr.values).map((v) => v?.value ?? '').filter(Boolean).join('; ');
  const [text, setText] = useState(initial);
  return (
    <div className="pe-lib-map-row">
      <div className="pe-lib-map-left">
        <span className={`pe-attr-badge ${badgeCls}`}>
          {src === 'rule' ? '规则' : src === 'exact' ? '精确' : src === 'fuzzy' ? `模糊 ${Number(attr._confidence || 0).toFixed(2)}` : 'AI'}
        </span>
        <span className="pe-lib-map-name">{attr._name_ru || `#${attr.id}`}</span>
        <span className="pe-muted"> (id {attr.id}{attr._required ? ', 必填' : ''})</span>
      </div>
      <div className="pe-lib-map-right">
        <input
          type="text"
          value={text}
          onChange={(e) => setText(e.target.value)}
          aria-label={`属性值 ${attr.id}`}
        />
        <button
          type="button"
          className="btn xs primary"
          onClick={() => onAdopt({
            ...attr,
            values: buildAdoptedValues(text, safeJsonArray(attr.values)),
          })}
        >采用</button>
        <button type="button" className="btn xs" onClick={onIgnore}>忽略</button>
      </div>
    </div>
  );
}

function ReviewInsights({ loading, summary }) {
  if (loading) {
    return (
      <div className="pe-hero-insights">
        <div className="pe-spinner" style={{ width: 18, height: 18, margin: 0 }} />
        <span className="pe-muted">正在分析评论…</span>
      </div>
    );
  }
  const insights = summary;
  if (!insights || insights.total === 0) return null;
  return (
    <div className="pe-hero-insights">
      <div className="pe-insight-row">
        <div className="pe-insight-cell">
          <span className="pe-insight-label">好评</span>
          <span className="pe-insight-value good">{insights.good_count}</span>
        </div>
        <div className="pe-insight-cell">
          <span className="pe-insight-label">差评</span>
          <span className="pe-insight-value bad">{insights.bad_count}</span>
        </div>
        <div className="pe-insight-cell">
          <span className="pe-insight-label">差评率</span>
          <span className="pe-insight-value">{(insights.bad_rate * 100).toFixed(1)}%</span>
        </div>
        <div className="pe-insight-cell">
          <span className="pe-insight-label">评论总数</span>
          <span className="pe-insight-value">{insights.total}</span>
        </div>
      </div>
      {insights.pros?.length > 0 && (
        <div className="pe-insight-tags">
          <span className="pe-insight-tag-label">优点：</span>
          {insights.pros.map((p, idx) => (
            <span key={idx} className="pe-insight-tag good">{p}</span>
          ))}
        </div>
      )}
      {insights.cons?.length > 0 && (
        <div className="pe-insight-tags">
          <span className="pe-insight-tag-label">缺点：</span>
          {insights.cons.map((c, idx) => (
            <span key={idx} className="pe-insight-tag bad">{c}</span>
          ))}
        </div>
      )}
    </div>
  );
}

/** 采集到的 Ozon 富文本图片（原生富块 / 纯图型描述都走这里）。 */
function RichImageStrip({ images = [], onPreview }) {
  if (!images.length) return null;
  return (
    <div className="pe-desc-rich-imgs">
      {images.map((url) => (
        <SafeImage key={url} src={url} alt="" onClick={() => onPreview?.(url)} />
      ))}
    </div>
  );
}

function DescTabs({ active, onChange, collectedAttrs = [] }) {
  return (
    <div className="pe-tabs">
      {[
        { key: 'edit', label: '编辑描述' },
        { key: 'collected', label: '采集描述' },
        { key: 'attributes', label: '商品属性' },
        { key: 'collected_attrs', label: `采集特性${collectedAttrs.length ? ` (${collectedAttrs.length})` : ''}` },
      ].map((t) => (
        <button
          key={t.key}
          type="button"
          className={`pe-tab ${active === t.key ? 'is-active' : ''}`}
          onClick={() => onChange(t.key)}
        >
          {t.label}
        </button>
      ))}
    </div>
  );
}

function DescPanel({
  descTab,
  draft,
  updateDraft,
  aiBusy,
  handleOptimizeDescription,
  collectedDescription,
  collectedRichImages = [],
  enrichmentLoading,
  loadEnrichment,
  applyCollectedDescription,
  attributes,
  collectedAttrs = [],
  loadData,
  setPreviewImage,
}) {
  if (descTab === 'edit') {
    return (
      <div className="pe-desc-edit">
        <div className="pe-input-action pe-input-action--top">
          <textarea
            rows={6}
            value={asText(draft?.description)}
            onChange={(e) => updateDraft('description', e.target.value)}
            placeholder="Ozon 商品描述"
          />
          <button className="btn sm pe-ai-btn" type="button" onClick={handleOptimizeDescription} disabled={aiBusy}>
            AI 优化
          </button>
        </div>
      </div>
    );
  }

  if (descTab === 'collected') {
    // 纯图型描述：Ozon 正文只有图片，没有文字（如 Apple Watch 这类）。
    // 只要抓到图就渲染富文本预览，而不是显示「暂无采集描述」。
    const hasText = Boolean(collectedDescription);
    const hasImages = collectedRichImages.length > 0;
    if (!hasText && hasImages) {
      return (
        <div className="pe-desc-collected">
          <div className="pe-desc-actions">
            <span className="pe-hint" style={{ marginRight: 'auto' }}>
              该商品描述为图片型（Ozon 原文只有图片，无文字），共 {collectedRichImages.length} 张
            </span>
            <button
              className="btn sm"
              type="button"
              onClick={() =>
                updateDraft(
                  'description',
                  collectedRichImages.map((u) => `![](${u})`).join('\n')
                )
              }
            >
              写入描述（图片 Markdown）
            </button>
          </div>
          <RichImageStrip images={collectedRichImages} onPreview={setPreviewImage} />
        </div>
      );
    }
    return (
      <div className="pe-desc-collected">
        {enrichmentLoading ? (
          <div className="pe-desc-loading">
            <div className="pe-spinner" />
            <span>加载采集描述…</span>
          </div>
        ) : !collectedDescription ? (
          <div className="pe-desc-empty">
            <p>暂无采集描述</p>
            <button className="btn sm" type="button" onClick={loadEnrichment} disabled={enrichmentLoading}>
              {enrichmentLoading ? '刷新中…' : '刷新状态'}
            </button>
          </div>
        ) : (
          <>
            <div className="pe-desc-actions">
              <button className="btn sm" type="button" onClick={applyCollectedDescription}>
                使用此描述
              </button>
            </div>
            <div className="pe-desc-md">
              <ReactMarkdown
                remarkPlugins={[remarkGfm]}
                components={{
                  img: ({ node, ...props }) => (
                    <img
                      {...props}
                      style={{ cursor: 'zoom-in', maxWidth: '100%' }}
                      onClick={() => setPreviewImage(props.src)}
                      alt={props.alt || ''}
                    />
                  ),
                }}
              >
                {collectedDescription}
              </ReactMarkdown>
            </div>
            {/* 描述文本常常只是 Ozon SEO 标题，真正的 Описание 是富文本图片，
                不能因为「有文字」就把图片藏起来（sku 5668052528）。 */}
            {collectedRichImages.length > 0 && (
              <>
                <div className="pe-hint" style={{ marginTop: 8 }}>
                  富文本内容（{collectedRichImages.length} 张，采集自 Ozon Описание）
                </div>
                <RichImageStrip images={collectedRichImages} onPreview={setPreviewImage} />
              </>
            )}
          </>
        )}
      </div>
    );
  }

  if (descTab === 'attributes') {
    return (
      <div className="pe-desc-attrs">
        {attributes.length === 0 ? (
          <div className="pe-desc-empty">
            <p>暂无采集属性</p>
            <button className="btn sm" type="button" onClick={loadData}>
              重新加载商品
            </button>
          </div>
        ) : (
          <div className="pe-attr-grid">
            {attributes.map((attr, idx) => {
              const key =
                attr?.key || attr?.name || attr?._fallback_name || attr?.attribute_name || `attr-${idx}`;
              // 草稿属性是 Ozon 形态 { id, complex_id, values:[{value}] }；
              // 采集属性是 { key, value }。两种都要渲染。
              const value =
                attr?.value ??
                attr?.value_text ??
                attr?.values?.[0]?.value ??
                attr;
              // ★ 绑定状态：id<=0 的属性提交前会被剥离，必须在 UI 上说清楚，
              //   否则用户看到「有 6 条属性」却提交失败，无从排查。
              const attrId = Number.isFinite(Number(attr?.id)) ? Number(attr.id) : 0;
              const bound = attrId > 0 && !attr?._unbound;
              return (
                <div key={key + idx} className="pe-attr-row">
                  <span className="pe-attr-key">{key}</span>
                  <span className="pe-attr-value">{formatAttributeValue(value)}</span>
                  <span className={bound ? 'pe-attr-badge ok' : 'pe-attr-badge warn'}>
                    {bound ? `ID ${attrId}` : '未绑定'}
                  </span>
                </div>
              );
            })}
          </div>
        )}
      </div>
    );
  }

  if (descTab === 'collected_attrs') {
    if (collectedAttrs.length === 0) {
      return (
        <div className="pe-desc-empty">
          <p>暂无采集特性</p>
          <p className="pe-desc-hint">
            该商品未跑过详情页增强，或详情页没有「关于商品」特性区块。可在列表页选中后点「深度采集」补齐。
          </p>
        </div>
      );
    }
    return (
      <div className="pe-desc-collected-attrs">
        <div className="pe-desc-hint">
          以下 {collectedAttrs.length} 项来自 Ozon 详情页「关于商品」，是原始采集值。
          其中可精确对应的（原产国 / 品牌 / 货号 / 包装数量 / 保修 / 类型 / 材料 / 尺寸）已自动填入上方表单；
          其余需按类目属性手动补进「商品属性」。
        </div>
        <div className="pe-attr-grid">
          {collectedAttrs.map((a, idx) => (
            <div key={`${a?.name}-${idx}`} className="pe-attr-row">
              <span className="pe-attr-key">{a?.name || '—'}</span>
              <span className="pe-attr-value">{formatAttributeValue(a?.value)}</span>
            </div>
          ))}
        </div>
      </div>
    );
  }

  return null;
}

function CollectedImagesSection({
  id,
  enrichmentImages,
  collectedImages,
  draftImages,
  addCollectedImage,
  enrichmentLoading,
  loadEnrichment,
  setPreviewImage,
  collapsed,
  onToggle,
}) {
  return (
    <Section
      id={id}
      title="采集图片"
      icon={<Icon name="image" size={18} />}
      desc={enrichmentImages.length
        ? '由 Ozon 详情探针抓取的商品主图 / SKU 图 / 详情图，可点击加入草稿图库。'
        : '由采集箱回写的商品图片，可点击加入草稿图库。'}
      extra={<span className="pe-count">{collectedImages.length}</span>}
      collapsed={collapsed}
      onToggle={onToggle}
    >
      {collectedImages.length === 0 ? (
        <div className="pe-desc-empty">
          <p>暂无采集图片</p>
          <button className="btn sm" type="button" onClick={loadEnrichment} disabled={enrichmentLoading}>
            {enrichmentLoading ? '刷新中…' : '刷新素材增强任务'}
          </button>
        </div>
      ) : (
        <div className="pe-image-grid pe-image-grid--collected">
          {collectedImages.map((url, idx) => {
            const inDraft = draftImages.includes(url);
            return (
              <div
                key={url + idx}
                className={`pe-image-card ${inDraft ? 'is-added' : ''}`}
              >
                <SafeImage src={url} alt="" onClick={() => setPreviewImage(url)} />
                {inDraft && <span className="pe-added-badge">已加入</span>}
                <div className="pe-image-hover">
                  {!inDraft && (
                    <button className="btn xs primary" type="button" onClick={() => addCollectedImage(url)}>
                      加入草稿
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </Section>
  );
}

/**
 * 采集视频区块：展示 Ozon 详情探针抓到的 <video-player> 视频。
 * 视频仅作预览/参考，暂不入草稿图库（Ozon /v3/product/import 主图只接受图片）。
 */
function CollectedVideosSection({
  id,
  enrichmentVideos,
  enrichmentLoading,
  loadEnrichment,
  collapsed,
  onToggle,
}) {
  return (
    <Section
      id={id}
      title="采集视频"
      icon={<Icon name="film" size={18} />}
      desc="由 Ozon 详情探针抓取的商品主视频，供参考或二次剪辑使用。"
      extra={<span className="pe-count">{enrichmentVideos.length}</span>}
      collapsed={collapsed}
      onToggle={onToggle}
    >
      {enrichmentVideos.length === 0 ? (
        <div className="pe-desc-empty">
          <p>暂无采集视频</p>
          <button className="btn sm" type="button" onClick={loadEnrichment} disabled={enrichmentLoading}>
            {enrichmentLoading ? '刷新中…' : '刷新素材增强任务'}
          </button>
        </div>
      ) : (
        <div className="pe-videos-grid">
          {enrichmentVideos.map((url, idx) => (
            <div key={url + idx} className="pe-video-card">
              <video
                src={url}
                controls
                preload="metadata"
                muted
                playsInline
                className="pe-video-player"
              />
              <a
                href={url}
                target="_blank"
                rel="noopener noreferrer"
                className="pe-video-url"
                title={url}
                onClick={(e) => { e.preventDefault(); openExternal(url); }}
              >
                打开原视频
              </a>
            </div>
          ))}
        </div>
      )}
    </Section>
  );
}

export default function ProductEditor({ productId, draftId = null, shopId: propShopId = null, onBack }) {
  const toast = useToast();
  const toastRef = useRef(toast);
  toastRef.current = toast;
  // 模式判定：透传 draftId 即编辑模式，否则为创建模式。
  const isEdit = Boolean(draftId);
  const mode = isEdit ? 'edit' : 'create';
  const [product, setProduct] = useState(null);
  const [draft, setDraft] = useState(null);
  const [shops, setShops] = useState([]);
  // 编辑模式：使用透传的 shopId 预选店铺；创建模式：初始化为 null，加载后默认 shops[0]。
  const [shopId, setShopId] = useState(propShopId ?? null);
  // S2 库存配置：当前店铺的 Ozon 仓库列表（供商品级初始库存选择）。
  const [warehouses, setWarehouses] = useState([]);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [aiBusy, setAiBusy] = useState(false);
  const [catSyncing, setCatSyncing] = useState(false); // 类目树同步中（红条「同步类目」按钮）
  // 建议定价（按目标净利率反推售价，含进口 VAT 18.03%，仅供参考）
  const [suggestBusy, setSuggestBusy] = useState(false);
  const [suggestResult, setSuggestResult] = useState(null);
  const [suggestMarginPct, setSuggestMarginPct] = useState(20);
  // ── 一键 AI 优化（P4：4 段编排进度 + 单段重试 + 类目中文名）──
  const [optimizeRunId, setOptimizeRunId] = useState(null);
  const [optimizeStages, setOptimizeStages] = useState(null); // {vision:{status,output,error}, ...}
  // ⑥ 段产出的发布就绪度：{ok, missing_required, missing_important, review_needed}。
  const [publishReadiness, setPublishReadiness] = useState(null);
  const [optimizePolling, setOptimizePolling] = useState(false);
  const optimizeTimerRef = useRef(null);
  // P4 AI 视觉/卖点图/批量改图面板状态
  const [aiVisualBusy, setAiVisualBusy] = useState('');
  const [aiVisualResult, setAiVisualResult] = useState(null);
  const [aiVisualError, setAiVisualError] = useState('');
  // 类目名缓存（`${cid}-${tid}` → name），Map 防重复请求
  const categoryNameCacheRef = useRef(new Map());
  // 类目完整对象缓存（`${cid}-${tid}` → category），供类目卡片渲染
  const categoryCacheRef = useRef(new Map());
  // 本次渲染内查询失败的 key 集合（不永久缓存，下次 effect 可重查）
  const failedSetRef = useRef(new Set());
  const [categoryNames, setCategoryNames] = useState({});
  // key → 完整类目对象：undefined=未查询 / null=查不到 / category=成功
  const [categoryMap, setCategoryMap] = useState({});
  // key → true 表示请求进行中（驱动「加载中…」态）
  const [categoryPending, setCategoryPending] = useState({});
  // 最近一次 AI 类目推荐结果（用于卡片展示置信度）
  const [recommendInfo, setRecommendInfo] = useState(null);
  const [generatedImages, setGeneratedImages] = useState([]);
  const [previewImage, setPreviewImage] = useState(null);
  // 变体「更换图片」弹窗：null=关闭，数字=正在为该索引的 SKU 选图。
  const [variantImagePickerIdx, setVariantImagePickerIdx] = useState(null);
  const [tagInput, setTagInput] = useState('');
  const [collapsedSections, setCollapsedSections] = useState({});
  // 类目树手动选择器是否显示。「类目与价格」顶部常驻入口可随时打开，
  // AI 推荐失败 / 异常时也会自动弹出作为降级。
  const [showCategoryTree, setShowCategoryTree] = useState(false);

  // ── 素材数据相关状态 ──
  const [descTab, setDescTab] = useState('edit'); // edit | collected | attributes
  const [enrichmentData, setEnrichmentData] = useState(null);
  const [enrichmentLoading, setEnrichmentLoading] = useState(false);

  // ── 评论 AI 洞察摘要 ──
  const [reviewSummary, setReviewSummary] = useState(null);
  const [reviewSummaryLoading, setReviewSummaryLoading] = useState(false);

  // ── AI 图片工具：用户自选参考图 ──
  const [selectedRefImages, setSelectedRefImages] = useState([]);

  // ── 页面级交互状态 ──
  const rootRef = useRef(null);
  const barcodeInputRef = useRef(null);
  const [activeSection, setActiveSection] = useState('main');
  const [scrollPct, setScrollPct] = useState(0);
  const [autosaveText, setAutosaveText] = useState('草稿已自动保存');

  /**
   * 加载商品、店铺、货源、素材增强任务摘要与完整度。
   * 将耗时请求并行执行，减少白屏时间。
   *
   * 初始化时即把「当前选中的货源链接」和「全部采集图片」回填到草稿，
   * 避免用户进入编辑器后看到空的货源地址和稀疏的草稿图库。
   */
  const loadData = useCallback(async () => {
    if (!productId) return;
    setLoading(true);
    try {
      // 并行加载商品、店铺、货源列表、素材增强任务；任一请求失败不阻断主流程。
      const [pRes, sRes, sourcesRes, eRes] = await Promise.all([
        api.getProduct(productId),
        api.listShops(),
        api.getSources(productId).catch((e) => {
          console.warn('[ProductEditor] 货源列表加载失败', e);
          return [];
        }),
        api.getEnrichmentJobs(productId).catch((e) => {
          console.warn('[ProductEditor] 素材增强任务预加载失败', e);
          return null;
        }),
      ]);
      const s = Array.isArray(sRes) ? sRes : [];
      setShops(s);
      // 创建模式：默认选中第一个店铺（若用户尚未选择）；编辑模式下店铺已由透传或草稿 shop_id 确定。
      if (!isEdit && s.length) setShopId((prev) => prev || s[0].id);
      const prod = pRes?.product || null;
      setProduct(prod);

      // 若素材增强任务已返回，提前写入状态，避免后续重复请求。
      if (eRes?.ok) {
        setEnrichmentData(eRes);
      }

      if (isEdit) {
        // 编辑模式：表单完全由后端 listing_draft 填充，复用 mergeBackendDraft 合并逻辑
        // （该函数正是为“后端草稿 → 前端表单”准备的，会统一 dimensions / package 字段）。
        // 若草稿不存在 / 加载失败，则优雅回退到创建模式（用采集表重建）并提示用户，不让其卡死。
        try {
          const d = await api.getDraft(draftId);
          if (d?.ok && d.draft) {
            // 以当前内存 draft 为底，后端草稿优先（hadDraft=true）覆盖，保证展示的是已保存数据。
            setDraft((prev) => mergeBackendDraft(d.draft, prev, true));
            // 确保店铺归属正确：优先使用草稿自身 shop_id，回退到透传 shopId。
            if (d.draft.shop_id) setShopId(d.draft.shop_id);
          } else {
            toastRef.current('草稿不存在，已按采集数据载入');
            if (prod) {
              const sources = Array.isArray(sourcesRes) ? sourcesRes : [];
              const selectedSource = sources.find(
                (src) => src.selected === 1 || src.selected === true || String(src.selected) === '1'
              );
              setDraft(buildInitialDraft(prod, eRes?.job, selectedSource));
            }
          }
        } catch (err) {
          console.warn('[ProductEditor] 草稿加载失败，回退采集表', err);
          toastRef.current('草稿加载失败，已按采集数据载入');
          if (prod) {
            const sources = Array.isArray(sourcesRes) ? sourcesRes : [];
            const selectedSource = sources.find(
              (src) => src.selected === 1 || src.selected === true || String(src.selected) === '1'
            );
            setDraft(buildInitialDraft(prod, eRes?.job, selectedSource));
          }
        }
      } else if (prod) {
        // 创建模式：用采集箱数据 + 当前选中货源 + 素材增强图片 预填表单
        const sources = Array.isArray(sourcesRes) ? sourcesRes : [];
        const selectedSource = sources.find(
          (src) => src.selected === 1 || src.selected === true || String(src.selected) === '1'
        );
        setDraft(buildInitialDraft(prod, eRes?.job, selectedSource));
      }

      // Hero「上架完整度」与缺失字段清单均由草稿本地推导（见 heroMetaChecks），
      // 不再调用 /collection/:id/completeness —— 那个接口查的是 collected_products
      // 原始采集字段，AI 优化结果反映不出来，分数会被钉死在 50。
    } catch (e) {
      console.error('[ProductEditor] 加载商品失败', e);
      toastRef.current('商品加载失败，请返回重试');
    } finally {
      setLoading(false);
    }
  }, [productId, isEdit, draftId]);

  /**
   * 单独拉取素材增强任务数据（描述/评论统计）。
   * 与主商品数据解耦，避免阻塞表单渲染。
   * 若当前 draft 缺少描述或图片，自动将 enrichment 中的描述/图片合并到 draft，
   * 实现从 enrichment_jobs 表自动加载上架所需素材。
   */
  const loadEnrichment = useCallback(async () => {
    if (!productId) return;
    setEnrichmentLoading(true);
    try {
      const res = await api.getEnrichmentJobs(productId);
      console.log('[ProductEditor] enrichment jobs response:', res);
      if (res?.ok) {
        setEnrichmentData(res);
        // 编辑模式：enrichment 仅用于只读参考面板（采集描述 / 图片 / 评论），
        // 禁止把采集图片/描述回写进 draft，避免偷偷改动已持久化的草稿数据。
        if (isEdit) return;
        // 创建模式：自动回填——若 draft 描述为空，使用 enrichment 采集描述；
        // 若草稿图库为空或较少，将 Ozon 采集图片追加到候选图库。
        const job = res.job || {};
        const collectedDesc = job.description || '';
        const collectedImgs = safeJsonArray(job.images_json);
        if (collectedDesc || collectedImgs.length) {
          setDraft((prev) => {
            if (!prev) return prev;
            const next = { ...prev };
            if (collectedDesc && !asText(next.description).trim()) {
              next.description = asText(collectedDesc);
            }
            if (collectedImgs.length) {
              const existing = safeJsonArray(next.images);
              const toAdd = collectedImgs.filter((u) => !existing.includes(u));
              if (toAdd.length) {
                next.images = [...existing, ...toAdd];
                next.primary_image = next.primary_image || toAdd[0];
              }
            }
            return next;
          });
        }
      }
    } catch (e) {
      console.warn('[ProductEditor] 素材增强数据加载失败', e);
    } finally {
      setEnrichmentLoading(false);
    }
  }, [productId, isEdit]);

  useEffect(() => {
    loadData();
  }, [loadData]);

  useEffect(() => {
    loadEnrichment();
  }, [loadEnrichment]);

  /**
   * 加载评论 AI 洞察摘要。
   * 展示好评数、差评数、差评率与优缺点，用于 Hero 区域与卖点提炼。
   */
  const loadReviewSummary = useCallback(async () => {
    if (!productId) return;
    setReviewSummaryLoading(true);
    try {
      const res = await api.getReviewSummary(productId);
      console.log('[ProductEditor] review summary response:', res);
      if (res?.ok) {
        setReviewSummary(res);
      }
    } catch (e) {
      console.warn('[ProductEditor] 评论洞察加载失败', e);
    } finally {
      setReviewSummaryLoading(false);
    }
  }, [productId]);

  useEffect(() => {
    loadReviewSummary();
  }, [loadReviewSummary]);

  // S2：店铺确定后拉取 Ozon 仓库列表（供商品级初始库存下拉）。
  useEffect(() => {
    let cancelled = false;
    if (!shopId) { setWarehouses([]); return undefined; }
    api.listOzonWarehouses(shopId)
      .then((r) => {
        if (cancelled) return;
        const list = Array.isArray(r?.warehouses) ? r.warehouses : (Array.isArray(r) ? r : []);
        setWarehouses(list);
      })
      .catch(() => { if (!cancelled) setWarehouses([]); });
    return () => { cancelled = true; };
  }, [shopId]);

  /**
   * 监听内容区滚动，更新顶部进度条百分比。
   * 兼容 .content 滚动容器与 window 回退。
   */
  useEffect(() => {
    const root = rootRef.current;
    if (!root) return;
    const scrollEl = root.closest('.content') || window;
    const element = scrollEl === window ? document.documentElement : scrollEl;

    const onScroll = () => {
      const max = element.scrollHeight - element.clientHeight;
      const pct = max > 0 ? (element.scrollTop / max) * 100 : 0;
      setScrollPct(Math.min(100, Math.max(0, pct)));
    };
    onScroll();
    scrollEl.addEventListener('scroll', onScroll, { passive: true });
    return () => scrollEl.removeEventListener('scroll', onScroll);
  }, [loading]);

  /**
   * 目录高亮：使用 IntersectionObserver 监听各 section，进入视口时激活对应目录项。
   */
  useEffect(() => {
    const root = rootRef.current;
    if (!root || loading) return;
    const scrollEl = root.closest('.content') || null;
    const sections = root.querySelectorAll('.pe-section[id]');
    if (!sections.length) return;

    const observer = new IntersectionObserver(
      (entries) => {
        entries.forEach((entry) => {
          if (entry.isIntersecting) {
            setActiveSection(entry.target.id);
          }
        });
      },
      {
        root: scrollEl,
        rootMargin: '-80px 0px -60% 0px',
        threshold: 0,
      }
    );
    sections.forEach((s) => observer.observe(s));
    return () => observer.disconnect();
  }, [loading]);

  /**
   * 自动保存（真实落库）：用户编辑停止 1.5s 后静默调用 updateDraft，无 toast 打扰。
   * - 此前该 effect 只改文案不保存，用户误以为已落库，实际关掉页面即丢失（barcode 误报根因之一）。
   * - 仅当草稿已有 id（已生成）时执行；创建模式提示用户手动「保存草稿」。
   * - AI 优化轮询期间暂停（optimizeTimerRef 非空）：此时本地 state 正被分段写回同步，
   *   保存会产生竞争、可能覆盖后端写回结果。
   */
  useEffect(() => {
    if (!draft) return undefined;
    if (!draft.id) {
      setAutosaveText('编辑中…（尚未保存，请点「保存草稿」）');
      return undefined;
    }
    setAutosaveText('编辑中…');
    const timer = setTimeout(async () => {
      if (optimizeTimerRef.current) return; // 优化轮询中，跳过本次
      try {
        const res = await api.updateDraft(draft.id, draft);
        setAutosaveText(
          res?.ok
            ? '草稿已自动保存 · ' +
                new Date().toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })
            : '自动保存失败，请手动点「保存草稿」'
        );
      } catch {
        setAutosaveText('自动保存失败，请手动点「保存草稿」');
      }
    }, 1500);
    return () => clearTimeout(timer);
  }, [draft]);

  /**
   * 把后端返回的 raw draft 与当前表单内容合并为最终 draft。
   * - 首次生成：以当前表单内容为准，后端仅补充缺失字段与元信息，避免用户已编辑内容被覆盖。
   * - 复用已有草稿：后端数据优先，缺省字段保留当前表单值。
   */
  const mergeBackendDraft = (backendDraft, currentDraft, hadDraft) => {
    if (!backendDraft) return currentDraft;
    if (!currentDraft) return backendDraft;
    const merged = hadDraft ? { ...currentDraft, ...backendDraft } : { ...backendDraft, ...currentDraft };
    // description 必须是字符串：后端列存原样 JSON，对象形态读回会让 .trim()/textarea 崩溃。
    merged.description = asText(merged.description);
    // 元信息必须来自后端
    merged.id = backendDraft.id;
    merged.status = backendDraft.status;
    merged.error_message = backendDraft.error_message;
    merged.ozon_task_id = backendDraft.ozon_task_id;
    merged.created_at = backendDraft.created_at;
    merged.updated_at = backendDraft.updated_at;
    // 关键字段兜底：若用户当前没有填写，则使用后端初始值。
    if (!String(merged.offer_id || '').trim()) merged.offer_id = backendDraft.offer_id;
    if (!String(merged.name || '').trim()) merged.name = backendDraft.name;
    // 条码由用户主动生成/编辑，首次生成时始终保留当前内存值。
    if (!hadDraft && String(currentDraft.barcode || '').trim()) {
      merged.barcode = currentDraft.barcode;
    }
    // 统一 dimensions / package_dimensions / package_weight_g 为 mm/g
    const dims = safeDimensions(merged.dimensions);
    const unified = {
      length_mm: dims.length_mm ?? '',
      width_mm: dims.width_mm ?? '',
      height_mm: dims.height_mm ?? '',
      weight_g: dims.weight_g ?? merged.package_weight_g ?? '',
    };
    return {
      ...merged,
      package_weight_g: unified.weight_g,
      package_dimensions: { ...unified },
      dimensions: { ...unified },
    };
  };

  /**
   * 生成或复用上架草稿。
   * 后端会返回 draft id；若该商品+店铺已有草稿则直接复用。
   * 返回合并后的 draft 对象（含 id），便于保存/提交时直接使用。
   */
  const ensureDraft = async () => {
    if (!shopId) {
      toast('请先在下方选择目标店铺');
      return null;
    }
    setLoading(true);
    try {
      const r = await api.generateDrafts([productId], shopId);
      if (!r?.ok || !r.draft_ids?.length) {
        toast('生成草稿失败：' + (r?.error || '未知错误'));
        return null;
      }
      const draftId = r.draft_ids[0];
      const d = await api.getDraft(draftId);
      if (!d?.ok || !d.draft) {
        toast('加载草稿失败：' + (d?.error || '未知错误'));
        return null;
      }
      // 在 await 间隙用户可能继续编辑，因此用当前最新 draft 快照合并。
      const hadDraft = Boolean(draft?.id);
      const currentSnapshot = draft;
      const nextDraft = mergeBackendDraft(d.draft, currentSnapshot, hadDraft);
      nextDraft.id = draftId;
      setDraft(nextDraft);
      toast('已加载上架草稿');
      return nextDraft;
    } finally {
      setLoading(false);
    }
  };

  /**
   * 局部更新 draft 字段。
   * 对 package_weight_g 特殊处理：同步更新 dimensions.weight_g，
   * 保证「包装重量」与 Ozon API 提交的 dimensions 一致。
   */
  const updateDraft = (key, value) => {
    setDraft((prev) => {
      if (!prev) return null;
      if (key === 'package_weight_g') {
        const dims = safeDimensions(prev.dimensions);
        const pkgDims = safeDimensions(prev.package_dimensions);
        return {
          ...prev,
          package_weight_g: value,
          dimensions: { ...dims, weight_g: value },
          package_dimensions: { ...pkgDims, weight_g: value },
        };
      }
      return { ...prev, [key]: value };
    });
  };

  // 按目标净利率反推建议售价（纯计算，含进口 VAT 18.03%，仅供参考）
  const handleSuggestPrice = async () => {
    const v = Array.isArray(draft?.variants) && draft.variants.length ? draft.variants[0] : null;
    const cost =
      Number(v?.purchase_price ?? product?.source_price ?? 0) +
      Number(product?.packaging_fee ?? 0);
    setSuggestBusy(true);
    setSuggestResult(null);
    try {
      const res = await api.suggestPricing({
        cost_cny: cost,
        freight_cny: Number(product?.intl_logistics ?? 0),
        commission_rate: Number(product?.category_commission_rate ?? 0),
        target_margin: Number(suggestMarginPct) / 100,
        loss_rate:
          Number(product?.return_reserve_rate ?? 0) + Number(product?.fx_buffer_rate ?? 0),
      });
      setSuggestResult(res);
    } catch (e) {
      setSuggestResult({ ok: false, error: e?.message || '网络异常' });
    } finally {
      setSuggestBusy(false);
    }
  };

  /**
   * 一键生成 EAN-13 条形码并回填到草稿。
   * 生成的条码会随「保存草稿」一起写入 listing_drafts 表。
   * 生成后聚焦并高亮输入框，确保用户能立即看到结果。
   */
  const handleGenerateBarcode = () => {
    try {
      const code = generateEan13();
      updateDraft('barcode', code);
      toast('已生成条形码：' + code);
      // 下一帧聚焦并选中文本，避免受 React 批量更新影响导致焦点丢失
      requestAnimationFrame(() => {
        const el = barcodeInputRef.current;
        if (el) {
          el.focus();
          el.select();
        }
      });
    } catch (e) {
      toast('生成条形码失败：' + e.message);
    }
  };

  /**
   * 更新 package_dimensions 子字段，并同步到 dimensions。
   */
  const updatePackageDim = (key, value) => {
    setDraft((prev) => {
      if (!prev) return null;
      const dims = safeDimensions(prev.package_dimensions);
      const nextDims = { ...dims, [key]: value };
      return { ...prev, package_dimensions: nextDims, dimensions: nextDims };
    });
  };

  /**
   * 主题标签操作。
   */
  const addTag = (raw) => {
    const tag = raw.trim();
    if (!tag) return;
    setDraft((prev) => {
      if (!prev) return null;
      const tags = Array.isArray(prev.subject_tags) ? prev.subject_tags : [];
      if (tags.includes(tag)) return prev;
      return { ...prev, subject_tags: [...tags, tag] };
    });
  };

  const removeTag = (tag) => {
    setDraft((prev) => {
      if (!prev) return null;
      const tags = Array.isArray(prev.subject_tags) ? prev.subject_tags : [];
      return { ...prev, subject_tags: tags.filter((t) => t !== tag) };
    });
  };

  const handleTagKeyDown = (e) => {
    if (e.key === 'Enter' || e.key === ',') {
      e.preventDefault();
      addTag(tagInput);
      setTagInput('');
    }
  };

  /**
   * 变体字段更新。
   */
  const updateVariant = (index, key, value) => {
    setDraft((prev) => {
      if (!prev) return null;
      const variants = Array.isArray(prev.variants) ? [...prev.variants] : [];
      variants[index] = { ...(variants[index] || {}), [key]: value };
      return { ...prev, variants };
    });
  };

  /** 同首行：把第 1 个 SKU 的长×宽×高与重量同步到其余 SKU（图4「同首行」按钮）。 */
  const handleSyncVariantSpecs = () => {
    setDraft((prev) => {
      if (!prev) return null;
      const variants = Array.isArray(prev.variants) ? [...prev.variants] : [];
      if (!variants.length) return prev;
      const first = variants[0] || {};
      const spec = {
        length_mm: first.length_mm ?? '',
        width_mm: first.width_mm ?? '',
        height_mm: first.height_mm ?? '',
        weight_g: first.weight_g ?? '',
      };
      return { ...prev, variants: variants.map((v) => ({ ...v, ...spec })) };
    });
  };

  /**
   * 一键为所有 SKU 生成 EAN-13 条形码（已有条码的行保留不动）。
   * Ozon /v3/product/import 要求每个 SKU 唯一条码，故同时与已有条码去重。
   */
  const handleGenerateAllVariantBarcodes = () => {
    setDraft((prev) => {
      if (!prev) return null;
      const variants = Array.isArray(prev.variants) ? [...prev.variants] : [];
      if (!variants.length) return prev;
      const used = new Set(
        [prev.barcode, ...variants.map((v) => v?.barcode)].filter(Boolean).map(String)
      );
      let filled = 0;
      const next = variants.map((v) => {
        if (String(v?.barcode || '').trim()) return v;
        let code = generateEan13();
        let guard = 0;
        while (used.has(code) && guard < 50) {
          code = generateEan13();
          guard += 1;
        }
        used.add(code);
        filled += 1;
        return { ...v, barcode: code };
      });
      if (filled) toast(`已生成 ${filled} 个 SKU 条形码`);
      else toast('所有 SKU 已有条形码');
      return { ...prev, variants: next };
    });
  };

  /**
   * 把第一个 SKU 的售价 / 划线价一键同步到其余 SKU。
   * @param {'price'|'old_price'} field
   */
  const handleSyncVariantPrice = (field) => {
    setDraft((prev) => {
      if (!prev) return null;
      const variants = Array.isArray(prev.variants) ? [...prev.variants] : [];
      if (!variants.length) return prev;
      const first = variants[0] || {};
      const base = field === 'price'
        ? (first.price ?? prev.price ?? '')
        : (first.old_price ?? prev.old_price ?? '');
      if (base === '' || base === null || base === undefined) {
        toast('第一个 SKU 还没填这个价格');
        return prev;
      }
      const next = variants.map((v, i) => (i === 0 ? v : { ...v, [field]: base }));
      toast(`已把首个 SKU 的${field === 'price' ? '售价' : '划线价'} ${base} 同步到 ${variants.length - 1} 个 SKU`);
      return { ...prev, variants: next };
    });
  };

  /**
   * 添加一个空 SKU 变体行。
   * 自动基于当前主 offer_id 生成变体 offer_id，避免用户漏填。
   */
  const addVariant = () => {
    setDraft((prev) => {
      if (!prev) return null;
      const variants = Array.isArray(prev.variants) ? [...prev.variants] : [];
      const baseOffer = prev.offer_id || String(prev.sku || '') || 'offer';
      const idx = variants.length + 1;
      variants.push({
        sku_name: '',
        offer_id: `${baseOffer}-v${idx}`,
        barcode: '',
        image: '',
        images: [],
        purchase_price: '',
        price: '',
        old_price: '',
        color_name: '',
        color: '',
        size: '',
        length_mm: '',
        width_mm: '',
        height_mm: '',
        image_process: 'none',
      });
      return { ...prev, variants };
    });
  };

  /**
   * 删除指定 SKU 变体行。
   */
  const removeVariant = (index) => {
    setDraft((prev) => {
      if (!prev) return null;
      const variants = Array.isArray(prev.variants) ? [...prev.variants] : [];
      variants.splice(index, 1);
      return { ...prev, variants };
    });
  };

  /**
   * 为指定 SKU 变体设置图片：同步更新 image 首图与 images 数组。
   */
  const setVariantImage = (index, url) => {
    setDraft((prev) => {
      if (!prev) return null;
      const variants = Array.isArray(prev.variants) ? [...prev.variants] : [];
      const row = variants[index] || {};
      variants[index] = {
        ...row,
        image: url,
        images: url ? [url] : [],
      };
      return { ...prev, variants };
    });
  };

  // ── AI 属性智能填充状态 ──
  const [attrFilling, setAttrFilling] = useState(false);
  /**
   * 无 schema 降级模式提示文案。
   *
   * 当 Ozon 属性 schema 拉取失败（类目失效 / 404）时，后端会走 Plan B：
   * 直接让 LLM 根据商品信息生成属性键值对，并返回 `fallback: true` +
   * `fallback_warning`。此处保存该提示，在「Ozon 属性」面板顶部常驻展示，
   * 提醒用户这些属性未绑定 Ozon 属性 ID、需要人工校正后才能提交。
   */
  const [attrFallbackWarning, setAttrFallbackWarning] = useState('');
  // ── 属性库映射（Seller API 被封替代路径）：AI 预填 + 人工确认 ──
  const [libMapping, setLibMapping] = useState(null); // {attributes, stat, category}
  const [libMappingBusy, setLibMappingBusy] = useState(false);
  const [libOnlyRequired, setLibOnlyRequired] = useState(false); // 仅看必填
  const [ruCategoryMatch, setRuCategoryMatch] = useState(null); // 俄语类目匹配结果
  const [ruCatMatching, setRuCatMatching] = useState(false);
  // ── AI 属性参数填充状态 ──
  const [paramsFilling, setParamsFilling] = useState(false);
  // ── AI 一键填充（型号/主题标签/要点）状态 ──
  const [metaFilling, setMetaFilling] = useState(false);

  // ── Ozon attributes 操作 ──

  /**
   * 更新 attributes 数组中某一项的字段。
   */
  const updateAttribute = (index, key, value) => {
    setDraft((prev) => {
      if (!prev) return null;
      const attrs = Array.isArray(prev.attributes) ? [...prev.attributes] : [];
      attrs[index] = { ...(attrs[index] || {}), [key]: value };
      return { ...prev, attributes: attrs };
    });
  };

  /**
   * 更新 attribute 的 values 数组（通常只有一个值，以换行/逗号分隔）。
   */
  const updateAttributeValues = (index, raw) => {
    const values = String(raw)
      .split(/\n|,/)
      .map((s) => s.trim())
      .filter(Boolean)
      .map((value) => ({ value }));
    updateAttribute(index, 'values', values);
  };

  const addAttribute = () => {
    setDraft((prev) => {
      if (!prev) return null;
      const attrs = Array.isArray(prev.attributes) ? [...prev.attributes] : [];
      attrs.push({ id: '', complex_id: 0, values: [{ value: '' }] });
      return { ...prev, attributes: attrs };
    });
  };

  const removeAttribute = (index) => {
    setDraft((prev) => {
      if (!prev) return null;
      const attrs = Array.isArray(prev.attributes) ? [...prev.attributes] : [];
      attrs.splice(index, 1);
      return { ...prev, attributes: attrs };
    });
  };

  // ── Ozon complex_attributes 操作（视频 / PDF 等复合属性） ──

  /**
   * 更新 complex_attributes 数组中某一项的字段。
   */
  const updateComplexAttribute = (index, key, value) => {
    setDraft((prev) => {
      if (!prev) return null;
      const attrs = Array.isArray(prev.complex_attributes) ? [...prev.complex_attributes] : [];
      attrs[index] = { ...(attrs[index] || {}), [key]: value };
      return { ...prev, complex_attributes: attrs };
    });
  };

  /**
   * 添加一条 Ozon 视频复合属性，自动拆分为名称(id=21837)与链接(id=21841)两个属性对象。
   */
  const addVideoComplexAttribute = (name = '', url = '') => {
    setDraft((prev) => {
      if (!prev) return null;
      const attrs = Array.isArray(prev.complex_attributes) ? [...prev.complex_attributes] : [];
      attrs.push({
        complex_id: 100001,
        id: 21837,
        values: [{ value: name }],
      });
      attrs.push({
        complex_id: 100001,
        id: 21841,
        values: [{ value: url }],
      });
      return { ...prev, complex_attributes: attrs };
    });
  };

  const removeComplexAttributePair = (index) => {
    setDraft((prev) => {
      if (!prev) return null;
      const attrs = Array.isArray(prev.complex_attributes) ? [...prev.complex_attributes] : [];
      // 每对视频属性占两个连续条目：名称(21837) + 链接(21841)
      const pairStart = index % 2 === 0 ? index : index - 1;
      attrs.splice(pairStart, 2);
      return { ...prev, complex_attributes: attrs };
    });
  };

  // ── AI 智能填充 Ozon 属性 ──

  /**
   * 调用后端 AI 接口，根据商品文本自动识别类目、提取并填写 Ozon 必填属性。
   * 结果写入当前 draft 的 attributes / complex_attributes 字段。
   */
  const handleAiFillAttributes = async () => {
    if (!product || !draft) return;
    setAttrFilling(true);
    try {
      const productInfo = {
        name: product.name || draft.name || '',
        description: product.description || draft.description || '',
        category_name: product.category_name || '',
        bullets: safeJsonArray(product.bullets),
        // 降级模式下图片链接是重要的补充线索（正常模式后端会忽略多余字段）
        images: safeJsonArray(draft.images).length
          ? safeJsonArray(draft.images)
          : safeJsonArray(product.images),
        description_category_id: draft.description_category_id || 0,
        type_id: draft.type_id || 0,
      };
      const res = await api.fillAttributes(productInfo, shopId);
      if (res.ok && res.attributes) {
        // 降级模式：后端返回的属性形如 [{ name, value }]，没有 Ozon 属性 ID。
        // 需要转换成编辑器的属性行结构，并以负数 id 标记「未映射」。
        const isFallback = Boolean(res.fallback);
        const nextAttributes = isFallback
          ? res.attributes.map((attr, idx) => ({
              id: -(idx + 1), // 负数 ID = 未绑定 Ozon 属性，提交前必须人工校正
              complex_id: 0,
              values: [{ value: String(attr?.value ?? '') }],
              _fallback: true,
              _fallback_name: String(attr?.name ?? ''),
            }))
          : res.attributes;

        setDraft((prev) => ({
          ...prev,
          attributes: nextAttributes,
          complex_attributes: res.complex_attributes || prev.complex_attributes || [],
          ...(res.description_category_id ? { description_category_id: res.description_category_id } : {}),
          // ★ 根因#4 修复：始终回写 type_id（含后端明确返回 0 表示「清除」的场景），
          //   不再因 res.type_id 为 0 而保留旧值，避免旧 cat_id 被错误当作 type_id 提交。
          type_id: res.type_id ?? 0,
        }));
        setAttrFallbackWarning(isFallback ? res.fallback_warning || '' : '');
        // 展开「Ozon 属性」面板，确保用户能立刻看到填充结果。
        setCollapsedSections((prev) => ({ ...prev, 'ozon-attrs': false }));
        if (isFallback) {
          toast(`Ozon 类目 schema 不可用，已降级生成 ${nextAttributes.length} 项属性，请人工确认`);
        } else {
          toast(`AI 已识别 ${res.attributes.length} 项属性`);
        }
      } else {
        toast('AI 属性识别失败：' + (res.error || '未知错误'));
      }
    } catch (e) {
      toast('AI 属性识别出错：' + (e.message || e));
    } finally {
      setAttrFilling(false);
    }
  };

  /**
   * 内部：用给定类目对象跑属性库映射（采集俄语特征 → 类目属性候选）。
   * autoAdopt=true 时把候选自动合并进 draft.attributes（类目匹配成功后一键填充场景）。
   * 返回生成的候选属性数（失败返回 0，错误已 toast）。
   */
  const runLibraryAttributeMapping = async (targetCategory, autoAdopt) => {
    const productInfo = {
      name: product.name || draft.name || '',
      description: product.description || draft.description || '',
      brand: product.brand || draft.brand || '',
      country_of_origin: product.country_of_origin || draft.country_of_origin || '',
      characteristics_all: safeJsonArray(product.characteristics_all),
      characteristics: product.characteristics || {},
      characteristics_mapped: product.characteristics_mapped || {},
    };
    const res = await api.mapAttributesFromLibrary(productInfo, targetCategory, true);
    if (!res?.ok) {
      toast('属性库映射失败：' + (res?.error || '未知错误'));
      return 0;
    }
    const attrs = res.attributes || [];
    setLibMapping({
      attributes: attrs,
      stat: res.stat || {},
      category: {
        cid: targetCategory?.description_category_id ?? targetCategory?.cid,
        type_id: targetCategory?.type_id || 0,
        name_ru: targetCategory?.name_ru,
        path_ru: targetCategory?.path_ru,
      },
    });
    setCollapsedSections((prev) => ({ ...prev, 'ozon-attrs': false }));
    if (autoAdopt && attrs.length) {
      setDraft((prev) => {
        if (!prev) return prev;
        return {
          ...prev,
          attributes: mergeAdoptedAttributes(safeJsonArray(prev.attributes), attrs),
        };
      });
    }
    return attrs.length;
  };

  /**
   * 属性库映射：采集到的俄语特征 ↔ 卖家后台类目属性库 → 候选 attributes（AI 预填）。
   * 先按草稿已选类目匹配；若草稿无类目，则用采集面包屑匹配。结果进入人工确认面板。
   */
  const handleMapAttributesFromLibrary = async () => {
    if (!product || !draft) return;
    setLibMappingBusy(true);
    try {
      const cid = Number(draft.description_category_id) || 0;
      const tid = Number(draft.type_id) || 0;
      let targetCategory = cid > 0
        ? await api
            .getCatalogAttributes({ cid, type_id: tid })
            .then((r) => (r?.ok ? r : null))
            .catch(() => null)
        : null;
      if (!targetCategory) {
        // 未选类目：用采集的**俄语**类目路径尝试匹配 cid。
        const { leaf, fullPath } = pickRuCategory();
        if (!leaf) {
          toast('请先选择类目，或确保采集数据含俄语类目');
          return;
        }
        const mr = await api.matchCategoryRu({
          site_id: String(product.ozon_category_site_id || ''),
          leaf_name: leaf,
          full_path: fullPath,
          product_info: { name: product.name || draft.name || '' },
        });
        if (!mr?.ok || !mr.cid) {
          toast('俄语类目匹配失败：' + (mr?.error || '无匹配'));
          return;
        }
        // 类目匹配结果同时回写草稿，供人工核对。
        updateDraft('description_category_id', Number(mr.cid));
        updateDraft('type_id', Number(mr.type_id) || 0);
        const catRes = await api
          .getCatalogAttributes({ cid: Number(mr.cid), type_id: Number(mr.type_id) || 0 })
          .catch(() => null);
        if (!catRes?.ok) {
          toast('已匹配类目 ' + mr.cid + '，但该类目属性库无数据');
          return;
        }
        targetCategory = catRes;
      }

      const count = await runLibraryAttributeMapping(targetCategory, false);
      if (count > 0) toast(`属性库映射生成 ${count} 项，请人工确认后采用`);
    } catch (e) {
      toast('属性库映射出错：' + (e.message || e));
    } finally {
      setLibMappingBusy(false);
    }
  };

  /**
   * 取采集商品的**俄语**类目末级名与全路径。
   *
   * 优先用 `ozon_category_path`（俄语数组）；`breadcrumbs` 存的是中文标题
   * （实测「中国商品 > 儿童用品 > …」），传给后端做俄语词干匹配纯属噪声，
   * 且违反 matcher「只用俄语原文匹配，禁止中文机翻」的设计纪律。
   */
  const pickRuCategory = () => {
    const ruPath = safeJsonArray(product?.ozon_category_path).filter(Boolean);
    const leaf = ruPath.length
      ? String(ruPath[ruPath.length - 1])
      : (product?.category_name || '');
    return { leaf, fullPath: ruPath.join(' > ') };
  };

  /** 用采集的俄语类目/面包屑匹配卖家后台 cid/type_id（Q1-A）。 */
  const handleMatchRuCategory = async () => {
    if (!product) return;
    setRuCatMatching(true);
    try {
      const { leaf, fullPath } = pickRuCategory();
      if (!leaf) {
        toast('采集数据无俄语类目，无法匹配');
        return;
      }
      const mr = await api.matchCategoryRu({
        site_id: String(product.ozon_category_site_id || ''),
        leaf_name: leaf,
        full_path: fullPath,
        product_info: { name: product.name || draft?.name || '' },
      });
      if (mr?.ok && mr.cid) {
        setRuCategoryMatch(mr);
        // ① 回填输入框（用统一的 updateDraft，与手动/AI 选类目一致）。
        updateDraft('description_category_id', Number(mr.cid));
        updateDraft('type_id', Number(mr.type_id) || 0);
        const methodLabel = mr.method === 'direct' ? '直通'
          : mr.method === 'need_manual' ? '本地匹配·待核对'
          : mr.method === 'manual' ? '人工' : 'AI';
        // ② 取该类目的属性库 schema，把采集特征映射后自动填充到 draft.attributes。
        const catRes = await api
          .getCatalogAttributes({ cid: Number(mr.cid), type_id: Number(mr.type_id) || 0 })
          .catch(() => null);
        let filled = 0;
        if (catRes?.ok && catRes.attributes) {
          filled = await runLibraryAttributeMapping(catRes, true);
        }
        // 一个 cid 可挂多个 type_id：提示用户核对，避免盲取 first。
        const multiType = Array.isArray(mr.type_ids) && mr.type_ids.length > 1;
        toast(
          `俄语类目已匹配：${mr.cid}（${methodLabel}）` +
            (filled ? `，已填充 ${filled} 项属性` : '；该类目暂无可填充属性') +
            (multiType ? `；该类目有 ${mr.type_ids.length} 个 type_id，请核对` : '')
        );
      } else {
        toast('俄语类目匹配失败：' + (mr?.error || '无匹配'));
      }
    } catch (e) {
      toast('俄语类目匹配出错：' + (e.message || e));
    } finally {
      setRuCatMatching(false);
    }
  };

  /** 把单条候选属性加入/更新到 draft.attributes（保留现有其它属性）。 */
  const adoptLibAttribute = (attr) => {
    if (!attr?.values?.length) {
      toast('属性值不能为空，请先填写后再采用');
      return;
    }
    setDraft((prev) => {
      if (!prev) return prev;
      return {
        ...prev,
        attributes: mergeAdoptedAttributes(safeJsonArray(prev.attributes), [attr]),
      };
    });
    toast(`已采用属性：${attr._name_ru || '#' + attr.id}`);
  };

  /** 全部采用：把候选面板里的属性合并进 draft.attributes。 */
  const adoptAllLibAttributes = () => {
    if (!libMapping?.attributes?.length) return;
    setDraft((prev) => {
      if (!prev) return prev;
      return {
        ...prev,
        attributes: mergeAdoptedAttributes(safeJsonArray(prev.attributes), libMapping.attributes),
      };
    });
    toast(`已采用 ${libMapping.attributes.length} 项属性（自动保存生效）`);
  };

  /**
   * AI 一键填充「属性参数」面板的补充字段
   * （目标受众、保质期、保修期、重量、材料、制造国等）。
   *
   * 后端只会返回白名单内的 14 个字段，且已保证数值字段为 number、
   * target_audience 为 成人/儿童/通用 之一；这里按字段合并进 draft，
   * 只覆盖后端给出了非空值的字段，不动用户已填但后端未返回的内容。
   */
  const handleAiFillParams = async () => {
    if (!product || !draft) return;
    setParamsFilling(true);
    try {
      const productInfo = {
        name: draft.name || product.name || '',
        description: draft.description || product.description || '',
        category_name: product.category_name || draft.category_name || '',
      };
      const res = await api.fillParams(productInfo, productId, shopId);
      if (res.ok && res.params) {
        const entries = Object.entries(res.params).filter(
          ([, val]) => val !== null && val !== undefined && val !== ''
        );
        if (entries.length === 0) {
          toast('AI 未能推断出可填充的属性参数');
          return;
        }
        setDraft((prev) => {
          if (!prev) return prev;
          const updated = { ...prev };
          entries.forEach(([key, val]) => {
            updated[key] = val;
          });
          return updated;
        });
        toast(`AI 已填充 ${entries.length} 项属性参数`);
      } else {
        toast('AI 属性参数填充失败：' + (res.error || '未知错误'));
      }
    } catch (e) {
      toast('AI 属性参数填充出错：' + (e.message || e));
    } finally {
      setParamsFilling(false);
    }
  };

  // ── AI 一键填充（型号/主题标签/要点） ──

  /** bullets 的 type → 俄文标签（运营在 textarea 里一眼看出分类，禁中文）。 */
  const META_BULLET_TYPE_LABELS = {
    selling_point: 'продажа',     // 卖点
    advantage: 'преимущество',     // 优势
    target_audience: 'аудитория',   // 目标人群
  };

  /**
   * AI 一键填充「产品属性」面板的三个字段：型号名称 / 主题标签 / 要点。
   *
   * 后端一次分析商品全量信息（标题 / 类目 / 属性 / 采集描述 / 图片 / enrichment），
   * 返回 `result.model_name` / `result.theme_tags` / `result.bullets`。
   * 这里把 bullets 的 type 作为**俄文**前缀拼进每行文本（绝不在 Ozon 上架文案内
   * 出现中文字符），落到 draft.bullets（textarea 每行一条，运营能直接看出
   * 「продажа / преимущество / аудитория」分类）。
   *
   * 语义是「覆盖填充」：已有型号/标签/要点会被覆盖，toast 提示用户；
   * 后端未推断出的字段（如 model_name 缺失）不会清空用户原有内容。
   */
  const handleAiFillMeta = async () => {
    if (!product || !draft) return;
    setMetaFilling(true);
    try {
      const draftAttrs = safeJsonArray(draft.attributes);
      const productInfo = {
        name: draft.name || product.name || '',
        description: draft.description || product.description || '',
        category_name: product.category_name || draft.category_name || '',
        attributes: draftAttrs.length ? draftAttrs : safeJsonArray(product.attributes),
        bullets: Array.isArray(draft.bullets) ? draft.bullets : [],
        images: Array.isArray(draft.images) && draft.images.length
          ? draft.images
          : safeJsonArray(product.images),
        enrichment: enrichmentData || null,
      };
      const res = await api.fillMeta(productInfo, productId);
      if (res.ok && res.result) {
        const result = res.result;
        const hadPrev =
          (draft.model_name || '').trim() !== '' ||
          (Array.isArray(draft.subject_tags) && draft.subject_tags.length > 0) ||
          (Array.isArray(draft.bullets) && draft.bullets.length > 0);
        setDraft((prev) => {
          if (!prev) return prev;
          const next = { ...prev };
          if (result.model_name) next.model_name = result.model_name;
          if (Array.isArray(result.theme_tags) && result.theme_tags.length) {
            next.subject_tags = result.theme_tags;
          }
          if (Array.isArray(result.bullets) && result.bullets.length) {
            // 用 ASCII 标点「—」做俄文类型前缀分隔（禁中文包装）。
            next.bullets = result.bullets.map((b) => {
              const label = META_BULLET_TYPE_LABELS[b.type] || b.type;
              return `${label} — ${b.text}`;
            });
          }
          return next;
        });
        toast(
          hadPrev
            ? 'AI 已一键填充（已覆盖原有型号/标签/要点）'
            : 'AI 已一键填充型号、主题标签与要点'
        );
      } else {
        toast('AI 一键填充失败：' + (res.error || '未知错误'));
      }
    } catch (e) {
      toast('AI 一键填充出错：' + (e.message || e));
    } finally {
      setMetaFilling(false);
    }
  };

  // ── 一键 AI 优化（P4）──

  // 4 段展示标签与顺序。
  const OPTIMIZE_STAGE_LABELS = [
    { key: 'vision', label: '视觉分析' },
    { key: 'category', label: '类目推荐' },
    { key: 'attributes', label: '属性填充' },
    { key: 'params', label: '参数填充' },
    { key: 'complete', label: '补全商业' },
    { key: 'validate', label: '发布校验' },
  ];

  /** 判断一次 run 是否已编排完成（4 ��均非 pending/in_progress）。 */
  const isOptimizeRunFinished = (stages) => {
    if (!stages) return false;
    return Object.values(stages).every((s) =>
      ['success', 'partial', 'failed'].includes(s?.status)
    );
  };

  /**
   * 部分成功写回：把某段的 success/partial output 写回 draft state，
   * 用户不必等全部跑完就能看到已填好的表格（与后端 apply_optimization_result 对齐）。
   */
  const applyOptimizeStageToDraft = (stage, output) => {
    if (!output || typeof output !== 'object') return;
    if (stage === 'vision') {
      // vision → 俄文关键词拼接为标题（与后端写回逻辑一致）。
      const kws = Array.isArray(output.keywords)
        ? output.keywords.filter((k) => k).slice(0, 3).join(' ')
        : '';
      if (kws) updateDraft('name', kws);
    } else if (stage === 'category') {
      const c0 = Array.isArray(output.candidates) ? output.candidates[0] : null;
      if (c0?.description_category_id) {
        updateDraft('description_category_id', Number(c0.description_category_id) || 0);
      }
      if (c0?.type_id) {
        updateDraft('type_id', Number(c0.type_id) || 0);
      }
    } else if (stage === 'attributes') {
      if (Array.isArray(output.attributes)) {
        // 降级模式（name/value，无 Ozon 属性 ID）→ 负数 id 行标记「未映射」。
        const isFallback = Boolean(output.fallback);
        const nextAttributes = isFallback
          ? output.attributes.map((attr, idx) => ({
              id: -(idx + 1),
              complex_id: 0,
              values: [{ value: String(attr?.value ?? '') }],
              _fallback: true,
              _fallback_name: String(attr?.name ?? ''),
            }))
          : output.attributes;
        setDraft((prev) => ({ ...prev, attributes: nextAttributes }));
      }
      if (Array.isArray(output.complex_attributes)) {
        setDraft((prev) => ({ ...prev, complex_attributes: output.complex_attributes }));
      }
    } else if (stage === 'params') {
      const entries = Object.entries(output).filter(
        ([, val]) => val !== null && val !== undefined && val !== ''
      );
      if (entries.length) {
        setDraft((prev) => {
          if (!prev) return prev;
          const updated = { ...prev };
          entries.forEach(([k, v]) => {
            updated[k] = v;
          });
          return updated;
        });
      }
    }
  };

  /** 轮询优化进度：每 5s getOptimizeRun，直到全部段完成；期间把 success 段写回 draft。 */
  const startOptimizePolling = useCallback((runId) => {
    if (optimizeTimerRef.current) clearInterval(optimizeTimerRef.current);
    setOptimizePolling(true);
    const poll = async () => {
      try {
        const res = await api.getOptimizeRun(runId);
        if (!res?.ok || !res.run) return;
        const stages = res.run.stages || {};
        setOptimizeStages(stages);
        // ⑥ 段产出发布就绪度，供「提交到 Ozon」门禁与复核清单使用。
        const readiness = stages?.validate?.output?.publish_readiness;
        if (readiness) setPublishReadiness(readiness);
        // 部分成功写回（只写 success/partial 段）。
        Object.entries(stages).forEach(([stage, info]) => {
          if (['success', 'partial'].includes(info?.status)) {
            applyOptimizeStageToDraft(stage, info.output);
          }
        });
        if (isOptimizeRunFinished(stages)) {
          if (optimizeTimerRef.current) clearInterval(optimizeTimerRef.current);
          optimizeTimerRef.current = null;
          setOptimizePolling(false);
          // ★ AI 写回兜底字段（barcode 自动生成 / vat 默认 20% / 型号 / 主题标签 /
          //   要点 / 简介 / 富内容）只存在于 DB，本地 state 仍是空值 —— 若不拉回，
          //   后续自动保存会用空值覆盖 AI 结果。
          //   仅在本地为空时采用后端值，绝不覆盖用户已填内容；
          //   唯一例外是 bullets：本地含中文（旧版 【卖点】 包装）时采用后端俄文版。
          try {
            const d = await api.getDraft(res.run.draft_id);
            if (d?.ok && d.draft) {
              const hasCjk = (s) => /[\u4e00-\u9fff\u3000-\u303f]/.test(String(s || ''));
              setDraft((prev) => {
                if (!prev) return prev;
                const next = { ...prev };
                if (!String(next.barcode || '').trim() && d.draft.barcode) {
                  next.barcode = d.draft.barcode;
                }
                if (
                  (next.vat === '' || next.vat === null || next.vat === undefined) &&
                  d.draft.vat !== null &&
                  d.draft.vat !== undefined &&
                  d.draft.vat !== ''
                ) {
                  next.vat = d.draft.vat;
                }
                if (!String(next.model_name || '').trim() && d.draft.model_name) {
                  next.model_name = d.draft.model_name;
                }
                if (
                  (!Array.isArray(next.subject_tags) || next.subject_tags.length === 0) &&
                  Array.isArray(d.draft.subject_tags) &&
                  d.draft.subject_tags.length > 0
                ) {
                  next.subject_tags = d.draft.subject_tags;
                }
                const localBullets = Array.isArray(next.bullets) ? next.bullets : [];
                const remoteBullets = Array.isArray(d.draft.bullets) ? d.draft.bullets : [];
                if (
                  remoteBullets.length > 0 &&
                  (localBullets.length === 0 || localBullets.some((b) => hasCjk(b)))
                ) {
                  next.bullets = remoteBullets;
                }
                if (!asText(next.description).trim() && d.draft.description) {
                  next.description = asText(d.draft.description);
                }
                const localRich = next.rich_content;
                const localRichEmpty =
                  !localRich ||
                  (typeof localRich === 'string' && !localRich.trim()) ||
                  (Array.isArray(localRich) && localRich.length === 0) ||
                  (typeof localRich === 'object' && !Array.isArray(localRich) && Object.keys(localRich).length === 0);
                if (localRichEmpty && d.draft.rich_content) {
                  next.rich_content = d.draft.rich_content;
                }
                return next;
              });
            }
          } catch (e) {
            console.warn('[ProductEditor] 优化完成后回拉草稿失败', e);
          }
          const failed = Object.entries(stages).filter(([, s]) => s?.status === 'failed');
          const success = Object.entries(stages).filter(([, s]) => s?.status === 'success');
          if (failed.length === 0) {
            toast('一键 AI 优化完成：6 段全部成功');
          } else {
            toast(`优化完成：${success.length} 段成功，${failed.length} 段失败（可点击重试）`);
          }
        }
      } catch (e) {
        console.warn('[ProductEditor] 轮询优化状态失败', e);
      }
    };
    poll();
    optimizeTimerRef.current = setInterval(poll, 5000);
  }, []);

  /** P4 视觉卖点分析：读图出结构化卖点（受 vision_enabled 控制）。 */
  const handleAiVisionAnalyze = async () => {
    const urls = allAvailableImages.slice(0, 5);
    if (!urls.length) return toast('请先采集或添加至少一张参考图');
    setAiVisualBusy('vision');
    setAiVisualError('');
    setAiVisualResult(null);
    try {
      const res = await api.aiAnalyzeImage({
        product_id: product?.id || 0,
        product_name: draft?.name || product?.title || '',
        category: draft?.category_name || product?.category_name || '',
        reference_image_urls: urls,
      });
      if (res?.ok) setAiVisualResult({ kind: 'vision', data: res.vision });
      else setAiVisualError(res?.error || res?.message || '视觉分析失败（可能未开启 vision_enabled）');
    } catch (e) {
      setAiVisualError(e?.message || '视觉分析请求失败');
    } finally {
      setAiVisualBusy('');
    }
  };

  /** P4 一键生成俄语卖点图（受 selling_point_image_enabled 控制）。 */
  const handleAiSellingPointImage = async () => {
    const urls = allAvailableImages.slice(0, 5);
    if (!urls.length) return toast('请先采集或添加至少一张参考图');
    setAiVisualBusy('selling');
    setAiVisualError('');
    setAiVisualResult(null);
    try {
      const res = await api.aiSellingPointImage({
        product_id: product?.id || 0,
        product_name: draft?.name || product?.title || '',
        category: draft?.category_name || product?.category_name || '',
        reference_image_urls: urls,
        count: 1,
      });
      if (res?.trace_id || res?.ok) {
        setAiVisualResult({ kind: 'selling', data: res });
        toast('卖点图三段链已提交，结果将异步生成');
      } else {
        setAiVisualError(res?.error || res?.message || '卖点图生成失败（可能未开启 selling_point_image_enabled）');
      }
    } catch (e) {
      setAiVisualError(e?.message || '卖点图请求失败');
    } finally {
      setAiVisualBusy('');
    }
  };

  /** P4 批量改图：对当前图集每张图执行通用改图指令（部分成功）。 */
  const handleAiBatchEdit = async () => {
    const urls = allAvailableImages.slice(0, 10);
    if (!urls.length) return toast('请先采集或添加至少一张图片');
    const instruction = window.prompt('输入改图指令（如：抹除中文文字并叠印俄语促销标签）', '');
    if (!instruction) return;
    setAiVisualBusy('batch');
    setAiVisualError('');
    setAiVisualResult(null);
    try {
      const res = await api.aiEditImageBatch(
        urls.map((image_url) => ({ image_url, instruction }))
      );
      setAiVisualResult({ kind: 'batch', data: res });
      const ok = (res?.results || []).filter((r) => r?.ok).length;
      toast(`批量改图完成：${ok}/${urls.length} 成功`);
    } catch (e) {
      setAiVisualError(e?.message || '批量改图请求失败');
    } finally {
      setAiVisualBusy('');
    }
  };

  /** 一键 AI 优化：启动 6 段编排并开始轮询。 */
  const handleListingOptimize = async () => {
    if (!product) return;
    setOptimizeStages(null);
    try {
      // ★ 根因修复：创建模式下 draftId 为 null，直接传 0 会让后端 ③⑤⑥ 段的
      //   `if draft_id > 0` 全部判定为假——AI 算出的属性一条都写不回草稿，
      //   ⑥ 段也只能拿 1688 采集数据校验而误报一整屏必填缺失。
      //   这里先确保草稿已存在，把真实 draft_id 交给后端。
      let targetDraftId = draft?.id || draftId || 0;
      if (!targetDraftId) {
        const saved = await handleGenerateAndSave();
        if (!saved?.id) {
          return toast('请先「生成并保存」草稿，再使用一键 AI 优化');
        }
        targetDraftId = saved.id;
      } else if (draft?.id) {
        // ★ 优化前先落库：⑥ 发布校验读的是 DB 草稿，刚填写/生成的 barcode、VAT 等
        //   若只停留在本地 state，会被误报缺失（表单有值、校验报缺）。
        const presave = await api.updateDraft(draft.id, draft);
        if (!presave?.ok) {
          return toast('当前表单保存失败，请先「保存草稿」再试：' + (presave?.error || '未知错误'));
        }
      }
      const res = await api.listingOptimize(
        productId,
        targetDraftId,
        shopId || 0,
        false
      );
      if (res.ok && res.run_id) {
        setOptimizeRunId(res.run_id);
        startOptimizePolling(res.run_id);
        toast('已启动一键 AI 优化（6 段串行）');
      } else {
        toast('启动优化失败：' + (res.error || '未知错误'));
      }
    } catch (e) {
      toast('启动优化出错：' + (e.message || e));
    }
  };

  /** 单段重试：只重跑指定段，随后重新轮询。 */
  const handleRerunStage = async (stage) => {
    if (!optimizeRunId) return;
    try {
      const res = await api.rerunOptimizeStage(optimizeRunId, stage);
      if (res.ok) {
        setOptimizeStages(res.stages || {});
        startOptimizePolling(optimizeRunId);
        const label = OPTIMIZE_STAGE_LABELS.find((s) => s.key === stage)?.label || stage;
        toast(`已重试「${label}」`);
      } else {
        toast('重试失败：' + (res.error || '未知错误'));
      }
    } catch (e) {
      toast('重试出错：' + (e.message || e));
    }
  };

  /** 同步等待一次优化 run 跑完（含 ⑤⑥），返回最终 stages；超时返回 null。 */
  const waitOptimizeDone = async (runId, maxMs = 180000) => {
    const start = Date.now();
    while (Date.now() - start < maxMs) {
      try {
        const res = await api.getOptimizeRun(runId);
        if (res?.ok && res.run) {
          const stages = res.run.stages || {};
          setOptimizeStages(stages);
          const readiness = stages?.validate?.output?.publish_readiness;
          if (readiness) setPublishReadiness(readiness);
          if (isOptimizeRunFinished(stages)) return stages;
        }
      } catch (e) {
        console.warn('[ProductEditor] 等待优化完成失败', e);
      }
      // eslint-disable-next-line no-await-in-loop
      await new Promise((r) => setTimeout(r, 4000));
    }
    return null;
  };

  /**
   * 类目详情查询：`GET /api/ozon/catalog/lookup`（统一类目目录）。
   *
   * 复合键 `(cid, typeId)`：type_id 在新表不是主键，旧实现按单个 id 查
   * `ozon_description_categories`（生产库 0 行）必然 not found。
   *
   * 缓存策略：
   * - 成功 → 永久缓存 name + 完整 category 对象；
   * - 失败 / 异常 → 只记入 failedSetRef（本次渲染内防重），下次 effect 仍可重查。
   */
  const loadCategoryName = useCallback(async (cid, typeId) => {
    const c = Number(cid) || 0;
    const t = Number(typeId) || 0;
    if (c <= 0) return '';
    const key = `${c}-${t}`;
    if (categoryNameCacheRef.current.has(key)) {
      return categoryNameCacheRef.current.get(key);
    }
    if (failedSetRef.current.has(key)) return ''; // 本次渲染内防重
    setCategoryPending((prev) => ({ ...prev, [key]: true }));
    try {
      const res = await api.getCatalogLookup({ cid: c, type_id: t });
      const cat = res?.ok ? (res.category || res.categories?.[0]) : null;
      if (cat) {
        categoryCacheRef.current.set(key, cat);
        const name = cat.category_name_zh || cat.category_name || cat.name_zh || cat.name_ru || '';
        categoryNameCacheRef.current.set(key, name);
        setCategoryNames((prev) => ({ ...prev, [key]: name }));
        setCategoryMap((prev) => ({ ...prev, [key]: cat }));
        return name;
      }
      failedSetRef.current.add(key);
      setCategoryMap((prev) => ({ ...prev, [key]: null })); // 标记为 not found
      return '';
    } catch {
      failedSetRef.current.add(key);
      return '';
    } finally {
      setCategoryPending((prev) => {
        if (!prev[key]) return prev;
        const next = { ...prev };
        delete next[key];
        return next;
      });
    }
  }, []);

  // 加载 draft 时查询类目详情（复合键 cid + type_id）。
  useEffect(() => {
    if (!draft) return;
    failedSetRef.current = new Set(); // 每次 ID 变化时重置失败集合，允许重查
    const cid = Number(draft.description_category_id) || 0;
    const tid = Number(draft.type_id) || 0;
    if (cid > 0) loadCategoryName(cid, tid);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [draft?.description_category_id, draft?.type_id]);

  // 轮询定时器清理（防内存泄漏）。
  useEffect(() => {
    return () => {
      if (optimizeTimerRef.current) clearInterval(optimizeTimerRef.current);
    };
  }, []);



  /**
   * 将采集到的描述回填到草稿描述框。
   */
  const applyCollectedDescription = () => {
    const desc = collectedDescription || '';
    if (!desc) return toast('暂无采集描述可回填');
    updateDraft('description', desc);
    toast('已回填采集描述');
  };

  /**
   * 将采集图片加入草稿图库。
   */
  const addCollectedImage = (url) => {
    setDraft((prev) => {
      if (!prev) return null;
      const imgs = safeJsonArray(prev.images);
      if (imgs.includes(url)) return prev;
      const next = [...imgs, url];
      return { ...prev, images: next, primary_image: prev.primary_image || url };
    });
    toast('已加入草稿图库');
  };

  /**
   * AI 优化标题。
   */
  const handleOptimizeTitle = async () => {
    setAiBusy(true);
    const res = await api.optimizeText(productId, 'title', {
      original: draft?.name || product?.title || '',
      category: product?.category_name || '',
      attributes: product?.attributes || [],
    });
    setAiBusy(false);
    if (res?.ok) {
      updateDraft('name', res.result);
      toast('标题已优化');
    } else {
      toast('标题优化失败：' + (res?.error || ''));
    }
  };

  /**
   * AI 优化描述。
   */
  const handleOptimizeDescription = async () => {
    setAiBusy(true);
    const res = await api.optimizeText(productId, 'description', {
      original: draft?.description || product?.description || '',
      category: product?.category_name || '',
      title: draft?.name || product?.title || '',
    });
    setAiBusy(false);
    if (res?.ok) {
      updateDraft('description', res.result);
      toast('描述已优化');
    } else {
      toast('描述优化失败：' + (res?.error || ''));
    }
  };

  /**
   * AI 处理图片：生成/翻译/替换。
   * 使用系统内置提示词，参考图为用户自选的 3 张图片（采集图/货源图）。
   */
  const BUILTIN_IMAGE_PROMPTS = {
    generate:
      '基于参考图，生成一张高质量、适合 Ozon 平台的商品主图。保持商品主体清晰完整，背景简洁明亮，突出商品核心卖点，整体风格符合俄罗斯市场审美。只返回商品主图，不要添加任何文字、水印或边框。',
    replace:
      '保持参考图中的商品主体完全不变，将背景替换为适合 Ozon 销售的简约室内/生活场景，光线明亮自然，不遮挡商品主体。不要添加任何文字、水印或边框。',
    translate:
      '将参考图中的非俄语文字（如中文/英文标签、说明文字）翻译或替换为俄语，保持整体设计风格、排版和商品主体不变，适合 Ozon 俄罗斯市场。不要添加额外装饰或水印。',
  };

  const handleEditImage = async (mode) => {
    const refs = selectedRefImages.length ? selectedRefImages : allAvailableImages.slice(0, 3);
    if (refs.length === 0) return toast('请先选择至少一张参考图片');
    if (refs.length < 3) return toast('建议选择 3 张参考图以获得更稳定的效果');
    setAiBusy(true);
    const res = await api.editImage({
      product_id: productId,
      mode,
      image_urls: refs.slice(0, 3),
      reference_image_urls: refs.slice(0, 3),
      prompt: BUILTIN_IMAGE_PROMPTS[mode] || '',
      count: 2,
    });
    setAiBusy(false);
    if (res?.ok) {
      setGeneratedImages(res.urls || []);
      toast(`已生成 ${res.urls?.length || 0} 张图片`);
    } else {
      toast('图片处理失败：' + (res?.error || ''));
    }
  };

  /**
   * 将 AI 生成的图片追加到草稿图库。
   */
  const addGeneratedImage = (url) => {
    setDraft((prev) => {
      if (!prev) return null;
      const imgs = safeJsonArray(prev.images);
      if (imgs.includes(url)) return prev;
      const next = [...imgs, url];
      return { ...prev, images: next, primary_image: prev.primary_image || url };
    });
  };

  /**
   * 切换 AI 图片工具的参考图选中状态（最多 3 张）。
   */
  const toggleRefImage = useCallback((url) => {
    setSelectedRefImages((prev) => {
      if (prev.includes(url)) return prev.filter((u) => u !== url);
      if (prev.length >= 3) return prev;
      return [...prev, url];
    });
  }, []);

  /**
   * 移除草稿中的某张图片。
   */
  const removeImage = (url) => {
    setDraft((prev) => {
      if (!prev) return null;
      const imgs = safeJsonArray(prev.images).filter((u) => u !== url);
      return {
        ...prev,
        images: imgs,
        primary_image: prev.primary_image === url ? imgs[0] || '' : prev.primary_image,
      };
    });
  };

  /**
   * 设置主图。
   */
  const setPrimaryImage = (url) => {
    updateDraft('primary_image', url);
  };

  /**
   * 类目自动推荐。
   */
  const handleRecommendCategory = async () => {
    if (!product?.category_name) return toast('商品缺少类目信息');
    setAiBusy(true);
    try {
      // 用商品完整上下文（而非仅父类目名）调用「上下文叶子级推荐」，
      // 让 AI 在已同步类目树的候选集中挑选带 type_id 的叶子类目。
      const product_info = {
        title: product.title,
        description: product.description,
        category_name: product.category_name,
        name: product.title,
        images: product.images,
        brand: product.brand,
      };
      const vision_json = product.vision || {};
      const res = await api.recommendCategoryContextual(product_info, vision_json);
      if (res?.ok && Array.isArray(res.candidates) && res.candidates.length > 0) {
        const cand = res.candidates[0];
        const cid = Number(cand.description_category_id) || 0;
        const tid = Number(cand.type_id) || 0;
        updateDraft('description_category_id', cid);
        updateDraft('type_id', tid);
        // ★ 主动预热新 ID 的类目详情（不等 useEffect 时序）
        const cn = cid > 0 ? await loadCategoryName(cid, tid) : '';
        const conf = Math.round((cand.confidence || 0) * 100);
        setRecommendInfo({ cid, confidence: cand.confidence || 0 });
        if (cn) {
          toast(`已推荐类目：${cn}${conf ? ' · 置信度 ' + conf + '%' : ''}`);
        } else {
          toast(`已推荐类目：${cid || '未返回类目'}`);
        }
      } else {
        const errMsg = res?.error || '';
        if (errMsg.includes('同步类目') || errMsg.includes('请先同步')) {
          toast('请到设置页同步类目');
        } else {
          toast(errMsg || '类目推荐失败');
        }
        // AI 推荐失败 → 自动打开手动选择降级入口
        setShowCategoryTree(true);
      }
    } catch (e) {
      toast('类目推荐出错：' + (e.message || e));
      // 异常（超时/网络错误）同样降级为手动选择
      setShowCategoryTree(true);
    } finally {
      setAiBusy(false);
    }
  };

  /**
   * 手动选择分类回调：把选中的 category_id / type_id 回写到草稿。
   */
  const handleCategoryTreeSelect = ({ categoryId, typeId, typeIds }) => {
    const cid = Number(categoryId) || 0;
    const tid = Number(typeId) || 0;
    // 先清掉旧的「匹配俄语类目」结果卡片，避免它继续显示错误的 cid 误导用户
    // （实测：手动选择成功后旧匹配卡片仍在，用户以为没填充）。
    setRuCategoryMatch(null);
    updateDraft('description_category_id', cid);
    updateDraft('type_id', tid);
    if (cid > 0) loadCategoryName(cid, tid);
    setShowCategoryTree(false);
    const multi = Array.isArray(typeIds) && typeIds.length > 1;
    toast(
      `已手动选择类目：cid=${cid}, type_id=${tid}` +
        (multi ? `（该类目有 ${typeIds.length} 个 type_id，请核对）` : '')
    );
  };

  /**
   * 同步类目：调统一同步端点（设置页是主入口，这里是编辑页的便捷入口）。
   * 成功后清掉「未找到」的缓存标记并重新查询当前类目。
   */
  const handleSyncCategory = async () => {
    if (catSyncing) return;
    setCatSyncing(true);
    try {
      const r = await api.syncCatalog({ source: 'seller_api', with_attributes: false });
      if (r?.ok) {
        toast(`类目同步完成（${r.tree_nodes ?? 0} 个节点）`);
        // 清缓存后重查，让红条立刻变成正常类目卡片
        const cid = Number(draft?.description_category_id) || 0;
        const tid = Number(draft?.type_id) || 0;
        const key = `${cid}-${tid}`;
        failedSetRef.current.delete(key);
        categoryNameCacheRef.current.delete(key);
        categoryCacheRef.current.delete(key);
        setCategoryMap((prev) => {
          const next = { ...prev };
          delete next[key];
          return next;
        });
        if (cid > 0) loadCategoryName(cid, tid);
      } else {
        toast('类目同步失败：' + (r?.error || '未知错误'));
      }
    } catch (e) {
      toast('类目同步出错：' + (e.message || e));
    } finally {
      setCatSyncing(false);
    }
  };

  /**
   * 渲染类目卡片（复合键 cid + type_id）。
   * state：loading（请求中）/ empty（未查询）/ error（查不到）/ ok（成功）。
   * @param {number} cid description_category_id（<=0 返回 null 不渲染）
   * @param {number} typeId type_id
   * @param {number} confidencePct 置信度百分比（0 表示不展示）
   */
  const renderCategoryCard = (cid, typeId, confidencePct) => {
    const c = Number(cid) || 0;
    if (c <= 0) return null;
    const t = Number(typeId) || 0;
    const key = `${c}-${t}`;
    const cat = categoryMap[key];
    const pending = Boolean(categoryPending[key]);
    let state = 'empty';
    if (pending) state = 'loading';
    else if (cat === null) state = 'error';
    else if (cat) state = 'ok';

    return (
      <div className={`pe-cat-card pe-cat-card--${state}`} key={`cat-${key}`}>
        {state === 'loading' && (
          <>
            <span className="pe-cat-spinner" />
            <span className="pe-cat-empty">加载中…</span>
          </>
        )}
        {state === 'empty' && <span className="pe-cat-empty">尚未查询</span>}
        {state === 'error' && (
          <>
            <span className="pe-cat-err">类目未找到，请先同步类目</span>
            <button type="button" className="btn xs" onClick={handleSyncCategory} disabled={catSyncing}>
              <Icon name="refresh" size={13} /> {catSyncing ? '同步中…' : '同步类目'}
            </button>
            <button type="button" className="btn xs" onClick={() => setShowCategoryTree(true)}>
              <Icon name="tag" size={13} /> 手动选择
            </button>
          </>
        )}
        {state === 'ok' && cat && (
          <div className="pe-cat-content">
            <div className="pe-cat-path">
              <Icon name="tag" size={13} className="pe-cat-path-icon" />
              {renderCategoryPath(cat)}
            </div>
            <div className="pe-cat-zh">{cat.category_name_zh || cat.name_zh || ''}</div>
            {(cat.category_name || cat.name_ru) && (
              <div className="pe-cat-ru">{cat.category_name || cat.name_ru}</div>
            )}
            <div className="pe-cat-meta">
              ID {c}
              {t > 0 ? ` · type_id ${t}` : ''}
              {confidencePct > 0 ? ` · 置信度 ${confidencePct}%` : ''}
            </div>
          </div>
        )}
      </div>
    );
  };

  /**
   * 路径面包屑：优先用后端算好的 display_path，其次 path_zh / path_ru。
   */
  const renderCategoryPath = (cat) => {
    const raw =
      cat?.display_path || cat?.path_zh || cat?.path_ru || cat?.category_name_zh || cat?.name_zh || '';
    const segs = String(raw)
      .split(/[/›>]/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (!segs.length) return null;
    if (segs.length === 1) {
      return <strong className="pe-cat-path-last">{segs[0]}</strong>;
    }
    return (
      <>
        {segs.slice(0, -1).map((s, i) => (
          <span key={i} className="pe-cat-path-seg">
            {s}
            <span className="pe-cat-path-sep"> / </span>
          </span>
        ))}
        <strong className="pe-cat-path-last">{segs[segs.length - 1]}</strong>
      </>
    );
  };

  /**
   * 通用保存逻辑：将 currentDraft 写入后端。
   * 成功后重新加载后端最新状态，同时保留用户当前内存中的编辑（防止延迟覆盖）。
   */
  const persistDraft = async (currentDraft) => {
    if (!currentDraft?.id) return { ok: false, error: '草稿 ID 缺失' };
    setSaving(true);
    try {
      const res = await api.updateDraft(currentDraft.id, currentDraft);
      if (res?.ok) {
        toast('草稿已保存');
        const d = await api.getDraft(currentDraft.id);
        if (d?.ok && d.draft) {
          setDraft((prev) => {
            if (!prev) return d.draft;
            // 后端数据打底，当前内存编辑优先，避免保存后表单被旧值覆盖。
            const merged = { ...d.draft, ...prev };
            merged.id = d.draft.id;
            merged.status = d.draft.status;
            merged.error_message = d.draft.error_message;
            merged.ozon_task_id = d.draft.ozon_task_id;
            merged.created_at = d.draft.created_at;
            merged.updated_at = d.draft.updated_at;
            return merged;
          });
        }
        return { ok: true };
      }
      toast('保存失败：' + (res?.error || ''));
      return { ok: false, error: res?.error };
    } finally {
      setSaving(false);
    }
  };

  /**
   * 生成并保存草稿。
   * 「生成并保存草稿」按钮专用：一次性完成草稿创建/复用 + 当前表单写入数据库。
   * 返回合并后的 draft 对象（含 id），便于后续提交使用。
   */
  const handleGenerateAndSave = async () => {
    if (!shopId) {
      toast('请先在下方选择目标店铺');
      return null;
    }
    setSaving(true);
    try {
      // 1. 生成或复用草稿
      const r = await api.generateDrafts([productId], shopId);
      if (!r?.ok || !r.draft_ids?.length) {
        toast('生成草稿失败：' + (r?.error || '未知错误'));
        return null;
      }
      const draftId = r.draft_ids[0];
      const d = await api.getDraft(draftId);
      if (!d?.ok || !d.draft) {
        toast('加载草稿失败：' + (d?.error || '未知错误'));
        return null;
      }
      // 2. 合并：以当前表单内容为准，后端补充缺失字段与元信息
      const hadDraft = Boolean(draft?.id);
      const currentSnapshot = draft;
      const nextDraft = mergeBackendDraft(d.draft, currentSnapshot, hadDraft);
      nextDraft.id = draftId;
      // 3. 直接保存当前表单内容
      const res = await api.updateDraft(draftId, nextDraft);
      if (res?.ok) {
        setDraft(nextDraft);
        toast('已生成并保存草稿');
        return nextDraft;
      }
      toast('保存失败：' + (res?.error || ''));
      return null;
    } finally {
      setSaving(false);
    }
  };

  /**
   * 保存草稿。
   * 已有 draft id 时直接保存；否则走「生成并保存」一体化流程。
   */
  const handleSave = async () => {
    if (draft?.id) {
      await persistDraft(draft);
    } else {
      await handleGenerateAndSave();
    }
  };

  /**
   * 提交到 Ozon（D3 一键补全并发布）。
   *
   * 流程：
   * 1. 确保草稿已保存；
   * 2. 若 ⑤⑥（补全商业 / 发布校验）段未跑完或缺失 → 触发一键 AI 优化（6 段）并同步等待完成；
   * 3. 读取发布就绪度 `publish_readiness`，未通过则阻断并展示缺失/复核清单；
   * 4. 通过则调用 `completeAndPublish` → 一键补全 + 发布，返回 task_id。
   */
  const handleSubmit = async () => {
    let currentDraft = draft;
    if (!currentDraft?.id) {
      currentDraft = await handleGenerateAndSave();
    }
    if (!currentDraft?.id) return toast('暂无草稿，请先生成草稿');
    // 提交前先把当前表单内容保存一次
    const saveRes = await persistDraft(currentDraft);
    if (!saveRes.ok) return;

    setSaving(true);
    try {
      // 2) 确保 ⑤⑥ 段已跑完（缺则启动一键 AI 优化并等待完成）。
      const stagesReady =
        optimizeRunId &&
        optimizeStages &&
        isOptimizeRunFinished(optimizeStages) &&
        ['success', 'partial'].includes(optimizeStages.complete?.status) &&
        ['success', 'partial'].includes(optimizeStages.validate?.status);

      let stages = stagesReady ? optimizeStages : null;
      if (!stages) {
        const res = await api.listingOptimize(
          productId,
          currentDraft.id,
          shopId || 0,
          false
        );
        if (!res?.ok || !res.run_id) {
          return toast('启动一键优化失败：' + (res?.error || '未知错误'));
        }
        setOptimizeRunId(res.run_id);
        startOptimizePolling(res.run_id);
        toast('已启动一键 AI 优化（6 段串行），完成后自动发布');
        stages = await waitOptimizeDone(res.run_id);
      }
      if (!stages) return toast('优化超时，请稍后重试');

      // 3) 读取发布就绪度（优先本次 run，其次既有状态）。
      const readiness = stages?.validate?.output?.publish_readiness || publishReadiness;
      setPublishReadiness(readiness || null);

      // 校验未通过 → 阻断发布，展示缺失/复核清单（E3 本地优先）。
      if (!readiness?.ok) {
        toast('本地校验未通过，请先完善缺失必填项');
        return;
      }

      // 4) 通过 → 一键补全并发布。
      const pub = await api.completeAndPublish(currentDraft.id, shopId || 0);
      if (pub?.ok) {
        toast(`发布成功${pub.task_id ? '，task_id: ' + pub.task_id : ''}`);
        const d = await api.getDraft(currentDraft.id);
        if (d?.ok && d.draft) setDraft((prev) => (prev ? { ...prev, ...d.draft } : d.draft));
      } else if (pub?.blocked) {
        setPublishReadiness(pub.publish_readiness || readiness || null);
        toast('发布前校验未通过，请先完善缺失必填项');
      } else {
        toast('发布失败：' + (pub?.error || ''));
      }
    } finally {
      setSaving(false);
    }
  };

  const toggleSection = (key) => {
    setCollapsedSections((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  // ── 渲染辅助 ──

  if (loading) {
    return (
      <div className="pe">
        <div className="pe-empty">
          <div className="pe-spinner" />
          <div>加载商品数据中…</div>
        </div>
      </div>
    );
  }

  if (!product && !isEdit) {
    return (
      <div className="pe">
        <div className="pe-empty">
          商品不存在或已被删除
          <div>
            <button type="button" className="btn" onClick={onBack}>返回采集箱</button>
          </div>
        </div>
      </div>
    );
  }

  // 编辑模式下商品（采集表）可能缺失，这里做空安全处理，避免渲染参考侧栏时崩溃。
  const productImages = product ? safeJsonArray(product.images) : [];
  const referenceImages = product ? safeJsonArray(product.reference_image_urls) : [];
  const draftImages = draft ? safeJsonArray(draft.images) : [];
  const dims = safeDimensions(draft?.dimensions);
  const pkgDims = safeDimensions(draft?.package_dimensions);
  const tags = Array.isArray(draft?.subject_tags) ? draft.subject_tags : [];
  const variants = Array.isArray(draft?.variants) ? draft.variants : [];
  // 商品属性优先取草稿侧（会真正提交给 Ozon 的那份）；
  // collected_products.attributes 全项目无写入点（恒为 []），只在草稿缺失时兜底。
  const draftAttributes = safeJsonArray(draft?.attributes);
  const attributes = draftAttributes.length
    ? draftAttributes
    : (product ? safeJsonArray(product.attributes) : []);
  // 详情页采集到的全部特性（中文键 + 值）。后端 characteristics_map 展开后挂在
  // product.characteristics_all —— 这些值此前一直躺在库里没进表单，这里做只读展示，
  // 已精确映射的部分会同时出现在上方表单字段里，其余的供人工参考手动补。
  const collectedAttrs = product ? safeJsonArray(product.characteristics_all) : [];
  const enrichmentJob = enrichmentData?.job || null;
  // “采集描述”仅展示 Ozon 详情探针采集到的描述，不回退到货源（1688）描述，避免混淆。
  const collectedDescription = enrichmentJob?.description || '';
  // 纯图型描述：正文只有图片时文本为空，图存在 rich_description 里，单独渲染。
  const collectedDescriptionImages = collectedRichImages(
    product?.rich_description || product?.description_images
  );
  // Ozon 详情探针抓取的图片优先；若 enrichment 未运行/无图，回退到商品自身图片
  const enrichmentImages = safeJsonArray(enrichmentJob?.images_json);
  const collectedImages = enrichmentImages.length ? enrichmentImages : productImages;
  // Ozon 详情探针抓取的商品主视频（与图片分离，Ozon 主图接口只接受图片）。
  const enrichmentVideos = safeJsonArray(enrichmentJob?.videos_json);

  /**
   * AI 图片工具可选参考图：采集图 + 货源参考图 + 商品自身图，去重。
   * 注意：此变量须在早期 return 之后计算，因此不能使用 useMemo 等 Hook。
   */
  const allAvailableImages = Array.from(
    new Set([...productImages, ...referenceImages, ...collectedImages])
  );

  /**
   * 左侧目录项定义，与中间表单 section id 一一对应。
   */
  // 顺序与下方 .pe-form 各 section 的 CSS order 一一对应（见 ProductEditor.css）。
  // 调整顺序时两处需同步修改。
  const outlineItems = [
    { id: 'main', label: '主要信息' },
    { id: 'variants', label: '变体设置' },
    { id: 'attrs', label: '产品属性' },
    { id: 'pricing', label: '类目与价格' },
    { id: 'ozon-attrs', label: 'Ozon 属性' },
    { id: 'complex-attrs', label: '复合属性' },
    { id: 'params', label: '属性参数' },
    { id: 'collected-images', label: '采集图片' },
    { id: 'collected-videos', label: '采集视频' },
    { id: 'draft-images', label: '草稿图库' },
    { id: 'ai-visual', label: 'AI 视觉生图' },
    { id: 'other', label: '其它' },
  ];

  const requiredProgress = computeRequiredProgress(draft);

  // Hero「上架完整度」：以**草稿**为准（12 个 v3 硬必填 + 4 个 meta 项），
  // 不用 collection completeness（那个查的是 collected_products 原始采集字段，
  // weight_kg/dimensions 这类 1688 常缺字段会把分数钉死在 50，AI 优化结果完全
  // 反映不出来）。
  const heroMetaChecks = [
    { key: 'model_name', label: '型号名称', ok: Boolean((draft?.model_name || '').trim()) },
    {
      key: 'subject_tags',
      label: '主题标签',
      ok: Array.isArray(draft?.subject_tags) && draft.subject_tags.length > 0,
    },
    { key: 'description', label: '简介 / 描述', ok: Boolean(asText(draft?.description).trim()) },
    {
      key: 'bullets',
      label: '要点',
      ok: Array.isArray(draft?.bullets) && draft.bullets.length > 0,
    },
  ];
  const heroTotal = requiredProgress.total + heroMetaChecks.length;
  const heroDone = requiredProgress.done + heroMetaChecks.filter((c) => c.ok).length;
  const score = heroTotal > 0 ? Math.round((heroDone / heroTotal) * 100) : 0;
  const heroReady = requiredProgress.pct === 100;
  const heroMissing = [...requiredProgress.missing, ...heroMetaChecks.filter((c) => !c.ok).map((c) => c.label)];

  return (
    <div className="pe" ref={rootRef} data-mode={mode}>
      {/* 顶部滚动进度条 */}
      <div className="pe-scroll-progress" aria-hidden="true">
        <i style={{ width: `${scrollPct}%` }} />
      </div>

      {/* 顶部子导航栏：返回、标题、自动保存指示 */}
      <div className="pe-subbar">
        <button type="button" className="pe-back" onClick={onBack}>
          <span className="pe-back-ico"><Icon name="chevronLeft" size={14} /></span> 返回采集箱
        </button>
        <div className="pe-subbar-title" title={product.title || '未命名商品'}>
          {product.title || '未命名商品'}
        </div>
        <div className="pe-spacer" />
        <div className={`pe-autosave ${autosaveText === '编辑中…' ? 'editing' : ''}`}>
          <span className="dot" />
          <span>{autosaveText}</span>
        </div>
      </div>

      {/* 跟卖可行性强提示：纯本土/非中国发货且无跨境跟卖卖家 */}
      {(draft?.follow_warning || draft?.extra_data?.follow_warning) && (
        <div className="pe-follow-warning" role="alert">
          <b>跟卖风险提示：</b>
          {draft?.follow_warning || draft?.extra_data?.follow_warning}
        </div>
      )}

      {/* S2 库存下发失败提示（上架成功但库存未下发 → 商品可能不可售） */}
      {(draft?.stock_error || draft?.extra_data?.stock_error) && (
        <div className="pe-follow-warning" role="alert" style={{ borderLeftColor: 'var(--color-danger)' }}>
          <b>库存未下发：</b>
          {draft?.stock_error || draft?.extra_data?.stock_error}
          <span style={{ marginLeft: 8, fontSize: 12 }}>（商品可能已上架但前台不可售，请检查下方库存配置）</span>
        </div>
      )}

      {/* 上次发布被 Ozon 拒的字段级错误（S1：发布后回写 extra_data，无需手动同步反馈） */}
      {(draft?.last_import_errors || draft?.extra_data?.last_import_errors) && (() => {
        const err = draft?.last_import_errors || draft?.extra_data?.last_import_errors;
        const items = Array.isArray(err?.errors) ? err.errors : [];
        return (
          <div className="pe-follow-warning" role="alert" style={{ borderLeftColor: 'var(--color-danger)' }}>
            <b>上次发布未成功（Ozon 反馈{err?.checked_at ? ` · ${err.checked_at}` : ''}）：</b>
            <ul style={{ margin: '6px 0 0', paddingLeft: 18 }}>
              {items.map((e, i) => {
                const field = e?.field || e?.code || '';
                const attr = e?.attribute_id || e?.attribute || '';
                const meta = [field && `字段 ${field}`, attr && `属性ID ${attr}`].filter(Boolean).join(' · ');
                return <li key={i}>{meta && <span style={{ color: 'var(--warning)', marginRight: 6 }}>[{meta}]</span>}{e?.message || JSON.stringify(e)}</li>;
              })}
              {items.length === 0 && <li>{err?.status || '未知错误'}</li>}
            </ul>
          </div>
        );
      })()}

      {/* Hero 头部卡片 */}
      <div className="pe-hero">
        <div className="pe-hero-inner">
          <div className="pe-hero-main">
            <div
              className="pe-hero-thumb"
              onClick={() => productImages[0] && setPreviewImage(productImages[0])}
              style={productImages[0] ? { cursor: 'zoom-in' } : undefined}
            >
              {productImages[0] ? (
                <SafeImage src={productImages[0]} alt="" />
              ) : (
                <span className="pe-hero-thumb-fallback"><Icon name="package" size={28} /></span>
              )}
            </div>
            <div className="pe-hero-text">
              <h1>{product.title || '未命名商品'}</h1>
              <p>编辑并校验 Ozon 上架信息，所有字段约束与 ImportProductsV3 接口保持一致。</p>
              <div className="pe-hero-chips">
                <span className="pe-hero-chip"><i>SKU</i>{product.sku || '—'}</span>
                <span className="pe-hero-chip"><i>类目</i>{product.category_name || '—'}</span>
                {draft?.brand && <span className="pe-hero-chip"><i>品牌</i>{draft.brand}</span>}
                <span className="pe-hero-chip"><i>店铺</i>{shops.find((s) => s.id === shopId)?.name || '未选择'}</span>
              </div>
              <ReviewInsights loading={reviewSummaryLoading} summary={reviewSummary} />
            </div>
          </div>
          <div className="pe-hero-compl">
            <div className="pe-compl-ring" style={{ '--score': String(score) }}>
              <span>{score}</span>
            </div>
            <div className="pe-compl-meta">
              <div className="pe-compl-label">上架完整度</div>
              {heroReady ? (
                <span className="badge done"><Icon name="check" size={11} /> 可上架</span>
              ) : (
                <span className="badge pending">待完善</span>
              )}
            </div>
          </div>
        </div>
      </div>

      {/* 一键 AI 优化（P4：4 段编排进度 + 单段重试） */}
      <div className="pe-optimize">
        <div className="pe-optimize-head">
          <span className="pe-optimize-title"><Icon name="trendingUp" size={14} /> 一键 AI 优化</span>
          {!optimizeRunId && (
            <button
              type="button"
              className="btn sm pe-ai-btn"
              onClick={handleListingOptimize}
              disabled={!product || optimizePolling}
            >
              开始优化
            </button>
          )}
          {optimizeRunId && (
            <span className="pe-optimize-runid" title={optimizeRunId}>
              run: {optimizeRunId.slice(0, 8)}…
            </span>
          )}
        </div>
        {optimizeRunId && (
          <div className="pe-optimize-stages">
            {OPTIMIZE_STAGE_LABELS.map(({ key, label }) => {
              const info = optimizeStages?.[key];
              const status = info?.status || 'pending';
              return (
                <div key={key} className={`pe-opt-chip pe-opt-chip-${status}`} title={info?.error || ''}>
                  <span className="pe-opt-chip-dot">
                    {status === 'in_progress' ? (
                      <span className="pe-spinner pe-spinner-xs" />
                    ) : status === 'success' ? (
                      <Icon name="check" size={12} />
                    ) : status === 'partial' ? (
                      <span className="pe-opt-warn">⚠</span>
                    ) : status === 'failed' ? (
                      <Icon name="x" size={12} />
                    ) : null}
                  </span>
                  <span className="pe-opt-chip-label">{label}</span>
                  {status === 'failed' && (
                    <button
                      type="button"
                      className="pe-opt-retry"
                      onClick={() => handleRerunStage(key)}
                    >
                      重试
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        )}
        {optimizeRunId && optimizeStages && isOptimizeRunFinished(optimizeStages) && (
          <div className="pe-optimize-done">
            {Object.values(optimizeStages).filter((s) => s?.status === 'success').length} 段成功，
            {Object.values(optimizeStages).filter((s) => s?.status === 'failed').length} 段失败
          </div>
        )}
        {/* 发布就绪度：校验未通过 → 缺失清单；通过但含默认字段 → 复核徽标（C3） */}
        {publishReadiness && !publishReadiness.ok && (
          <div className="pe-readiness-panel pe-readiness-blocked">
            <div className="pe-readiness-title">发布前校验未通过，请先完善以下项：</div>
            {publishReadiness.missing_required?.length > 0 && (
              <div className="pe-readiness-group">
                <span className="pe-readiness-tag pe-readiness-tag-req">缺失必填</span>
                <ul className="pe-readiness-list">
                  {publishReadiness.missing_required.map((f) => <li key={f}>{f}</li>)}
                </ul>
              </div>
            )}
            {publishReadiness.missing_important?.length > 0 && (
              <div className="pe-readiness-group">
                <span className="pe-readiness-tag pe-readiness-tag-imp">缺失重要项</span>
                <ul className="pe-readiness-list">
                  {publishReadiness.missing_important.map((f) => <li key={f}>{f}</li>)}
                </ul>
              </div>
            )}
          </div>
        )}
        {publishReadiness && publishReadiness.ok && publishReadiness.review_needed?.length > 0 && (
          <div className="pe-readiness-panel pe-readiness-review">
            <div className="pe-readiness-title">以下字段由系统默认填充，建议发布前人工复核：</div>
            <div className="pe-review-badges">
              {publishReadiness.review_needed.map((f) => (
                <span key={f} className="pe-review-badge">{f}</span>
              ))}
            </div>
          </div>
        )}

        {/* S2 库存配置：商品级初始库存，发布成功后按此下发（留空则用店铺默认库存） */}
        <div className="pe-readiness-panel" style={{ marginTop: 12 }}>
          <div className="pe-readiness-title">发布库存（上架成功后下发到 Ozon 仓库）</div>
          <div style={{ display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', marginTop: 8 }}>
            <label style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
              <span style={{ fontSize: 13 }}>仓库</span>
              <select
                value={draft?.warehouse_id ?? ''}
                onChange={(e) => setDraft((d) => ({ ...d, warehouse_id: e.target.value ? Number(e.target.value) : undefined }))}
                style={{ maxWidth: 200 }}
              >
                <option value="">店铺默认</option>
                {warehouses.map((w) => (
                  <option key={w.warehouse_id ?? w.id} value={w.warehouse_id ?? w.id}>
                    {w.name || w.warehouse_id || w.id}
                  </option>
                ))}
              </select>
            </label>
            <label style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
              <span style={{ fontSize: 13 }}>初始库存</span>
              <input
                type="number"
                min="0"
                value={draft?.initial_stock ?? ''}
                placeholder="留空用店铺默认"
                onChange={(e) => setDraft((d) => ({ ...d, initial_stock: e.target.value === '' ? undefined : Number(e.target.value) }))}
                style={{ width: 140 }}
              />
            </label>
            <span style={{ fontSize: 12, color: 'var(--muted)' }}>
              FBS/rFBS 新品默认 0 库存前台不可售，建议设置 &gt; 0
            </span>
          </div>
        </div>
      </div>

      {/* 草稿状态横幅 */}
      {draft?.id && (
        <div className={`pe-status pe-status-${draft.status}`}>
          <span className="pe-status-dot" />
          <span>草稿状态：{draft.status || 'pending'}</span>
          {draft.error_message ? <span className="pe-status-msg">· {draft.error_message}</span> : null}
          {draft.ozon_task_id ? <span className="pe-status-msg">· task_id: {draft.ozon_task_id}</span> : null}
        </div>
      )}

      {/* 三栏主体布局 */}
      <div className="pe-body">
        {/* 左侧目录导航 + AI 图片工具 */}
        <aside className="pe-outline">
          {/* 表单分区导航卡片 */}
          <div className="pe-outline-nav">
            <h4>表单分区</h4>
            {outlineItems.map((item, idx) => (
              <a
                key={item.id}
                href={`#${item.id}`}
                className={activeSection === item.id ? 'active' : ''}
                onClick={(e) => {
                  e.preventDefault();
                  const el = document.getElementById(item.id);
                  if (el) el.scrollIntoView({ behavior: 'smooth', block: 'start' });
                }}
              >
                <span className="num">{idx + 1}</span>
                <span className="label">{item.label}</span>
              </a>
            ))}
          </div>

          {/* 以下卡片原位于右侧 rail，现统一移入左侧栏 */}

          {/* 目标店铺选择（与表单同步） */}
          <div className="pe-card">
            <div className="pe-card-h">目标店铺</div>
            <div className="pe-card-b">
              <select
                value={shopId || ''}
                onChange={(e) => setShopId(Number(e.target.value))}
                className="pe-shop-select"
              >
                <option value="">选择店铺</option>
                {shops.map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.name} {s.has_key ? '（已配置）' : '（未配密钥）'}
                  </option>
                ))}
              </select>
              <p className="pe-hint" style={{ marginTop: 8 }}>
                {draft?.id ? `已绑定草稿 #${draft.id}` : '选择店铺后生成上架草稿'}
              </p>
            </div>
          </div>

          {/* 填写进度 */}
          <div className="pe-card">
            <div className="pe-card-h">填写进度</div>
            <div className="pe-card-b">
              <div className="pe-progress-line">
                <span>必填项完成度</span>
                <b>{requiredProgress.pct}%</b>
              </div>
              <div className="pe-progress-bar">
                <i style={{ width: `${requiredProgress.pct}%` }} />
              </div>
              {requiredProgress.missing.length > 0 ? (
                <div className="pe-missing-mini">
                  <span className="pe-missing-label">待完善：</span>
                  {requiredProgress.missing.join('、')}
                </div>
              ) : (
                <p className="pe-hint" style={{ marginTop: 10, color: 'var(--success)' }}>
                  <Icon name="check" size={11} /> 所有必填项已填写
                </p>
              )}
            </div>
          </div>

          {/* 缺失字段提示（与 Hero 上架完整度同源：草稿驱动） */}
          {heroMissing.length > 0 && (
            <div className="pe-card" style={{ borderColor: 'var(--danger-soft)' }}>
              <div className="pe-card-h">缺失字段</div>
              <div className="pe-card-b">
                <ul className="pe-missing">
                  {heroMissing.map((m) => (
                    <li key={m}>{m}</li>
                  ))}
                </ul>
              </div>
            </div>
          )}

          {/* 素材增强面板 */}
          <EnrichmentPanel productId={productId} />

          {/* AI 图片工具卡片（置于左栏最下方） */}
          <div className="pe-outline-ai">
            <AiToolsPanel
              allAvailableImages={allAvailableImages}
              selectedRefImages={selectedRefImages}
              onToggleRefImage={toggleRefImage}
              generatedImages={generatedImages}
              aiBusy={aiBusy}
              onEditImage={handleEditImage}
              onPreview={setPreviewImage}
              onAddGenerated={addGeneratedImage}
            />
          </div>
        </aside>

        {/* 中间表单 */}
        <div className="pe-form">
          {/* 主要信息 */}
          <Section
            title="主要信息"
            id="main"
            icon={<Icon name="package" size={18} />}
            desc="商品核心标识与物流尺寸，提交后名称与 SKU 不可随意修改"
            reqCount="必填 5 项"
            collapsed={Boolean(collapsedSections.main)}
            onToggle={() => toggleSection('main')}
          >
            <div className="pe-grid pe-grid-2">
              <div className="pe-field">
                <label>上架店铺 <span className="pe-required">*</span></label>
                <select value={shopId || ''} onChange={(e) => setShopId(Number(e.target.value))}>
                  <option value="">选择店铺</option>
                  {shops.map((s) => (
                    <option key={s.id} value={s.id}>{s.name}</option>
                  ))}
                </select>
              </div>
              <div className="pe-field">
                <label>产品类目 <span className="pe-required">*</span></label>
                <input
                  type="text"
                  value={draft?.category_name || ''}
                  onChange={(e) => updateDraft('category_name', e.target.value)}
                  placeholder="小百货和配饰 / 服装和鞋类配件 / 干鞋机"
                />
              </div>
            </div>

            <div className="pe-field">
              <label>标题（俄语） <span className="pe-required">*</span></label>
              <div className="pe-input-action">
                <input
                  type="text"
                  value={draft?.name || ''}
                  onChange={(e) => updateDraft('name', e.target.value)}
                  placeholder="Ozon 商品标题"
                />
                <button type="button" className="btn sm pe-ai-btn" onClick={handleOptimizeTitle} disabled={aiBusy}>
                  AI 优化
                </button>
              </div>
            </div>

            <div className="pe-grid pe-grid-2">
              <div className="pe-field">
                <label>offer_id（卖家 SKU） <span className="pe-required">*</span></label>
                <input
                  type="text"
                  value={draft?.offer_id || ''}
                  onChange={(e) => updateDraft('offer_id', e.target.value)}
                  placeholder="offer-1-123"
                />
                <span className="pe-hint">Ozon /v3/product/import 必填，同一店铺内唯一</span>
              </div>
              <div className="pe-field">
                <label>品牌</label>
                <input
                  type="text"
                  value={draft?.brand || ''}
                  onChange={(e) => updateDraft('brand', e.target.value)}
                  placeholder="无品牌"
                />
              </div>
            </div>

            <div className="pe-grid pe-grid-2">
              <div className="pe-field">
                <label>包装重量 <span className="pe-required">*</span></label>
                <div className="pe-unit-input">
                  <input
                    type="number"
                    value={draft?.package_weight_g ?? ''}
                    onChange={(e) => updateDraft('package_weight_g', safeNumber(e.target.value))}
                    placeholder="250"
                  />
                  <span className="pe-unit">g</span>
                </div>
                <span className="pe-hint">Ozon /v3/product/import 必填，单位为克</span>
              </div>
              <div className="pe-field">
                <label>包装尺寸 <span className="pe-required">*</span></label>
                <div className="pe-dims-row">
                  <div className="pe-unit-input">
                    <input
                      type="number"
                      value={pkgDims.length_mm ?? ''}
                      onChange={(e) => updatePackageDim('length_mm', safeNumber(e.target.value))}
                      placeholder="长"
                    />
                    <span className="pe-unit">mm</span>
                  </div>
                  <span className="pe-dims-sep">×</span>
                  <div className="pe-unit-input">
                    <input
                      type="number"
                      value={pkgDims.width_mm ?? ''}
                      onChange={(e) => updatePackageDim('width_mm', safeNumber(e.target.value))}
                      placeholder="宽"
                    />
                    <span className="pe-unit">mm</span>
                  </div>
                  <span className="pe-dims-sep">×</span>
                  <div className="pe-unit-input">
                    <input
                      type="number"
                      value={pkgDims.height_mm ?? ''}
                      onChange={(e) => updatePackageDim('height_mm', safeNumber(e.target.value))}
                      placeholder="高"
                    />
                    <span className="pe-unit">mm</span>
                  </div>
                </div>
                <span className="pe-hint">Ozon /v3/product/import 必填，单位为毫米</span>
              </div>
            </div>
          </Section>

          {/* 产品属性：含描述/属性/评论标签页 */}
          <Section
            title="产品属性"
            id="attrs"
            icon={<Icon name="tag" size={18} />}
            desc="描述、主题标签、要点与富内容，建议用俄语填写以提升转化"
            reqCount="必填 1 项"
            extra={
              <button
                className={`btn xs ${metaFilling ? 'disabled' : 'primary'}`}
                type="button"
                onClick={(e) => {
                  // 按钮位于 section header 内，header 自身绑定了折叠切换，
                  // 这里必须阻止冒泡，否则点击填充会同时折叠面板、看不到填充结果。
                  e.stopPropagation();
                  handleAiFillMeta();
                }}
                disabled={metaFilling || !product}
                title="AI 分析商品信息后自动填充型号、主题标签与分类要点"
                style={{ marginLeft: 8 }}
              >
                {metaFilling ? 'AI 填充中...' : 'AI 一键填充'}
              </button>
            }
            collapsed={Boolean(collapsedSections.attrs)}
            onToggle={() => toggleSection('attrs')}
          >
            <div className="pe-grid pe-grid-2">
              <div className="pe-field">
                <label>型号名称 <span className="pe-required">*</span></label>
                <input
                  type="text"
                  value={draft?.model_name || ''}
                  onChange={(e) => updateDraft('model_name', e.target.value)}
                  placeholder="如 BL-280-BK，或货号 1432504525"
                />
              </div>
              <div className="pe-field">
                <label>条形码</label>
                <div className="pe-input-action">
                  <input
                    ref={barcodeInputRef}
                    type="text"
                    value={draft?.barcode || ''}
                    onChange={(e) => updateDraft('barcode', e.target.value)}
                    placeholder="2005200810996"
                  />
                  <button className="btn sm" onClick={handleGenerateBarcode} type="button">
                    生成
                  </button>
                </div>
              </div>
            </div>

            <div className="pe-field">
              <label>主题标签</label>
              <div className="pe-tags">
                {tags.map((tag) => (
                  <span key={tag} className="pe-tag">
                    #{tag}
                    <button type="button" onClick={() => removeTag(tag)} aria-label="移除">×</button>
                  </span>
                ))}
                <input
                  type="text"
                  value={tagInput}
                  onChange={(e) => setTagInput(e.target.value)}
                  onKeyDown={handleTagKeyDown}
                  placeholder={tags.length ? '输入标签后回车' : '#сушилкадляобуви'}
                />
              </div>
            </div>

            <div className="pe-field pe-desc-field">
              <label>简介 / 描述</label>
              <DescTabs active={descTab} onChange={setDescTab} collectedAttrs={collectedAttrs} />
              <DescPanel
                descTab={descTab}
                draft={draft}
                updateDraft={updateDraft}
                aiBusy={aiBusy}
                handleOptimizeDescription={handleOptimizeDescription}
                collectedDescription={collectedDescription}
                collectedRichImages={collectedDescriptionImages}
                enrichmentLoading={enrichmentLoading}
                loadEnrichment={loadEnrichment}
                applyCollectedDescription={applyCollectedDescription}
                attributes={attributes}
                collectedAttrs={collectedAttrs}
                loadData={loadData}
                setPreviewImage={setPreviewImage}
              />
            </div>

            <div className="pe-field">
              <label>JSON 富内容</label>
              <textarea
                rows={4}
                value={typeof draft?.rich_content === 'string' ? draft.rich_content : JSON.stringify(draft?.rich_content || {}, null, 2)}
                onChange={(e) => updateDraft('rich_content', e.target.value)}
                placeholder='{"content": "..."}'
              />
              {(() => {
                // 2026-11-08：Ozon 会封锁含站外链接 / 热链图的商品详情，编辑时即时提示。
                const audit = auditRichContentText(draft?.rich_content);
                return audit.externalLinks > 0 || audit.foreignImages > 0 ? (
                  <div style={{ color: 'var(--color-danger)', fontSize: 12, marginTop: 6, lineHeight: 1.5 }}>
                    注意：检测到 {audit.externalLinks} 处站外链接、{audit.foreignImages} 处非 Ozon CDN 图片。
                    保存与发布时会自动移除；Ozon 内容审核会封锁含外链或热链图的商品详情，
                    图片请通过编辑器直传。
                  </div>
                ) : null;
              })()}
            </div>

            <div className="pe-field">
              <label>要点（Bullets，每行一条）</label>
              <textarea
                rows={3}
                value={Array.isArray(draft?.bullets) ? draft.bullets.join('\n') : ''}
                onChange={(e) =>
                  updateDraft(
                    'bullets',
                    e.target.value.split('\n').map((s) => s.trim()).filter(Boolean)
                  )
                }
                placeholder="卖点1\n卖点2\n卖点3"
              />
            </div>
          </Section>

          {/* 属性参数 */}
          <Section
            title="属性参数"
            id="params"
            icon={<Icon name="sliders" size={18} />}
            desc="保修、材料、年龄限制等补充参数，按类目要求选填"
            extra={
              <button
                className={`btn xs ${paramsFilling ? 'disabled' : 'primary'}`}
                type="button"
                onClick={(e) => {
                  // 按钮位于 section header 内，header 自身绑定了折叠切换，
                  // 这里必须阻止冒泡，否则点击填充会同时折叠面板、看不到填充结果。
                  e.stopPropagation();
                  handleAiFillParams();
                }}
                disabled={paramsFilling || !product}
                title="AI 根据商品信息自动推断并填充属性参数"
                style={{ marginLeft: 8 }}
              >
                {paramsFilling ? 'AI 填充中...' : 'AI 一键填充'}
              </button>
            }
            collapsed={Boolean(collapsedSections.params)}
            onToggle={() => toggleSection('params')}
          >
            <div className="pe-grid pe-grid-3">
              <div className="pe-field">
                <label>目标受众</label>
                <select
                  value={draft?.target_audience || ''}
                  onChange={(e) => updateDraft('target_audience', e.target.value)}
                >
                  <option value="">请选择</option>
                  <option value="成人">成人</option>
                  <option value="儿童">儿童</option>
                  <option value="通用">通用</option>
                </select>
              </div>
              <div className="pe-field">
                <label>保质期（天）</label>
                <input
                  type="number"
                  value={draft?.shelf_life_days ?? ''}
                  onChange={(e) => updateDraft('shelf_life_days', safeNumber(e.target.value))}
                />
              </div>
              <div className="pe-field">
                <label>保修期</label>
                <input
                  type="text"
                  value={draft?.warranty_period || ''}
                  onChange={(e) => updateDraft('warranty_period', e.target.value)}
                  placeholder="12 个月"
                />
              </div>
            </div>

            <div className="pe-grid pe-grid-2">
              <div className="pe-field">
                <label>配置</label>
                <input
                  type="text"
                  value={draft?.configuration || ''}
                  onChange={(e) => updateDraft('configuration', e.target.value)}
                />
              </div>
              <div className="pe-field">
                <label>Ozon 视频</label>
                <input
                  type="text"
                  value={draft?.ozon_video || ''}
                  onChange={(e) => updateDraft('ozon_video', e.target.value)}
                  placeholder="视频中的产品"
                />
              </div>
            </div>

            <div className="pe-grid pe-grid-2">
              <div className="pe-field">
                <label>PDF 文件名称</label>
                <input
                  type="text"
                  value={draft?.pdf_file_name || ''}
                  onChange={(e) => updateDraft('pdf_file_name', e.target.value)}
                />
              </div>
              <div className="pe-field">
                <label>PDF 文件</label>
                <input
                  type="text"
                  value={draft?.pdf_file || ''}
                  onChange={(e) => updateDraft('pdf_file', e.target.value)}
                  placeholder="PDF URL"
                />
              </div>
            </div>

            <div className="pe-field">
              <label>欧亚经济联盟对外经济活动商品命名代码（ТН ВЭД）</label>
              <input
                type="text"
                value={draft?.tnved_code || ''}
                onChange={(e) => updateDraft('tnved_code', e.target.value)}
                placeholder="8543708000 - 具有单独功能的电气机械和设备..."
              />
            </div>

            <div className="pe-grid pe-grid-4">
              <div className="pe-field">
                <label>商品重量（g）</label>
                <input
                  type="number"
                  value={draft?.product_weight_g ?? ''}
                  onChange={(e) => updateDraft('product_weight_g', safeNumber(e.target.value))}
                  placeholder="300"
                />
              </div>
              <div className="pe-field">
                <label>单包商品数量</label>
                <input
                  type="number"
                  value={draft?.items_per_package ?? ''}
                  onChange={(e) => updateDraft('items_per_package', safeNumber(e.target.value))}
                />
              </div>
              <div className="pe-field">
                <label>原厂包装数量</label>
                <input
                  type="number"
                  value={draft?.original_factory_quantity ?? ''}
                  onChange={(e) => updateDraft('original_factory_quantity', safeNumber(e.target.value))}
                  placeholder="1"
                />
              </div>
              <div className="pe-field">
                <label>产品在 UEI 中的数量</label>
                <input
                  type="number"
                  value={draft?.uei_quantity ?? ''}
                  onChange={(e) => updateDraft('uei_quantity', safeNumber(e.target.value))}
                />
              </div>
            </div>

            <div className="pe-grid pe-grid-3">
              <div className="pe-field">
                <label>分组名称</label>
                <input
                  type="text"
                  value={draft?.group_name || ''}
                  onChange={(e) => updateDraft('group_name', e.target.value)}
                />
              </div>
              <div className="pe-field">
                <label>材料</label>
                <input
                  type="text"
                  value={draft?.material || ''}
                  onChange={(e) => updateDraft('material', e.target.value)}
                />
              </div>
              <div className="pe-field">
                <label>用紫外线</label>
                <select
                  value={draft?.uv_feature || ''}
                  onChange={(e) => updateDraft('uv_feature', e.target.value)}
                >
                  <option value="">请选择</option>
                  <option value="是">是</option>
                  <option value="否">否</option>
                </select>
              </div>
            </div>

            <div className="pe-grid pe-grid-4">
              <div className="pe-field">
                <label>儿童最小年龄</label>
                <input
                  type="number"
                  value={draft?.child_min_age ?? ''}
                  onChange={(e) => updateDraft('child_min_age', safeNumber(e.target.value))}
                />
              </div>
              <div className="pe-field">
                <label>儿童最大年龄</label>
                <input
                  type="number"
                  value={draft?.child_max_age ?? ''}
                  onChange={(e) => updateDraft('child_max_age', safeNumber(e.target.value))}
                />
              </div>
              <div className="pe-field">
                <label>制造国</label>
                <input
                  type="text"
                  value={draft?.country_of_origin || ''}
                  onChange={(e) => updateDraft('country_of_origin', e.target.value)}
                />
              </div>
              <div className="pe-field">
                <label>危险等级</label>
                <select
                  value={draft?.dangerous_goods_class || ''}
                  onChange={(e) => updateDraft('dangerous_goods_class', e.target.value)}
                >
                  <option value="">请选择</option>
                  <option value="不危险">不危险</option>
                  <option value="危险">危险</option>
                </select>
              </div>
            </div>
          </Section>

          {/* 类目与价格 */}
          <Section
            title="类目与价格"
            id="pricing"
            icon={<Icon name="trendingUp" size={18} />}
            desc="类目 ID、售价、VAT 等直接影响 Ozon 上架结果的核心字段"
            reqCount="必填 5 项"
            collapsed={Boolean(collapsedSections.pricing)}
            onToggle={() => toggleSection('pricing')}
          >
            <div className="pe-inline pe-cat-inline">
              <div className="pe-field">
                <label>description_category_id <span className="pe-required">*</span></label>
                <input
                  type="number"
                  value={draft?.description_category_id || ''}
                  onChange={(e) => updateDraft('description_category_id', Number(e.target.value) || 0)}
                  placeholder="17054869"
                />
                <span className="pe-cat-name">
                  {categoryNames[`${Number(draft?.description_category_id) || 0}-${Number(draft?.type_id) || 0}`] || '—'}
                </span>
              </div>
              <div className="pe-field">
                <label>type_id <span className="pe-required">*</span></label>
                <input
                  type="number"
                  value={draft?.type_id || ''}
                  onChange={(e) => updateDraft('type_id', Number(e.target.value) || 0)}
                  placeholder="AI 推荐后自动填充"
                />
                <span className="pe-cat-name">
                  {categoryNames[`${Number(draft?.description_category_id) || 0}-${Number(draft?.type_id) || 0}`] || '—'}
                </span>
              </div>
              <button
                type="button"
                className="btn sm pe-ai-btn"
                onClick={handleRecommendCategory}
                disabled={aiBusy}
              >
                {aiBusy && <span className="pe-ai-spinner" />}
                {aiBusy ? '推荐中…' : 'AI 推荐类目'}
              </button>
              {/* 手动选择类目：常驻入口，不再只在类目查询失败时作为降级按钮出现 */}
              <button
                type="button"
                className="btn sm pe-ai-btn"
                onClick={() => setShowCategoryTree(true)}
                title="从类目树手动选择 description_category_id / type_id"
              >
                <Icon name="tag" size={13} /> 手动选择类目
              </button>
              <button
                type="button"
                className="btn sm pe-ai-btn"
                onClick={handleMatchRuCategory}
                disabled={ruCatMatching}
                title="用采集的俄语类目/面包屑匹配卖家后台类目（词干 + AI）"
              >
                {ruCatMatching ? '匹配中…' : '匹配俄语类目'}
              </button>
            </div>
            {ruCategoryMatch ? (
              <div className="pe-ru-cat-card">
                <span className={`pe-attr-badge ${ruCategoryMatch.method === 'need_manual' ? 'warn' : 'ok'}`}>
                  {ruCategoryMatch.method === 'direct' ? '直通'
                    : ruCategoryMatch.method === 'need_manual' ? '本地匹配·待核对'
                    : ruCategoryMatch.method === 'manual' ? '人工' : 'AI'}
                </span>
                <span>
                  cid {ruCategoryMatch.cid} · type_id {ruCategoryMatch.type_id || 0}
                  {ruCategoryMatch.name_ru ? ` · ${ruCategoryMatch.name_ru}` : ''}
                </span>
                {ruCategoryMatch.path_ru ? <span className="pe-muted"> · {ruCategoryMatch.path_ru}</span> : null}
                {Array.isArray(ruCategoryMatch.type_ids) && ruCategoryMatch.type_ids.length > 1 && (
                  <span className="pe-muted">
                    {' '}· 该类目有 {ruCategoryMatch.type_ids.length} 个 type_id：
                    {ruCategoryMatch.type_ids.join(' / ')}（当前取 {ruCategoryMatch.type_id}，请核对）
                  </span>
                )}
                {typeof ruCategoryMatch.score === 'number' && (
                  <span className="pe-muted"> · 匹配分 {ruCategoryMatch.score.toFixed(2)}</span>
                )}
              </div>
            ) : null}
            {/* 采集参考：竞品 PDP 自带的站点类目路径与 hashtag 标签。
                类目 id 用的是 Ozon 站点命名空间（≠ Seller description_category_id），
                因此只作「该往哪个类目填」的指引，不直接写入上面的输入框。 */}
            {(safeJsonArray(product?.ozon_category_path).length > 0 ||
              safeJsonArray(product?.hashtags).length > 0) && (
              <div className="pe-collect-ref">
                {safeJsonArray(product?.ozon_category_path).length > 0 && (
                  <div className="pe-collect-row">
                    <span className="pe-collect-label">采集类目</span>
                    <span className="pe-collect-value">
                      {safeJsonArray(product.ozon_category_path).join(' › ')}
                      {Number(product?.ozon_category_site_id) > 0 && (
                        <span className="pe-collect-id">
                          站点 id {product.ozon_category_site_id}
                        </span>
                      )}
                    </span>
                  </div>
                )}
                {safeJsonArray(product?.hashtags).length > 0 && (
                  <div className="pe-collect-row">
                    <span className="pe-collect-label">采集标签</span>
                    <span className="pe-collect-tags">
                      {safeJsonArray(product.hashtags).map((t) => (
                        <span key={t} className="pe-tag-chip">#{t}</span>
                      ))}
                    </span>
                  </div>
                )}
              </div>
            )}
            {/* 类目卡片：路径面包屑 + 双语 + ID + 置信度（复合键 cid + type_id 一张） */}
            <div className="pe-cat-cards">
              {renderCategoryCard(
                Number(draft?.description_category_id) || 0,
                Number(draft?.type_id) || 0,
                recommendInfo && recommendInfo.cid === (Number(draft?.description_category_id) || 0)
                  ? Math.round((recommendInfo.confidence || 0) * 100)
                  : 0
              )}
            </div>
            <div className="pe-inline">
              <div className="pe-field">
                <label>售价（{currencySymbol(draft?.currency_code)}） <span className="pe-required">*</span></label>
                <input
                  type="number"
                  step="0.01"
                  value={draft?.price ?? ''}
                  onChange={(e) => updateDraft('price', safeNumber(e.target.value))}
                />
              </div>
              <div className="pe-field">
                <label>划线价（{currencySymbol(draft?.currency_code)}）</label>
                <input
                  type="number"
                  step="0.01"
                  value={draft?.old_price ?? ''}
                  onChange={(e) => updateDraft('old_price', safeNumber(e.target.value))}
                  placeholder="促销划线价"
                />
              </div>
              <div className="pe-field">
                <label>货币</label>
                <input
                  type="text"
                  value={draft?.currency_code || 'RUB'}
                  onChange={(e) => updateDraft('currency_code', e.target.value)}
                />
              </div>
              <div className="pe-field">
                <label>VAT（%） <span className="pe-required">*</span></label>
                <select
                  value={draft?.vat ?? '0'}
                  onChange={(e) => updateDraft('vat', safeNumber(e.target.value))}
                >
                  <option value="">请选择</option>
                  <option value={0}>0%</option>
                  <option value={10}>10%</option>
                  <option value={20}>20%</option>
                </select>
              </div>
            </div>

            {/* 建议定价：按目标净利率反推售价（含进口 VAT 18.03%，仅供参考） */}
            <div className="pe-field" style={{ marginTop: 8 }}>
              <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
                <label style={{ margin: 0 }}>目标净利率(%)</label>
                <input
                  type="number"
                  step="0.1"
                  style={{ width: 90 }}
                  value={suggestMarginPct}
                  onChange={(e) => setSuggestMarginPct(e.target.value)}
                />
                <button
                  type="button"
                  className="btn xs pe-ai-btn"
                  onClick={handleSuggestPrice}
                  disabled={suggestBusy || !product}
                >
                  {suggestBusy ? '测算中…' : '按目标净利率反推建议售价'}
                </button>
                <span className="pe-hint">含进口 VAT 18.03%；建议价仅供参考，采用后写入上方售价（₽）</span>
              </div>
              {suggestResult?.ok && (
                <div className="pe-ru-cat-card" style={{ marginTop: 8, display: 'block' }}>
                  <div>建议售价（人民币）：<b>{moneyCny(suggestResult.suggested_price)}</b></div>
                  <div>卢布参考：₽{Number(suggestResult.suggested_price_rub).toFixed(2)}</div>
                  <div>
                    区间：{suggestResult.band} · 服务费 {moneyCny(suggestResult.service_fee_cny)}
                  </div>
                  <div>
                    校验净利率：{pct(suggestResult.self_check.achieved_margin)}
                    （目标 {pct(suggestResult.self_check.target_margin)}）
                  </div>
                  <button
                    type="button"
                    className="btn xs primary"
                    style={{ marginTop: 6 }}
                    onClick={() => updateDraft('price', safeNumber(suggestResult.suggested_price_rub))}
                  >
                    采用到售价
                  </button>
                </div>
              )}
              {suggestResult && !suggestResult.ok && (
                <div style={{ color: 'var(--danger)', marginTop: 6 }}>{suggestResult.error}</div>
              )}
            </div>

            <div className="pe-field">
              <label>物流尺寸与重量（长×宽×高 mm / g）</label>
              <div className="pe-dims-row">
                <div className="pe-unit-input">
                  <input
                    type="number"
                    value={dims.length_mm ?? ''}
                    readOnly
                    placeholder="长"
                  />
                  <span className="pe-unit">mm</span>
                </div>
                <span className="pe-dims-sep">×</span>
                <div className="pe-unit-input">
                  <input
                    type="number"
                    value={dims.width_mm ?? ''}
                    readOnly
                    placeholder="宽"
                  />
                  <span className="pe-unit">mm</span>
                </div>
                <span className="pe-dims-sep">×</span>
                <div className="pe-unit-input">
                  <input
                    type="number"
                    value={dims.height_mm ?? ''}
                    readOnly
                    placeholder="高"
                  />
                  <span className="pe-unit">mm</span>
                </div>
                <div className="pe-unit-input">
                  <input
                    type="number"
                    value={dims.weight_g ?? ''}
                    readOnly
                    placeholder="重"
                  />
                  <span className="pe-unit">g</span>
                </div>
              </div>
              <span className="pe-hint">已统一换算为 mm/g 提交给 Ozon，请在「主要信息」中编辑</span>
            </div>
          </Section>

          {/* Ozon 属性（attributes） */}
          <Section
            title="Ozon 属性 (attributes)"
            id="ozon-attrs"
            icon={<Icon name="bookmark" size={18} />}
            desc="对应 Ozon /v3/product/import 的 attributes 字段，id + complex_id + values"
            reqCount="必填 ≥1 项"
            extra={
              <>
                <span className="pe-count">{safeJsonArray(draft?.attributes).length}</span>
                <button
                  className={`btn xs ${attrFilling ? 'disabled' : 'primary'}`}
                  type="button"
                  onClick={(e) => {
                    // 按钮位于 section header 内，header 自身绑定了折叠切换，
                    // 这里必须阻止冒泡，否则点击填充会同时折叠面板、看不到填充结果。
                    e.stopPropagation();
                    handleAiFillAttributes();
                  }}
                  disabled={attrFilling || !product}
                  title="AI 根据商品信息自动识别类目并填充 Ozon 必填属性"
                  style={{ marginLeft: 8 }}
                >
                  {attrFilling ? 'AI 识别中...' : 'AI 智能填充'}
                </button>
                <button
                  className={`btn xs ${libMappingBusy ? 'disabled' : ''}`}
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    handleMapAttributesFromLibrary();
                  }}
                  disabled={libMappingBusy || !product}
                  title="用采集到的俄语特征与卖家后台类目属性库做本地映射 + AI 补缺（Seller API 被封时使用）"
                  style={{ marginLeft: 6 }}
                >
                  {libMappingBusy ? '映射中...' : '属性库映射'}
                </button>
              </>
            }
            collapsed={Boolean(collapsedSections['ozon-attrs'])}
            onToggle={() => toggleSection('ozon-attrs')}
          >
            <p className="pe-muted">
              对应 Ozon /v3/product/import 的 attributes 字段，每条属性包含 id、complex_id 与一个或多个值。
            </p>
            {attrFallbackWarning ? (
              <div className="pe-attr-fallback-banner">
                <span className="pe-attr-fallback-banner-text">{attrFallbackWarning}</span>
                <button
                  type="button"
                  className="btn xs"
                  onClick={() => setAttrFallbackWarning('')}
                  title="关闭提示"
                >
                  知道了
                </button>
              </div>
            ) : null}
            {libMapping ? (
              <div className="pe-lib-map-panel">
                <div className="pe-lib-map-head">
                  <div className="pe-lib-map-meta">
                    <strong>属性库映射结果</strong>
                    {libMapping.category?.cid ? (
                      <span className="pe-muted">
                        {' '}· 类目 {libMapping.category.cid}
                        {libMapping.category.type_id > 0 ? ` / type_id ${libMapping.category.type_id}` : ''}
                        {libMapping.category.name_ru ? ` ${libMapping.category.name_ru}` : ''}
                      </span>
                    ) : null}
                    <span className="pe-muted">
                      {' '}· 规则 {libMapping.stat?.rule || 0} / 精确 {libMapping.stat?.exact || 0} / 模糊 {libMapping.stat?.fuzzy || 0} / AI {libMapping.stat?.ai || 0}
                      {libMapping.stat?.unfilled_required > 0 ? ` / 必填未填 ${libMapping.stat.unfilled_required}` : ''}
                    </span>
                  </div>
                  <div className="pe-lib-map-actions">
                    <label className="pe-lib-map-check">
                      <input
                        type="checkbox"
                        checked={libOnlyRequired}
                        onChange={(e) => setLibOnlyRequired(e.target.checked)}
                      /> 仅看必填
                    </label>
                    <button type="button" className="btn xs primary" onClick={adoptAllLibAttributes}>
                      全部采用
                    </button>
                    <button type="button" className="btn xs" onClick={() => setLibMapping(null)}>
                      关闭
                    </button>
                  </div>
                </div>
                <div className="pe-lib-map-list">
                  {libMapping.attributes
                    .map((a, i) => ({ a, i }))
                    .filter(({ a }) => !libOnlyRequired || a._required)
                    .map(({ a, i }) => (
                      <LibMapRow
                        key={`${libMapping.category?.cid || 0}-${a.id}-${i}`}
                        attr={a}
                        onAdopt={adoptLibAttribute}
                        onIgnore={() => setLibMapping((prev) => ({
                          ...prev,
                          attributes: prev.attributes.filter((_, j) => j !== i),
                        }))}
                      />
                    ))}
                </div>
                <p className="pe-muted" style={{ marginTop: 6 }}>
                  「采用」只写入本地草稿，停手 1.5 秒后自动保存；「忽略」仅从本次候选移除，不影响已采用项。
                </p>
              </div>
            ) : null}
            <div className="pe-ozon-attrs">
              {safeJsonArray(draft?.attributes).map((attr, idx) => (
                <div
                  key={idx}
                  className={`pe-ozon-attr-row${attr._fallback ? ' pe-ozon-attr-row--fallback' : ''}`}
                >
                  <div className="pe-ozon-attr-fields">
                    <div className="pe-field">
                      <label>属性 ID</label>
                      <input
                        type="number"
                        value={attr.id ?? ''}
                        onChange={(e) => updateAttribute(idx, 'id', Number(e.target.value) || 0)}
                        placeholder="85"
                        title={
                          attr._fallback
                            ? '降级模式生成，尚未绑定 Ozon 属性 ID（负数为占位），请手动填入正确 ID 后再提交'
                            : undefined
                        }
                      />
                    </div>
                    <div className="pe-field">
                      <label>complex_id</label>
                      <input
                        type="number"
                        value={attr.complex_id ?? 0}
                        onChange={(e) => updateAttribute(idx, 'complex_id', Number(e.target.value) || 0)}
                        placeholder="0"
                      />
                    </div>
                    <div className="pe-field pe-ozon-attr-values">
                      <label>
                        属性值（每行一个）
                        {attr._fallback ? (
                          <span className="pe-attr-fallback-tag">
                            未映射 · {attr._fallback_name || '未命名属性'}
                          </span>
                        ) : null}
                      </label>
                      <textarea
                        rows={2}
                        value={safeJsonArray(attr.values).map((v) => v.value ?? '').join('\n')}
                        onChange={(e) => updateAttributeValues(idx, e.target.value)}
                        placeholder={attr._fallback ? attr._fallback_name || 'Значение 1' : 'Значение 1'}
                      />
                    </div>
                  </div>
                  <button type="button" className="btn xs danger" onClick={() => removeAttribute(idx)}>
                    删除
                  </button>
                </div>
              ))}
              <button type="button" className="btn sm" onClick={addAttribute}>
                + 添加属性
              </button>
            </div>
          </Section>

          {/* 复合属性（complex_attributes） */}
          <Section
            title="复合属性 (complex_attributes)"
            id="complex-attrs"
            icon={<Icon name="film" size={18} />}
            desc="视频名称 + URL 的复合属性对，用于 Ozon 商品详情页视频展示"
            extra={<span className="pe-count">{Math.floor(safeJsonArray(draft?.complex_attributes).length / 2)}</span>}
            collapsed={Boolean(collapsedSections['complex-attrs'])}
            onToggle={() => toggleSection('complex-attrs')}
          >
            <p className="pe-muted">
              对应 Ozon /v3/product/import 的 complex_attributes 字段，当前支持视频名称 + 视频 URL 的复合属性对。
            </p>
            <p className="pe-muted">
              AI 智能填充仅处理上方普通属性，视频复合属性请点击下方按钮手动添加。
            </p>
            <div className="pe-complex-attrs">
              {(() => {
                const attrs = safeJsonArray(draft?.complex_attributes);
                const videos = [];
                for (let i = 0; i < attrs.length; i += 2) {
                  const nameAttr = attrs[i];
                  const urlAttr = attrs[i + 1];
                  videos.push({
                    nameIdx: i,
                    urlIdx: i + 1,
                    name: nameAttr?.values?.[0]?.value || '',
                    url: urlAttr?.values?.[0]?.value || '',
                  });
                }
                return videos.length === 0 ? (
                  <p className="pe-muted">暂无视频复合属性，点击下方按钮添加。</p>
                ) : (
                  videos.map((v, idx) => (
                    <div key={idx} className="pe-complex-attr-row">
                      <div className="pe-field">
                        <label>视频名称</label>
                        <input
                          type="text"
                          value={v.name}
                          onChange={(e) => updateComplexAttribute(v.nameIdx, 'values', [{ value: e.target.value }])}
                          placeholder="视频中的产品"
                        />
                      </div>
                      <div className="pe-field">
                        <label>视频 URL</label>
                        <input
                          type="text"
                          value={v.url}
                          onChange={(e) => updateComplexAttribute(v.urlIdx, 'values', [{ value: e.target.value }])}
                          placeholder="https://cdn1.ozone.ru/.../my-video.mp4"
                        />
                      </div>
                      <button type="button" className="btn xs danger" onClick={() => removeComplexAttributePair(v.nameIdx)}>
                        删除
                      </button>
                    </div>
                  ))
                );
              })()}
              <button type="button" className="btn sm" onClick={() => addVideoComplexAttribute()}>
                + 添加视频属性
              </button>
            </div>
          </Section>

          {/* P4 AI 视觉 / 卖点图 / 批量改图 */}
          <Section
            title="AI 视觉生图"
            id="ai-visual"
            icon={<Icon name="image" size={18} />}
            desc="视觉卖点分析、俄语卖点图三段链、批量改图（需在设置页开启对应 AI 能力开关）"
            collapsed={Boolean(collapsedSections['ai-visual'])}
            onToggle={() => toggleSection('ai-visual')}
          >
            <div className="pe-ai-visual-actions">
              <button type="button" className="btn sm pe-ai-btn" onClick={handleAiVisionAnalyze}
                disabled={!!aiVisualBusy || allAvailableImages.length === 0}>
                {aiVisualBusy === 'vision' ? '分析中…' : '视觉卖点分析'}
              </button>
              <button type="button" className="btn sm pe-ai-btn" onClick={handleAiSellingPointImage}
                disabled={!!aiVisualBusy || allAvailableImages.length === 0}>
                {aiVisualBusy === 'selling' ? '生成中…' : '一键生成俄语卖点图'}
              </button>
              <button type="button" className="btn sm pe-ai-btn" onClick={handleAiBatchEdit}
                disabled={!!aiVisualBusy || allAvailableImages.length === 0}>
                {aiVisualBusy === 'batch' ? '处理中…' : '批量改图'}
              </button>
            </div>
            {aiVisualError && <p className="pe-ai-visual-error" role="alert">{aiVisualError}</p>}
            {aiVisualResult && (
              <pre className="pe-ai-visual-result">
                {JSON.stringify(aiVisualResult.data, null, 2)}
              </pre>
            )}
            {!aiVisualResult && !aiVisualError && (
              <p className="pe-hint" style={{ marginTop: 8 }}>
                使用采集图 / 草稿图作为参考图。批量改图会逐张处理，部分成功也会返回结果。
              </p>
            )}
          </Section>

          {/* 变体设置 */}
          <Section
            title="变体设置"
            id="variants"
            icon={<Icon name="layers" size={18} />}
            desc="多 SKU / 颜色 / 规格变体，采集源提供多规格时自动填充，亦可手动添加"
            extra={<span className="pe-count">{variants.length}</span>}
            collapsed={Boolean(collapsedSections.variants)}
            onToggle={() => toggleSection('variants')}
          >
            {variants.length === 0 ? (
              <>
                <p className="pe-muted">暂无变体数据。若采集源提供多 SKU，将自动填充。</p>
                <button type="button" className="btn sm" style={{ marginTop: 12 }} onClick={addVariant}>
                  + 手动添加 SKU
                </button>
              </>
            ) : (
              <>
                <div className="pe-table-wrap">
                  <table className="pe-table">
                    <thead>
                      <tr>
                        <th>序号</th>
                        <th>SKU 名称</th>
                        <th>图片</th>
                        <th>货号</th>
                        <th>
                          <span className="pe-th-flex">
                            条形码
                            <button
                              type="button"
                              className="pe-th-btn"
                              title="为所有还没有条码的 SKU 生成 EAN-13 条形码"
                              onClick={handleGenerateAllVariantBarcodes}
                            >
                              一键生成
                            </button>
                          </span>
                        </th>
                        <th>采购价</th>
                        <th>
                          <span className="pe-th-flex">
                            售价
                            <button
                              type="button"
                              className="pe-th-btn"
                              title="把第 1 个 SKU 的售价同步到其余 SKU"
                              onClick={() => handleSyncVariantPrice('price')}
                            >
                              同步首个
                            </button>
                          </span>
                        </th>
                        <th>
                          <span className="pe-th-flex">
                            划线价
                            <button
                              type="button"
                              className="pe-th-btn"
                              title="把第 1 个 SKU 的划线价同步到其余 SKU"
                              onClick={() => handleSyncVariantPrice('old_price')}
                            >
                              同步首个
                            </button>
                          </span>
                        </th>
                        <th>
                          <span className="pe-th-flex">
                            尺寸（长×宽×高 mm）
                            <button
                              type="button"
                              className="pe-th-btn"
                              title="把第 1 个 SKU 的长宽高同步到其余 SKU"
                              onClick={handleSyncVariantSpecs}
                            >
                              同首行
                            </button>
                          </span>
                        </th>
                        <th>
                          <span className="pe-th-flex">
                            重量（g）
                            <button
                              type="button"
                              className="pe-th-btn"
                              title="把第 1 个 SKU 的重量同步到其余 SKU"
                              onClick={handleSyncVariantSpecs}
                            >
                              同首行
                            </button>
                          </span>
                        </th>
                        <th>预计利润（¥ / 毛利率）</th>
                        <th>操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      {variants.map((v, idx) => {
                        const variantProfit = computeVariantProfit(v, product);
                        return (
                          <tr key={idx}>
                            <td>{idx + 1}</td>
                            <td>
                              <input
                                type="text"
                                value={v.sku_name || v.name || ''}
                                onChange={(e) => updateVariant(idx, 'sku_name', e.target.value)}
                                placeholder="如：红色-M"
                              />
                            </td>
                            <td>
                              {/* 横向布局：图片在左，处理下拉 + 更换图片按钮在右 */}
                              <div className="pe-variant-img-cell">
                                <div className="pe-variant-img-thumb-wrap">
                                  {v.image ? (
                                    <SafeImage
                                      src={v.image}
                                      alt=""
                                      className="pe-variant-thumb"
                                      onClick={() => setPreviewImage(v.image)}
                                    />
                                  ) : (
                                    <span className="pe-variant-thumb-empty">—</span>
                                  )}
                                </div>
                                <div className="pe-variant-img-actions">
                                  {/* 主图处理：不处理 / 重绘 / 中转俄 / 英转俄 */}
                                  <select
                                    value={v.image_process || 'none'}
                                    onChange={(e) => updateVariant(idx, 'image_process', e.target.value)}
                                    className="pe-variant-img-select"
                                    title="主图处理方式"
                                    aria-label={`第 ${idx + 1} 个 SKU 主图处理方式`}
                                  >
                                    <option value="none">不处理</option>
                                    <option value="redraw">重绘</option>
                                    <option value="zh2ru">中转俄</option>
                                    <option value="en2ru">英转俄</option>
                                  </select>
                                  {/* 更换图片：点击打开网格选图弹窗 */}
                                  <button
                                    type="button"
                                    className="pe-variant-img-change"
                                    onClick={() => setVariantImagePickerIdx(idx)}
                                    title="从采集/生成的图片中选择一张作为该 SKU 主图"
                                  >
                                    更换图片
                                  </button>
                                </div>
                              </div>
                            </td>
                            <td>
                              <input
                                type="text"
                                value={v.offer_id || v.articul || ''}
                                onChange={(e) => updateVariant(idx, 'offer_id', e.target.value)}
                              />
                            </td>
                            <td>
                              <input
                                type="text"
                                value={v.barcode || ''}
                                onChange={(e) => updateVariant(idx, 'barcode', e.target.value)}
                              />
                            </td>
                            <td>
                              <input
                                type="number"
                                step="0.01"
                                value={v.purchase_price ?? ''}
                                onChange={(e) => updateVariant(idx, 'purchase_price', safeNumber(e.target.value))}
                              />
                            </td>
                            <td>
                              <input
                                type="number"
                                step="0.01"
                                value={v.price ?? ''}
                                onChange={(e) => updateVariant(idx, 'price', safeNumber(e.target.value))}
                              />
                            </td>
                            <td>
                              <input
                                type="number"
                                step="0.01"
                                value={v.old_price ?? ''}
                                onChange={(e) => updateVariant(idx, 'old_price', safeNumber(e.target.value))}
                              />
                            </td>
                            {/* 尺寸：图4样式 长×宽×高(mm)，默认值已在 buildInitialDraft 里从采集尺寸填充 */}
                            <td>
                              <div className="pe-variant-dims">
                                <input
                                  type="number"
                                  min="0"
                                  value={v.length_mm ?? ''}
                                  onChange={(e) => updateVariant(idx, 'length_mm', safeNumber(e.target.value))}
                                  placeholder="长"
                                  title="长 (mm)"
                                />
                                <span>×</span>
                                <input
                                  type="number"
                                  min="0"
                                  value={v.width_mm ?? ''}
                                  onChange={(e) => updateVariant(idx, 'width_mm', safeNumber(e.target.value))}
                                  placeholder="宽"
                                  title="宽 (mm)"
                                />
                                <span>×</span>
                                <input
                                  type="number"
                                  min="0"
                                  value={v.height_mm ?? ''}
                                  onChange={(e) => updateVariant(idx, 'height_mm', safeNumber(e.target.value))}
                                  placeholder="高"
                                  title="高 (mm)"
                                />
                              </div>
                            </td>
                            <td>
                              <input
                                type="number"
                                step="0.01"
                                min="0"
                                value={v.weight_g ?? ''}
                                onChange={(e) => updateVariant(idx, 'weight_g', safeNumber(e.target.value))}
                                placeholder="重量 g"
                                title="重量 (g)"
                              />
                            </td>
                            <td className="num">
                              {variantProfit
                                ? `¥${variantProfit.profit.toFixed(2)} / ${(variantProfit.margin * 100).toFixed(0)}%`
                                : '—'}
                            </td>
                            <td>
                              <button type="button" className="btn xs danger" onClick={() => removeVariant(idx)}>
                                删除
                              </button>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
                <button type="button" className="btn sm" style={{ marginTop: 12 }} onClick={addVariant}>
                  + 继续添加 SKU
                </button>
              </>
            )}
          </Section>

          {/* 素材数据：采集图片（含 enrichment 采集图） */}
          <CollectedImagesSection
            id="collected-images"
            enrichmentImages={enrichmentImages}
            collectedImages={collectedImages}
            draftImages={draftImages}
            addCollectedImage={addCollectedImage}
            enrichmentLoading={enrichmentLoading}
            loadEnrichment={loadEnrichment}
            setPreviewImage={setPreviewImage}
            collapsed={Boolean(collapsedSections['collected-images'])}
            onToggle={() => toggleSection('collected-images')}
          />

          {/* 素材数据：采集视频（Ozon <video-player>） */}
          <CollectedVideosSection
            id="collected-videos"
            enrichmentVideos={enrichmentVideos}
            enrichmentLoading={enrichmentLoading}
            loadEnrichment={loadEnrichment}
            collapsed={Boolean(collapsedSections['collected-videos'])}
            onToggle={() => toggleSection('collected-videos')}
          />

          {/* 草稿图片库 */}
          {draft && (
            <section className="pe-section" id="draft-images">
              <div className="pe-section-head">
                <div className="pe-section-ico" aria-hidden="true"><Icon name="image" size={18} /></div>
                <div className="pe-section-title-wrap">
                  <h3>草稿图片库</h3>
                  <p>已加入草稿的商品图片，首张默认作为主图</p>
                </div>
                <span className="pe-count">{draftImages.length}</span>
              </div>
              <div className="pe-section-body">
              {draftImages.length === 0 && (
                <p className="pe-muted">暂无图片，请从左侧「AI 图片工具」生成或从上方采集图选择。</p>
              )}
              <div className="pe-image-grid">
                {draftImages.map((url, idx) => (
                  <div
                    key={url + idx}
                    className={`pe-image-card ${draft.primary_image === url ? 'is-primary' : ''}`}
                  >
                    <SafeImage src={url} alt="" onClick={() => setPreviewImage(url)} />
                    {draft.primary_image === url && <span className="pe-primary-badge">主图</span>}
                    <div className="pe-image-hover">
                      <button type="button"
                        className="btn xs"
                        onClick={() => setPrimaryImage(url)}
                        disabled={draft.primary_image === url}
                      >
                        {draft.primary_image === url ? '已主图' : '设为主图'}
                      </button>
                      <button type="button" className="btn xs danger" onClick={() => removeImage(url)}>
                        移除
                      </button>
                    </div>
                  </div>
                ))}
              </div>
              </div>
            </section>
          )}

          {/* 其它 */}
          <Section
            title="其它"
            id="other"
            icon={<Icon name="edit" size={18} />}
            desc="货源地址、备注等内部管理信息，不会提交到 Ozon"
          >
            <div className="pe-field">
              <label>货源地址</label>
              <input
                type="text"
                value={draft?.source_address || ''}
                onChange={(e) => updateDraft('source_address', e.target.value)}
                placeholder="请输入货源地址"
              />
            </div>
            <div className="pe-field">
              <label>货源备注</label>
              <textarea
                rows={3}
                value={draft?.source_notes || ''}
                onChange={(e) => updateDraft('source_notes', e.target.value)}
                placeholder="请输入货源备注"
              />
            </div>
          </Section>
        </div>

      </div>

      {/* 常驻底部操作栏：关键操作（生成/保存/提交）始终可访问，不随页面滚动而消失。
         原右栏"操作"卡片已合并到这里，避免在 sticky rail 内被裁切。 */}
      <div className="pe-mobile-actions">
        {!draft?.id && (
          <button type="button" className="btn" onClick={ensureDraft} disabled={saving}>
            {saving ? '生成中…' : '生成上架草稿'}
          </button>
        )}
        <button type="button" className="btn" onClick={draft?.id ? handleSave : handleGenerateAndSave} disabled={saving}>
          {saving ? '保存中…' : (draft?.id ? '保存草稿' : '生成并保存草稿')}
        </button>
        <button type="button" className="btn primary" onClick={handleSubmit} disabled={saving}>
          {saving ? '提交中…' : '提交到 Ozon'}
        </button>
      </div>

      {/* 变体「更换图片」弹窗：网格选择图片（Portal 挂载到 body，避免受表格 overflow 影响） */}
      {variantImagePickerIdx !== null &&
        createPortal(
          <div
            className="pe-img-picker-backdrop"
            onClick={() => setVariantImagePickerIdx(null)}
            role="dialog"
            aria-modal="true"
            aria-label="更换主图"
          >
            <div className="pe-img-picker" onClick={(e) => e.stopPropagation()}>
              <div className="pe-img-picker-head">
                <div>
                  <h3>更换主图</h3>
                  <p>请选择一张图片作为第 {variantImagePickerIdx + 1} 个 SKU 的主图</p>
                </div>
                <button
                  type="button"
                  className="pe-img-picker-close"
                  aria-label="关闭"
                  onClick={() => setVariantImagePickerIdx(null)}
                >
                  ×
                </button>
              </div>
              <div className="pe-img-picker-body">
                {allAvailableImages.length === 0 ? (
                  <p className="pe-muted">暂无可选图片，请先从采集图片或 AI 图片工具添加。</p>
                ) : (
                  <div className="pe-img-picker-grid">
                    {allAvailableImages.map((url, i) => {
                      const isCurrent = (variants[variantImagePickerIdx]?.image || '') === url;
                      return (
                        <button
                          type="button"
                          key={url + i}
                          className={`pe-img-picker-item ${isCurrent ? 'is-current' : ''}`}
                          onClick={() => {
                            setVariantImage(variantImagePickerIdx, url);
                            setVariantImagePickerIdx(null);
                          }}
                          title={isCurrent ? '当前主图' : '点击设为主图'}
                        >
                          <SafeImage src={url} alt="" className="pe-img-picker-thumb" />
                          <span className="pe-img-picker-label">
                            {isCurrent ? '当前主图' : `图片 ${i + 1}`}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>
            </div>
          </div>,
          document.body
        )}

      {/* 全页图片点击放大 Lightbox：使用 Portal 挂载到 body，避免受父级 transform/overflow 影响，确保始终居中 */}
      {previewImage &&
        createPortal(
          <div
            className="pe-lightbox"
            onClick={() => setPreviewImage(null)}
            role="dialog"
            aria-modal="true"
          >
            <button type="button" className="pe-lightbox-close" aria-label="关闭" onClick={() => setPreviewImage(null)}>
              ×
            </button>
            <img
              src={proxyImg(previewImage)}
              alt=""
              onClick={(e) => e.stopPropagation()}
            />
          </div>,
          document.body
        )}

      {/* 类目树手动选择器：顶部常驻入口 / AI 推荐失败自动降级（Portal 挂载到 body） */}
      <CategoryTreeSelector
        visible={showCategoryTree}
        onClose={() => setShowCategoryTree(false)}
        onSelect={handleCategoryTreeSelect}
        currentCategoryId={Number(draft?.description_category_id) || 0}
        currentTypeId={Number(draft?.type_id) || 0}
      />
    </div>
  );
}
