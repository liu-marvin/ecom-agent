//! Ozon Seller API 上架/佣金端口（外部集成契约面）。
//!
//! 返回形态保留既有 `Value`（与 `ozon::*` 模块函数一致），保证 `application` 层
//! `res["success"].as_bool()` 等契约不变（行为等价护栏，见设计 §4.1）。
use serde_json::Value;
use std::fmt;

/// Ozon Seller API 调用错误。
#[derive(Debug)]
pub enum OzonError {
    Network(String),
    Auth(String),
    Api(Value),
    Parse(String),
    Other(String),
}

/// Ozon 业务错误码 → 可执行的中文诊断。
///
/// 依据实测（api-seller.ozon.ru）：
/// - 无效 Api-Key → HTTP 401 + `code 16`；
/// - 凭证有效但账户无 API 权限 → HTTP 403 + `code 7` + `Api access disabled`；
/// - 密钥本身被停用 → HTTP 403 + `code 7` + `Api-key is deactivated`。
///
/// `code 7` 不能只看错误码下结论：后两种情况的处置完全不同，必须再看 `message`。
/// 否则会把「这把钥匙被停用」误判成「整个账户 API 被关」，或反过来。
pub fn ozon_code_hint(code: i64) -> Option<&'static str> {
    ozon_code_hint_for(code, "")
}

/// 按「错误码 + Ozon 原始 message」给出诊断。
///
/// `message` 为空时按账户级 API 禁用兜底，兼容只拿到 code 的旧调用点。
pub fn ozon_code_hint_for(code: i64, message: &str) -> Option<&'static str> {
    let m = message.to_ascii_lowercase();
    match code {
        7 if m.contains("deactivated")
            || m.contains("use another one")
            || m.contains("generate a new one") =>
        {
            Some(
                "API 密钥已停用（code 7）：Ozon 明确返回当前 Api-Key 处于停用状态。常见原因是后台停用了这把密钥、生成新密钥后停用/删除了旧密钥，或账户 Seller API 权限被限制导致新密钥也未激活。请到 seller.ozon.ru → 设置 → Seller API 启用密钥或重新生成，再把 Client-Id / Api-Key 更新到系统配置与店铺配置；若后台显示账户 API 访问被限制，则需提交工单申请重新开通。",
            )
        }
        7 => Some(
            "API 访问被禁用（code 7）：Client-Id / Api-Key 本身有效，但 Ozon 已关闭该卖家账户的 Seller API 权限。这是账户侧问题，改代码无效——请到 seller.ozon.ru → 设置 → API 检查密钥是否被吊销、账户是否被限制，或提交工单申请重新开通。",
        ),
        16 => Some(
            "凭证无效（code 16）：Client-Id 或 Api-Key 填错（注意别把两者填反，也别把 Performance 的 key 填到这里）。请重新生成密钥后填写。",
        ),
        3 => Some(
            "请求参数不合法（code 3）：多为字段类型/取值不符合 Ozon 规范（例如价格类字段必须是字符串）。检查提交 payload。",
        ),
        _ => None,
    }
}

/// 从 Ozon 错误响应体里取业务错误码。
pub fn ozon_error_code(v: &Value) -> Option<i64> {
    v.get("code").and_then(|c| c.as_i64())
}

/// 直接从 Ozon 原始错误响应体取诊断（保留 `message` 细分，避免只看 code 误判）。
pub fn ozon_api_error_hint(v: &Value) -> Option<&'static str> {
    let code = ozon_error_code(v)?;
    let message = v.get("message").and_then(|m| m.as_str()).unwrap_or("");
    ozon_code_hint_for(code, message)
}

/// 是否为「凭证/权限」类错误 —— 重试无意义，调用方应停止并提示用户。
pub fn is_credential_error(v: &Value) -> bool {
    matches!(ozon_error_code(v), Some(7) | Some(16))
}

/// [`is_credential_error`] 的文本版：用于错误已经被 `to_string()` 抹成 String 的调用链
/// （例如类目同步的 `Err(String)`）。既认 JSON 片段里的 `"code":N`，也认 Ozon 原文。
pub fn is_credential_error_text(s: &str) -> bool {
    if let Some(idx) = s.find("\"code\"") {
        let tail = &s[idx + 6..];
        let digits: String = tail
            .trim_start_matches(|c: char| c == ':' || c == ' ' || c == '"')
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(code) = digits.parse::<i64>() {
            return matches!(code, 7 | 16);
        }
    }
    let lower = s.to_ascii_lowercase();
    lower.contains("api access disabled")
        || lower.contains("api-key is deactivated")
        || lower.contains("use another one or generate a new one")
        || lower.contains("invalid api-key")
}

