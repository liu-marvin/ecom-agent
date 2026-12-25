//! 选品拦截池强类型 SQLite 仓储：强制租户过滤、ANSI SQL、禁 `predicate`、禁返动态字典。

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use platform_spi::{Currency, ExecutionContext, Money, PlatformId};
use rusqlite::{params, Connection, OptionalExtension, Row};
use selection_core::{
    GateStage, PageRequest, PageResult, RejectionFilter, RejectionRecord, RejectionSortBy,
    RejectionSortOrder, SelectionRejectionRepository, StoreError,
};
use serde::{Deserialize, Serialize};

use crate::connection::ConnHandle;
use crate::migrator::{apply_migrations, ALL_MIGRATIONS};

/// 任务漏斗快照（与 `tasks.funnel_stats_json` 同构）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FunnelSnapshot {
    pub seen: i64,
    pub zero_sales: i64,
    pub pre_rejected: i64,
    pub post_rejected: i64,
    pub inserted: i64,
    pub overridden: i64,
    pub by_code: std::collections::BTreeMap<String, i64>,
}

/// 漏斗查询结果（按 `reject_code` 分组的计数）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRejectionStats {
    pub total: i64,
    pub pre_rejected: i64,
    pub post_rejected: i64,
    pub overridden: i64,
    pub by_code: std::collections::BTreeMap<String, i64>,
}

/// `SelectionRejectionRepository` 的 SQLite 适配器。
pub struct SqliteSelectionRejectionRepository {
    conn: ConnHandle,
}

impl SqliteSelectionRejectionRepository {
    #[must_use]
    pub const fn from_connection(conn: Arc<Mutex<Connection>>) -> Self {
        Self {
            conn: ConnHandle::Owned(conn),
        }
    }

    #[must_use]
    pub const fn from_static_connection(conn: &'static Mutex<Connection>) -> Self {
        Self {
            conn: ConnHandle::Static(conn),
        }
    }

