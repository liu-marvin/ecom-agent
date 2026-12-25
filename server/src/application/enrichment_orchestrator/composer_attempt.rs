//! composer API 采集尝试：API 优先采集商品详情与评论，失败交由 DOM 回退。
//!
//! 承载 `try_api_detail` / `try_api_reviews`。均为行为不变的搬移。

use serde_json::Value;

use crate::persistence::repositories::enrichment_repository::EnrichmentReviewInput;

use super::{EnrichmentOrchestrator, MAX_API_ATTEMPTS};

/// 判断 Ozon 登录 cookie 是否已过期。
///
/// Ozon 的 `__Secure-access-token` 形如 `12.<uid>.<id>.<ttl>.<sig>.<created_yyyymmddhhmmss>.<expires_yyyymmddhhmmss>.<n>...`，
/// 其中第 6/7 段是 `YYYYMMDDHHMMSS` 格式的创建/过期时间戳（UTC）。解析出过期时间与当前比对，
/// 已过期则返回 true（composer API 重放必然被 antibot 403，直接跳过走 DOM 回退）。
fn cookie_expired(cookie: &str) -> bool {
    if cookie.trim().is_empty() {
        return true;
    }
    // 提取 access-token 的过期时间戳（第 7 段，14 位数字）。
    let Some(token) = cookie
        .split(';')
        .map(|p| p.trim())
        .find(|p| p.starts_with("__Secure-access-token="))
    else {
        // 没有 access-token，无法判断；保守起见不判过期（交由实际请求结果决定）。
        return false;
    };
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() < 7 {
        return false;
    }
    let exp = parts[6];
    if exp.len() != 14 || !exp.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let Ok(year) = exp[0..4].parse::<i64>() else {
        return false;
    };
    let Ok(month) = exp[4..6].parse::<i64>() else {
        return false;
    };
    let Ok(day) = exp[6..8].parse::<i64>() else {
        return false;
    };
    let Ok(hour) = exp[8..10].parse::<i64>() else {
        return false;
    };
    let Ok(min) = exp[10..12].parse::<i64>() else {
        return false;
    };
    let Ok(sec) = exp[12..14].parse::<i64>() else {
        return false;
    };

    // 将 YYYYMMDD 转成「天数序号」（days_from_civil 算法，Howard Hinnant），
    // 与 Unix 时间戳换算的天数用同一基准（1970-01-01）比较。
    let days_from_civil = |y: i64, m: i64, d: i64| -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400; // [0, 399]
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1; // [0, 365]
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
        era * 146097 + doe - 719468 // 相对 1970-01-01 的天数
    };

    let exp_unix = days_from_civil(year, month, day) * 86400 + hour * 3600 + min * 60 + sec;
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    // 相差超过 1 天即判过期，避免时区/时钟误差导致误判。
    now_unix - exp_unix > 86400
}

impl EnrichmentOrchestrator {
    /// API 优先采集商品详情（图片 + 描述 + 特性 + 商业字段）。
    /// 按用户要求：同一端点最多请求两次，失败后返回 None，由调用方回退 DOM。
    ///
    /// 商业字段（跟卖/价格体系）顺路从同一响应的 widgetStates 解析：API 直通路径
    /// 不开浏览器，这是该路径拿到跟卖数据的唯一来源（列表页卡片没有跟卖信息）。
    pub(crate) async fn try_api_detail(
        ozon_url: &str,
        cookie: &str,
    ) -> Option<(
        Vec<String>,
        String,
        Value,
        super::composer_parse::ComposerCommercial,
    )> {
        if cookie.trim().is_empty() {
            log::warn!("[Enrichment] API detail skipped: ozon.session_cookie is empty");
            return None;
        }
        if cookie_expired(cookie) {
            log::warn!(
                "[Enrichment] API detail skipped: ozon.session_cookie access-token expired, fallback to DOM (anonymous)"
            );
            return None;
        }
        let api_url = Self::build_composer_api_url(ozon_url);
        for attempt in 1..=MAX_API_ATTEMPTS {
            log::info!(
                "[Enrichment] API detail attempt {}/{}: {}",
                attempt,
                MAX_API_ATTEMPTS,
                api_url
            );
            match Self::fetch_composer_json(&api_url, cookie, ozon_url).await {
                Ok(json) => {
                    let images = Self::extract_composer_images(&json);
                    let description = Self::extract_composer_description(&json);
                    let characteristics = Self::extract_composer_characteristics(&json);
                    let commercial = Self::extract_composer_commercial(&json);
                    if !images.is_empty() {
                        log::info!(
                            "[Enrichment] API detail success on attempt {}: {} images, description_len={}, characteristics={}, follow={}, follow_min={:?}",
                            attempt,
                            images.len(),
                            description.len(),
                            characteristics.as_object().map(|m| m.len()).unwrap_or(0),
                            commercial.follow_count,
                            commercial.follow_min_price,
                        );
                        return Some((images, description, characteristics, commercial));
                    }
                    log::warn!(
                        "[Enrichment] API detail attempt {} returned empty images",
                        attempt
                    );
                }
                Err(e) => {
                    let msg = e.to_string();
                    // antibot 拦截属预期（cookie 失效/IP 被标记），降级为 debug 避免刷屏；
                    // 其余错误保持 warn。被 antibot 拦截直接退出循环走 DOM 回退。
                    if msg.contains("antibot") {
                        log::debug!(
                            "[Enrichment] API detail attempt {} failed (antibot, fallback to DOM): {}",
                            attempt, msg
                        );
                        break;
                    }
                    log::warn!(
                        "[Enrichment] API detail attempt {} failed: {}",
                        attempt,
                        msg
                    );
                }
            }
        }
        log::warn!(
            "[Enrichment] API detail failed after {} attempts, will fallback to DOM",
            MAX_API_ATTEMPTS
        );
        None
    }

