//! 1688 货源采集（仅作比价，不采集 1688 商品数据）。
//!
//! 承载 1688 货源模型（`Raw1688Source`、`ScrollResult`）与采集入口
//! （`collect_1688` / `collect_1688_from_url` / `parse_1688`）。

use crate::config;
use anyhow::{anyhow, Result};
use reqwest::Client;
use scraper::{Html, Selector};
use serde_json::Value;
use std::time::Duration;
use url::form_urlencoded;

const UA: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36";

/// 1688 货源（比价用，非选品采集对象）。
pub struct Raw1688Source {
    pub spec: String,
    pub monthly_sales: i64,
    pub price: f64,
    pub stock: i64,
    pub image: String,
    pub weight_kg: f64,
    pub link: String,
}

fn client() -> Client {
    crate::egress::direct_builder()
        .timeout(Duration::from_secs(25))
        .user_agent(UA)
        .cookie_store(true)
        .build()
        .unwrap()
}



/// 滚动结果（替代旧 `scroll_once` 的 `bool` 返回值）。
/// `bottom`：真实容器是否已触底；`scrolled`：本轮是否真正发生了滚动；
/// `content_changed`：滚动后页面商品数量是否增加（用于识别滚动未触发懒加载的情况）。
pub struct ScrollResult {
    pub bottom: bool,
    pub scrolled: bool,
    pub content_changed: bool,
}

/// 采集 1688 真实货源（按关键词搜索后解析）。
/// sort 来自 1688 选品配置：default / price_asc / sales_desc。
pub async fn collect_1688(
    keyword: &str,
    count: usize,
    _filters: &Value,
    source_1688_config: &Value,
) -> Result<Vec<Raw1688Source>> {
    let encoded: String = form_urlencoded::byte_serialize(keyword.as_bytes()).collect();
    let sort = source_1688_config
        .get("sort_by")
        .and_then(|v| v.as_str())
        .unwrap_or("default");
    let sort_param = match sort {
        "price_asc" => "&sortType=price_asc",
        "sales_desc" => "&sortType=total_sales_desc",
        _ => "",
    };
    let url = format!(
        "https://s.1688.com/browse/offerList.htm?keywords={}{}",
        encoded, sort_param
    );
    let cookie = std::env::var("A1688_COOKIE").unwrap_or_else(|_| {
        config::load()
            .get("ozon")
            .and_then(|o| o.get("a1688_cookie"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    });
    let mut req = client().get(&url);
    if !cookie.is_empty() {
        req = req.header("Cookie", cookie);
    }
    let html = req.send().await?.text().await?;
    parse_1688(&html, count)
}

fn num_from(text: &str) -> f64 {
    text.chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .parse::<f64>()
        .unwrap_or(0.0)
}

fn weight_from_text(text: &str) -> f64 {
    let s: String = text
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == ' ')
        .collect();
    let parts: Vec<&str> = s.split_whitespace().collect();
    if let Some(first) = parts.first() {
        if let Ok(n) = first.parse::<f64>() {
            if text.to_lowercase().contains('g') && !text.to_lowercase().contains("kg") {
                return n / 1000.0;
            }
            return n;
        }
    }
    0.0
}

/// 从 1688 商品详情页 URL 解析真实价格/标题/重量。
pub async fn collect_1688_from_url(url: &str, cookie: &str) -> Result<Raw1688Source> {
    let mut req = client().get(url);
    if !cookie.is_empty() {
        req = req.header("Cookie", cookie);
    }
    let html = req.send().await?.text().await?;
    let doc = Html::parse_document(&html);
    let title = doc
        .select(&Selector::parse("h1, .title-text, .d-title").unwrap())
        .next()
        .map(|e| e.text().collect::<String>().trim().to_string())
        .unwrap_or_default();
    let price = doc
        .select(
            &Selector::parse(".price-integer, .price, .unit-price, [data-current-price]").unwrap(),
        )
        .next()
        .map(|e| num_from(&e.text().collect::<String>()))
        .unwrap_or(0.0);
    let weight = doc
        .select(&Selector::parse(".props-item, .offer-attr-item, .table-tr, .prop").unwrap())
        .map(|e| e.text().collect::<String>())
        .find(|t| t.contains("重量") || t.contains("净重") || t.contains("毛重"))
        .map(|t| weight_from_text(&t))
        .unwrap_or(0.0);
    if title.is_empty() || price <= 0.0 {
        return Err(anyhow!("无法从该 1688 链接解析到价格或标题"));
    }
    Ok(Raw1688Source {
        spec: title,
        monthly_sales: 0,
        price,
        stock: 0,
        image: String::new(),
        weight_kg: weight,
        link: url.to_string(),
    })
}

fn parse_1688(html: &str, count: usize) -> Result<Vec<Raw1688Source>> {
    let doc = Html::parse_document(html);
    let mut out = Vec::new();

    let selectors = [
        ".offer-item",
        ".list-item",
        "div[data-offerid]",
        ".product-item",
    ];
    for sel in selectors {
        if let Ok(s) = Selector::parse(sel) {
            for el in doc.select(&s) {
                let title = el
                    .select(&Selector::parse(".title, .name, a.title").unwrap())
                    .next()
                    .map(|e| e.text().collect::<String>())
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let price = el
                    .select(&Selector::parse(".price, .price-text, .rmb").unwrap())
                    .next()
                    .map(|e| num_from(&e.text().collect::<String>()))
                    .unwrap_or(0.0);
                let sales = el
                    .select(&Selector::parse(".sale, .sold, .deal-cnt").unwrap())
                    .next()
                    .map(|e| num_from(&e.text().collect::<String>()))
                    .unwrap_or(0.0) as i64;
                let link = el
                    .value()
                    .attr("href")
                    .map(|h| h.to_string())
                    .or_else(|| {
                        el.select(&Selector::parse("a").unwrap())
                            .next()
                            .and_then(|a| a.value().attr("href").map(|h| h.to_string()))
                    })
                    .unwrap_or_default();
                let link = if link.starts_with("//") {
                    format!("https:{}", link)
                } else if link.starts_with('/') {
                    format!("https://www.1688.com{}", link)
                } else if !link.starts_with("http") {
                    format!("https://www.1688.com/{}", link)
                } else {
                    link
                };
                if !title.is_empty() && price > 0.0 {
                    out.push(Raw1688Source {
                        spec: title.clone(),
                        monthly_sales: sales,
                        price,
                        stock: 0,
                        image: String::new(),
                        weight_kg: 0.0,
                        link,
                    });
                }
            }
            if !out.is_empty() {
                break;
            }
        }
    }
    let n = count.max(1);
    out.truncate(n);
    Ok(out)
}

