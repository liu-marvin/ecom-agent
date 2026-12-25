//! 素材增强探针常量（JS 源码内联）。
//!
//! 探针在已打开的 Ozon 商品页面（`Collector::run_probe`）上执行，返回结构化 JSON：
//! - detail：`{ ok, images: string[], description: string }`
//! - reviews：`{ ok, reviews: [{ rating, content, time, nickname, video_url }] }`
//! 失败统一 `ok:false` 并带 `reason`（见设计文档探针返回值契约）。
pub const EXTRACT_OZON_DETAIL_JS: &str = include_str!("../shared/js/extract_ozon_detail.js");
pub const EXTRACT_OZON_REVIEWS_JS: &str = include_str!("../shared/js/extract_ozon_reviews.js");
/// 评论「不跳页」探针：在商品页内 fetch 评论页的 composer widgetStates，零导航取评论。
/// 旧探针靠点击「Отзывы」tab，而现网该 tab 是整页链接，会把采集窗口导航到 /reviews/；
/// 本探针是首选通道，失败（`ok:false`）才回退旧探针。
pub const OZON_REVIEWS_API_JS: &str = include_str!("../shared/js/ozon_reviews_api.js");
/// PDP 详情页「结构化商业字段」探针：价格体系（黑标/绿标/钱包价）、卖家、库存、
/// 发货模式、跟卖、销售统计、面包屑、变体、主题标签、富文本描述、视频封面。
/// 由「按需深度采集」在商品详情页执行（区别于上面两个素材类探针）。
pub const EXTRACT_OZON_PDP_FIELDS_JS: &str =
    include_str!("../shared/js/extract_ozon_pdp_fields.js");
/// 列表页补充字段探针：划线价 / 库存文案 / 变体提示。
/// 走 `evaluate` 传入执行，因此改它无需重打包 Electron app（区别于内置在 app 里的
/// `stage1_collect.js`）。
pub const EXTRACT_OZON_LIST_EXTRA_JS: &str =
    include_str!("../shared/js/extract_ozon_list_extra.js");
/// PDP 结构化补全探针：聚合 Ozon widget 状态（`data-state` 内联 + 页面内 fetch composer）
/// 并归一化为品牌 / 图集 / 完整特性 / 描述 / 条码 / 重量尺寸 / 变体 / 主题标签。
/// 与素材类探针互补：它是「Ozon 自己说的字段」，不依赖 CSS 选择器。
pub const OZON_PDP_STRUCT_JS: &str = include_str!("../shared/js/ozon_pdp_struct.js");
/// 「其他卖家的优惠」弹层探针：在已打开的详情页内 fetch `webSellerList` widget，
/// 取全部跟卖报价并按 `iconOrderPlane`/`iconOrderCar` 标记跨境直邮/本地仓。
/// 入库后的深采通道，可刷新/补全列表页首采已写入的报价分布。
pub const OZON_SELLER_OFFERS_JS: &str = include_str!("../shared/js/ozon_seller_offers.js");
/// 列表页毛子 ERP 跟卖报价探针（异步）：按 `[data-mz-widget]` 的 SKU 在页面内
/// fetch 与毛子插件相同的 composer 端点，读 `webSellerList` 的完整 sellers[]。
/// 实证：插件浮层「头像/卖家/地区/SKU/价格↓/评分/评论数」的数据源就是这个端点，
/// 与详情页弹层同源且带官方配送图标，因此首采入库阶段即可算出 P25。
/// 由 `ElectronCollector::enrich_maozi_panel` 经 evaluate 执行后合并进面板 JSON。
pub const MAOZI_FOLLOW_OFFERS_JS: &str = include_str!("../shared/js/maozi_follow_offers.js");
/// 卖家后台类目属性批量抓取探针（ego-lite 已登录页面内 fetch）。
/// Rust 注入 __BATCH__/__COMPANY_ID__/__DICT_LIMIT__ 占位符后经 evaluate 执行。
pub const FETCH_OZON_ATTRS_JS: &str = include_str!("../shared/js/fetch_ozon_attrs.js");
/// 卖家后台类目树抓取探针（ego-lite 已登录页面内 fetch seller-tree）。
/// Rust 注入 __COMPANY_ID__ 后经 evaluate 执行。
pub const FETCH_SELLER_TREE_JS: &str = include_str!("../shared/js/fetch_seller_tree.js");
