//! 合同币种 / VAT 归一化与 Ozon 导入结果聚合（纯函数，IO 在 submission.rs）。
//!
//! 事故背景（2026-11-07）：Eastbuy2 是中国主体，合同币种 CNY；草稿按 RUB 提交
//! 被 Ozon 以 `currency_differs_from_contract` 拒绝（第一次任务 failed、重复提交
//! 的第二次 skipped）。另外 `/v3/product/import` 返回 task_id 只代表「受理」，
//! 必须轮询 `/v1/product/import/info` 消费逐条校验结果，才能如实落地状态。

use serde_json::{json, Value};

use super::ozon_price::price_to_f64;

/// `/v1/product/import/info` 逐条结果的聚合判定。
pub(crate) enum ImportOutcome {
    /// 全部条目 imported —— 可以放心标记「已上架」。
    Imported,
    /// Ozon 仍在处理（轮询窗口内未出结果），草稿保持 importing。
    Pending,
    /// 至少一条 failed/skipped，携带聚合后的错误文案（含 offer_id 前缀）。
    Failed(String),
}

/// 从 /v1/seller/info 响应取 `company.<key>`（大写归一，空串视为缺失）。
fn company_field(info: &Value, key: &str) -> Option<String> {
    info.get("company")
        .and_then(|c| c.get(key))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_uppercase())
        .filter(|s| !s.is_empty())
}

/// 合同币种（如 "CNY" / "RUB"）。
pub(crate) fn contract_currency(info: &Value) -> Option<String> {
    company_field(info, "currency")
}

/// 卖家主体国家（如 "CHN" / "RUS"）。
pub(crate) fn contract_country(info: &Value) -> Option<String> {
    company_field(info, "country")
}

/// 当前工具支持的换算币种对（其余交由 Ozon 报错兜底）。
fn is_supported_pair(from: &str, to: &str) -> bool {
    let (f, t) = (from.to_uppercase(), to.to_uppercase());
    matches!((f.as_str(), t.as_str()), ("RUB", "CNY") | ("CNY", "RUB"))
}

/// 价格换算：`rub_to_cny_rate` = 1 RUB 兑 CNY 数量（exchange 模块口径）。
///
/// price ≤ 0 / 汇率未就绪 / 同币种 / 不支持币种对 → 原样返回，由上层拦截。
pub(crate) fn convert_price(price: f64, from: &str, to: &str, rub_to_cny_rate: f64) -> f64 {
    if price <= 0.0 || rub_to_cny_rate <= 0.0 {
        return price;
    }
    let (f, t) = (from.to_uppercase(), to.to_uppercase());
    if f == t {
        return price;
    }
    let converted = match (f.as_str(), t.as_str()) {
        ("RUB", "CNY") => price * rub_to_cny_rate,
        ("CNY", "RUB") => price / rub_to_cny_rate,
        _ => return price,
    };
    (converted * 100.0).round() / 100.0
}

/// 把草稿价格字段整体换算到合同币种并改写 `currency_code`。
///
/// 覆盖 `price` / `old_price` 与 `extra_data.commercial` 的四个价格策略字段
/// （marketing_price / premium_price / min_ozon_price / old_ozon_price）。
/// 返回是否发生了改写；币种一致 / 币种对不支持 / 汇率 ≤ 0 时不做任何改动。
pub(crate) fn normalize_draft_currency(
    draft: &mut Value,
    contract: &str,
    rub_to_cny_rate: f64,
) -> bool {
    let from = draft
        .get("currency_code")
        .and_then(|v| v.as_str())
        .unwrap_or("RUB")
        .to_string();
    if from.eq_ignore_ascii_case(contract)
        || !is_supported_pair(&from, contract)
        || rub_to_cny_rate <= 0.0
    {
        return false;
    }
    let rewrite = |v: &mut Value| {
        let p = convert_price(price_to_f64(Some(v)), &from, contract, rub_to_cny_rate);
        *v = json!(p);
    };
    if let Some(v) = draft.get_mut("price") {
        rewrite(v);
    }
    if let Some(v) = draft.get_mut("old_price") {
        rewrite(v);
    }
    // 变体 SKU 价格同口径换算（load_skus_into_draft 已把 listing_draft_skus 注入 variants）。
    if let Some(arr) = draft.get_mut("variants").and_then(|v| v.as_array_mut()) {
        for v in arr.iter_mut() {
            for key in ["price", "old_price"] {
                if let Some(p) = v.get_mut(key) {
                    rewrite(p);
                }
            }
        }
    }
    if let Some(comm) = draft
        .get_mut("extra_data")
        .and_then(|e| e.get_mut("commercial"))
    {
        for key in [
            "marketing_price",
            "premium_price",
            "min_ozon_price",
            "old_ozon_price",
        ] {
            if let Some(v) = comm.get_mut(key) {
                rewrite(v);
            }
        }
    }
    draft["currency_code"] = json!(contract.to_uppercase());
    true
}

/// VAT 归一：中国主体（CHN）税率必须 0%，否则 Ozon 警告
/// `vat_not_zero_banned_in_country`。非中国主体不干预。
pub(crate) fn normalize_vat_for_country(draft: &mut Value, country: &str) {
    if country.eq_ignore_ascii_case("CHN") {
        draft["vat"] = json!(0.0);
    }
}

/// 聚合 `/v1/product/import/info` 响应。
///
/// 判定规则：任一 failed/skipped → `Failed`（先看失败，防止「一条成功掩盖另一条被拒」）；
/// 全部 imported → `Imported`；仍有条目在处理（pending/未知状态，含响应缺
/// result/items）→ `Pending`。
pub(crate) fn aggregate_import_result(info: &Value) -> ImportOutcome {
    let items = info
        .get("result")
        .and_then(|r| r.get("items"))
        .and_then(|i| i.as_array());
    let Some(items) = items else {
        return ImportOutcome::Pending;
    };
    if items.is_empty() {
        return ImportOutcome::Pending;
    }
    let mut errors: Vec<String> = Vec::new();
    let mut all_done = true;
    for it in items {
        // 状态枚举：imported / failed / skipped 为终态；pending 等其余视为处理中。
        match it
            .get("status")
            .and_then(|s| s.as_str())
            .unwrap_or("pending")
        {
            "imported" => {}
            "failed" | "skipped" => errors.push(item_error_text(it)),
            _ => all_done = false,
        }
    }
    if !errors.is_empty() {
        ImportOutcome::Failed(errors.join("; "))
    } else if all_done {
        ImportOutcome::Imported
    } else {
        ImportOutcome::Pending
    }
}

/// 单条目错误文案：`[offer_id] Ozon message`；skipped 无 errors 时给通用说明。
fn item_error_text(item: &Value) -> String {
    let offer = item.get("offer_id").and_then(|v| v.as_str()).unwrap_or("?");
    let mut msgs: Vec<String> = item
        .get("errors")
        .and_then(|e| e.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    e.get("message")
                        .and_then(|m| m.as_str())
                        .map(|s| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    if msgs.is_empty() {
        msgs.push(
            "Ozon 跳过该条目（常见原因：同一 offer_id 的上一个导入任务还在处理中）".to_string(),
        );
    }
    format!("[{}] {}", offer, msgs.join("; "))
}
