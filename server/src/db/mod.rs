//! 真实 SQLite 数据层。连接本地文件数据库，所有读写都是真实 SQL。

use rusqlite::Connection;

pub mod connection;
pub mod query;

pub use connection::{data_dir, db, reset_for_test};
pub use query::{
    execute, execute_vals, execute_vals_result, get_one, get_one_vals, list_prompt_overrides,
    query_json, query_vals, query_vals_result,
};

// 测试通道：恢复原单文件模块命名空间，供 tests 的 use super::* 取用。
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use query::to_sql_val;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use rusqlite::types::Value as SqlValue;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use serde_json::Value;

fn ensure_columns(conn: &Connection) {
    // 按表分组补齐历史迭代新增列/表结构；各表迁移相互独立、可重入。
    ensure_tasks_columns(conn);
    ensure_shops_columns(conn);
    ensure_collected_products_columns(conn);
    ensure_product_sources_columns(conn);
    ensure_product_source_attempts_table(conn);
    ensure_enrichment_jobs_columns(conn);
    ensure_enrichment_reviews_columns(conn);
    ensure_listing_drafts_columns(conn);
    ensure_listing_draft_skus_columns(conn);
    ensure_ai_prompt_logs_columns(conn);
    ensure_ozon_category_match_cache(conn);
    ensure_ai_listing_optimization_runs_columns(conn);
    ensure_ozon_feedback_tables(conn);
    ensure_ozon_carriage_tables(conn);
    ensure_product_skus_table(conn);
    ensure_listing_details_table(conn);

    // —— P4：卖点图三段链中间状态 ——
    // 建表语句同时写在 `SCHEMA` 里（新库直接建全），这里再兜一次给旧库；
    // `IF NOT EXISTS` 保证幂等。索引供「按商品查历史卖点图草稿」使用。
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_ai_selling_point_drafts_product \
         ON ai_selling_point_drafts(product_id)",
        [],
    );
}

/// Ozon 反馈回写相关 schema 的列级迁移。
///
/// 建表 DDL 统一放在 `SCHEMA`：`db()` 每次启动都 `execute_batch(SCHEMA)`，
/// `CREATE TABLE IF NOT EXISTS` 会兜住旧库建表，避免两处 DDL 漂移。
/// 此处只补「已存在的 listing_drafts 加列」与 UPSERT 依赖的唯一索引。
fn ensure_ozon_feedback_tables(conn: &Connection) {
    let _ = conn.execute(
        "ALTER TABLE listing_drafts ADD COLUMN ozon_product_id TEXT DEFAULT ''",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE listing_drafts ADD COLUMN ozon_sku TEXT DEFAULT ''",
        [],
    );
    let _ = conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS uq_ozon_feedback_shop_offer \
         ON ozon_product_feedback(shop_id, offer_id)",
        [],
    );
}

/// 为旧库补齐 `product_skus` 表（R3 多 SKU 结构化表，对应 ProductSkuRepository）。
/// 新库通过 SCHEMA 中的 CREATE TABLE IF NOT EXISTS 直接建全；旧库升级时此处兜底。
fn ensure_product_skus_table(conn: &Connection) {
    let _ = conn.execute(
        "CREATE TABLE IF NOT EXISTS product_skus (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          product_id INTEGER NOT NULL,
          sku_id TEXT,
          sku_name TEXT,
          barcode TEXT,
          image TEXT,
          images TEXT,
          purchase_price REAL,
          price REAL,
          old_price REAL,
          color_name TEXT,
          color TEXT,
          size TEXT,
          weight_g REAL,
          length_mm REAL,
          width_mm REAL,
          height_mm REAL,
          stock INTEGER,
          attributes TEXT,
          sort_order INTEGER DEFAULT 0,
          created_at TEXT NOT NULL,
          updated_at TEXT NOT NULL,
          tenant_id TEXT NOT NULL DEFAULT 'local',
          workspace_id TEXT NOT NULL DEFAULT 'default'
        )",
        [],
    );
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_product_skus_product ON product_skus(product_id)",
        [],
    );
}

/// 为旧库补齐 `listing_details` 表（平台详情扩展表，对应 ListingDetailRepository）。
fn ensure_listing_details_table(conn: &Connection) {
    let _ = conn.execute(
        "CREATE TABLE IF NOT EXISTS listing_details (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          product_id INTEGER NOT NULL,
          platform TEXT NOT NULL,
          data TEXT NOT NULL DEFAULT '{}',
          raw TEXT NOT NULL DEFAULT '{}',
          created_at TEXT NOT NULL,
          updated_at TEXT NOT NULL,
          tenant_id TEXT NOT NULL DEFAULT 'local',
          workspace_id TEXT NOT NULL DEFAULT 'default',
          UNIQUE(product_id, platform)
        )",
        [],
    );
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_listing_details_product ON listing_details(product_id)",
        [],
    );
}

/// OGL carriage 发运单本地留痕的幂等索引（建表 DDL 统一在 `SCHEMA`）。
fn ensure_ozon_carriage_tables(conn: &Connection) {
    let _ = conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS uq_ozon_carriages_shop_carriage \
         ON ozon_carriages(shop_id, carriage_id)",
        [],
    );
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_ozon_carriages_shop \
         ON ozon_carriages(shop_id)",
        [],
    );
}

/// 为 `shops` 表补齐「上架成功自动下发的默认仓库 / 初始库存」配置列（幂等）。
fn ensure_shops_columns(conn: &Connection) {
    let _ = conn.execute(
        "ALTER TABLE shops ADD COLUMN default_warehouse_id INTEGER DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE shops ADD COLUMN default_initial_stock INTEGER DEFAULT 0",
        [],
    );
}

/// 为 `tasks` 表补齐历史迭代新增的列与表结构（幂等：已存在时 SQL 报错被忽略）。
fn ensure_tasks_columns(conn: &Connection) {
    let cols = [
        "progress",
        "processed",
        "total",
        "log",
        "error_msg",
        "started_at",
        "finished_at",
    ];
    for c in cols {
        let sql = format!("ALTER TABLE tasks ADD COLUMN {} TEXT DEFAULT ''", c);
        let _ = conn.execute(&sql, []);
    }
    let _ = conn.execute("ALTER TABLE tasks ADD COLUMN progress REAL DEFAULT 0", []);

    let _ = conn.execute(
        "ALTER TABLE tasks ADD COLUMN processed INTEGER DEFAULT 0",
        [],
    );

    let _ = conn.execute("ALTER TABLE tasks ADD COLUMN total INTEGER DEFAULT 0", []);

    // 新建任务页面新增字段：物流商、运输方式、商品重量、类目 ID
    let extra = [
        "logistics_provider",
        "shipping_method",
        "package_weight",
        "category_id",
    ];
    for c in extra {
        let sql = format!("ALTER TABLE tasks ADD COLUMN {} TEXT DEFAULT ''", c);
        let _ = conn.execute(&sql, []);
    }
    let _ = conn.execute(
        "ALTER TABLE tasks ADD COLUMN package_weight REAL DEFAULT 0",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE tasks ADD COLUMN category_id INTEGER DEFAULT 0",
        [],
    );

    // 1688 选品配置与单商品维度字段
    let _ = conn.execute(
        "ALTER TABLE tasks ADD COLUMN source_1688_config TEXT DEFAULT '{}'",
        [],
    );

    // 本次采集是否启用 AI 相关性判定。持久化到任务行，服务重启续采时据此恢复。
    let _ = conn.execute(
        "ALTER TABLE tasks ADD COLUMN enable_ai INTEGER DEFAULT 0",
        [],
    );

    // 选品 v2：多平台标识、策略包固化快照、财务费率快照与漏斗统计。
    let task_text_cols = [
        ("platform", "'ozon'"),
        ("policy_id", "'ozon-balanced-v1'"),
        ("policy_snapshot_json", "'{}'"),
        ("strategy_overrides", "'{}'"),
        ("funnel_stats_json", "'{}'"),
    ];
    for (col, default_val) in task_text_cols {
        let sql = format!(
            "ALTER TABLE tasks ADD COLUMN {} TEXT DEFAULT {}",
            col, default_val
        );
        let _ = conn.execute(&sql, []);
    }
    for col in [
        "return_reserve_rate",
        "fx_buffer_rate",
        "packaging_fee",
        "vat_rate",
    ] {
        let sql = format!("ALTER TABLE tasks ADD COLUMN {} REAL DEFAULT 0", col);
        let _ = conn.execute(&sql, []);
    }
}

