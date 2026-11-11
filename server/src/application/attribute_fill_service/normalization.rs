//! 输出校验与归一：校验 LLM 提取、注入必填默认值、复合属性分组。
//!
//! 承载第五步及提交前的最终校准。方法均为 `impl AttributeFillService`，
//! `validate_output` 为实例方法，`inject_mandatory_defaults` / `group_complex_attributes`
//! 为关联函数（不依赖 `self`）。

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use super::AttributeFillService;

impl AttributeFillService {
    /// 第五步：校验输出。
    pub(crate) fn validate_output(
        &self,
        extracted: &Value,
        schema: &[Value],
        dictionaries: &HashMap<i64, Vec<(i64, String)>>,
    ) -> Vec<Value> {
        let mut result: Vec<Value> = Vec::new();
        let schema_ids: HashSet<i64> = schema
            .iter()
            .filter_map(|a| a.get("id").and_then(|v| v.as_i64()))
            .collect();

        if let Some(arr) = extracted.as_array() {
            for item in arr {
                let id = item.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                if id <= 0 || !schema_ids.contains(&id) {
                    // 不在 schema 中，丢弃
                    continue;
                }
                let complex_id = item.get("complex_id").and_then(|v| v.as_i64()).unwrap_or(0);

                let mut values: Vec<Value> = Vec::new();
                if let Some(vals) = item.get("values").and_then(|v| v.as_array()) {
                    for v in vals {
                        let dict_vid = v
                            .get("dictionary_value_id")
                            .and_then(|x| x.as_i64())
                            .unwrap_or(0);
                        let txt = v
                            .get("value")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();

                        if let Some(pairs) = dictionaries.get(&id) {
                            // 字典属性：必须在字典值中选择
                            if dict_vid > 0 {
                                if pairs.iter().any(|(vid, _)| *vid == dict_vid) {
                                    let real_val = pairs
                                        .iter()
                                        .find(|(vid, _)| *vid == dict_vid)
                                        .map(|(_, val)| val.clone())
                                        .unwrap_or_default();
                                    values.push(json!({ "value": real_val, "dictionary_value_id": dict_vid }));
                                } else if !txt.is_empty() && txt != "未知" {
                                    // dictionary_value_id 非法 → 降级为纯文本值
                                    values.push(json!({ "value": txt }));
                                } else {
                                    values.push(json!({ "value": "未知" }));
                                }
                            } else if !txt.is_empty() && txt != "未知" {
                                // 未提供 dictionary_value_id：尝试按文本反查
                                let matched = pairs.iter().find(|(_, val)| val == &txt);
                                if let Some((vid, _)) = matched {
                                    values
                                        .push(json!({ "value": txt, "dictionary_value_id": *vid }));
                                } else {
                                    values.push(json!({ "value": txt }));
                                }
                            } else {
                                values.push(json!({ "value": "未知" }));
                            }
                        } else {
                            // 非字典属性：使用文本值
                            if txt.is_empty() {
                                values.push(json!({ "value": "未知" }));
                            } else {
                                values.push(json!({ "value": txt }));
                            }
                        }
                    }
                }

                if values.is_empty() {
                    values.push(json!({ "value": "未知" }));
                }

                result.push(json!({
                    "id": id,
                    "complex_id": complex_id,
                    "values": values
                }));
            }
        }
        result
    }

