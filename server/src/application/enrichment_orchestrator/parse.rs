//! 中间态与纯解析工具：JobDetail（API/DOM 合并态）、characteristics 合并、字符串数组收集。
//!
//! 承载 `JobDetail` 结构体与 `merge_characteristics` / `collect_string_array` / `dedup_chain`。
//! 均为行为不变的搬移：原 `enrichment_orchestrator.rs` 的同名定义原样平移至此。

use serde_json::{json, Value};

use super::composer_parse::ComposerCommercial;
use super::pdp_struct::{merge_images, PdpStruct};
use super::EnrichmentOrchestrator;

/// 一次 job 运行中的商品详情中间态：API 先填，DOM 回填补缺。
///
/// `source` 是状态机标记，取值 `dom` / `api` / `api_partial` / `api+dom`：
/// 只有 `api` 表示「无需 DOM 回退」，其余都要走浏览器补齐。
pub(crate) struct JobDetail {
    pub(crate) images: Vec<String>,
    pub(crate) videos: Vec<String>,
    pub(crate) description: String,
    pub(crate) source: String,
    pub(crate) characteristics: Value,
    /// widget 状态解析出的结构化商业规格（品牌/条码/重量尺寸/变体…）。
    /// 为空表示该商品没跑过补全阶段或 Ozon 未返回这些 widget。
    pub(crate) pdp: Option<PdpStruct>,
    /// composer API 响应里解析出的商业字段（跟卖/价格体系）。
    /// API 直通路径不开浏览器，这是该路径拿到跟卖数据的唯一来源。
    pub(crate) commercial: Option<ComposerCommercial>,
}

impl JobDetail {
    /// 初始态视作「只有 DOM 可用」，API 命中后再升级为 `api*`。
    pub(crate) fn new() -> Self {
        Self {
            images: Vec::new(),
            videos: Vec::new(),
            description: String::new(),
            source: "dom".to_string(),
            characteristics: json!({}),
            pdp: None,
            commercial: None,
        }
    }

    /// 合并 PDP 结构化补全结果。
    ///
    /// 冲突处理：
    /// - 图片：PDP 图集完整，置于 DOM 之前；
    /// - 描述：仅在当前为空时采用（DOM 描述若已命中真实区块则更贴近正文）；
    /// - 特性：PDP 的完整表优先，DOM 的短表只补缺。
    pub(crate) fn merge_pdp(&mut self, p: PdpStruct) {
        self.images = merge_images(&p.images, &self.images);
        if self.description.trim().is_empty() && !p.description.trim().is_empty() {
            self.description = p.description.clone();
        }
        let pdp_chars = p.characteristics_map();
        let has_pdp_chars = pdp_chars
            .as_object()
            .map(|m| !m.is_empty())
            .unwrap_or(false);
        if has_pdp_chars {
            // PDP 的「Характеристики」是 Ozon 自己的特性表，DOM 回退则是全页启发式扫描，
            // 历史上混入过页脚菜单（"Ozon fresh"/"Ozon Банк"）这类噪音键。
            // 因此 PDP 有表时**整表覆盖**，不做合并 —— 混入噪音比少一两个键更糟。
            self.characteristics = pdp_chars;
        }
        self.pdp = Some(p);
    }

    /// 写入 API 结果。描述与特性齐全标 `api`，缺任一项标 `api_partial`（仍需 DOM 补）。
    ///
    /// Ozon composer 对懒加载区块经常缺数据：图拿到不代表描述/特性齐全，
    /// 所以不能只看图片数量就跳过浏览器。
    /// 返回 `(has_desc, has_chars)` 供调用方记日志。
    pub(crate) fn apply_api(
        &mut self,
        images: Vec<String>,
        description: String,
        characteristics: Value,
    ) -> (bool, bool) {
        self.images = images;
        self.description = description;
        self.characteristics = characteristics;
        let has_desc = !self.description.trim().is_empty();
        let has_chars = self.character_count() > 0;
        self.source = if has_desc && has_chars {
            "api".to_string()
        } else {
            "api_partial".to_string()
        };
        (has_desc, has_chars)
    }

    pub(crate) fn character_count(&self) -> usize {
        self.characteristics
            .as_object()
            .map(|m| m.len())
            .unwrap_or(0)
    }

    /// API 已拿到完整详情，无需启动浏览器。
    pub(crate) fn is_complete_via_api(&self) -> bool {
        self.source == "api"
    }

    /// 合并 DOM 回填：图片/视频去重拼接；描述仅在 API 为空时覆盖；特性 API 优先、DOM 补缺。
    pub(crate) fn merge_dom(&mut self, dom: &Value) {
        let dom_images = collect_string_array(dom, "images");
        let dom_videos = collect_string_array(dom, "videos");
        let dom_description = dom
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let dom_characteristics = dom
            .get("characteristics")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let images = std::mem::take(&mut self.images);
        self.images = dedup_chain(images, dom_images);
        let videos = std::mem::take(&mut self.videos);
        self.videos = dedup_chain(videos, dom_videos);

        if self.description.trim().is_empty() && !dom_description.trim().is_empty() {
            self.description = dom_description;
        }
        self.characteristics = EnrichmentOrchestrator::merge_characteristics(
            &self.characteristics,
            &dom_characteristics,
        );
        self.source = if self.source == "api_partial" {
            "api+dom".to_string()
        } else {
            "dom".to_string()
        };
    }
}

/// 取 JSON 里的字符串数组字段，非数组/缺失均返回空。
pub(crate) fn collect_string_array(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// 依次拼接并去重，保留首次出现的顺序。
pub(crate) fn dedup_chain(prefix: Vec<String>, suffix: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    prefix
        .into_iter()
        .chain(suffix)
        .filter(|u| seen.insert(u.clone()))
        .collect()
}

impl EnrichmentOrchestrator {
    /// 合并 API 与 DOM 提取到的 characteristics：API 优先，DOM 仅补充缺失 key。
    pub(crate) fn merge_characteristics(api: &Value, dom: &Value) -> Value {
        let mut merged = serde_json::Map::new();
        if let Some(obj) = dom.as_object() {
            for (k, v) in obj {
                merged.insert(k.clone(), v.clone());
            }
        }
        if let Some(obj) = api.as_object() {
            for (k, v) in obj {
                merged.insert(k.clone(), v.clone());
            }
        }
        Value::Object(merged)
    }
}