/// `collected_products` 历史迭代累积新增的列定义（顺序即执行顺序）。
///
/// 语义约定：`REAL` / `INTEGER` 不带 DEFAULT 即允许 NULL = 未采到；
/// `available_stock` / `follow_count` / `declared_variant_total` 用 -1 表示未采到，
/// 与真实 0 严格区分。
const COLLECTED_PRODUCT_COLUMNS: &[&str] = &[
    // —— 基础维度与列表页字段 ——
    "weight_kg REAL DEFAULT 0",
    "ozon_category_id INTEGER DEFAULT 0",
    "ozon_category_site_id INTEGER DEFAULT 0",
    "ozon_category_path TEXT DEFAULT ''",
    "category_name TEXT DEFAULT ''",
    "length_cm REAL DEFAULT 0",
    "width_cm REAL DEFAULT 0",
    "height_cm REAL DEFAULT 0",
    "ozon_url TEXT DEFAULT ''",
    "sku INTEGER DEFAULT 0",
    "seo_url TEXT DEFAULT ''",
    "old_price REAL DEFAULT 0",
    "rating REAL DEFAULT 0",
    "review_count INTEGER DEFAULT 0",
    "images TEXT DEFAULT '[]'",
    "has_list_carousel INTEGER DEFAULT 0",
    // —— 货源状态与上架引用（G1/G2：三级兜底 + AI 上架） ——
    "source_status TEXT DEFAULT 'pending'",
    "source_freight_price REAL DEFAULT NULL",
    "reference_image_urls TEXT DEFAULT '[]'",
    // —— 插件溯源（G2：毛子 ERP window.pb 原始贡献，未采到写 NULL） ——
    "plugin_weight_kg REAL DEFAULT NULL",
    "plugin_length_cm REAL DEFAULT NULL",
    "plugin_width_cm REAL DEFAULT NULL",
    "plugin_height_cm REAL DEFAULT NULL",
    // —— ERP 面板运营数据（G2：佣金 / 销量 / 广告 / 流量转化） ——
    "maozi_panel_json TEXT DEFAULT ''",
    "rfbs_commission_rates TEXT DEFAULT '[]'",
    "fbp_commission_rates TEXT DEFAULT '[]'",
    "monthly_sales INTEGER DEFAULT 0",
    "monthly_sales_rub REAL DEFAULT 0",
    "monthly_sales_rmb REAL DEFAULT 0",
    "monthly_turnover_pct REAL DEFAULT 0",
    "ad_spend_ratio REAL DEFAULT 0",
    "promotion_days INTEGER DEFAULT 0",
    "promotion_discount_pct REAL DEFAULT 0",
    "promotion_conversion_pct REAL DEFAULT 0",
    "paid_promotion_days INTEGER DEFAULT 0",
    "card_views INTEGER DEFAULT 0",
    "search_views INTEGER DEFAULT 0",
    "card_add_to_cart_rate REAL DEFAULT 0",
    "search_add_to_cart_rate REAL DEFAULT 0",
    "display_conversion_rate REAL DEFAULT 0",
    "product_click_rate REAL DEFAULT 0",
    "return_pickup_fee REAL DEFAULT 0",
    "shelf_time TEXT DEFAULT ''",
    "shipping_mode TEXT DEFAULT ''",
    "delivery_scope TEXT DEFAULT ''",
    "origin_country TEXT DEFAULT ''",
    "description TEXT DEFAULT ''",
    "attributes TEXT DEFAULT '[]'",
    "characteristics TEXT DEFAULT '{}'",
    "updated_at TEXT DEFAULT ''",
    "variants TEXT DEFAULT '[]'",
    // —— PDP 详情页深度采集（按需写入；未采到写 NULL 或 -1） ——
    "black_price REAL",
    "green_price REAL",
    "wallet_price REAL",
    "price_currency TEXT DEFAULT ''",
    "green_price_inferred INTEGER DEFAULT 0",
    "is_available INTEGER DEFAULT -1",
    "seller_name TEXT DEFAULT ''",
    "seller_link TEXT DEFAULT ''",
    "seller_id INTEGER DEFAULT 0",
    "brand TEXT DEFAULT ''",
    "brand_link TEXT DEFAULT ''",
    "brand_id INTEGER DEFAULT 0",
    // 条码：Ozon PDP 不直接暴露 GTIN，只能从特性「Штрихкод / GTIN」取；
    // 命名与 listing_drafts.barcode 对齐，便于 build_draft_payload 直读。
    "barcode TEXT DEFAULT ''",
    "available_stock INTEGER DEFAULT -1",
    "follow_count INTEGER DEFAULT -1",
    "follow_min_price REAL",
    "pdp_sold_count INTEGER",
    "pdp_sold_sum REAL",
    "pdp_gmv_sum REAL",
    "pdp_avg_price REAL",
    "pdp_views INTEGER",
    "pdp_session_count INTEGER",
    "pdp_conv_to_cart REAL",
    "pdp_conv_to_order REAL",
    "pdp_discount REAL",
    "first_list_date TEXT DEFAULT ''",
    "lunch_date TEXT DEFAULT ''",
    "breadcrumbs TEXT DEFAULT '[]'",
    "ozon_variants TEXT DEFAULT '[]'",
    "variant_dimensions TEXT DEFAULT '[]'",
    "declared_variant_total INTEGER DEFAULT -1",
    "hashtags TEXT DEFAULT '[]'",
    "rich_description TEXT DEFAULT ''",
    "rich_text TEXT DEFAULT ''",
    "video_urls TEXT DEFAULT '[]'",
    "video_covers TEXT DEFAULT '[]'",
    // —— 跟卖报价分布与定价口径（2026-11-08 P25 核价）——
    // 全部跟卖报价（含配送分类），一次弹层可拿 200+ 条；只加列不回填旧数据。
    "follow_offers_json TEXT DEFAULT '[]'",
    // 核价用的配送分类：cross_border(中国跨境直邮) / local(本地仓) / all(全部)。
    // 空值按 cross_border 处理（见 offer_stats::ScopeFilter::parse）。
    "pricing_scope TEXT DEFAULT 'cross_border'",
    // 编辑器「采集特性」tab 展示的完整特征表 [{name,value}]（探针采到的全部特性，
    // 含未映射到表单字段的部分）。此前只存在内存里没落库，前端恒空。
    "characteristics_all TEXT DEFAULT '[]'",
    // —— 定价决策与审计（2026-12-15 利润引擎重构）——
    // 定价决策类型：market_ceiling / market_ceiling_below_target / no_ceiling_needs_review / below_breakeven
    "pricing_decision TEXT DEFAULT ''",
    // 定价预警信息（JSON 数组）
    "pricing_warnings TEXT DEFAULT '[]'",
    // 盈亏平衡价（人民币）
    "breakeven_price REAL DEFAULT 0",
    // VAT 税率（默认俄罗斯 NDS 20% → 0.1667）
    "vat_rate REAL DEFAULT 0.1667",
    // —— 选品 v2：真实成交价双口径、退货取消率、蓝海评分与人工否决标记 ——
    "platform TEXT DEFAULT 'ozon'",
    "return_cancel_rate REAL DEFAULT NULL",
    "deal_price_rub REAL DEFAULT NULL",
    "deal_price_cny REAL DEFAULT NULL",
    "deal_price_source TEXT DEFAULT ''",
    "hypothetical_price_cny REAL DEFAULT NULL",
    "hypothetical_profit_cny REAL DEFAULT NULL",
    "hypothetical_margin REAL DEFAULT NULL",
    "blue_ocean_score REAL DEFAULT NULL",
    "blue_ocean_grade TEXT DEFAULT ''",
    "blue_ocean_detail TEXT DEFAULT '{}'",
    "is_manual_override INTEGER DEFAULT 0",
    "manual_override_reason TEXT DEFAULT ''",
    // PDP 类目匹配查询需要的 type_id 列（pdp_field_service/mod.rs 查询 collected_products.type_id）；
    // 旧库升级时通过 ensure_columns 补齐，避免 "no such column: type_id" 导致详情页加载失败。
    "type_id INTEGER DEFAULT 0",
];