    /// 打开指定路径并幂等执行迁移（供单测使用）。
    pub fn open_path(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)
            .map_err(|e| StoreError::Backend(format!("打开拦截库失败：{e}")))?;
        apply_migrations(&conn, ALL_MIGRATIONS)?;
        Ok(Self {
            conn: ConnHandle::Owned(Arc::new(Mutex::new(conn))),
        })
    }

    /// 按 ID 读取单条拦截记录（强制租户过滤）。
    pub fn get_by_id_sync(
        &self,
        ctx: &ExecutionContext,
        rejection_id: i64,
    ) -> Result<Option<RejectionRecord>, StoreError> {
        let conn = self.conn.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT * FROM selection_rejections                  WHERE id = ?1 AND tenant_id = ?2 AND workspace_id = ?3",
            )
            .map_err(|e| StoreError::Backend(format!("准备拦截详情查询失败：{e}")))?;
        let found = stmt
            .query_row(
                params![rejection_id, ctx.tenant_id, ctx.workspace_id],
                row_to_rejection,
            )
            .optional()
            .map_err(|e| StoreError::Backend(format!("查询拦截详情失败：{e}")))?;
        Ok(found)
    }

    /// 查询任务漏斗聚合（强制租户过滤）。
    pub fn funnel_for_task(
        &self,
        ctx: &ExecutionContext,
        task_id: i64,
    ) -> Result<TaskRejectionStats, StoreError> {
        let conn = self.conn.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT stage, reject_code, COUNT(1), SUM(CASE WHEN overridden = 1 THEN 1 ELSE 0 END) \
                 FROM selection_rejections \
                 WHERE tenant_id = ?1 AND workspace_id = ?2 AND task_id = ?3 \
                 GROUP BY stage, reject_code",
            )
            .map_err(|e| StoreError::Backend(format!("准备漏斗查询失败：{e}")))?;
        let rows = stmt
            .query_map(params![ctx.tenant_id, ctx.workspace_id, task_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .map_err(|e| StoreError::Backend(format!("漏斗查询失败：{e}")))?;

        let mut stats = TaskRejectionStats {
            total: 0,
            pre_rejected: 0,
            post_rejected: 0,
            overridden: 0,
            by_code: std::collections::BTreeMap::new(),
        };
        for row in rows {
            let (stage, code, count, overridden) =
                row.map_err(|e| StoreError::Backend(format!("读取漏斗行失败：{e}")))?;
            stats.total += count;
            stats.overridden += overridden;
            if stage == "pre_source" || stage == "pre_gate" {
                stats.pre_rejected += count;
            } else {
                stats.post_rejected += count;
            }
            *stats.by_code.entry(code).or_insert(0) += count;
        }
        Ok(stats)
    }

    /// 回标捞回状态（强类型参数，禁止字符串拼接 SQL）。
    pub fn mark_overridden_sync(
        &self,
        ctx: &ExecutionContext,
        rejection_id: i64,
        reason: &str,
        rescued_product_id: i64,
    ) -> Result<(), StoreError> {
        let conn = self.conn.lock()?;
        let now = Utc::now().to_rfc3339();
        let changed = conn
            .execute(
                "UPDATE selection_rejections \
                 SET overridden = 1, override_reason = ?1, rescued_product_id = ?2, \
                     overridden_by = ?3, overridden_at = ?4 \
                 WHERE id = ?5 AND tenant_id = ?6 AND workspace_id = ?7",
                params![
                    reason,
                    rescued_product_id,
                    ctx.user_id,
                    now,
                    rejection_id,
                    ctx.tenant_id,
                    ctx.workspace_id
                ],
            )
            .map_err(|e| StoreError::Backend(format!("回标捞回状态失败：{e}")))?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("拦截记录 {rejection_id}")));
        }
        Ok(())
    }

    /// 幂等写入拦截记录（同步版本，供宿主在 `spawn_blocking` 中调用）。
    pub fn upsert_rejection_sync(
        &self,
        ctx: &ExecutionContext,
        record: &RejectionRecord,
    ) -> Result<i64, StoreError> {
        let conn = self.conn.lock()?;
        conn.execute(
            UPSERT_REJECTION_SQL,
            rusqlite::params_from_iter(upsert_params(ctx, record)),
        )
        .map_err(|e| StoreError::Backend(format!("写入拦截记录失败：{e}")))?;
        let id: i64 = conn
            .query_row(
                "SELECT id FROM selection_rejections \
                 WHERE tenant_id = ?1 AND workspace_id = ?2 AND task_id = ?3 AND item_id = ?4",
                params![
                    ctx.tenant_id,
                    ctx.workspace_id,
                    record.task_id,
                    record.item_id
                ],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Backend(format!("读取拦截记录 id 失败：{e}")))?;
        Ok(id)
    }

    /// 分页查询拦截列表（同步版本，供宿主在 `spawn_blocking` 中调用）。
    pub fn list_for_task_sync(
        &self,
        ctx: &ExecutionContext,
        task_id: i64,
        filter: &RejectionFilter,
        page: PageRequest,
    ) -> Result<PageResult<RejectionRecord>, StoreError> {
        let conn = self.conn.lock()?;
        let (predicate, mut values) = build_list_predicate(ctx, task_id, filter);
        let order = order_clause(filter.sort_by, filter.sort_order);
        let offset = i64::from(page.page.saturating_sub(1)) * i64::from(page.page_size);
        let limit_marker = values.len() + 1;
        let offset_marker = values.len() + 2;
        let sql = format!(
            "SELECT * FROM selection_rejections WHERE {predicate} ORDER BY {order} LIMIT ?{limit_marker} OFFSET ?{offset_marker}"
        );
        let total: i64 = conn
            .query_row(
                &format!("SELECT COUNT(1) FROM selection_rejections WHERE {predicate}"),
                rusqlite::params_from_iter(values.iter()),
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Backend(format!("统计拦截记录失败：{e}")))?;
        values.push(i64::from(page.page_size).into());
        values.push(offset.into());

        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| StoreError::Backend(format!("准备拦截列表查询失败：{e}")))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values.iter()), row_to_rejection)
            .map_err(|e| StoreError::Backend(format!("查询拦截列表失败：{e}")))?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(|e| StoreError::Backend(format!("读取拦截行失败：{e}")))?);
        }
        Ok(PageResult {
            items,
            total: total as u64,
            page: page.page,
            page_size: page.page_size,
        })
    }
}