    /// API 优先采集评论。
    /// 同样遵循「同一端点重试两次」；主商品端点通常无完整评论，因此大多会回退 DOM。
    pub(crate) async fn try_api_reviews(
        ozon_url: &str,
        cookie: &str,
    ) -> Option<Vec<EnrichmentReviewInput>> {
        if cookie.trim().is_empty() {
            log::warn!("[Enrichment] API reviews skipped: ozon.session_cookie is empty");
            return None;
        }
        if cookie_expired(cookie) {
            log::warn!(
                "[Enrichment] API reviews skipped: ozon.session_cookie access-token expired, fallback to DOM (anonymous)"
            );
            return None;
        }
        let api_url = Self::build_composer_api_url(ozon_url);
        for attempt in 1..=MAX_API_ATTEMPTS {
            log::info!(
                "[Enrichment] API reviews attempt {}/{}: {}",
                attempt,
                MAX_API_ATTEMPTS,
                api_url
            );
            match Self::fetch_composer_json(&api_url, cookie, ozon_url).await {
                Ok(json) => {
                    let reviews = Self::extract_composer_reviews(&json);
                    if !reviews.is_empty() {
                        log::info!(
                            "[Enrichment] API reviews success on attempt {}: {} reviews",
                            attempt,
                            reviews.len()
                        );
                        return Some(reviews);
                    }
                    log::warn!(
                        "[Enrichment] API reviews attempt {} returned empty reviews",
                        attempt
                    );
                }
                Err(e) => {
                    let msg = e.to_string();
                    if msg.contains("antibot") {
                        log::debug!(
                            "[Enrichment] API reviews attempt {} failed (antibot, fallback to DOM): {}",
                            attempt, msg
                        );
                        break;
                    }
                    log::warn!(
                        "[Enrichment] API reviews attempt {} failed: {}",
                        attempt,
                        msg
                    );
                }
            }
        }
        log::warn!(
            "[Enrichment] API reviews failed after {} attempts, will fallback to DOM",
            MAX_API_ATTEMPTS
        );
        None
    }
}

#[cfg(test)]
mod tests {
    use super::cookie_expired;

    #[test]
    fn test_cookie_expired_empty() {
        assert!(cookie_expired(""), "空 cookie 应判过期");
        assert!(cookie_expired("   "), "空白 cookie 应判过期");
    }

    #[test]
    fn test_cookie_expired_no_access_token() {
        // 无 access-token 时保守起见不判过期（交由实际请求结果决定）。
        assert!(!cookie_expired("foo=bar; baz=qux"));
    }

    #[test]
    fn test_cookie_expired_past_token() {
        // access-token 过期时间 2026-07-19 17:07:24（已过期）。
        let cookie = "__Secure-access-token=12.265492270.x.y.z.20260712074435.20260719170724.2.abc";
        assert!(cookie_expired(cookie), "过期 token 应判过期");
    }

    #[test]
    fn test_cookie_expired_future_token() {
        // access-token 过期时间 2099-01-01 00:00:00（未过期）。
        let cookie = "__Secure-access-token=12.265492270.x.y.z.20260101000000.20990101000000.2.abc";
        assert!(!cookie_expired(cookie), "未过期 token 不应判过期");
    }

    #[test]
    fn test_cookie_expired_malformed_token() {
        // 段数不足 / 时间戳非数字 → 保守不判过期。
        assert!(!cookie_expired("__Secure-access-token=12.265492270.x.y"));
        assert!(!cookie_expired("__Secure-access-token=a.b.c.d.e.f.xxxx"));
    }
}