/// 为 `collected_products` 表补齐历史迭代新增的列（幂等：已存在时 SQL 报错被忽略）。
fn ensure_collected_products_columns(conn: &Connection) {
    for spec in COLLECTED_PRODUCT_COLUMNS {
        let sql = format!("ALTER TABLE collected_products ADD COLUMN {}", spec);
        let _ = conn.execute(&sql, []);
    }
}

/// 为 `product_sources` 表补齐历史迭代新增的列与表结构（幂等：已存在时 SQL 报错被忽略）。
fn ensure_product_sources_columns(conn: &Connection) {
    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN link TEXT DEFAULT ''",
        [],
    );

    // product_sources：货源侧真实采购价之外的运费/重量/尺寸（下单详情页抽取）
    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN freight_price REAL DEFAULT NULL",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN weight_kg REAL DEFAULT NULL",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN length_cm REAL DEFAULT NULL",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN width_cm REAL DEFAULT NULL",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN height_cm REAL DEFAULT NULL",
        [],
    );

    // 起批数量（MOQ）：1688 详情页新增字段
    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN moq INTEGER DEFAULT 0",
        [],
    );

    // 发货时效文案（如"48小时发货"）：CREATE TABLE 已含该列，但旧库升级漏了这条 ALTER，
    // 导致 INSERT 报 no column named shipping_time、所有 1688 货源入库失败。补上幂等迁移。
    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN shipping_time TEXT DEFAULT ''",
        [],
    );

    // 商品名（product_name）：本 INSERT（insert_source_product）长期引用 product_name 列，
    // 但 CREATE TABLE 与既有 ALTER 均漏建该列，导致 INSERT 报 no column named product_name、
    // 所有 1688 货源入库失败。此处补一条幂等迁移（与 shipping_time 同款处理方式），
    // 保证单行/多行入库均可正常执行。
    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN product_name TEXT DEFAULT ''",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN reference_images TEXT DEFAULT '[]'",
        [],
    );

    // 商品描述与全部商品图片（最多 15 张）：1688 详情页采集增强（设计 §5.2 采集增强），
    // 分别用于 Ozon 上架描述与多图；product_sources 镜像一份便于溯源。
    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN description TEXT DEFAULT ''",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN images TEXT DEFAULT '[]'",
        [],
    );

    // 每个 SKU 的具体价格与起批数（1688 详情页 SKU 表格抽取，JSON 数组）。
    // 与 freight/weight 同等地位，缺失即 '[]'；保证 INSERT 新列不报 no column。
    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN sku_prices TEXT DEFAULT '[]'",
        [],
    );

    // 货源平台标识：只补列，不回填历史行。存量数据由后续采集重新覆盖，
    // 历史行的 platform 保持空字符串（前端展示仍按链接域名兜底）。
    let _ = conn.execute(
        "ALTER TABLE product_sources ADD COLUMN platform TEXT DEFAULT ''",
        [],
    );
}

/// `product_source_attempts` 旧库兜底建表（只建表，不回填历史终态）。
///
/// 存量商品没有终态记录，补齐任务会把它们视为「该平台未采过」并重新采集，
/// 这是预期行为：旧数据不迁移，由新一轮采集写入带平台标识的结果。
fn ensure_product_source_attempts_table(conn: &Connection) {
    let _ = conn.execute(
        "CREATE TABLE IF NOT EXISTS product_source_attempts ( \
           id INTEGER PRIMARY KEY AUTOINCREMENT, \
           product_id INTEGER NOT NULL, \
           platform TEXT NOT NULL, \
           status TEXT NOT NULL, \
           found_count INTEGER DEFAULT 0, \
           reason TEXT DEFAULT '', \
           task_id INTEGER DEFAULT 0, \
           updated_at TEXT DEFAULT '')",
        [],
    );
    let _ = conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_psa_product_platform \
         ON product_source_attempts(product_id, platform)",
        [],
    );
}

/// 为 `enrichment_jobs` 表补齐历史迭代新增的列与表结构（幂等：已存在时 SQL 报错被忽略）。
fn ensure_enrichment_jobs_columns(conn: &Connection) {
    // enrichment_jobs / enrichment_reviews 字段补全（素材增强）。
    // 旧库升级可能遗漏以下列，幂等添加以避免查询/入库失败。
    let _ = conn.execute(
        "ALTER TABLE enrichment_jobs ADD COLUMN images_json TEXT DEFAULT '[]'",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE enrichment_jobs ADD COLUMN videos_json TEXT DEFAULT '[]'",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE enrichment_jobs ADD COLUMN video_count INT DEFAULT 0",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE enrichment_jobs ADD COLUMN characteristics TEXT DEFAULT '{}'",
        [],
    );
}

/// 为 `enrichment_reviews` 表补齐历史迭代新增的列与表结构（幂等：已存在时 SQL 报错被忽略）。
fn ensure_enrichment_reviews_columns(conn: &Connection) {
    let _ = conn.execute(
        "ALTER TABLE enrichment_reviews ADD COLUMN created_at TEXT DEFAULT ''",
        [],
    );
}