/// 拦截记录 UPSERT（ANSI `ON CONFLICT ... DO UPDATE`，强制租户唯一键）。
const UPSERT_REJECTION_SQL: &str = "INSERT INTO selection_rejections \
    (tenant_id,workspace_id,platform,currency,task_id,task_name,item_id,title,image,item_url,category_name,stage,reject_code,reject_reason,listing_price_amount,deal_price_amount,deal_price_cny,deal_price_source,breakeven_price_cny,expected_margin_at_deal,hypothetical_margin,monthly_sales,monthly_sales_amount,competition_count,return_cancel_rate,weight_g,blue_ocean_score,blue_ocean_grade,blue_ocean_detail_json,snapshot_json,best_source_json,overridden,override_reason,created_at) \
    VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34) \
    ON CONFLICT(tenant_id, workspace_id, task_id, item_id) DO UPDATE SET \
    title=excluded.title, image=excluded.image, item_url=excluded.item_url, \
    category_name=excluded.category_name, stage=excluded.stage, reject_code=excluded.reject_code, \
    reject_reason=excluded.reject_reason, listing_price_amount=excluded.listing_price_amount, \
    deal_price_amount=excluded.deal_price_amount, deal_price_cny=excluded.deal_price_cny, \
    deal_price_source=excluded.deal_price_source, breakeven_price_cny=excluded.breakeven_price_cny, \
    expected_margin_at_deal=excluded.expected_margin_at_deal, hypothetical_margin=excluded.hypothetical_margin, \
    monthly_sales=excluded.monthly_sales, monthly_sales_amount=excluded.monthly_sales_amount, \
    competition_count=excluded.competition_count, \
    return_cancel_rate=excluded.return_cancel_rate, weight_g=excluded.weight_g, \
    blue_ocean_score=excluded.blue_ocean_score, blue_ocean_grade=excluded.blue_ocean_grade, \
    blue_ocean_detail_json=excluded.blue_ocean_detail_json, snapshot_json=excluded.snapshot_json, \
    best_source_json=excluded.best_source_json";

///  UPSERT 参数按列序构造，避免长函数并杜绝错位。
fn upsert_params(ctx: &ExecutionContext, record: &RejectionRecord) -> Vec<rusqlite::types::Value> {
    vec![
        ctx.tenant_id.clone().into(),
        ctx.workspace_id.clone().into(),
        record.platform.as_str().to_string().into(),
        record.currency.clone().into(),
        record.task_id.into(),
        record.task_name.clone().into(),
        record.item_id.clone().into(),
        record.title.clone().into(),
        record.image.clone().into(),
        record.item_url.clone().into(),
        record.category_name.clone().into(),
        stage_str(record.stage).to_string().into(),
        record.reject_code.clone().into(),
        record.reject_reason.clone().into(),
        record.listing_price.amount.to_string().into(),
        record.deal_price.map(|m| m.amount.to_string()).into(),
        record.deal_price_cny.map(|m| m.amount.to_string()).into(),
        record.deal_price_source.clone().into(),
        record
            .breakeven_price_cny
            .map(|m| m.amount.to_string())
            .into(),
        record.expected_margin_at_deal.map(|v| v.to_string()).into(),
        record.hypothetical_margin.map(|v| v.to_string()).into(),
        record.monthly_sales.into(),
        record.monthly_sales_amount.amount.to_string().into(),
        record.competition_count.into(),
        record.return_cancel_rate.map(|v| v.to_string()).into(),
        record.weight_g.into(),
        record.blue_ocean_score.map(|v| v.to_string()).into(),
        record.blue_ocean_grade.clone().into(),
        record.blue_ocean_detail_json.clone().into(),
        record.snapshot_json.clone().into(),
        record.best_source_json.clone().into(),
        i64::from(record.overridden).into(),
        record.override_reason.clone().into(),
        record.created_at.to_rfc3339().into(),
    ]
}