impl fmt::Display for OzonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OzonError::Network(s) => write!(f, "网络请求失败: {}", s),
            OzonError::Auth(s) => write!(f, "认证失败: {}", s),
            OzonError::Api(v) => match ozon_api_error_hint(v) {
                Some(hint) => write!(f, "Ozon API 错误: {} | 诊断: {}", v, hint),
                None => write!(f, "Ozon API 错误: {}", v),
            },
            OzonError::Parse(s) => write!(f, "解析响应失败: {}", s),
            OzonError::Other(s) => write!(f, "{}", s),
        }
    }
}

impl OzonError {
    /// 是否为凭证/权限类错误：重试不会好转，调用方应停止重试并提示用户。
    pub fn is_credential(&self) -> bool {
        match self {
            OzonError::Api(v) => is_credential_error(v),
            OzonError::Auth(_) => true,
            _ => false,
        }
    }
}

impl std::error::Error for OzonError {}

#[async_trait::async_trait]
pub trait OzonPort: Send + Sync {
    /// 一键上架：通过 SKU 复制 Ozon 商品卡片（/v1/product/import-by-sku）。
    /// 活调用点：`application/listing_service.rs`。委托 `crate::ozon::ozon_quick_list`。
    async fn quick_list(&self, product: &Value, shop: &Value) -> Value;

    /// 编辑式上架（未来功能，当前无调用方）。委托 `crate::ozon::ozon_edit_list`。
    async fn edit_list(&self, product: &Value, shop: &Value) -> Value;

    /// 类目佣金率（当前无调用方；活的佣金路径在 `commission_service → tariff`）。
    /// 委托 `crate::ozon::commission_rate`。
    async fn commission_rate(&self, category_id: i64, shop: &Value) -> Value;

    /// 类目广告费率（当前无调用方）。委托 `crate::ozon::ad_fee_rate`。
    async fn ad_fee_rate(&self, category_id: i64, shop: &Value) -> Value;

    /// 从商品 URL 提取 Ozon 类目 ID（sync 纯解析，无 IO）。
    /// 活调用点：`application/commission_service.rs`。委托 `crate::ozon::extract_category_id_from_url`。
    fn extract_category_id_from_url(&self, url: &str) -> Option<i64>;

    /// 批量导入/更新商品（/v3/product/import）。
    /// 用于 Ozon 商品上架草稿提交，返回 task_id 或每 offer 结果。
    async fn import_products_v3(&self, items: Vec<Value>) -> Result<Value, OzonError>;

    /// 卖家主体/合同信息（POST /v1/seller/info）。
    /// 返回 `{"company": {currency, country, ...}}`；用于提交前把价格归一到合同币种。
    /// 默认实现返回 Err（调用方降级为「按草稿原币种提交」），保证既有 mock 不破。
    async fn seller_info(&self) -> Result<Value, OzonError> {
        Err(OzonError::Other("seller_info 未实现".to_string()))
    }

    /// 导入任务逐条结果（POST /v1/product/import/info）。
    /// task_id 来自 /v3/product/import 的响应；返回
    /// `{"result": {"items": [{offer_id, status, errors: [...]}]}}`。
    /// 默认实现返回 Err（调用方视为 Pending），保证既有 mock 不破。
    async fn import_info(&self, task_id: i64) -> Result<Value, OzonError> {
        let _ = task_id;
        Err(OzonError::Other("import_info 未实现".to_string()))
    }

    /// 类目属性 schema（POST /v1/description-category/attribute）。
    /// 提交前用它校验「内容字段 → 属性 ID」是否适用于该类目，
    /// 避免把类目不接受的 ID 硬塞进 payload。默认实现返回 Err（调用方降级）。
    async fn category_attributes(
        &self,
        description_category_id: i64,
        type_id: i64,
    ) -> Result<Value, OzonError> {
        let _ = (description_category_id, type_id);
        Err(OzonError::Other("category_attributes 未实现".to_string()))
    }

    /// 拉取 Ozon 描述类目树（POST /v1/description-category/tree）。
    ///
    /// 返回 Ozon 原始 JSON（`{result: [{description_category_id, category_name, disabled, children: [...]}]}`），
    /// 由调用方递归遍历并落库。凭证从 `shop_config` 的 `client_id` / `api_key` 提取。
    ///
    /// `language` 为请求体 `{"language": ...}`：`"DEFAULT"` 返回俄文类目名，
    /// `"ZH_HANS"` 返回简体中文类目名。同步服务会分别拉取两次并合并。
    ///
    /// 设计依据：AI 模块一键优化设计 §7.6 + Ozon 官方契约
    /// （https://docs.ozon.ru/api/seller/zh/#operation/DescriptionCategoryAPI_GetTree）。
    async fn description_category_tree(
        &self,
        shop_config: &Value,
        language: &str,
    ) -> Result<Value, OzonError>;

