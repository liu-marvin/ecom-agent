//! Ozon 价格与税率的字符串归一化。

use serde_json::Value;

/// vat → Ozon /v3/product/import 要求的字符串形态（"0" / "0.1" / "0.2"）。
///
/// 本地存的是百分数（0/10/20，前端 select 的语义）或小数字符串（"0.1"）：
/// - 10 → "0.1"，20 → "0.2"，0 → "0"；
/// - 已是小数（0.1/0.2）或对应字符串 → 原样归一；
/// - 其他税率（如 5%）：>1 视为百分数除以 100；
/// - 缺失/非数字 → "0"（调用方在发布校验后才会走到这里，缺失必已被拦截，此为双保险）。
pub(crate) fn ozon_vat_string(v: Option<&Value>) -> String {
    let n = v.and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
    });
    match n {
        Some(x) if x.abs() < 1e-9 => "0".to_string(),
        Some(x) if (x - 10.0).abs() < 1e-9 || (x - 0.1).abs() < 1e-9 => "0.1".to_string(),
        Some(x) if (x - 20.0).abs() < 1e-9 || (x - 0.2).abs() < 1e-9 => "0.2".to_string(),
        Some(x) => {
            let f = if x > 1.0 { x / 100.0 } else { x };
            format!("{}", f)
        }
        None => "0".to_string(),
    }
}

/// 任意价格入参 → f64（草稿里既可能是 number，也可能是前端传来的字符串）。
///
/// 无法解析 / 非有限值 / 负数 → 0.0（调用方按业务语义决定如何处理 0）。
pub(crate) fn price_to_f64(v: Option<&Value>) -> f64 {
    let n = v.and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_i64().map(|i| i as f64))
            .or_else(|| {
                v.as_str()
                    .and_then(|s| s.trim().replace(',', ".").parse::<f64>().ok())
            })
    });
    match n {
        Some(x) if x.is_finite() && x > 0.0 => x,
        _ => 0.0,
    }
}

/// 价格 → Ozon /v3/product/import 要求的字符串形态。
///
/// Ozon 的 `price` / `old_price` / `marketing_price` 等是 **string** 字段（proto3）：
/// 传 JSON number（如 `1630.0` 或 `1630`）会被拒——
/// `proto: invalid value for string field old_price: 1630.0`。
/// 草稿库里价格以 REAL 存储（读取即 f64），因此提交前必须显式转字符串。
///
/// 形态：四舍五入到 2 位小数并去掉无意义的尾随零（1630.0 → "1630"，1234.567 → "1234.57"）。
/// 缺失/非数字/≤0 → "0"（Ozon 视 "0" 为未设置）。
pub(crate) fn ozon_price_string(v: Option<&Value>) -> String {
    let x = price_to_f64(v);
    if x <= 0.0 {
        return "0".to_string();
    }
    let rounded = (x * 100.0).round() / 100.0;
    let s = format!("{:.2}", rounded);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// old_price → Ozon 字符串形态：必须 **大于** price，否则回落 "0"。
///
/// Ozon 校验划线价必须高于售价（否则整批 items 被拒）；采集价低于我方售价是常态
/// （1688 采集 + 卢布换算后划线价可能反而更低），此时宁可不展示划线价。
pub(crate) fn ozon_old_price_string(old: Option<&Value>, price: f64) -> String {
    let o = price_to_f64(old);
    if o <= 0.0 || (price > 0.0 && o <= price) {
        return "0".to_string();
    }
    let rounded = (o * 100.0).round() / 100.0;
    let s = format!("{:.2}", rounded);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}
