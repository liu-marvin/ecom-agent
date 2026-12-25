//! Ozon 上架后反馈同步服务：四路回拉 → 合并 → 落库，以及定时/手动触发。
//!
//! 设计要点：
//! - 四路接口（状态 / 内容评级 / 价格指数 / 分仓库存）互相独立，单路失败不阻断其它路；
//! - 凭证或权限类错误（HTTP 403 code 7 / 401 code 16）立即中止本轮，避免无意义重试刷日志；
//! - 内容评级在审核期会返回 null「计算中」，落库保持 NULL 而非 0 分；
//! - 后台每 6h 拉一次，手动刷新走同一个 `sync_once`。
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::adapter_port::adapters::ozon_api::OzonApiAdapter;
use crate::adapter_port::ozon_port::{ozon_code_hint_for, ozon_error_code, OzonError, OzonPort};
use crate::persistence::blocking;
use crate::persistence::repositories::OzonFeedbackRepository;

use super::ozon_feedback_parse::{
    build_feedback_row, parse_info_list, parse_prices, parse_ratings, parse_stocks, raw_for,
};

/// 同步间隔：审核结果 / 内容评级通常 1 天内稳定，6h 足够且远离限流。
const SYNC_INTERVAL_SECS: u64 = 6 * 3600;
/// Ozon 各接口单批上限（prices v5 / stocks v4 均为 100）。
const BATCH_SIZE: usize = 100;
static SYNC_STARTED: AtomicBool = AtomicBool::new(false);

pub struct OzonFeedbackService {
    port: Arc<dyn OzonPort>,
}

