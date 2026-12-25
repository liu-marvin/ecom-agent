//! Ozon /v3/product/import 主商品载荷构造。

use serde_json::{json, Value};

use super::ozon_attributes::{
    guard_attributes, minimal_submit_attributes, resolve_country_of_origin,
};
use super::ozon_content::content_attributes;
use super::ozon_model::BaseItem;
use super::ozon_price::{ozon_old_price_string, ozon_price_string, price_to_f64};
use super::ozon_variants::expand_variant_items;
use super::ListingDraftService;

impl ListingDraftService {
    pub(crate) fn build_ozon_items(draft: &Value) -> Vec<Value> {
        // ★ 2026-11-08 发布前合规护栏（唯一 /v3/product/import 收敛点）：
        //   无论从哪个入口进来（单条提交 / 批量 / 一键补全并发布 / 免检 import_ids），
        //   送出去的载荷一律先净化，保证站外链接、幻觉文档链接、非 Ozon CDN 富内容图片
        //   绝不会到达 Ozon「质量监督 → 商品详情」的内容审核。
        //   shadow 同名变量，后续所有 draft.get(...) 自动读净化后的值。
        let cleaned = crate::application::pre_publish_guard::sanitize_draft(draft);
        let draft = &cleaned;

        let base = BaseItem::from_draft(draft);
        let commercial = draft
            .get("extra_data")
            .and_then(|e| e.get("commercial"))
            .cloned()
            .unwrap_or(json!({}));
        let c_get = |key: &str| commercial.get(key).cloned();

        // promotions：移除硬编码 REVIEWS_PROMO，改由店铺策略/商业配置决定；缺省为 []。
        let promotions = c_get("promotions")
            .or_else(|| draft.get("promotions").cloned())
            .filter(|v| !v.is_null())
            .unwrap_or(json!([]));

        // 营销价/会员价必须是「低于售价」才有意义，≥ 售价时回落 "0"（Ozon 会拒）。
        let lower_than_price = |v: Option<&Value>| -> String {
            let x = price_to_f64(v);
            if x <= 0.0 || (base.price_num > 0.0 && x >= base.price_num) {
                "0".to_string()
            } else {
                ozon_price_string(v)
            }
        };

        // ★ 2026-11-07：把编辑页已有数据（描述 / Rich / 原产国 / 隐藏特征）换成
        // Ozon 真正认识的 attributes。顶层 description/rich_content/... 会被静默忽略。
        // 已有真 ID 属性优先，不覆盖用户在编辑器里手工绑定的结果。
        let mut attributes_out = guard_attributes(draft, &base.offer_id);
        let schema_ids: Option<Vec<i64>> = draft
            .get("_ozon_schema_ids")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|x| x.as_i64()).collect());
        // 类目 schema 可用时，连草稿里已有的「猜出来的 ID」一并校验：
        // 例如旧数据里的 23487（中文「中国」）并不在该类目属性表中，提交会被 Ozon
        // 静默丢弃或报错；原产国正确写法是 4389 + 字典值 Китай。
        if let Some(ids) = &schema_ids {
            attributes_out.retain(|a| {
                let id = a.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                ids.contains(&id)
            });
        }
        for a in content_attributes(draft, schema_ids.as_deref()) {
            let id = a.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let occupied = attributes_out
                .iter()
                .any(|x| x.get("id").and_then(|v| v.as_i64()) == Some(id));
            if !occupied {
                attributes_out.push(a);
            }
        }
        // ★ S1 死锁修复：若上面的守卫+schema过滤+内容映射后仍为空（典型：属性段整个降级为
        // AI fallback，guard 全部剥离），注入跨类目通用的最小可提交属性集 brand+country，
        // 保证 attributes 非空；否则本地校验看到剥离前的 fallback 非空而放行，Ozon 却收到
        // 空数组直接拒，形成「校验通过但发布必败」的死锁。
        if attributes_out.is_empty() {
            let fallback = minimal_submit_attributes(draft);
            if let Some(ids) = &schema_ids {
                let filtered: Vec<Value> = fallback
                    .iter()
                    .filter(|a| {
                        let id = a.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                        ids.contains(&id)
                    })
                    .cloned()
                    .collect();
                // 过滤后仍有则用过滤结果；若该类目两个 ID 都不在 schema（改用别的 ID），
                // 保留未过滤的最小集以保证非空——交由 Ozon 判定，好过必败的空数组。
                attributes_out = if filtered.is_empty() {
                    fallback
                } else {
                    filtered
                };
            } else {
                attributes_out = fallback;
            }
            log::warn!(
                "[属性守卫] offer_id={} 属性剥离后为空，已注入最小可提交集(brand+country)，请检查属性填充段",
                base.offer_id
            );
        }

        let item = json!({
            "offer_id": base.offer_id.clone(),
            "name": base.name.clone(),
            "description": draft.get("description").cloned().unwrap_or(json!("")),
            "description_category_id": draft.get("description_category_id").cloned().unwrap_or(json!(0)),
            "type_id": draft.get("type_id").cloned().unwrap_or(json!(0)),
            "price": base.price_str.clone(),
            "old_price": base.old_price_str.clone(),
            "currency_code": draft.get("currency_code").cloned().unwrap_or(json!("RUB")),
            "vat": base.vat.clone(),
            "barcode": base.barcode.clone(),
            "images": base.images.clone(),
            "primary_image": base.primary_image.clone(),
            "attributes": json!(attributes_out),
            "complex_attributes": draft.get("complex_attributes").cloned().unwrap_or(json!([])),
            "depth": base.dims.length_mm,
            "width": base.dims.width_mm,
            "height": base.dims.height_mm,
            "dimension_unit": "mm",
            "weight": base.dims.weight_g,
            "weight_unit": "g",
            "country_of_origin": resolve_country_of_origin(draft, &commercial),
            // ★ 根因#2 修复：补齐 Ozon ImportProductsV3 规范要求的字段。
            // description_source：详情来源枚举，默认 "supplier"。
            "description_source": draft
                .get("description_source")
                .cloned()
                .unwrap_or(json!("supplier")),
            // rich_content：富文本详情区块数组，缺省为 []。
            "rich_content": draft.get("rich_content").cloned().unwrap_or(json!([])),
            // keywords：俄文搜索词数组（由 attributes 段生成），缺省为 []。
            // 优先读草稿顶层（③ 段写回）；回落 extra_data.keywords（⑤ 段备份）。
            "keywords": draft
                .get("keywords")
                .cloned()
                .or_else(|| draft.get("extra_data").and_then(|e| e.get("keywords")).cloned())
                .unwrap_or(json!([])),
            // promotions：促销配置数组，改由店铺策略决定（不再硬编码 REVIEWS_PROMO）。
            "promotions": promotions,
            // ── 全字段补全：媒体与复合类（C3 默认空，标记需复核） ──
            // video：Ozon 接受空（null）。
            "video": draft.get("video").cloned().filter(|v| !v.is_null())
                .or_else(|| c_get("video"))
                .filter(|v| !v.is_null())
                .unwrap_or(json!(null)),
            // images_360：3D 全景图，缺省空。
            "images_360": draft.get("images_360").cloned().filter(|v| !v.is_null())
                .or_else(|| c_get("images_360"))
                .filter(|v| !v.is_null())
                .unwrap_or(json!(null)),
            // color_image：颜色图 URL 字符串，缺省空字符串。
            "color_image": draft.get("color_image").cloned().and_then(|v| v.as_str().map(|s| s.to_string()))
                .or_else(|| c_get("color_image").and_then(|v| v.as_str().map(|s| s.to_string())))
                .unwrap_or_default(),
            // pdf_list：证书 PDF 数组，缺省空数组。
            "pdf_list": draft.get("pdf_list").cloned().filter(|v| !v.is_null())
                .or_else(|| c_get("pdf_list"))
                .filter(|v| !v.is_null())
                .unwrap_or(json!([])),
            // ── 全字段补全：价格策略类（C3 默认与 price 对齐） ──
            // marketing_price 必须 < price，premium/min_ozon_price 不得 > price；越界回落 "0"。
            "marketing_price": c_get("marketing_price")
                .or_else(|| draft.get("marketing_price").cloned())
                .filter(|v| !v.is_null())
                .map(|v| lower_than_price(Some(&v)))
                .unwrap_or_else(|| "0".to_string()),
            "premium_price": c_get("premium_price")
                .or_else(|| draft.get("premium_price").cloned())
                .filter(|v| !v.is_null())
                .map(|v| lower_than_price(Some(&v)))
                .unwrap_or_else(|| "0".to_string()),
            // old_ozon_price 语义同 old_price（需 > price）。
            "old_ozon_price": c_get("old_ozon_price")
                .or_else(|| draft.get("old_ozon_price").cloned())
                .filter(|v| !v.is_null())
                .map(|v| ozon_old_price_string(Some(&v), base.price_num))
                .unwrap_or_else(|| base.old_price_str.clone()),
            // min_ozon_price：允许的最低价，> price 无意义，回落与 price 对齐。
            "min_ozon_price": c_get("min_ozon_price")
                .or_else(|| draft.get("min_ozon_price").cloned())
                .filter(|v| !v.is_null())
                .map(|v| lower_than_price(Some(&v)))
                .unwrap_or_else(|| base.price_str.clone()),
            "price_indexes": c_get("price_indexes")
                .or_else(|| draft.get("price_indexes").cloned())
                .filter(|v| !v.is_null())
                .unwrap_or(json!({})),
            // ── 全字段补全：商业开关类（C3 默认双履约开启） ──
            "fbo_enabled": c_get("fbo_enabled")
                .or_else(|| draft.get("fbo_enabled").cloned())
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            "fbs_enabled": c_get("fbs_enabled")
                .or_else(|| draft.get("fbs_enabled").cloned())
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            // sno：税务系统，缺省 ОСН（一般纳税人）。
            "sno": c_get("sno")
                .or_else(|| draft.get("sno").cloned())
                .and_then(|v| v.as_str().map(|s| s.to_string()))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "ОСН".to_string()),
            "has_invoice_doc": c_get("has_invoice_doc")
                .or_else(|| draft.get("has_invoice_doc").cloned())
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            "auto_action_enabled_enabled": c_get("auto_action_enabled_enabled")
                .or_else(|| draft.get("auto_action_enabled_enabled").cloned())
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            "activating_questions": c_get("activating_questions")
                .or_else(|| draft.get("activating_questions").cloned())
                .and_then(|v| v.as_str().map(|s| s.to_string()))
                .unwrap_or_default(),
        });

        // ★ 2026-11-07：Ozon 的变体是 items 数组里的多个独立 item，不是
        // `item.variants` 字段（该字段不存在，旧实现塞进去被静默忽略，后台只剩单 SKU）。
        let variants: Vec<Value> = draft
            .get("variants")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        expand_variant_items(&item, &variants)
    }
}