fn build_list_predicate(
    ctx: &ExecutionContext,
    task_id: i64,
    filter: &RejectionFilter,
) -> (String, Vec<rusqlite::types::Value>) {
    let mut predicate = String::from("tenant_id = ?1 AND workspace_id = ?2 AND task_id = ?3");
    let mut values: Vec<rusqlite::types::Value> = vec![
        ctx.tenant_id.clone().into(),
        ctx.workspace_id.clone().into(),
        task_id.into(),
    ];
    if let Some(stage) = filter.stage {
        values.push(stage_str(stage).to_string().into());
        predicate.push_str(&format!(" AND stage = ?{}", values.len()));
    }
    if let Some(code) = &filter.reject_code {
        values.push(code.clone().into());
        predicate.push_str(&format!(" AND reject_code = ?{}", values.len()));
    }
    if let Some(overridden) = filter.overridden {
        values.push(i64::from(overridden).into());
        predicate.push_str(&format!(" AND overridden = ?{}", values.len()));
    }
    if filter.redesign_only {
        predicate.push_str(
            " AND stage = 'post_source' \
             AND reject_code IN ('below_breakeven','margin_below_target','profit_below_floor','drop_stress_failed','tier_stress_failed','red_ocean_price_squeeze') \
             AND blue_ocean_score IS NOT NULL \
             AND CAST(blue_ocean_score AS REAL) >= 72.0",
        );
    }
    (predicate, values)
}

fn order_clause(sort_by: Option<RejectionSortBy>, order: Option<RejectionSortOrder>) -> String {
    let dir = match order.unwrap_or(RejectionSortOrder::Desc) {
        RejectionSortOrder::Asc => "ASC",
        RejectionSortOrder::Desc => "DESC",
    };
    match sort_by.unwrap_or(RejectionSortBy::CreatedAt) {
        RejectionSortBy::BlueOceanScore => format!(
            "CASE WHEN blue_ocean_score IS NULL THEN 1 ELSE 0 END ASC, CAST(blue_ocean_score AS REAL) {dir}, id {dir}"
        ),
        RejectionSortBy::MonthlySales => format!("monthly_sales {dir}, id {dir}"),
        RejectionSortBy::DealPrice => format!(
            "CASE WHEN deal_price_cny IS NULL THEN 1 ELSE 0 END ASC, CAST(deal_price_cny AS REAL) {dir}, id {dir}"
        ),
        RejectionSortBy::CreatedAt => format!("created_at {dir}, id {dir}"),
    }
}

#[async_trait]
impl SelectionRejectionRepository for SqliteSelectionRejectionRepository {
    async fn upsert_rejection(
        &self,
        ctx: &ExecutionContext,
        record: &RejectionRecord,
    ) -> Result<i64, StoreError> {
        self.upsert_rejection_sync(ctx, record)
    }

    async fn list_for_task(
        &self,
        ctx: &ExecutionContext,
        task_id: i64,
        filter: &RejectionFilter,
        page: PageRequest,
    ) -> Result<PageResult<RejectionRecord>, StoreError> {
        self.list_for_task_sync(ctx, task_id, filter, page)
    }

    async fn mark_overridden(
        &self,
        ctx: &ExecutionContext,
        rejection_id: i64,
        reason: &str,
        rescued_product_id: i64,
    ) -> Result<(), StoreError> {
        self.mark_overridden_sync(ctx, rejection_id, reason, rescued_product_id)
    }
}

fn stage_str(stage: GateStage) -> &'static str {
    match stage {
        GateStage::PreSource => "pre_source",
        GateStage::PostSource => "post_source",
    }
}

fn parse_stage(value: &str) -> GateStage {
    if value == "pre_source" || value == "pre_gate" {
        GateStage::PreSource
    } else {
        GateStage::PostSource
    }
}

fn parse_currency(raw: &str) -> Currency {
    match raw.trim().to_ascii_uppercase().as_str() {
        "CNY" => Currency::Cny,
        "RUB" => Currency::Rub,
        "USD" => Currency::Usd,
        "EUR" => Currency::Eur,
        "SAR" => Currency::Sar,
        "AED" => Currency::Aed,
        "MYR" => Currency::Myr,
        "THB" => Currency::Thb,
        "VND" => Currency::Vnd,
        "IDR" => Currency::Idr,
        "GBP" => Currency::Gbp,
        _ => Currency::Rub,
    }
}