pub(crate) fn base_url() -> String {
    crate::config::load()
        .get("ozon")
        .and_then(|v| v.get("api_base"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://api-seller.ozon.ru")
        .to_string()
}

fn txt(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// 按店铺取凭证；`shop_id=0` 取第一家配置了凭证的店铺。
pub(crate) async fn shop_credentials(shop_id: i64) -> Option<(String, String)> {
    let (sql, params) = if shop_id > 0 {
        (
            "SELECT client_id, api_key FROM shops WHERE id=? LIMIT 1".to_string(),
            vec![json!(shop_id)],
        )
    } else {
        (
            "SELECT client_id, api_key FROM shops WHERE client_id<>'' AND api_key<>'' \
             ORDER BY id LIMIT 1"
                .to_string(),
            vec![],
        )
    };
    let row = blocking::get_one_vals(sql, params).await.ok().flatten()?;
    let cid = txt(&row, "client_id");
    let key = txt(&row, "api_key");
    if cid.is_empty() || key.is_empty() {
        None
    } else {
        Some((cid, key))
    }
}

/// 单路结果归一：非凭证错误记下来继续；凭证/权限错误返回 `fatal=true` 让调用方中止。
fn settle(label: &str, r: Result<Value, OzonError>, errors: &mut Vec<String>) -> (Value, bool) {
    match r {
        Ok(v) => (v, false),
        Err(e) => {
            let fatal = e.is_credential();
            let msg = format!("{}: {}", label, e);
            if !fatal {
                log::warn!("[ozon_feedback] {}（本路跳过）", msg);
            }
            errors.push(msg);
            (Value::Null, fatal)
        }
    }
}

fn run_id() -> String {
    format!("fb-{}", chrono::Local::now().format("%Y%m%d%H%M%S%3f"))
}

impl OzonFeedbackService {
    pub async fn from_shop(shop_id: i64) -> Option<Self> {
        let (cid, key) = shop_credentials(shop_id).await?;
        Some(Self {
            port: Arc::new(OzonApiAdapter::new(base_url(), cid, key)),
        })
    }

    /// 一轮同步。`offer_ids` 非空时只刷新指定商品（手动单条刷新用）。
    pub async fn sync_once(
        &self,
        shop_id: i64,
        offer_ids: Option<Vec<String>>,
    ) -> Result<Value, String> {
        let mut targets = OzonFeedbackRepository::list_sync_targets(shop_id)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(ref ids) = offer_ids {
            targets.retain(|t| ids.contains(&txt(t, "offer_id")));
        }
        let rid = run_id();
        let scope = if offer_ids.is_some() {
            "manual"
        } else {
            "scheduled"
        };
        OzonFeedbackRepository::start_run(&rid, shop_id, scope, targets.len())
            .await
            .map_err(|e| e.to_string())?;

        let mut errors: Vec<String> = Vec::new();
        let mut succeeded = 0usize;
        let mut failed = 0usize;
        for chunk in targets.chunks(BATCH_SIZE) {
            match self.sync_chunk(chunk, &mut errors).await {
                Ok((ok, bad)) => {
                    succeeded += ok;
                    failed += bad;
                }
                Err(fatal) => {
                    OzonFeedbackRepository::finish_run(
                        &rid,
                        "failed",
                        succeeded,
                        failed,
                        targets.len().saturating_sub(succeeded + failed),
                        &fatal,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    return Err(fatal);
                }
            }
        }
        let last_error = errors.join(" | ");
        let status = if failed > 0 { "partial" } else { "success" };
        OzonFeedbackRepository::finish_run(&rid, status, succeeded, failed, 0, &last_error)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "ok": true, "run_id": rid, "total": targets.len(),
            "succeeded": succeeded, "failed": failed,
            "skipped": targets.len().saturating_sub(succeeded + failed),
            "errors": errors,
        }))
    }

    /// 一批 ≤100 个 offer：四路拉取 → 合并 → upsert。
    async fn sync_chunk(
        &self,
        chunk: &[Value],
        errors: &mut Vec<String>,
    ) -> Result<(usize, usize), String> {
        let offers: Vec<String> = chunk.iter().map(|t| txt(t, "offer_id")).collect();
        let (info_resp, fatal) = settle(
            "商品状态",
            self.port.product_info_list(&offers).await,
            errors,
        );
        if fatal {
            return Err(errors.last().cloned().unwrap_or_default());
        }
        let info = parse_info_list(&info_resp);

        // 三码映射：Ozon 返回的 product_id / sku 回写草稿，后续回拉不再依赖全量扫描。
        let mut skus: Vec<String> = Vec::new();
        for t in chunk {
            let offer = txt(t, "offer_id");
            let pid = info
                .get(&offer)
                .map(|i| i.product_id.clone())
                .unwrap_or_default();
            let sku = ozon_sku(t, info.get(&offer));
            if !sku.is_empty() && !skus.contains(&sku) {
                skus.push(sku.clone());
            }
            let draft_id = t.get("draft_id").and_then(|v| v.as_i64()).unwrap_or(0);
            if draft_id > 0 {
                let _ = OzonFeedbackRepository::set_draft_ozon_ids(draft_id, &pid, &sku).await;
            }
        }
        let (rating_resp, fatal) = settle(
            "内容评级",
            self.port.product_rating_by_sku(&skus).await,
            errors,
        );
        if fatal {
            return Err(errors.last().cloned().unwrap_or_default());
        }
        let (price_resp, _) = settle("价格指数", self.port.product_prices(&offers).await, errors);
        let (stock_resp, _) = settle("分仓库存", self.port.product_stocks(&offers).await, errors);

        let ratings = parse_ratings(&rating_resp);
        let prices = parse_prices(&price_resp);
        let stocks = parse_stocks(&stock_resp);
        let last_error = errors.join(" | ");
        let mut ok = 0usize;
        let mut bad = 0usize;
        for t in chunk {
            let offer = txt(t, "offer_id");
            let sku = ozon_sku(t, info.get(&offer));
            let raw = json!({
                "info": raw_for(&info_resp, "offer_id", &offer),
                "rating": raw_for(&rating_resp, "sku", &sku),
                "price": raw_for(&price_resp, "offer_id", &offer),
                "stock": raw_for(&stock_resp, "offer_id", &offer),
            });
            let row = build_feedback_row(
                t,
                info.get(&offer),
                ratings.get(&sku),
                prices.get(&offer),
                stocks.get(&offer),
                &json!([]),
                &raw,
                &last_error,
            );
            match OzonFeedbackRepository::upsert_feedback(&row).await {
                Ok(_) => ok += 1,
                Err(e) => {
                    log::warn!("[ozon_feedback] {} 落库失败: {}", offer, e);
                    bad += 1;
                }
            }
        }
        Ok((ok, bad))
    }

    /// 权限体检：逐个探测只读接口，明确区分「密钥填错 / 账户被关 / 接口可用」。
    /// 不探测写接口，避免体检本身改动线上库存。
    pub async fn check_permissions(&self) -> Value {
        let probes = vec![
            probe(
                "商品状态 /v3/product/info/list",
                self.port.product_info_list(&["__probe__".into()]).await,
            ),
            probe(
                "内容评级 /v1/product/rating-by-sku",
                self.port.product_rating_by_sku(&["0".into()]).await,
            ),
            probe(
                "价格指数 /v5/product/info/prices",
                self.port.product_prices(&["__probe__".into()]).await,
            ),
            probe(
                "分仓库存 /v4/product/info/stocks",
                self.port.product_stocks(&["__probe__".into()]).await,
            ),
            probe(
                "仓库列表 /v2/warehouse/list",
                self.port.warehouse_list(1, "").await,
            ),
            probe(
                "OGL 发运配送方式 /v2/carriage/delivery/list",
                self.port.carriage_delivery_list(&json!({})).await,
            ),
        ];
        let ok_count = probes.iter().filter(|p| p["ok"] == true).count();
        let blocked = probes
            .iter()
            .all(|p| matches!(p["code"].as_i64(), Some(7) | Some(16)));
        // code 7 有「密钥停用」与「账户 API 被关」两种文案，按首个探测结果给出对应处置建议。
        let hint = if blocked {
            probes
                .iter()
                .find_map(|p| {
                    let code = p["code"].as_i64()?;
                    let message = p["error"].as_str().unwrap_or("");
                    ozon_code_hint_for(code, message)
                })
                .unwrap_or("")
        } else {
            ""
        };
        // O6 凭证级停用埋点：blocked 是「6 路探测全被 code 7/16 拒绝」这一事实的
        // 唯一确证分支；kind/code/available 全取运行期值，不改下方 API JSON 结构。
        if blocked {
            log_ozon_credential_blocked(&probes, ok_count);
        }
        json!({
            "ok": ok_count > 0,
            "blocked": blocked,
            "available": ok_count,
            "total": probes.len(),
            "hint": hint,
            "probes": probes,
        })
    }

    /// 启动后台定时同步（幂等 CAS，无 tokio 运行时时跳过）。
    pub fn spawn_background() -> bool {
        if SYNC_STARTED
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async {
                    loop {
                        match Self::from_shop(0).await {
                            Some(svc) => match svc.sync_once(0, None).await {
                                Ok(v) => log::info!(
                                    "[ozon_feedback] 定时同步完成 | {}/{}",
                                    v["succeeded"],
                                    v["total"]
                                ),
                                Err(e) => log::warn!("[ozon_feedback] 定时同步跳过: {}", e),
                            },
                            None => log::info!("[ozon_feedback] 未配置店铺凭证，跳过本轮同步"),
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(SYNC_INTERVAL_SECS))
                            .await;
                    }
                });
                true
            }
            Err(_) => {
                SYNC_STARTED.store(false, Ordering::SeqCst);
                false
            }
        }
    }
}