/// 为 `listing_drafts` 表补齐历史迭代新增的列与表结构（幂等：已存在时 SQL 报错被忽略）。
fn ensure_listing_drafts_columns(conn: &Connection) {
    // —— Ozon /v3/product/import 必填/常用字段扩展 ——
    // listing_drafts 新增 vat / old_price / barcode / complex_attributes，
    // 与 SCHEMA 保持一致，确保 draft 保存与 Ozon 提交不丢字段。
    let _ = conn.execute(
        "ALTER TABLE listing_drafts ADD COLUMN vat REAL DEFAULT 0",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE listing_drafts ADD COLUMN old_price REAL DEFAULT 0",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE listing_drafts ADD COLUMN barcode TEXT DEFAULT ''",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE listing_drafts ADD COLUMN complex_attributes TEXT DEFAULT '[]'",
        [],
    );

    // listing_drafts 扩展字段兜底：前端表单中除核心字段外的大量属性参数/产品属性/内部备注等字段，
    // 统一序列化到 extra_data JSON，避免每次新增字段都改表结构。
    let _ = conn.execute(
        "ALTER TABLE listing_drafts ADD COLUMN extra_data TEXT DEFAULT '{}'",
        [],
    );
}

/// 为 `listing_draft_skus` 表补齐历史迭代新增的列与表结构（幂等：已存在时 SQL 报错被忽略）。
fn ensure_listing_draft_skus_columns(conn: &Connection) {
    // 多 SKU 支持：上架草稿的变体子表，旧库升级幂等创建。
    let _ = conn.execute(
        "CREATE TABLE IF NOT EXISTS listing_draft_skus (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          draft_id INTEGER NOT NULL,
          sku_name TEXT DEFAULT '',
          offer_id TEXT DEFAULT '',
          barcode TEXT DEFAULT '',
          image TEXT DEFAULT '',
          images TEXT DEFAULT '[]',
          purchase_price REAL DEFAULT 0,
          price REAL DEFAULT 0,
          old_price REAL DEFAULT 0,
          color_name TEXT DEFAULT '',
          color TEXT DEFAULT '',
          size TEXT DEFAULT '',
          weight_g REAL DEFAULT 0,
          length_mm REAL DEFAULT 0,
          width_mm REAL DEFAULT 0,
          height_mm REAL DEFAULT 0,
          attributes TEXT DEFAULT '[]',
          sort_order INTEGER DEFAULT 0,
          created_at TEXT,
          updated_at TEXT,
          FOREIGN KEY (draft_id) REFERENCES listing_drafts(id) ON DELETE CASCADE
        )",
        [],
    );

    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_listing_draft_skus_draft_id ON listing_draft_skus(draft_id)",
        [],
    );
}

/// 为 `ai_prompt_logs` 表补齐历史迭代新增的列与表结构（幂等：已存在时 SQL 报错被忽略）。
fn ensure_ai_prompt_logs_columns(conn: &Connection) {
    // —— P3 可观测：ai_prompt_logs 字段补齐 ——
    // P3 前该表只有 11 列，既查不到「这次调用用的哪条 prompt」，也算不出 token 成本，
    // 更无法把同一业务请求内的多次 AI 调用串成一条链路。以下 6 列由
    // `ai::capability::logging::AiCallLog` 写入，旧库幂等升级（重复执行报错被忽略）。
    let _ = conn.execute(
        "ALTER TABLE ai_prompt_logs ADD COLUMN prompt_id TEXT DEFAULT ''",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE ai_prompt_logs ADD COLUMN capability TEXT DEFAULT ''",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE ai_prompt_logs ADD COLUMN prompt_tokens INTEGER DEFAULT 0",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE ai_prompt_logs ADD COLUMN completion_tokens INTEGER DEFAULT 0",
        [],
    );

    // REAL 而非 INTEGER：成本是美元小数，`to_sql_val` 会把 serde `Number` 的
    // 浮点分支绑定为 REAL，两端类型一致。
    let _ = conn.execute(
        "ALTER TABLE ai_prompt_logs ADD COLUMN estimated_cost REAL DEFAULT 0",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE ai_prompt_logs ADD COLUMN trace_id TEXT DEFAULT ''",
        [],
    );

    // 链路排查高频入口：按 trace_id 聚合一次业务请求内的全部 AI 调用。
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_ai_prompt_logs_trace_id ON ai_prompt_logs(trace_id)",
        [],
    );
}

/// 类目名匹配缓存表（SCHEMA 已含，此处兜底给从未执行 SCHEMA 的旧库；幂等）。
///
/// 旧的两张类目表（`ozon_categories` / `ozon_description_categories`）已废弃，
/// 统一到 `ozon_category_catalog`（见 `persistence/repositories/ozon_category_catalog_repository.rs`）。
/// 匹配缓存仍需要，故保留。
fn ensure_ozon_category_match_cache(conn: &Connection) {
    let _ = conn.execute(
        "CREATE TABLE IF NOT EXISTS ozon_category_match_cache (\
          query_norm TEXT PRIMARY KEY,\
          site_id TEXT DEFAULT '',\
          query_name TEXT DEFAULT '',\
          query_path TEXT DEFAULT '',\
          cid TEXT DEFAULT '',\
          type_id TEXT DEFAULT '',\
          score REAL DEFAULT 0,\
          method TEXT DEFAULT '',\
          candidates_json TEXT DEFAULT '[]',\
          manual_confirmed INTEGER DEFAULT 0,\
          created_at TEXT DEFAULT '',\
          updated_at TEXT DEFAULT ''\
        )",
        [],
    );
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_ocmc_cid ON ozon_category_match_cache(cid)",
        [],
    );
}

/// 为 `ai_listing_optimization_runs` 表补齐历史迭代新增的列与表结构（幂等：已存在时 SQL 报错被忽略）。
fn ensure_ai_listing_optimization_runs_columns(conn: &Connection) {
    // —— P3：一键 AI 优化 run 表（6 段独立持久化，⑤⑥ 商业补全 + 发布校验）——
    // 旧库升级幂等创建（SCHEMA 已含，此处兜底给从未执行 SCHEMA 的旧库）。
    let _ = conn.execute(
        "CREATE TABLE IF NOT EXISTS ai_listing_optimization_runs (\
          run_id TEXT PRIMARY KEY,\
          product_id INTEGER DEFAULT 0,\
          draft_id INTEGER DEFAULT 0,\
          shop_id INTEGER DEFAULT 0,\
          trace_id TEXT DEFAULT '',\
          optimization_strategy TEXT DEFAULT '',\
          vision_status TEXT DEFAULT 'pending',\
          vision_json TEXT DEFAULT '{}',\
          vision_error TEXT DEFAULT '',\
          category_status TEXT DEFAULT 'pending',\
          category_output TEXT DEFAULT '{}',\
          category_error TEXT DEFAULT '',\
          attributes_status TEXT DEFAULT 'pending',\
          attributes_output TEXT DEFAULT '{}',\
          attributes_error TEXT DEFAULT '',\
          params_status TEXT DEFAULT 'pending',\
          params_output TEXT DEFAULT '{}',\
          params_error TEXT DEFAULT '',\
          complete_status TEXT DEFAULT 'pending',\
          complete_output TEXT DEFAULT '{}',\
          complete_error TEXT DEFAULT '',\
          validate_status TEXT DEFAULT 'pending',\
          validate_output TEXT DEFAULT '{}',\
          validate_error TEXT DEFAULT '',\
          created_at TEXT,\
          updated_at TEXT,\
          finished_at TEXT\
        )",
        [],
    );

    // —— 列级幂等迁移：旧库已存在 4 段表时补全 ⑤⑥ 字段（已存在再 ADD 会失败，
    // 用 `let _ =` 兜住不影响主链路）。跑过一次后 `PRAGMA table_info` 可看到 6 段列。
    let _ = conn.execute(
        "ALTER TABLE ai_listing_optimization_runs ADD COLUMN complete_status TEXT DEFAULT 'pending'",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE ai_listing_optimization_runs ADD COLUMN complete_output TEXT DEFAULT '{}'",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE ai_listing_optimization_runs ADD COLUMN complete_error TEXT DEFAULT ''",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE ai_listing_optimization_runs ADD COLUMN validate_status TEXT DEFAULT 'pending'",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE ai_listing_optimization_runs ADD COLUMN validate_output TEXT DEFAULT '{}'",
        [],
    );

    let _ = conn.execute(
        "ALTER TABLE ai_listing_optimization_runs ADD COLUMN validate_error TEXT DEFAULT ''",
        [],
    );

    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_listing_opt_runs_product ON ai_listing_optimization_runs(product_id)",
        [],
    );

    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_listing_opt_runs_draft ON ai_listing_optimization_runs(draft_id)",
        [],
    );

    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_listing_opt_runs_trace ON ai_listing_optimization_runs(trace_id)",
        [],
    );
}

