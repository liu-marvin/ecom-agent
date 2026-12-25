//! Ozon 原始商品模型与货源状态。
//!
//! `RawOzonItem` 是列表页 / 插件面板 / PDP 三条采集路径汇入的统一结构；
//! `SourceStatus` 标记其在「三级兜底」流程中的补全进度。

use crate::application::offer_stats::FollowOffer;
use crate::domain::Sku;

use super::maozi::MaoziPanelData;
use super::pdp::PdpFields;

/// 货源状态（三级兜底标记，对应 DB 文本 pending/partial/complete）。
/// - `Pending`：Ozon 采集后关键字段（重量恒缺；尺寸/类目若也缺）未补全，等待货源模块。
/// - `Partial`：已运行货源模块但仅部分取得真实值（如拿到采购价/运费但尺寸/重量仍缺）。
/// - `Complete`：货源模块成功补全 采购价 + 运费 + 尺寸(3维) + 重量 全部真实值。

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SourceStatus {
    #[default]
    Pending,
    Partial,
    Complete,
}

/// 毛子 ERP 插件面板的加载状态（按 SKU 粒度，而非页面粒度）。
///
/// 毛子插件是懒加载：widget 容器先渲染、卡片进入视口后才异步填数据。
/// 因此「页面有 widget」不等于「该 SKU 有数据」——必须按 SKU 是否真正
/// 解析到有效面板来判定，才能区分「没加载出来」（应延迟到下一轮再采）
/// 与「加载了但本来没值」（应丢弃）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MaoziPanelState {
    /// 尚未执行面板补全（如未走采集主链路的旁路构造）。
    #[default]
    NotChecked,
    /// 该 SKU 的面板数据没加载出来（页面无 widget，或 widget 渲染了但该 SKU
    /// 仍是占位符 "--"，数据未填充）。应延迟到下一轮滚动（卡片进视口）再采。
    Absent,
    /// 该 SKU 匹配到有效面板数据，可据月销量判定是否入库。
    Present,
}

impl SourceStatus {
    /// 转 DB 存储文本。
    pub fn as_str(&self) -> &'static str {
        match self {
            SourceStatus::Pending => "pending",
            SourceStatus::Partial => "partial",
            SourceStatus::Complete => "complete",
        }
    }

    /// 从 DB 文本解析（未知值统一归为 `Pending`）。
    pub fn from_str(s: &str) -> SourceStatus {
        match s {
            "partial" => SourceStatus::Partial,
            "complete" => SourceStatus::Complete,
            _ => SourceStatus::Pending,
        }
    }
}

/// Ozon 商品（阶段1~4 采集后的完整结构，字段严格对齐文档 §5.1~§5.3）。
/// 注：文档明确「客户端不采集」的运营分析指标（月销量/周周转/广告占比等）一律不在此结构内。
/// 增量：毛子 ERP 插件面板数据（maozi）—— 若页面存在插件注入面板，则解析其中运营指标。
#[derive(Debug, Default)]
pub struct RawOzonItem {
    pub sku: i64,
    /// 商品的多规格 / 多变体 SKU 列表（R3 多 SKU 改造）。Ozon 多规格、TK/Noon 等平台的
    /// 变体结构都汇入此处；采集端未填充时为空，向后兼容单 SKU 入库流程。
    pub skus: Vec<Sku>,
    pub title: String,
    pub url: String,
    pub image: String,
    pub images: Vec<String>,
    pub price: f64,
    pub old_price: f64,
    pub rating: f64,
    pub review_count: i64,
    pub seo_url: String,
    pub has_list_carousel: bool,
    pub follow_lowest: f64,
    pub follow_highest: f64,
    pub follow_sellers: i64,
    /// 首采时从列表页 `webSellerList` 抓到的逐卖家报价（卢布，带配送分类）。
    /// 判定与入库定价共用，避免 p25/p50/mean 在首采阶段恒回退平均天花板。
    pub follow_offers: Vec<FollowOffer>,
    pub weight_kg: f64,
    pub category_id: i64,
    pub description_category_id: i64,
    pub category_name: String,
    pub length_cm: f64,
    pub width_cm: f64,
    pub height_cm: f64,
    pub brand: String,
    pub shipping_mode: String,
    /// 发货区域：`cross_border_cn`（中国跨境直邮）/ `cross_border_other`（其他境外发货）
    /// / `local_ru`（俄罗斯本土）/ `unknown`（未识别）。供采集阶段区域准入过滤与前端徽章使用。
    pub delivery_scope: String,
    /// 发货国家/地区原文（如 "Китай" / "Россия" / "Турция"）。
    pub origin_country: String,
    /// 页面上的发货文案原文（如 "Доставка из Китая" / "Со склада Ozon"）。
    pub delivery_text: String,
    /// 跟卖列表中是否存在中国跨境直邮（✈ iconOrderPlane）报价。
    pub has_cn_cross_border_seller: bool,
    /// 货源状态（G1 三级兜底标记）：Ozon 采集后先置 `Pending`，货源模块回写成功置 `Complete`/`Partial`。
    pub source_status: SourceStatus,
    /// 插件原始贡献溯源（G2 增量）：仅当尺寸/重量来自插件 API 数据时写入真实值，
    /// 否则保持 0（入库时映射为 NULL，与「生效列缺失」严格区分）。
    pub plugin_weight_kg: f64,
    pub plugin_length_cm: f64,
    pub plugin_width_cm: f64,
    pub plugin_height_cm: f64,
    /// 毛子 ERP 插件面板数据（可选）。解析后用于补全类目/品牌/佣金/尺寸/重量/跟卖等字段。
    pub maozi: Option<MaoziPanelData>,
    /// 毛子面板加载状态：区分「没加载出来」与「加载了但没值」，供采集阶段按三态处理。
    pub maozi_panel_state: MaoziPanelState,
    /// PDP 详情页深度采集结果（可选）。由「按需深度采集」填充，承载价格体系、
    /// 卖家、库存、变体等列表页拿不到的字段。
    pub pdp: Option<PdpFields>,
    /// 可售库存。来源优先级：列表页 skuGrid 文案 → PDP `freeRest`。
    /// `-1` 表示未采到，与「真实 0（缺货）」严格区分。
    pub available_stock: i64,
}

impl RawOzonItem {
    /// 三级兜底判定（写库前/货源回写前调用）：
    /// Ozon 详情页能拿到类目(category_name)、尺寸(length/width/height)（实测可行）；
    /// Ozon 永远拿不到重量（Q7）→ 恒待补充。
    /// 规则：
    /// - 重量恒缺 且（尺寸缺失 或 类目缺失）→ `Pending`（关键字段未补全）
    /// - 重量恒缺 但 尺寸+类目齐全 → 至少 `Partial`
    /// - 仅当货源模块补全了 采购价+运费+尺寸(3维)+重量 全部真实值时才 `Complete`（在 `run_source_collection` 回写时置）
    pub fn resolve_source_status(&self) -> SourceStatus {
        let weight_missing = self.weight_kg <= 0.0;
        let dims_missing = self.length_cm <= 0.0 || self.width_cm <= 0.0 || self.height_cm <= 0.0;
        let cat_missing = self.category_name.trim().is_empty();
        if weight_missing && (dims_missing || cat_missing) {
            SourceStatus::Pending
        } else if weight_missing {
            SourceStatus::Partial
        } else {
            // 重量已具备（通常来自货源补全）：至少 Partial，是否 Complete 由回写侧按全字段判定
            SourceStatus::Partial
        }
    }
}
