//! 入库落库：主商品写入、SKU/平台详情关联写入、货源写入与批量回写。

use crate::adapter_port::factory as adapter_factory;
use crate::application::profit_calc::SourceProfitInfo;
use crate::collectors;
use crate::collectors::build_ozon_listing_detail;
use crate::domain::{Product, Source};
use crate::persistence::repositories::{
    ListingDetailRepository, ProductRepository, ProductSkuRepository,
    RusqliteListingDetailRepository, RusqliteProductRepository, RusqliteProductSkuRepository,
    RusqliteSourceRepository, SourceRepository,
};
use crate::source_collector::SourceProduct;

use serde_json::{json, Value};

use super::SourcingService;

/// 判定货源平台：链接域名是硬证据，优先于采集器写入的字段；
/// 链接缺失或经过改写时回退 `SourceProduct.platform`（手工添加货源走这条）。
pub(crate) fn resolve_platform(s: &SourceProduct) -> String {
    let link = s.link.to_ascii_lowercase();
    if link.contains("1688.com") {
        return "1688".to_string();
    }
    if link.contains("pinduoduo.com") || link.contains("yangkeduo.com") {
        return "pdd".to_string();
    }
    match s.platform.trim().to_ascii_lowercase().as_str() {
        "1688" => "1688".to_string(),
        "pdd" => "pdd".to_string(),
        _ => String::new(),
    }
}

impl SourcingService {
    /// 主商品入库：去重判断 + 定价纯计算 + 组装 raw 列 + 关联写入（保持旧口径签名兼容）。
    pub async fn insert_product(
        task: &Value,
        it: &collectors::RawOzonItem,
        source: Option<&SourceProduct>,
        eff_weight: f64,
        eff_l: f64,
        eff_w: f64,
        eff_h: f64,
        intl: f64,
        tail: f64,
        ccr: f64,
        adr: f64,
    ) -> Result<(i64, bool), String> {
        Self::insert_product_with_policy(
            task, it, source, eff_weight, eff_l, eff_w, eff_h, intl, tail, ccr, adr, None,
        )
        .await
    }

    /// 支持按选品策略入库：传入 `Some(policy)` 时走选品 v2 `@deal_price` 双口径；`None` 保持旧口径。
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_product_with_policy(
        task: &Value,
        it: &collectors::RawOzonItem,
        source: Option<&SourceProduct>,
        eff_weight: f64,
        eff_l: f64,
        eff_w: f64,
        eff_h: f64,
        intl: f64,
        _tail: f64, // OGL 官方费率已含尾程，保留参数兼容性但不使用
        ccr: f64,
        adr: f64,
        policy: Option<&selection_core::SelectionPolicy>,
    ) -> Result<(i64, bool), String> {
        let task_id = task.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        if task_id > 0 && it.sku > 0 {
            if let Some(existing_id) =
                RusqliteProductRepository::find_id_by_task_sku(task_id, it.sku)
                    .await
                    .map_err(|e| e.to_string())?
            {
                log::info!(
                    "[入库] 任务 {} 的 SKU {} 已存在（product_id={}），跳过重复主商品写入",
                    task_id,
                    it.sku,
                    existing_id
                );
                return Ok((existing_id, false));
            }
        }

        // 定价 / 派生是纯计算（无 DB 副作用），已抽成 `compute_insert_pricing` 便于单测。
        // 汇率由调用方取一次后传入，纯计算内部不读全局缓存。
        // OGL 官方费率已含尾程，tail 传 0
        let rate = adapter_factory::build_exchange().current_rate();
        let pricing = match policy {
            Some(p) => Self::compute_insert_pricing_v2(
                task, it, source, eff_weight, eff_l, eff_w, eff_h, intl, ccr, adr, rate, p,
            ),
            None => Self::compute_insert_pricing(
                task, it, source, eff_weight, eff_l, eff_w, eff_h, intl, 0.0, ccr, adr, rate,
            ),
        };
        if let Some(sp) = source {
            let mut verified = sp.clone();
            super::unit_quote::bind(&super::unit_quote::item_target(it), &it.brand, &mut verified)?;
            if verified.price != sp.price || crate::application::profit_calc::lowest(it).is_none()
                || !pricing.margin.is_finite() || pricing.margin < crate::application::f(task, "min_profit_margin").max(0.0) || pricing.my_price <= 0.0 {
                return Err("单件报价不一致、最低跟卖价缺失或利润不足，禁止入库".into());
            }
        }
        let raw = Self::build_product_raw(
            task,
            it,
            source,
            &pricing,
            [eff_weight, eff_l, eff_w, eff_h],
            [intl, 0.0, ccr, adr], // OGL 已含尾程
        );

        // M4（Tier A）：经 ProductRepository::insert 走 spawn_blocking 隔离阻塞 I/O（修复评审 D2）。
        let product = Product {
            raw,
            ..Default::default()
        };
        let pid = RusqliteProductRepository::insert(&product)
            .await
            .map_err(|e| e.to_string())?;

        Self::persist_related(pid, it).await;
        Ok((pid, true))
    }