/// 站点 sku 优先用本次 info 返回值，回退到草稿已存值。
fn ozon_sku(target: &Value, info: Option<&super::ozon_feedback_parse::InfoFields>) -> String {
    let fresh = info.map(|i| i.sku.clone()).unwrap_or_default();
    if !fresh.is_empty() {
        return fresh;
    }
    txt(target, "ozon_sku")
}

fn probe(label: &str, r: Result<Value, OzonError>) -> Value {
    match r {
        Ok(_) => json!({ "name": label, "ok": true }),
        Err(OzonError::Api(v)) => json!({
            "name": label, "ok": false,
            "code": ozon_error_code(&v),
            "error": v.get("message").and_then(|x| x.as_str()).unwrap_or(""),
        }),
        Err(e) => json!({ "name": label, "ok": false, "error": e.to_string() }),
    }
}

/// 凭证探测全数被拒时的日志埋点（O6）。仅在 check_permissions 判定 blocked 时调用，
/// 即「6 路探测全被 code 7/16 拒绝」这一凭证停用事实的确证点，不臆造触发分支。
/// kind 按 Ozon 原文区分密钥停用 / 账户 API 被关；code 与 available 均取运行期
/// 动态值（available=ok_count），绝不写死 total=6 或 available=6/6 常量断言。
fn log_ozon_credential_blocked(probes: &[Value], ok_count: usize) {
    let (code, message) = probes
        .iter()
        .find_map(|p| {
            let code = p["code"].as_i64()?;
            let message = p["error"].as_str().unwrap_or("");
            Some((code, message))
        })
        .unwrap_or((0, ""));
    let lower = message.to_ascii_lowercase();
    let kind = if lower.contains("deactivated")
        || lower.contains("use another one")
        || lower.contains("generate a new one")
    {
        "key_deactivated"
    } else {
        "account_disabled"
    };
    log::warn!(
        "event=ozon_credential kind={} code={} available={}",
        kind,
        code,
        ok_count
    );
}