    /// 注入 Ozon 强必填属性的确定性默认值（brand / country_of_origin）。
    ///
    /// Ozon 常把 `brand`(属性 id 85 或 31) 与 `country_of_origin`(属性 id 23487 或 4389)
    /// 列为必填，但 LLM 推断不稳定，且草稿顶层 `brand` / `country_of_origin` 文本不会自动
    /// 映射进 `attributes[]`，无品牌商品极易因 brand 缺失被拒。
    ///
    /// 在 [`Self::validate_output`] 之后调用：若最终 `attributes` 中仍缺失这些 ID，则注入
    /// 合法默认值，保证至少有 brand / country 字段，避免被 Ozon 以必填缺失拒绝。
    ///
    /// 注入格式与 [`Self::validate_output`] 的输出保持一致（使用 `id` 字段），
    /// 以便下游 `submit` 校验（`attr.get("id")`）与 Ozon 导入链路可直接消费。
    /// （任务草案示例写成 `attribute_id`；但本仓库 `validate_output` 产出与 `submit`
    ///  校验均基于 `id`，这里以 `id` 为准以保证端到端一致。）
    ///
    /// - brand → `{"id": <id>, "complex_id": <schema 中的 complex_id 或 0>,
    ///             "values":[{"dictionary_value_id":126745801,"value":"Нет бренда"}]}`
    ///   （dictionary_value_id 126745801 = Ozon「Нет бренда / 无品牌」字典值）
    /// - country → `{"id": <id>, "complex_id": <schema 中的 complex_id 或 0>,
    ///              "values":[{"value":"中国"}]}`
    pub(crate) fn inject_mandatory_defaults(schema: &Value, attributes: &mut Vec<Value>) {
        const BRAND_IDS: [i64; 2] = [85, 31];
        const COUNTRY_IDS: [i64; 2] = [23487, 4389];

        let empty_schema: Vec<Value> = Vec::new();
        let schema_arr = schema.as_array().unwrap_or(&empty_schema);

        // 收集已有 attribute id 集合，避免重复注入。
        let existing_ids: HashSet<i64> = attributes
            .iter()
            .filter_map(|a| a.get("id").and_then(|v| v.as_i64()))
            .collect();

        // 从 schema 中查找目标属性，用于提取 complex_id（如有）。
        let find_in_schema = |id: i64| -> Option<Value> {
            schema_arr
                .iter()
                .find(|a| a.get("id").and_then(|v| v.as_i64()) == Some(id))
                .cloned()
        };

        let complex_of = |sch: &Value| -> i64 {
            sch.get("complex_id")
                .and_then(|v| v.as_i64())
                .or_else(|| sch.get("category_id").and_then(|v| v.as_i64()))
                .unwrap_or(0)
        };

        // 注入 brand：优先 85，其次 31。
        let has_brand = BRAND_IDS.iter().any(|b| existing_ids.contains(b));
        if !has_brand {
            let mut injected = false;
            for bid in BRAND_IDS {
                if let Some(sch) = find_in_schema(bid) {
                    let complex_id = complex_of(&sch);
                    attributes.push(json!({
                        "id": bid,
                        "complex_id": complex_id,
                        "values": [{"dictionary_value_id": 126745801, "value": "Нет бренда"}]
                    }));
                    injected = true;
                    break;
                }
            }
            // schema 中无 brand 定义（仍属 Ozon 必填）→ 用 85 兜底注入。
            if !injected {
                attributes.push(json!({
                    "id": 85,
                    "complex_id": 0,
                    "values": [{"dictionary_value_id": 126745801, "value": "Нет бренда"}]
                }));
            }
        }

        // 注入 country：优先 23487，其次 4389。
        let has_country = COUNTRY_IDS.iter().any(|c| existing_ids.contains(c));
        if !has_country {
            let mut injected = false;
            for cid in COUNTRY_IDS {
                if let Some(sch) = find_in_schema(cid) {
                    let complex_id = complex_of(&sch);
                    attributes.push(json!({
                        "id": cid,
                        "complex_id": complex_id,
                        "values": [{"value": "中国"}]
                    }));
                    injected = true;
                    break;
                }
            }
            // schema 中无 country 定义（仍属 Ozon 必填）→ 用 23487 兜底注入。
            if !injected {
                attributes.push(json!({
                    "id": 23487,
                    "complex_id": 0,
                    "values": [{"value": "中国"}]
                }));
            }
        }
    }

    /// 把 `complex_id > 0` 的属性按父 `complex_id` 分组为 Ozon `complex_attributes` 结构。
    ///
    /// Ozon 复合属性（如「套装内容」「尺寸组合」）必须走独立数组：
    /// `[ { "id": <complex_id>, "attributes": [ { "id": <子属性id>, "complex_id": <complex_id>, "values": [...] } ] } ]`。
    /// 分组完全依赖 [`Self::validate_output`] 已产出的真实 `complex_id`，**禁止另造**。
    pub(crate) fn group_complex_attributes(attributes: &[Value]) -> Vec<Value> {
        use std::collections::HashMap;
        let mut groups: HashMap<i64, Vec<Value>> = HashMap::new();
        for a in attributes {
            let cid = a.get("complex_id").and_then(|v| v.as_i64()).unwrap_or(0);
            if cid <= 0 {
                continue;
            }
            let mut child = a.clone();
            if let Some(obj) = child.as_object_mut() {
                obj.insert("complex_id".to_string(), json!(cid));
            }
            groups.entry(cid).or_default().push(child);
        }
        let mut out: Vec<Value> = Vec::new();
        for (cid, attrs) in groups {
            out.push(json!({ "id": cid, "attributes": attrs }));
        }
        out
    }
}