    /// 主商品入库后的关联写入：SKU 子表 + 平台详情。均为非致命，失败仅告警。
    async fn persist_related(pid: i64, it: &collectors::RawOzonItem) {
        // R3 多 SKU：将采集端 SKU 列表持久化到 `product_skus` 表（按 product_id 整体替换）。
        // 非致命：SKU 写入失败仅告警，不阻断主商品入库，向后兼容单 SKU 流程（it.skus 为空时跳过）。
        if !it.skus.is_empty() {
            if let Err(e) = RusqliteProductSkuRepository::replace_for_product(pid, &it.skus).await {
                log::warn!("[入库] 商品 {} 的 SKU 写入失败（已忽略）：{}", pid, e);
            }
        }
        // R3 平台详情：若采集端已回写 PDP 深采字段，则按 (product_id, platform) 落 listing_details，
        // 不再往宽表加列。非致命：失败仅告警。platform 当前固定 "ozon"（R1 平台泛化后改为取自任务）。
        if let Some(ref pdp) = it.pdp {
            let mut detail = build_ozon_listing_detail(pdp);
            detail.product_id = pid;
            if let Err(e) = RusqliteListingDetailRepository::upsert(&detail).await {
                log::warn!("[入库] 商品 {} 的平台详情写入失败（已忽略）：{}", pid, e);
            }
        }
    }

    /// 写入货源模块（图片搜同款）抽取到的真实货源（含运费/重量/尺寸/起批数量新列）。
    /// 缺失值（weight/dims 未取得）写 NULL，不写 0，与全局「缺失即 NULL」约定一致。
    /// 返回 Result，避免单条写入失败导致整个任务崩溃。
    /// `selected` 用于标识当前被采纳的货源（主表定价依据），同商品下应只有一条为 1。
    pub async fn insert_source_product(
        pid: i64,
        s: &SourceProduct,
        selected: i32,
    ) -> Result<i64, String> {
        // 去重键带 platform：不同平台的同一链接不互相吞掉；link 为空时按平台去重，
        // 避免无详情链接的货源被每次补齐反复写新行。两者都空时无可用键，保持不去重。
        let platform = resolve_platform(s);
        if !s.link.is_empty() || !platform.is_empty() {
            if let Some(existing) =
                RusqliteSourceRepository::find_by_platform_link(pid, &platform, &s.link)
                    .await
                    .map_err(|e| e.to_string())?
            {
                log::info!(
                    "[货源] 商品 {} 的 {}/{} 货源已存在（source_id={}），跳过重复写入",
                    pid,
                    platform,
                    s.link,
                    existing.id
                );
                return Ok(existing.id);
            }
        }
        // M4（Tier A）：经 SourceRepository::insert 走 spawn_blocking 隔离阻塞 I/O（修复评审 D2）。
        let source = Source {
            product_id: pid,
            image: s.image.clone(),
            description: s.description.clone(),
            images: s.images.clone(),
            product_name: s.product_name.clone(),
            spec: s.spec.clone(),
            monthly_sales: s.monthly_sales,
            price: s.price,
            stock: s.stock,
            moq: s.moq,
            link: s.link.clone(),
            selected,
            platform: platform.clone(),
            // 缺失值（weight/dims 未取得）写 NULL，不写 0，与全局「缺失即 NULL」约定一致。
            freight_price: Some(s.freight_price),
            weight_kg: if s.weight_kg > 0.0 {
                Some(s.weight_kg)
            } else {
                None
            },
            length_cm: if s.length_cm > 0.0 {
                Some(s.length_cm)
            } else {
                None
            },
            width_cm: if s.width_cm > 0.0 {
                Some(s.width_cm)
            } else {
                None
            },
            height_cm: if s.height_cm > 0.0 {
                Some(s.height_cm)
            } else {
                None
            },
            shipping_time: s.shipping_time.clone(),
            skus: s.skus.clone(),
            reference_images: s.reference_images.clone(),
            ..Default::default()
        };
        RusqliteSourceRepository::insert(&source)
            .await
            .map_err(|e| e.to_string())
    }

