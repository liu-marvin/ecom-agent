//! 第 ⑤-⑥ 段：商业默认值补全 + 发布前本地全字段合规校验。

use serde_json::{json, Value};

use crate::ai::error::AiResult;
use crate::application::listing_draft_service::ListingDraftService;
use crate::application::meta_fill_service::{contains_cjk, MetaFillService};
use crate::application::publish_validator::{self, REVIEW_FIELDS};
use crate::persistence::blocking::get_one_vals;

use super::model::ListingOptimizeRun;
use super::ListingOptimizeService;

impl ListingOptimizeService {
    /// 从商品信息（优先）与店铺配置（回退）构造「商业开关/价格策略/原产国」默认值对象，
    /// 并写入草稿 `extra_data.commercial`（§2.1 ⑤）。
    ///
    /// 这些字段 Ozon 接受默认值/空值，AI 难以从 1688 文本获得真实数据，因此走 C3 默认策略
    /// （见 `build_ozon_items`），并在 `review_fields` 中声明「本段会默认填充」的字段清单，
    /// 供 ⑥ 校验段标「需人工复核」（review_needed 永不阻断发布）。
    fn build_commercial_defaults(&self, product_info: &Value, shop: &Value) -> Value {
        // sno（税务系统）：店铺配置优先（shop.sno / shop.tax_system），缺省 ОСН（一般纳税人）。
        let sno = shop
            .get("sno")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                shop.get("tax_system")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| "ОСН".to_string());

        // promotions：店铺策略决定（shop.promotions），缺省 []（已移除硬编码 REVIEWS_PROMO）。
        let promotions = shop
            .get("promotions")
            .cloned()
            .filter(|v| !v.is_null())
            .unwrap_or(json!([]));

        // country_of_origin（Ozon 必填）：优先 product_info（来自 collected_products 真实数据），
        // 其次 shop 配置，缺省 "中国"（跨境 1688 → Ozon 场景下没有别的合理默认）。
        let country = product_info
            .get("country_of_origin")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                product_info
                    .get("extra_data")
                    .and_then(|e| e.get("country_of_origin"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                shop.get("country_of_origin")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "中国".to_string());

        json!({
            "fbo_enabled": true,
            "fbs_enabled": true,
            "sno": sno,
            "promotions": promotions,
            "country_of_origin": country,
            "has_invoice_doc": false,
            "auto_action_enabled_enabled": false,
            "review_fields": REVIEW_FIELDS.iter().map(|s| s.to_string()).collect::<Vec<String>>(),
        })
    }

    /// ⑤ 补全段：构建 `commercial` 默认值 + 复用/补生成 `keywords`，写回草稿 `extra_data`。
    ///
    /// best-effort：草稿不存在或写回失败只记日志，不影响 ①-④ 的成果。始终返回 `Ok(output)`，
    /// 因此 run_stages 中该段恒为 `success`（即便只是「计算了默认值但没存盘」）。
    pub(crate) async fn stage_complete_commercial(
        &self,
        run: &mut ListingOptimizeRun,
        _trace_id: &str,
    ) -> AiResult<Value> {
        let product_info = self.product_info_for(run).await;
        let shop_config = self.shop_config_for(run).await;

        let commercial = self.build_commercial_defaults(&product_info, &shop_config);

        // keywords：优先复用 ③ 段已产出的 keywords（fill_attributes 内部已调 ID_KEYWORDS_GEN），
        // 缺失时再补一次 LLM 调用（best-effort，失败回落空数组）。
        let keywords = if let Some(k) = run
            .attributes_output
            .get("keywords")
            .filter(|v| !v.is_null())
        {
            k.clone()
        } else {
            self.attributes
                .generate_keywords(&product_info)
                .await
                .unwrap_or_default()
        };

        // ── meta / description / rich_content 补全 ──
        // 「AI 一键优化 = 参数全部补齐」：型号名称 / 主题标签 / 要点 / 简介 / JSON 富内容
        // 也由本段生成（此前只能点各面板的小「AI 一键填充」按钮，与一键优化语义不符）。
        // 全部 best-effort：任一失败只缺对应键，不影响 commercial/keywords 主链路。
        let extra = product_info
            .get("extra_data")
            .cloned()
            .and_then(|v| {
                if v.is_string() {
                    serde_json::from_str(v.as_str().unwrap_or("{}")).ok()
                } else {
                    Some(v)
                }
            })
            .unwrap_or(json!({}));
        let str_non_empty = |v: Option<&Value>| {
            v.and_then(|x| x.as_str())
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        };
        let arr_non_empty = |v: Option<&Value>| {
            v.and_then(|x| x.as_array())
                .map(|a| !a.is_empty())
                .unwrap_or(false)
        };

        // 要点：为空 或 任一条含中文（旧版 【卖点】 包装残留）→ 需重生成。
        let draft_bullets = product_info
            .get("bullets")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let bullets_bad = draft_bullets.is_empty()
            || draft_bullets
                .iter()
                .any(|b| b.as_str().map(contains_cjk).unwrap_or(false));
        let meta_needed = bullets_bad
            || !str_non_empty(extra.get("model_name"))
            || !arr_non_empty(extra.get("subject_tags"));
        let meta = if meta_needed {
            let ai_cfg = crate::app_config_get("llm").await;
            let out = MetaFillService::new(self.attributes.ai_port(), ai_cfg)
                .fill(run.product_id, &product_info)
                .await;
            out.get("result").cloned().filter(|v| v.is_object())
        } else {
            None
        };

        // 简介 / 描述：为空时基于标题 / 类目 / 属性生成俄语简介。
        let description = if !str_non_empty(product_info.get("description")) {
            self.attributes.generate_description(&product_info).await
        } else {
            None
        };

        // JSON 富内容：为空时基于图片 + 描述 + ③ 段已生成属性生成结构化详情。
        let rich_have =
            arr_non_empty(extra.get("rich_content")) || str_non_empty(extra.get("rich_content"));
        let rich_content = if !rich_have {
            let attrs = run
                .attributes_output
                .get("attributes")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let complex = run
                .attributes_output
                .get("complex_attributes")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            self.attributes
                .fill_rich_content(&product_info, &attrs, &complex)
                .await
        } else {
            None
        };

        let output = json!({
            "ok": true,
            "commercial": commercial,
            "keywords": keywords,
            "meta": meta,
            "description": description,
            "rich_content": rich_content,
        });

        if run.draft_id > 0 {
            let patch = json!({
                "commercial": commercial,
                "keywords": keywords,
            });
            let _ = ListingDraftService::merge_extra_data(run.draft_id, &patch).await;
        }
        Ok(output)
    }