    // ── 上架后反馈回写 / 仓库配置（2026-11-08）─────────────────────────
    // 全部给默认实现，保证既有 mock / 老适配器不必跟着改（行为等价护栏）。
    // 路径版本按 Ozon 2026-09 停用公告：info/list v3、prices v5、
    // stocks v4、warehouse/list v2；写库存仍为 /v2/products/stocks。

    /// 商品状态、审核错误与 offer_id↔product_id↔sku 三码映射。
    async fn product_info_list(&self, offer_ids: &[String]) -> Result<Value, OzonError> {
        let _ = offer_ids;
        Err(OzonError::Other("product_info_list 未实现".to_string()))
    }

    /// 内容评级与可提升项（groups[].conditions[].improve_attributes[].id）。
    async fn product_rating_by_sku(&self, skus: &[String]) -> Result<Value, OzonError> {
        let _ = skus;
        Err(OzonError::Other("product_rating_by_sku 未实现".to_string()))
    }

    /// 价格指数、竞品最低价与佣金。
    async fn product_prices(&self, offer_ids: &[String]) -> Result<Value, OzonError> {
        let _ = offer_ids;
        Err(OzonError::Other("product_prices 未实现".to_string()))
    }

    /// 按仓可售/预留库存。
    async fn product_stocks(&self, offer_ids: &[String]) -> Result<Value, OzonError> {
        let _ = offer_ids;
        Err(OzonError::Other("product_stocks 未实现".to_string()))
    }

    /// FBS / rFBS 仓库列表。`v2/warehouse/list` 是游标分页，默认仅返回 10 条，
    /// 调用方必须按 `has_next + cursor` 翻页，否则多仓时 OGL 仓会被截断。
    async fn warehouse_list(&self, limit: i64, cursor: &str) -> Result<Value, OzonError> {
        let _ = (limit, cursor);
        Err(OzonError::Other("warehouse_list 未实现".to_string()))
    }

    /// 设置商品在指定仓库的库存；`stocks` 为 Ozon 原样数组。
    async fn update_stocks(&self, stocks: &Value) -> Result<Value, OzonError> {
        let _ = stocks;
        Err(OzonError::Other("update_stocks 未实现".to_string()))
    }

    // ── OGL carriage 发运单（2026-11-08）────────────────────────────────
    // 版本依据：v1/carriage/delivery/list 于 2026-03-20 停用，改用 v2；
    // /v2/posting/fbs/act/create 于 2026-09-07 停用，确认发运改走 carriage/approve。
    // 请求体由服务层组装后透传：这些接口尚未联调（账户 Seller API 被停），
    // 不在适配层硬编码未经验证的字段结构。

    /// 配送方式与发运单列表：`delivery_method_id` / `warehouse_id` 来源。
    async fn carriage_delivery_list(&self, body: &Value) -> Result<Value, OzonError> {
        let _ = body;
        Err(OzonError::Other(
            "carriage_delivery_list 未实现".to_string(),
        ))
    }

    /// 创建发运单（人工触发，确认后货位数不可修改）。
    async fn carriage_create(&self, body: &Value) -> Result<Value, OzonError> {
        let _ = body;
        Err(OzonError::Other("carriage_create 未实现".to_string()))
    }

    /// 确认发运单，进入「已形成」状态。
    async fn carriage_approve(&self, body: &Value) -> Result<Value, OzonError> {
        let _ = body;
        Err(OzonError::Other("carriage_approve 未实现".to_string()))
    }

    /// 取消发运单。
    async fn carriage_cancel(&self, body: &Value) -> Result<Value, OzonError> {
        let _ = body;
        Err(OzonError::Other("carriage_cancel 未实现".to_string()))
    }

    /// 发运单详情：`available_actions` 决定是否需要创建进仓通行证。
    async fn carriage_get(&self, body: &Value) -> Result<Value, OzonError> {
        let _ = body;
        Err(OzonError::Other("carriage_get 未实现".to_string()))
    }

    /// 自送集运仓的进仓通行证（上门揽收由圆通/中通外部系统预约，无本接口）。
    async fn carriage_pass_create(&self, body: &Value) -> Result<Value, OzonError> {
        let _ = body;
        Err(OzonError::Other("carriage_pass_create 未实现".to_string()))
    }

    /// 大包（货位）标签。
    async fn carriage_container_labels(&self, body: &Value) -> Result<Value, OzonError> {
        let _ = body;
        Err(OzonError::Other(
            "carriage_container_labels 未实现".to_string(),
        ))
    }
}

#[cfg(test)]
#[path = "tests_ozon_port_ozon_error.rs"]
mod tests_ozon_port_ozon_error;