const SCHEMA: &str = r#"
-- Ozon 类目目录统一表：Seller API 同步与 Cookie 同步写**同一张表**，
-- 存储结构完全一致，仅 source 字段区分数据源。
-- 复合主键 (description_category_id, type_id)：同一 cid 可挂多个 type_id。
-- 树字段与属性字段分列 upsert，杜绝「抓属性把类目名清空」的覆盖 bug。
-- 完整 DDL 见 persistence/repositories/ozon_category_catalog_repository.rs。
CREATE TABLE IF NOT EXISTS ozon_category_catalog (
  description_category_id INTEGER NOT NULL,
  type_id INTEGER NOT NULL DEFAULT 0,
  parent_category_id INTEGER NOT NULL DEFAULT 0,
  depth INTEGER NOT NULL DEFAULT 0,
  is_leaf INTEGER NOT NULL DEFAULT 0,
  disabled INTEGER NOT NULL DEFAULT 0,
  name_ru TEXT NOT NULL DEFAULT '',
  name_zh TEXT NOT NULL DEFAULT '',
  path_ru TEXT NOT NULL DEFAULT '',
  path_zh TEXT NOT NULL DEFAULT '',
  attribute_count INTEGER NOT NULL DEFAULT 0,
  attributes_json TEXT NOT NULL DEFAULT '[]',
  attrs_synced_at TEXT NOT NULL DEFAULT '',
  source TEXT NOT NULL DEFAULT '',
  tree_synced_at TEXT NOT NULL DEFAULT '',
  updated_at TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (description_category_id, type_id)
);
CREATE INDEX IF NOT EXISTS idx_catalog_parent ON ozon_category_catalog(parent_category_id);
CREATE INDEX IF NOT EXISTS idx_catalog_type ON ozon_category_catalog(type_id);
CREATE INDEX IF NOT EXISTS idx_catalog_name_ru ON ozon_category_catalog(name_ru);
CREATE INDEX IF NOT EXISTS idx_catalog_name_zh ON ozon_category_catalog(name_zh);
CREATE INDEX IF NOT EXISTS idx_catalog_source ON ozon_category_catalog(source);
-- 类目目录同步状态（断点续传 + 设置页进度，单行 id=1）。
CREATE TABLE IF NOT EXISTS ozon_catalog_sync_state (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  status TEXT NOT NULL DEFAULT 'idle',
  source TEXT NOT NULL DEFAULT '',
  phase TEXT NOT NULL DEFAULT '',
  total INTEGER NOT NULL DEFAULT 0,
  processed INTEGER NOT NULL DEFAULT 0,
  tree_nodes INTEGER NOT NULL DEFAULT 0,
  attrs_ok INTEGER NOT NULL DEFAULT 0,
  attrs_fail INTEGER NOT NULL DEFAULT 0,
  last_error TEXT NOT NULL DEFAULT '',
  started_at TEXT NOT NULL DEFAULT '',
  updated_at TEXT NOT NULL DEFAULT ''
);
INSERT OR IGNORE INTO ozon_catalog_sync_state(id) VALUES (1);
CREATE TABLE IF NOT EXISTS tasks (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  target_urls TEXT DEFAULT '[]',
  target_count INTEGER DEFAULT 50,
  min_profit_margin REAL DEFAULT 0.3,
  intl_logistics REAL DEFAULT 0,
  domestic_logistics REAL DEFAULT 0,
  other_fee REAL DEFAULT 0,
  agent_fee REAL DEFAULT 0,
  category_commission_rate REAL DEFAULT 0.1,
  ad_fee_rate REAL DEFAULT 0.05,
  price_basis TEXT DEFAULT 'collection_price',
  sort_by TEXT DEFAULT 'default',
  filters TEXT DEFAULT '{}',
  selection_type TEXT DEFAULT 'ai',
  custom_rules TEXT DEFAULT '{}',
  source_1688_config TEXT DEFAULT '{}',
  logistics_provider TEXT DEFAULT '',
  shipping_method TEXT DEFAULT '',
  package_weight REAL DEFAULT 0,
  category_id INTEGER DEFAULT 0,
  status TEXT DEFAULT 'idle',
  progress REAL DEFAULT 0,
  processed INTEGER DEFAULT 0,
  total INTEGER DEFAULT 0,
  log TEXT DEFAULT '',
  error_msg TEXT DEFAULT '',
  started_at TEXT,
  finished_at TEXT,
  created_at TEXT,
  enable_ai INTEGER DEFAULT 0,
  platform TEXT DEFAULT 'ozon',
  policy_id TEXT DEFAULT 'ozon-balanced-v1',
  policy_snapshot_json TEXT DEFAULT '{}',
  strategy_overrides TEXT DEFAULT '{}',
  return_reserve_rate REAL DEFAULT 0,
  fx_buffer_rate REAL DEFAULT 0,
  packaging_fee REAL DEFAULT 0,
  vat_rate REAL DEFAULT 0,
  funnel_stats_json TEXT DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS collection_checkpoints (
  task_id INTEGER PRIMARY KEY,
  state_json TEXT NOT NULL DEFAULT '{}',
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS collected_products (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id INTEGER,
  task_name TEXT,
  image TEXT DEFAULT '',
  title TEXT DEFAULT '',
  listing_status TEXT DEFAULT 'pending',
  price_basis TEXT DEFAULT 'collection_price',
  collection_price REAL DEFAULT 0,
  follow_seller_count INTEGER DEFAULT 0,
  follow_lowest_price REAL DEFAULT 0,
  source_price REAL DEFAULT 0,
  intl_logistics REAL DEFAULT 0,
  category_commission_rate REAL DEFAULT 0.1,
  ad_fee_rate REAL DEFAULT 0.05,
  tail_logistics REAL DEFAULT 0,
  other_fee REAL DEFAULT 0,
  competitor_profit REAL DEFAULT 0,
  my_price REAL DEFAULT 0,
  profit_margin REAL DEFAULT 0,
  weight_kg REAL DEFAULT 0,
  ozon_category_id INTEGER DEFAULT 0,
  ozon_category_site_id INTEGER DEFAULT 0,
  ozon_category_path TEXT DEFAULT '',
  collected_at TEXT,
  ozon_url TEXT DEFAULT '',
  sku INTEGER DEFAULT 0,
  seo_url TEXT DEFAULT '',
  old_price REAL DEFAULT 0,
  rating REAL DEFAULT 0,
  review_count INTEGER DEFAULT 0,
  images TEXT DEFAULT '[]',
  has_list_carousel INTEGER DEFAULT 0,
  source_status TEXT DEFAULT 'pending',
  source_freight_price REAL DEFAULT NULL,
  plugin_weight_kg REAL DEFAULT NULL,
  plugin_length_cm REAL DEFAULT NULL,
  plugin_width_cm REAL DEFAULT NULL,
  plugin_height_cm REAL DEFAULT NULL,
  maozi_panel_json TEXT DEFAULT '',
  rfbs_commission_rates TEXT DEFAULT '[]',
  fbp_commission_rates TEXT DEFAULT '[]',
  monthly_sales INTEGER DEFAULT 0,
  monthly_sales_rub REAL DEFAULT 0,
  monthly_sales_rmb REAL DEFAULT 0,
  monthly_turnover_pct REAL DEFAULT 0,
  ad_spend_ratio REAL DEFAULT 0,
  promotion_days INTEGER DEFAULT 0,
  promotion_discount_pct REAL DEFAULT 0,
  promotion_conversion_pct REAL DEFAULT 0,
  paid_promotion_days INTEGER DEFAULT 0,
  card_views INTEGER DEFAULT 0,
  search_views INTEGER DEFAULT 0,
  card_add_to_cart_rate REAL DEFAULT 0,
  search_add_to_cart_rate REAL DEFAULT 0,
  display_conversion_rate REAL DEFAULT 0,
  product_click_rate REAL DEFAULT 0,
  return_pickup_fee REAL DEFAULT 0,
  shelf_time TEXT DEFAULT '',
  description TEXT DEFAULT '',
  category_name TEXT DEFAULT '',
  attributes TEXT DEFAULT '[]',
  characteristics TEXT DEFAULT '{}',
  variants TEXT DEFAULT '[]',
  updated_at TEXT DEFAULT '',
  black_price REAL,
  green_price REAL,
  wallet_price REAL,
  price_currency TEXT DEFAULT '',
  green_price_inferred INTEGER DEFAULT 0,
  is_available INTEGER DEFAULT -1,
  seller_name TEXT DEFAULT '',
  seller_link TEXT DEFAULT '',
  seller_id INTEGER DEFAULT 0,
  brand TEXT DEFAULT '',
  brand_link TEXT DEFAULT '',
  brand_id INTEGER DEFAULT 0,
  available_stock INTEGER DEFAULT -1,
  follow_count INTEGER DEFAULT -1,
  follow_min_price REAL,
  pdp_sold_count INTEGER,
  pdp_sold_sum REAL,
  pdp_gmv_sum REAL,
  pdp_avg_price REAL,
  pdp_views INTEGER,
  pdp_session_count INTEGER,
  pdp_conv_to_cart REAL,
  pdp_conv_to_order REAL,
  pdp_discount REAL,
  first_list_date TEXT DEFAULT '',
  lunch_date TEXT DEFAULT '',
  breadcrumbs TEXT DEFAULT '[]',
  ozon_variants TEXT DEFAULT '[]',
  variant_dimensions TEXT DEFAULT '[]',
  declared_variant_total INTEGER DEFAULT -1,
  hashtags TEXT DEFAULT '[]',
  rich_description TEXT DEFAULT '',
  rich_text TEXT DEFAULT '',
  video_urls TEXT DEFAULT '[]',
  video_covers TEXT DEFAULT '[]',
  follow_offers_json TEXT DEFAULT '[]',
  pricing_scope TEXT DEFAULT 'cross_border',
  pricing_decision TEXT DEFAULT '',
  pricing_warnings TEXT DEFAULT '[]',
  breakeven_price REAL DEFAULT 0,
  vat_rate REAL DEFAULT 0.1667,
  platform TEXT DEFAULT 'ozon',
  return_cancel_rate REAL DEFAULT NULL,
  deal_price_rub REAL DEFAULT NULL,
  deal_price_cny REAL DEFAULT NULL,
  deal_price_source TEXT DEFAULT '',
  hypothetical_price_cny REAL DEFAULT NULL,
  hypothetical_profit_cny REAL DEFAULT NULL,
  hypothetical_margin REAL DEFAULT NULL,
  blue_ocean_score REAL DEFAULT NULL,
  blue_ocean_grade TEXT DEFAULT '',
  blue_ocean_detail TEXT DEFAULT '{}',
  is_manual_override INTEGER DEFAULT 0,
  manual_override_reason TEXT DEFAULT ''
);
CREATE TABLE IF NOT EXISTS product_sources (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id INTEGER,
  image TEXT DEFAULT '',
  spec TEXT DEFAULT '',
  monthly_sales INTEGER DEFAULT 0,
  price REAL DEFAULT 0,
  stock INTEGER DEFAULT 0,
  moq INTEGER DEFAULT 0,
  link TEXT DEFAULT '',
  selected INTEGER DEFAULT 0,
  freight_price REAL DEFAULT NULL,
  weight_kg REAL DEFAULT NULL,
  length_cm REAL DEFAULT NULL,
  width_cm REAL DEFAULT NULL,
  height_cm REAL DEFAULT NULL,
  shipping_time TEXT DEFAULT '',
  sku_prices TEXT DEFAULT '[]',
  platform TEXT DEFAULT ''
);
-- 按平台记录货源采集终态：区分「采到」「合法无同款」「通道失败（登录/风控/页面异常）」。
-- 一个商品可以只有 1688、只有 pdd 或两者都有，故终态按 (product_id, platform) 独立存放，
-- 不参与 collected_products.source_status 的字段完整度判定。
CREATE TABLE IF NOT EXISTS product_source_attempts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id INTEGER NOT NULL,
  platform TEXT NOT NULL,
  status TEXT NOT NULL,
  found_count INTEGER DEFAULT 0,
  reason TEXT DEFAULT '',
  task_id INTEGER DEFAULT 0,
  updated_at TEXT DEFAULT ''
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_psa_product_platform ON product_source_attempts(product_id, platform);

-- R3 多 SKU 结构化表：每个 Ozon 变体一行，可按 (product_id, sku_id) 查询/比价。
CREATE TABLE IF NOT EXISTS product_skus (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id INTEGER NOT NULL,
  sku_id TEXT,
  sku_name TEXT,
  barcode TEXT,
  image TEXT,
  images TEXT,
  purchase_price REAL,
  price REAL,
  old_price REAL,
  color_name TEXT,
  color TEXT,
  size TEXT,
  weight_g REAL,
  length_mm REAL,
  width_mm REAL,
  height_mm REAL,
  stock INTEGER,
  attributes TEXT,
  sort_order INTEGER DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  tenant_id TEXT NOT NULL DEFAULT 'local',
  workspace_id TEXT NOT NULL DEFAULT 'default'
);
CREATE INDEX IF NOT EXISTS idx_product_skus_product ON product_skus(product_id);

-- 平台详情扩展表：按 (product_id, platform) 唯一挂接，避免往 collected_products 宽表加列。
CREATE TABLE IF NOT EXISTS listing_details (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id INTEGER NOT NULL,
  platform TEXT NOT NULL,
  data TEXT NOT NULL DEFAULT '{}',
  raw TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  tenant_id TEXT NOT NULL DEFAULT 'local',
  workspace_id TEXT NOT NULL DEFAULT 'default',
  UNIQUE(product_id, platform)
);
CREATE INDEX IF NOT EXISTS idx_listing_details_product ON listing_details(product_id);

CREATE TABLE IF NOT EXISTS shops (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  client_id TEXT DEFAULT '',
  api_key TEXT DEFAULT '',
  created_at TEXT
);
CREATE TABLE IF NOT EXISTS app_config (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  is_encrypted INTEGER DEFAULT 0,
  updated_at TEXT
);
CREATE TABLE IF NOT EXISTS listing_drafts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id INTEGER DEFAULT 0,
  shop_id INTEGER DEFAULT 0,
  offer_id TEXT DEFAULT '',
  name TEXT DEFAULT '',
  description TEXT DEFAULT '',
  bullets TEXT DEFAULT '[]',
  description_category_id INTEGER DEFAULT 0,
  type_id INTEGER DEFAULT 0,
  price REAL DEFAULT 0,
  old_price REAL DEFAULT 0,
  currency_code TEXT DEFAULT 'RUB',
  vat REAL DEFAULT 0,
  barcode TEXT DEFAULT '',
  images TEXT DEFAULT '[]',
  primary_image TEXT DEFAULT '',
  attributes TEXT DEFAULT '[]',
  complex_attributes TEXT DEFAULT '[]',
  dimensions TEXT DEFAULT '{}',
  status TEXT DEFAULT 'pending',
  error_message TEXT DEFAULT '',
  ozon_task_id TEXT DEFAULT '',
  ozon_product_id TEXT DEFAULT '',
  ozon_sku TEXT DEFAULT '',
  extra_data TEXT DEFAULT '{}',
  created_at TEXT,
  updated_at TEXT
);
CREATE TABLE IF NOT EXISTS category_mappings (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  source_category TEXT NOT NULL UNIQUE,
  description_category_id INTEGER DEFAULT 0,
  type_id INTEGER DEFAULT 0,
  confidence REAL DEFAULT 0,
  manual_confirmed INTEGER DEFAULT 0
);
-- 类目名匹配结果缓存：key 用规范化俄语查询串（site_id 与 cid 命名空间不同，不做直查）。
CREATE TABLE IF NOT EXISTS ozon_category_match_cache (
  query_norm TEXT PRIMARY KEY,
  site_id TEXT DEFAULT '',
  query_name TEXT DEFAULT '',
  query_path TEXT DEFAULT '',
  cid TEXT DEFAULT '',
  type_id TEXT DEFAULT '',
  score REAL DEFAULT 0,
  method TEXT DEFAULT '',
  candidates_json TEXT DEFAULT '[]',
  manual_confirmed INTEGER DEFAULT 0,
  created_at TEXT DEFAULT '',
  updated_at TEXT DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_ocmc_cid ON ozon_category_match_cache(cid);
CREATE TABLE IF NOT EXISTS ai_prompt_logs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id INTEGER DEFAULT 0,
  field TEXT DEFAULT '',
  provider TEXT DEFAULT '',
  model TEXT DEFAULT '',
  request_prompt TEXT DEFAULT '',
  response_text TEXT DEFAULT '',
  response_image_urls TEXT DEFAULT '[]',
  duration_ms INTEGER DEFAULT 0,
  status TEXT DEFAULT '',
  error TEXT DEFAULT '',
  prompt_id TEXT DEFAULT '',
  capability TEXT DEFAULT '',
  prompt_tokens INTEGER DEFAULT 0,
  completion_tokens INTEGER DEFAULT 0,
  estimated_cost REAL DEFAULT 0,
  trace_id TEXT DEFAULT '',
  created_at TEXT
);
-- P4 · 卖点图三段链（vision → reason → image）的分段中间状态。
--
-- 存在的唯一理由：**让 image 段失败时只需重跑 image 段**。
-- 生图是三段里最贵、最慢、最易失败的一段；如果不落中间态，一次 5xx 就要把
-- 视觉理解与文案推理重跑一遍（多花两次模型调用的钱）。
--
-- `trace_id` 是三段共享的主键（同一次业务请求内 `ai_prompt_logs.trace_id` 与本表
-- 一致，可直接 JOIN 出「这张卖点图经历了哪几次模型调用」）。
-- 三个 `*_status` 取值：pending / success / error。
CREATE TABLE IF NOT EXISTS ai_selling_point_drafts (
  trace_id TEXT PRIMARY KEY,
  product_id INTEGER DEFAULT 0,
  product_name TEXT DEFAULT '',
  category TEXT DEFAULT '',
  notes TEXT DEFAULT '',
  source_image_urls TEXT DEFAULT '[]',
  vision_status TEXT DEFAULT 'pending',
  vision_json TEXT DEFAULT '{}',
  vision_error TEXT DEFAULT '',
  reason_status TEXT DEFAULT 'pending',
  reason_json TEXT DEFAULT '{}',
  reason_error TEXT DEFAULT '',
  image_status TEXT DEFAULT 'pending',
  image_urls TEXT DEFAULT '[]',
  image_error TEXT DEFAULT '',
  created_at TEXT,
  updated_at TEXT
);
CREATE TABLE IF NOT EXISTS listing_upload_logs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  draft_id INTEGER DEFAULT 0,
  shop_id INTEGER DEFAULT 0,
  offer_id TEXT DEFAULT '',
  request_payload TEXT DEFAULT '{}',
  response_payload TEXT DEFAULT '{}',
  status TEXT DEFAULT '',
  error_code TEXT DEFAULT '',
    created_at TEXT
);
CREATE TABLE IF NOT EXISTS enrichment_jobs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id BIGINT,
  ozon_url TEXT DEFAULT '',
  status TEXT DEFAULT 'pending',
  stage TEXT DEFAULT 'init',
  progress REAL DEFAULT 0,
  retry_count INT DEFAULT 0,
  max_retries INT DEFAULT 3,
  last_error TEXT DEFAULT '',
  logs TEXT DEFAULT '[]',
  images_json TEXT DEFAULT '[]',
  videos_json TEXT DEFAULT '[]',
  description TEXT DEFAULT '',
  image_count INT DEFAULT 0,
  video_count INT DEFAULT 0,
  has_description INT DEFAULT 0,
  review_count INT DEFAULT 0,
  video_review_count INT DEFAULT 0,
  characteristics TEXT DEFAULT '{}',
  created_at TEXT,
  updated_at TEXT,
  finished_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_enrich_jobs_pid ON enrichment_jobs(product_id);