fn opt_decimal(value: Option<String>) -> Option<platform_spi::Decimal> {
    value.and_then(|v| v.parse().ok())
}

fn opt_money(value: Option<String>, currency: Currency) -> Option<Money> {
    opt_decimal(value).map(|amount| Money::new(amount, currency))
}

fn row_to_rejection(row: &Row<'_>) -> Result<RejectionRecord, rusqlite::Error> {
    let platform: String = row.get("platform")?;
    let currency_raw: String = row.get("currency")?;
    let local_currency = parse_currency(&currency_raw);
    let stage: String = row.get("stage")?;
    let created: String = row.get("created_at")?;
    Ok(RejectionRecord {
        id: row.get("id")?,
        tenant_id: row.get("tenant_id")?,
        workspace_id: row.get("workspace_id")?,
        platform: parse_platform(&platform),
        currency: currency_raw,
        task_id: row.get("task_id")?,
        task_name: row.get("task_name")?,
        item_id: row.get("item_id")?,
        title: row.get("title")?,
        image: row.get("image")?,
        item_url: row.get("item_url")?,
        category_name: row.get("category_name")?,
        stage: parse_stage(&stage),
        reject_code: row.get("reject_code")?,
        reject_reason: row.get("reject_reason")?,
        listing_price: Money::new(
            opt_decimal(row.get("listing_price_amount")?).unwrap_or_default(),
            local_currency,
        ),
        deal_price: opt_money(row.get("deal_price_amount")?, local_currency),
        deal_price_cny: opt_money(row.get("deal_price_cny")?, Currency::Cny),
        deal_price_source: row.get("deal_price_source")?,
        breakeven_price_cny: opt_money(row.get("breakeven_price_cny")?, Currency::Cny),
        expected_margin_at_deal: opt_decimal(row.get("expected_margin_at_deal")?),
        hypothetical_margin: opt_decimal(row.get("hypothetical_margin")?),
        monthly_sales: row.get("monthly_sales")?,
        monthly_sales_amount: Money::new(
            opt_decimal(row.get("monthly_sales_amount")?).unwrap_or_default(),
            local_currency,
        ),
        competition_count: row.get("competition_count")?,
        return_cancel_rate: opt_decimal(row.get("return_cancel_rate")?),
        weight_g: row.get("weight_g")?,
        blue_ocean_score: opt_decimal(row.get("blue_ocean_score")?),
        blue_ocean_grade: row.get("blue_ocean_grade")?,
        blue_ocean_detail_json: row.get("blue_ocean_detail_json")?,
        snapshot_json: row.get("snapshot_json")?,
        best_source_json: row.get("best_source_json")?,
        overridden: row.get::<_, i64>("overridden")? == 1,
        override_reason: row.get("override_reason")?,
        overridden_by: row
            .get::<_, Option<String>>("overridden_by")?
            .unwrap_or_default(),
        overridden_at: row
            .get::<_, Option<String>>("overridden_at")?
            .unwrap_or_default(),
        rescued_product_id: row
            .get::<_, Option<i64>>("rescued_product_id")?
            .unwrap_or(0),
        created_at: DateTime::parse_from_rfc3339(&created)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now()),
    })
}

