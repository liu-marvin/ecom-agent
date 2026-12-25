//! 汇率模块：RUB -> CNY。真实请求外部 API，带内存缓存。
//! 主源：open.er-api.com (返回 1 RUB = X CNY)
//! 备源：cbr-xml-daily.ru (返回 1 CNY = X RUB，需取倒数)
use anyhow::{anyhow, Result};
use chrono::{DateTime, Local};
use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};

static CACHE: OnceLock<Mutex<CachedRate>> = OnceLock::new();

struct CachedRate {
    rate: f64,
    updated_at: Option<DateTime<Local>>,
    source: String,
}

fn cache() -> &'static Mutex<CachedRate> {
    CACHE.get_or_init(|| {
        Mutex::new(CachedRate {
            rate: 0.0,
            updated_at: None,
            source: String::new(),
        })
    })
}

/// 同步读取当前缓存汇率。如果为 0，说明尚未刷新成功。
pub fn current_rate() -> f64 {
    cache().lock().unwrap().rate
}

/// 当前汇率信息（用于前端展示）。
pub fn rate_info() -> Value {
    let c = cache().lock().unwrap();
    json!({
        "rate": c.rate,
        "updated_at": c.updated_at.map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default(),
        "source": c.source,
    })
}

/// 异步刷新汇率，返回结果。
pub async fn refresh_rate() -> Value {
    match fetch_rate().await {
        Ok((rate, source)) => {
            let mut c = cache().lock().unwrap();
            c.rate = rate;
            c.updated_at = Some(Local::now());
            c.source = source.clone();
            json!({ "ok": true, "rate": rate, "source": source })
        }
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

/// 确保汇率可用：如果缓存为 0，则尝试刷新一次。
pub async fn ensure_rate() -> f64 {
    let r = current_rate();
    if r > 0.0 {
        return r;
    }
    refresh_rate().await;
    current_rate()
}

/// 将卢布金额按当前汇率换算为人民币。
pub fn rub_to_cny(rub: f64) -> f64 {
    rub * current_rate()
}

/// 将人民币金额按当前汇率换算为卢布。
pub fn cny_to_rub(cny: f64) -> f64 {
    let rate = current_rate();
    if rate > 0.0 {
        cny / rate
    } else {
        0.0
    }
}

async fn fetch_rate() -> Result<(f64, String)> {
    if let Ok(r) = fetch_open_er_api().await {
        return Ok(r);
    }
    if let Ok(r) = fetch_cbr().await {
        return Ok(r);
    }
    Err(anyhow!("所有汇率源均不可用"))
}

async fn fetch_open_er_api() -> Result<(f64, String)> {
    let client = crate::egress::direct_builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let resp = client
        .get("https://open.er-api.com/v6/latest/RUB")
        .send()
        .await?;
    let text = resp.text().await?;
    let v: Value = serde_json::from_str(&text)?;
    let rate = v
        .get("rates")
        .and_then(|v| v.get("CNY"))
        .and_then(|v| v.as_f64())
        .ok_or_else(|| anyhow!("主源未返回 CNY 汇率"))?;
    if rate <= 0.0 {
        return Err(anyhow!("主源汇率非法"));
    }
    Ok((rate, "open.er-api.com".to_string()))
}

async fn fetch_cbr() -> Result<(f64, String)> {
    let client = crate::egress::direct_builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let resp = client
        .get("https://www.cbr-xml-daily.ru/daily_json.js")
        .send()
        .await?;
    let text = resp.text().await?;
    let v: Value = serde_json::from_str(&text)?;
    let cny_per_rub = v["Valute"]["CNY"]["Value"]
        .as_f64()
        .ok_or_else(|| anyhow!("CBR 未返回 CNY 汇率"))?;
    if cny_per_rub <= 0.0 {
        return Err(anyhow!("CBR 汇率非法"));
    }
    // CBR 返回的是 1 CNY = X RUB，转换为 1 RUB = 1/X CNY
    Ok((1.0 / cny_per_rub, "cbr-xml-daily.ru".to_string()))
}