    /// 将全部货源计算结果批量写入 `product_sources` 表。
    ///
    /// - 第一条 `qualifies=true` 的货源标记 `selected=1`（主表定价依据），
    ///   其余货源（含未达标者）标记 `selected=0`。
    /// - 单条写入失败不会阻塞后续条目，失败信息写入 `logs`。
    /// - 返回 `(成功条数, 失败条数)`，便于调用方统计与日志记录。
    pub async fn persist_source_results(
        product_id: i64,
        results: &[SourceProfitInfo],
        logs: &mut Vec<String>,
    ) -> (usize, usize) {
        // 找到第一条达标货源的索引；理论上调用方已保证至少一条达标。
        let selected_idx = results.iter().position(|r| r.qualifies).unwrap_or(0);
        let mut success = 0usize;
        let mut failed = 0usize;
        for (idx, info) in results.iter().enumerate() {
            let selected = if idx == selected_idx { 1 } else { 0 };
            match Self::insert_source_product(product_id, &info.source, selected).await {
                Ok(id) => {
                    log::info!(
                        "[1688] 商品 {} 排名 {} 货源已写入 product_sources (id={}, selected={}, qualifies={}, margin={:.2}%)",
                        product_id, idx, id, selected, info.qualifies, info.profit_margin * 100.0
                    );
                    success += 1;
                }
                Err(e) => {
                    log::warn!(
                        "[1688] 商品 {} 排名 {} 货源写入失败: {}",
                        product_id,
                        idx,
                        e
                    );
                    logs.push(format!(
                        "[{}] [1688] 商品 {} 排名 {} 货源写入失败（跳过）: {}",
                        crate::application::now_str(),
                        product_id,
                        idx,
                        e
                    ));
                    failed += 1;
                }
            }
        }
        if failed > 0 {
            logs.push(format!(
                "[{}] [1688] 商品 {} 批量写入货源：成功 {} 条，失败 {} 条",
                crate::application::now_str(),
                product_id,
                success,
                failed
            ));
        }
        (success, failed)
    }

    /// 货源运费落库值（设计 §溯源列）：
    /// - 有来源时写真实运费（含 0 / 包邮），以便与「未知(NULL)」区分；
    /// - 无来源时写 NULL。
    /// 运费不参与定价，仅影响溯源展示，故此处严格区分「免费」与「未知」。
    pub fn source_freight_db_value(source: Option<&SourceProduct>, freight: f64) -> Value {
        if source.is_some() {
            json!(freight)
        } else {
            Value::Null
        }
    }
}