fn parse_platform(value: &str) -> PlatformId {
    match value {
        "ozon" => PlatformId::Ozon,
        "wildberries" => PlatformId::Wildberries,
        "yandex_market" => PlatformId::YandexMarket,
        "tiktok_shop" => PlatformId::TikTokShop,
        "noon" => PlatformId::Noon,
        other => PlatformId::Custom(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform_spi::Decimal;
    use selection_core::SelectionRejectionRepository;

    fn record(task_id: i64, item_id: &str, stage: GateStage) -> RejectionRecord {
        RejectionRecord {
            id: 0,
            tenant_id: "local".to_string(),
            workspace_id: "default".to_string(),
            platform: PlatformId::Ozon,
            currency: "RUB".to_string(),
            task_id,
            task_name: "测试任务".to_string(),
            item_id: item_id.to_string(),
            title: "测试商品".to_string(),
            image: String::new(),
            item_url: String::new(),
            category_name: String::new(),
            stage,
            reject_code: "low_monthly_sales".to_string(),
            reject_reason: "月销量过低".to_string(),
            listing_price: Money::new(Decimal::from(100), Currency::Rub),
            deal_price: Some(Money::new(Decimal::from(80), Currency::Rub)),
            deal_price_cny: Some(Money::new(Decimal::from(20), Currency::Cny)),
            deal_price_source: "p25".to_string(),
            breakeven_price_cny: Some(Money::new(Decimal::from(15), Currency::Cny)),
            expected_margin_at_deal: Some(Decimal::new(25, 2)),
            hypothetical_margin: None,
            monthly_sales: 5,
            monthly_sales_amount: Money::new(Decimal::from(1500), Currency::Rub),
            competition_count: 10,
            return_cancel_rate: None,
            weight_g: Some(300),
            blue_ocean_score: Some(Decimal::from(72)),
            blue_ocean_grade: "A".to_string(),
            blue_ocean_detail_json: "{}".to_string(),
            snapshot_json: "{}".to_string(),
            best_source_json: "{}".to_string(),
            overridden: false,
            override_reason: String::new(),
            overridden_by: String::new(),
            overridden_at: String::new(),
            rescued_product_id: 0,
            created_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn test_rejection_roundtrip_and_funnel() {
        let dir = std::env::temp_dir().join(format!("sel_rej_repo_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("test.db");
        let _ = std::fs::remove_file(&path);
        let repo = SqliteSelectionRejectionRepository::open_path(&path).expect("open repo");
        let ctx = ExecutionContext::local_default();

        let id = repo
            .upsert_rejection(&ctx, &record(1, "item-1", GateStage::PreSource))
            .await
            .expect("upsert");
        assert!(id > 0);
        // 幂等：同 task + item 再写一次应复用同一行
        let id2 = repo
            .upsert_rejection(&ctx, &record(1, "item-1", GateStage::PreSource))
            .await
            .expect("upsert again");
        assert_eq!(id, id2);
        repo.upsert_rejection(&ctx, &record(1, "item-2", GateStage::PostSource))
            .await
            .expect("upsert 2");

        let page = repo
            .list_for_task(
                &ctx,
                1,
                &RejectionFilter::default(),
                PageRequest {
                    page: 1,
                    page_size: 10,
                },
            )
            .await
            .expect("list");
        assert_eq!(page.total, 2);
        assert_eq!(page.items.len(), 2);
        assert!(page.items.iter().all(|r| r.tenant_id == "local"));

        let stats = repo.funnel_for_task(&ctx, 1).expect("funnel");
        assert_eq!(stats.total, 2);
        assert_eq!(stats.pre_rejected, 1);
        assert_eq!(stats.post_rejected, 1);

        repo.mark_overridden(&ctx, id, "人工确认", 99)
            .await
            .expect("override");
        let page = repo
            .list_for_task(
                &ctx,
                1,
                &RejectionFilter {
                    overridden: Some(true),
                    ..RejectionFilter::default()
                },
                PageRequest::default(),
            )
            .await
            .expect("list overridden");
        assert_eq!(page.total, 1);
        assert!(page.items[0].overridden);
        assert_eq!(page.items[0].rescued_product_id, 99);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_rejection_currency_null_sort_and_full_upsert() {
        let dir = std::env::temp_dir().join(format!("sel_rej_curr_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("test.db");
        let _ = std::fs::remove_file(&path);
        let repo = SqliteSelectionRejectionRepository::open_path(&path).expect("open repo");
        let ctx = ExecutionContext::local_default();

        let mut sar_rec = record(2, "item-sar", GateStage::PreSource);
        sar_rec.currency = "SAR".to_string();
        sar_rec.listing_price = Money::new(Decimal::from(150), Currency::Sar);
        sar_rec.deal_price = Some(Money::new(Decimal::from(120), Currency::Sar));
        sar_rec.blue_ocean_score = None;
        repo.upsert_rejection(&ctx, &sar_rec)
            .await
            .expect("insert sar");

        // 同任务更新 title / item_url / monthly_sales 验证 ON CONFLICT 全字段更新
        sar_rec.title = "更新后标题".to_string();
        sar_rec.item_url = "https://noon.com/p/1".to_string();
        sar_rec.monthly_sales = 88;
        sar_rec.monthly_sales_amount = Money::new(Decimal::from(4321), Currency::Sar);
        repo.upsert_rejection(&ctx, &sar_rec)
            .await
            .expect("update sar");

        let mut scored_rec = record(2, "item-scored", GateStage::PostSource);
        scored_rec.blue_ocean_score = Some(Decimal::from(65));
        repo.upsert_rejection(&ctx, &scored_rec)
            .await
            .expect("insert scored");

        let page = repo
            .list_for_task(
                &ctx,
                2,
                &RejectionFilter {
                    sort_by: Some(RejectionSortBy::BlueOceanScore),
                    ..RejectionFilter::default()
                },
                PageRequest::default(),
            )
            .await
            .expect("sort by score");
        assert_eq!(page.total, 2);
        // 有评分的排在前，NULL 评分的排在后
        assert_eq!(page.items[0].item_id, "item-scored");
        assert_eq!(page.items[1].item_id, "item-sar");
        assert_eq!(page.items[1].listing_price.currency, Currency::Sar);
        assert_eq!(
            page.items[1].deal_price.map(|m| m.currency),
            Some(Currency::Sar)
        );
        assert_eq!(page.items[1].title, "更新后标题");
        assert_eq!(page.items[1].item_url, "https://noon.com/p/1");
        assert_eq!(page.items[1].monthly_sales, 88);
        assert_eq!(
            page.items[1].monthly_sales_amount,
            Money::new(Decimal::from(4321), Currency::Sar)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_funnel_snapshot_partial_json_uses_defaults() {
        let parsed: FunnelSnapshot =
            serde_json::from_str(r#"{"seen":30,"zero_sales":4,"inserted":20}"#)
                .expect("partial funnel snapshot should deserialize");
        assert_eq!(parsed.seen, 30);
        assert_eq!(parsed.zero_sales, 4);
        assert_eq!(parsed.inserted, 20);
        assert_eq!(parsed.pre_rejected, 0);
        assert_eq!(parsed.post_rejected, 0);
        assert_eq!(parsed.overridden, 0);
        assert!(parsed.by_code.is_empty());
    }

    #[tokio::test]
    async fn test_rejection_redesign_only_filter() {
        let dir = std::env::temp_dir().join(format!("sel_rej_redesign_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("test.db");
        let _ = std::fs::remove_file(&path);
        let repo = SqliteSelectionRejectionRepository::open_path(&path).expect("open repo");
        let ctx = ExecutionContext::local_default();

        // 1) 符合可改造条件：post_source + margin_below_target + score=78
        let mut hit = record(9, "hit-1", GateStage::PostSource);
        hit.reject_code = "margin_below_target".to_string();
        hit.blue_ocean_score = Some(Decimal::from(78));
        repo.upsert_rejection(&ctx, &hit).await.expect("hit");

        // 2) 搜前拦截即使分高也不应算进改造池
        let mut pre = record(9, "pre-1", GateStage::PreSource);
        pre.reject_code = "red_ocean_sellers".to_string();
        pre.blue_ocean_score = Some(Decimal::from(88));
        repo.upsert_rejection(&ctx, &pre).await.expect("pre");

        // 3) 搜后低分不应算进改造池
        let mut low = record(9, "low-1", GateStage::PostSource);
        low.reject_code = "below_breakeven".to_string();
        low.blue_ocean_score = Some(Decimal::from(60));
        repo.upsert_rejection(&ctx, &low).await.expect("low");

        let page = repo
            .list_for_task(
                &ctx,
                9,
                &RejectionFilter {
                    redesign_only: true,
                    ..RejectionFilter::default()
                },
                PageRequest::default(),
            )
            .await
            .expect("list redesign_only");
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].item_id, "hit-1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
