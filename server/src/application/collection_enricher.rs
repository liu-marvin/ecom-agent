//! 采集补全与完整度评分：对 collected_products 做字段检查，触发二次补全。
use crate::persistence::blocking;
use serde_json::{json, Value};

pub struct CollectionEnricher;

impl CollectionEnricher {
    /// 返回商品字段完整度评分 0-100，并列出缺失字段。
    ///
    /// 数据源优先级（与「上架就绪」语义对齐，而非仅 1688 采集质量）：
    /// 1. `collected_products`（1688 采集主表）；
    /// 2. `listing_drafts.extra_data`（AI 优化已生成的字段，视为已就绪）；
    /// 3. `product_sources.images`（详情页 1688 图片数组，collected.images 空时回退）。
    ///
    /// 如此分母固定 70，AI 一键优化完成后 ≥60 即可「可上架」；不让「1688 详情页没
    /// 描述/没图片」拖死整个上架流程。
    pub async fn completeness(product_id: i64) -> Value {
        let row = match blocking::get_one_vals(
            "SELECT title, description, images, sku, weight_kg, length_cm, width_cm, height_cm, category_name FROM collected_products WHERE id=?".to_string(),
            vec![json!(product_id)],
        ).await {
            Ok(Some(r)) => r,
            Ok(None) => return json!({"ok": false, "error": "product not found"}),
            Err(e) => return json!({"ok": false, "error": e.to_string()}),
        };

        // description/images 的兜底：listing_draft 已有值即视为就绪；
        // images 还可回退到 product_sources（collected.images 在多源合采时常为空）。
        let draft_extra = Self::load_draft_extra(product_id).await;
        let src_image_count = Self::source_image_count(product_id).await;

        let mut score = 0i64;
        let mut missing = vec![];
        let check = |k: &str, cond: bool, score: &mut i64, missing: &mut Vec<String>| {
            if cond {
                *score += 10
            } else {
                missing.push(k.to_string())
            }
        };

        check(
            "title",
            row.get("title")
                .and_then(|v| v.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false),
            &mut score,
            &mut missing,
        );

        let collected_desc = row
            .get("description")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let draft_desc = draft_extra
            .as_ref()
            .and_then(|e| e.get("description"))
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty() && !looks_like_url(s))
            .unwrap_or(false);
        check(
            "description",
            collected_desc || draft_desc,
            &mut score,
            &mut missing,
        );

        let collected_imgs = row
            .get("images")
            .and_then(|v| v.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        let draft_imgs = draft_extra
            .as_ref()
            .and_then(|e| e.get("images"))
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .any(|x| x.as_str().map(|s| !s.is_empty()).unwrap_or(false))
            })
            .unwrap_or(false);
        check(
            "images",
            collected_imgs || draft_imgs || src_image_count > 0,
            &mut score,
            &mut missing,
        );

        check(
            "sku",
            row.get("sku").and_then(|v| v.as_i64()).unwrap_or(0) > 0,
            &mut score,
            &mut missing,
        );
        check(
            "weight_kg",
            row.get("weight_kg").and_then(|v| v.as_f64()).unwrap_or(0.0) > 0.0,
            &mut score,
            &mut missing,
        );
        check(
            "dimensions",
            {
                let l = row.get("length_cm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let w = row.get("width_cm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let h = row.get("height_cm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                l > 0.0 && w > 0.0 && h > 0.0
            },
            &mut score,
            &mut missing,
        );
        check(
            "category_name",
            row.get("category_name")
                .and_then(|v| v.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false),
            &mut score,
            &mut missing,
        );

        json!({"ok": true, "score": score, "missing": missing, "ready": score >= 60 })
    }

    /// 触发二次采集补全。
    /// MVP 阶段：采集增强已在 JS 脚本中完成（抓取多图、参考图、完整描述）。
    /// 本接口先返回当前完整度，后续可扩展为调用采集器重新抓取详情。
    pub async fn enrich(product_id: i64) -> Value {
        Self::completeness(product_id).await
    }

    /// 拉取该 product 对应草稿的 `extra_data`（AI 优化写回）。失败/无草稿返回 None。
    async fn load_draft_extra(product_id: i64) -> Option<Value> {
        let raw = blocking::get_one_vals(
            "SELECT extra_data FROM listing_drafts WHERE product_id=? ORDER BY updated_at DESC LIMIT 1".to_string(),
            vec![json!(product_id)],
        )
        .await
        .ok()
        .flatten()?;
        let s = raw.get("extra_data")?.as_str()?;
        if s.is_empty() {
            return None;
        }
        serde_json::from_str::<Value>(s).ok()
    }

    /// 统计 product_sources.images 中非空 URL 数量。0 表示没有可兜底的图片。
    async fn source_image_count(product_id: i64) -> usize {
        let raw = blocking::get_one_vals(
            "SELECT images FROM product_sources WHERE product_id=? ORDER BY id ASC LIMIT 1"
                .to_string(),
            vec![json!(product_id)],
        )
        .await
        .ok()
        .flatten();
        let Some(raw) = raw else { return 0 };
        let Some(s) = raw.get("images").and_then(|v| v.as_str()) else {
            return 0;
        };
        let Ok(v) = serde_json::from_str::<Value>(s) else {
            return 0;
        };
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter(|x| x.as_str().map(|s| !s.is_empty()).unwrap_or(false))
                    .count()
            })
            .unwrap_or(0)
    }
}

/// 简单判断：是否像 URL（http/https 开头，含 ://）。用于把误写入 description 的 URL 当作缺失。
fn looks_like_url(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 8 && (t.starts_with("http://") || t.starts_with("https://"))
}

#[cfg(test)]
#[path = "tests_collection_enricher.rs"]
mod tests_collection_enricher;