    /// 精确读取草稿行：**只在草稿真实存在时返回 Some**，不存在返回 None（不回落 product_info）。
    ///
    /// 与 [`Self::load_draft_value`] 的区别：后者在草稿缺失时会静默回落到 product_info——
    /// 用于「校验目标」合理，但用于「草稿是否已有类目」这类判断会误判（测试库里
    /// draft_id=2 并不存在，却会拿到 product_info 的类目）。
    pub(crate) async fn load_draft_row(&self, run: &ListingOptimizeRun) -> Option<Value> {
        if run.draft_id <= 0 {
            return None;
        }
        get_one_vals(
            "SELECT * FROM listing_drafts WHERE id=?".to_string(),
            vec![json!(run.draft_id)],
        )
        .await
        .ok()
        .flatten()
    }

    /// 取用于校验的草稿值：草稿存在则读 DB 全行（含 extra_data），否则回落 product_info。
    async fn load_draft_value(&self, run: &ListingOptimizeRun) -> Value {
        if let Some(d) = self.load_draft_row(run).await {
            return d;
        }
        // 无真实草稿（如单测）：回落到 product_info（校验会据此报告缺失必填，符合预期）。
        self.product_info_for(run).await
    }

    /// ⑥ 校验段：调用 `PublishValidator::validate_for_publish`，结果写回
    /// 草稿 `extra_data.publish_readiness = { ok, missing_required, missing_important, review_needed }`。
    ///
    /// best-effort：草稿不存在或写回失败只记日志，不影响主链路。始终返回 `Ok(output)`，
    /// run_stages 中该段恒为 `success`。
    pub(crate) async fn stage_validate_for_publish(
        &self,
        run: &mut ListingOptimizeRun,
        _trace_id: &str,
    ) -> AiResult<Value> {
        // ① 取草稿值：草稿存在读 DB 全行（含 extra_data），否则回落 product_info。
        let draft = self.load_draft_value(run).await;

        let cat_id = draft
            .get("description_category_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let type_id = draft.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);
        let shop = self.shop_config_for(run).await;

        // 拉取类目 schema（无凭证/404 → 空数组，退化为仅做 item 级校验）。
        let schema = self
            .attributes
            .attribute_schema(cat_id, type_id, &shop)
            .await;

        // 证书类目判定（C3 风险边界）：schema 中出现「сертификат」（俄文「证书」）属性
        // → 视为该类目要求上传 PDF 证书，缺失则 ⑥ 升为 missing_required。
        let pdf_cert_required = schema.iter().any(|a| {
            a.get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_lowercase().contains("сертификат"))
                .unwrap_or(false)
        });

        let result =
            publish_validator::validate_for_publish_draft(&draft, &schema, pdf_cert_required);
        let mut readiness = result.to_value();

        // ★ 2026-11-08：把发布护栏的四类内容审核红线违规并入 publish_readiness，
        //   让「一键补全并发布」(D/E) 与前端 `readiness.ok` 一起阻断，而不是等 Ozon 封禁。
        let guard = crate::application::pre_publish_guard::check_draft(&draft);
        if guard.has_blocking() {
            if let Some(obj) = readiness.as_object_mut() {
                obj.insert("ok".to_string(), json!(false));
                let mut missing: Vec<Value> = obj
                    .get("missing_required")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                for label in guard.blocking_labels() {
                    missing.push(json!(label));
                }
                obj.insert("missing_required".to_string(), json!(missing));
                obj.insert("guard_violations".to_string(), guard.to_value());
            }
            log::warn!(
                "[发布护栏] ⑥ 段就绪度标为不通过：{}",
                crate::application::pre_publish_guard::guard_summary(&guard)
            );
        }

        if run.draft_id > 0 {
            let patch = json!({ "publish_readiness": readiness });
            let _ = ListingDraftService::merge_extra_data(run.draft_id, &patch).await;
        }
        Ok(json!({ "ok": true, "publish_readiness": readiness }))
    }
}
