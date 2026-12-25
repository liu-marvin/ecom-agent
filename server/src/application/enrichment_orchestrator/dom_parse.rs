//! DOM 采集相关的纯函数：错误归类与评论解析。均为行为不变的搬移。

use serde_json::Value;

use crate::persistence::repositories::enrichment_repository::EnrichmentReviewInput;

/// 判断错误原因是否可重试：timeout/network/intercept/empty → true；structure → false。
pub(crate) fn classify_error(reason: &str) -> bool {
    matches!(reason, "timeout" | "network" | "intercept" | "empty")
}

/// 将 build_product_collector 的 anyhow 错误归类为探针 reason。
pub(crate) fn classify_collector_error(e: &anyhow::Error) -> String {
    let s = e.to_string().to_lowercase();
    if s.contains("login")
        || s.contains("intercept")
        || s.contains("验证码")
        || s.contains("未登录")
        || s.contains("auth")
        || s.contains("unauthorized")
    {
        "intercept".to_string()
    } else if s.contains("timeout") || s.contains("timed out") || s.contains("deadline") {
        "timeout".to_string()
    } else if s.contains("plugin")
        || s.contains("extension")
        || s.contains("manifest")
        || s.contains("structure")
        || s.contains("selector")
    {
        "structure".to_string()
    } else {
        "network".to_string()
    }
}

/// 解析评论探针返回，仅保留 rating∈{1,2,5}，每个 bucket（positive/negative）最多 10 条。
pub(crate) fn parse_reviews(v: &Value) -> Vec<EnrichmentReviewInput> {
    let arr = v
        .get("reviews")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out: Vec<EnrichmentReviewInput> = Vec::new();
    let mut pos: usize = 0;
    let mut neg: usize = 0;
    for r in arr {
        let rating = r.get("rating").and_then(|x| x.as_i64()).unwrap_or(0) as i32;
        if rating != 1 && rating != 2 && rating != 5 {
            continue;
        }
        let bucket = if rating == 5 { "positive" } else { "negative" }.to_string();
        let cap = if rating == 5 { &mut pos } else { &mut neg };
        if *cap >= 10 {
            continue;
        }
        *cap += 1;
        out.push(EnrichmentReviewInput {
            rating,
            content: r
                .get("content")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            review_time: r
                .get("time")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            nickname: r
                .get("nickname")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            video_url: r
                .get("video_url")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            bucket,
        });
    }
    out
}