CREATE TABLE IF NOT EXISTS enrichment_reviews (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  job_id BIGINT,
  product_id BIGINT,
  rating INT,
  content TEXT DEFAULT '',
  review_time TEXT DEFAULT '',
  nickname TEXT DEFAULT '',
  video_url TEXT DEFAULT '',
  bucket TEXT DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_enr_rev_job ON enrichment_reviews(job_id);
CREATE TABLE IF NOT EXISTS review_summaries (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id BIGINT NOT NULL UNIQUE,
  job_id BIGINT DEFAULT 0,
  good_count INTEGER DEFAULT 0,
  bad_count INTEGER DEFAULT 0,
  bad_rate REAL DEFAULT 0,
  total INTEGER DEFAULT 0,
  pros_json TEXT DEFAULT '[]',
  cons_json TEXT DEFAULT '[]',
  created_at TEXT,
  updated_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_review_summaries_pid ON review_summaries(product_id);
CREATE TABLE IF NOT EXISTS listing_draft_skus (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  draft_id INTEGER NOT NULL,
  sku_name TEXT DEFAULT '',
  offer_id TEXT DEFAULT '',
  barcode TEXT DEFAULT '',
  image TEXT DEFAULT '',
  images TEXT DEFAULT '[]',
  purchase_price REAL DEFAULT 0,
  price REAL DEFAULT 0,
  old_price REAL DEFAULT 0,
  color_name TEXT DEFAULT '',
  color TEXT DEFAULT '',
  size TEXT DEFAULT '',
  weight_g REAL DEFAULT 0,
  length_mm REAL DEFAULT 0,
  width_mm REAL DEFAULT 0,
  height_mm REAL DEFAULT 0,
  attributes TEXT DEFAULT '[]',
  sort_order INTEGER DEFAULT 0,
  created_at TEXT,
  updated_at TEXT,
  FOREIGN KEY (draft_id) REFERENCES listing_drafts(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_listing_draft_skus_draft_id ON listing_draft_skus(draft_id);
CREATE TABLE IF NOT EXISTS prompt_overrides (
  prompt_id TEXT PRIMARY KEY,
  system TEXT DEFAULT '',
  user_template TEXT DEFAULT '',
  version INTEGER DEFAULT 1,
  enabled INTEGER DEFAULT 0,
  created_at TEXT,
  updated_at TEXT
);
-- P3 · 一键 AI 优化 run 表：6 段独立持久化（仿 ai_selling_point_drafts 但字段正交）。
--
-- 存在的唯一理由：**让单段重跑只需重跑该段**，其余段保留原结果。
-- 6 段（vision → category → attributes → params → complete → validate）互相独立，
-- 任一段失败落 error 不中断后续段；`trace_id` 6 段共享，与 ai_prompt_logs.trace_id
-- 可直接 JOIN 出「这一次优化经历了哪几次模型调用」。
-- 段状态取值：pending / in_progress / success / partial / failed。
-- complete / validate ⑤⑥ 商业补全 + 发布前校验由 `listing_optimize_service.rs`
-- 内部 store 写入；列级迁移见 `ensure_columns` 中 ALTER TABLE 语句。
CREATE TABLE IF NOT EXISTS ai_listing_optimization_runs (
  run_id TEXT PRIMARY KEY,
  product_id INTEGER DEFAULT 0,
  draft_id INTEGER DEFAULT 0,
  shop_id INTEGER DEFAULT 0,
  trace_id TEXT DEFAULT '',
  optimization_strategy TEXT DEFAULT '',
  vision_status TEXT DEFAULT 'pending',
  vision_json TEXT DEFAULT '{}',
  vision_error TEXT DEFAULT '',
  category_status TEXT DEFAULT 'pending',
  category_output TEXT DEFAULT '{}',
  category_error TEXT DEFAULT '',
  attributes_status TEXT DEFAULT 'pending',
  attributes_output TEXT DEFAULT '{}',
  attributes_error TEXT DEFAULT '',
  params_status TEXT DEFAULT 'pending',
  params_output TEXT DEFAULT '{}',
  params_error TEXT DEFAULT '',
  complete_status TEXT DEFAULT 'pending',
  complete_output TEXT DEFAULT '{}',
  complete_error TEXT DEFAULT '',
  validate_status TEXT DEFAULT 'pending',
  validate_output TEXT DEFAULT '{}',
  validate_error TEXT DEFAULT '',
  created_at TEXT,
  updated_at TEXT,
  finished_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_listing_opt_runs_product ON ai_listing_optimization_runs(product_id);
CREATE INDEX IF NOT EXISTS idx_listing_opt_runs_draft ON ai_listing_optimization_runs(draft_id);
CREATE INDEX IF NOT EXISTS idx_listing_opt_runs_trace ON ai_listing_optimization_runs(trace_id);
-- Ozon 上架后平台反馈：状态/缺陷/内容评级/价格指数/分仓库存。
-- 每个 (shop_id, offer_id) 只保留一行当前快照；content_rating / price_index_value
-- 允许 NULL，表示「尚未取到 / 审核计算中」，不可写成 0 分（会误判成差评）。
CREATE TABLE IF NOT EXISTS ozon_product_feedback (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  shop_id INTEGER DEFAULT 0,
  draft_id INTEGER DEFAULT 0,
  offer_id TEXT DEFAULT '',
  ozon_product_id TEXT DEFAULT '',
  ozon_sku TEXT DEFAULT '',
  status_state TEXT DEFAULT '',
  status_description TEXT DEFAULT '',
  status_tooltip TEXT DEFAULT '',
  visibility TEXT DEFAULT '',
  content_rating REAL,
  rating_groups_json TEXT DEFAULT '[]',
  defect_count INTEGER DEFAULT 0,
  price_index_color TEXT DEFAULT '',
  price_index_value REAL,
  competitor_min_price TEXT DEFAULT '',
  price_currency TEXT DEFAULT '',
  stock_total INTEGER DEFAULT 0,
  stock_by_warehouse_json TEXT DEFAULT '[]',
  import_errors_json TEXT DEFAULT '[]',
  raw_json TEXT DEFAULT '{}',
  last_error TEXT DEFAULT '',
  synced_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_ozon_feedback_shop_offer ON ozon_product_feedback(shop_id, offer_id);
CREATE INDEX IF NOT EXISTS idx_ozon_feedback_shop ON ozon_product_feedback(shop_id);
-- 每次反馈同步的批次记录（手动 / 定时共用）。
CREATE TABLE IF NOT EXISTS ozon_feedback_sync_runs (
  run_id TEXT PRIMARY KEY,
  shop_id INTEGER DEFAULT 0,
  scope TEXT DEFAULT '',
  status TEXT DEFAULT 'running',
  total INTEGER DEFAULT 0,
  succeeded INTEGER DEFAULT 0,
  failed INTEGER DEFAULT 0,
  skipped INTEGER DEFAULT 0,
  error TEXT DEFAULT '',
  started_at TEXT,
  finished_at TEXT
);
-- OGL / rFBS carriage 发运单本地留痕：只记录本工具发起的操作，不做自动履约。
-- status 沿用 Ozon 返回的状态串（new / formed / confirmed / shipped / cancelled 等）；
-- raw_json 保存最后一次原始响应，便于未联调阶段回查字段差异。
CREATE TABLE IF NOT EXISTS ozon_carriages (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  shop_id INTEGER DEFAULT 0,
  carriage_id INTEGER DEFAULT 0,
  delivery_method_id INTEGER DEFAULT 0,
  warehouse_id INTEGER DEFAULT 0,
  warehouse_name TEXT DEFAULT '',
  is_ogl INTEGER DEFAULT 0,
  first_mile_date TEXT DEFAULT '',
  first_mile_from_time TEXT DEFAULT '',
  first_mile_to_time TEXT DEFAULT '',
  status TEXT DEFAULT 'new',
  postings_count INTEGER DEFAULT 0,
  last_action TEXT DEFAULT '',
  pass_json TEXT DEFAULT '{}',
  raw_json TEXT DEFAULT '{}',
  error TEXT DEFAULT '',
  created_at TEXT,
  updated_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_ozon_carriages_shop_carriage ON ozon_carriages(shop_id, carriage_id);
CREATE INDEX IF NOT EXISTS idx_ozon_carriages_shop ON ozon_carriages(shop_id);
"#;

#[cfg(test)]
#[path = "tests_db.rs"]
mod tests_db;
