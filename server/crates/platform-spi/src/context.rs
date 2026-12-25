//! 多平台标识与全链路租户执行上下文。

use serde::{Deserialize, Serialize};

/// 电商销售平台标识，支持已知标准平台与外部插件扩展平台。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformId {
    Ozon,
    Wildberries,
    YandexMarket,
    TikTokShop,
    Noon,
    Custom(String),
}

impl PlatformId {
    /// 返回规范化小写平台标识字符串，供存储与路由使用。
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Ozon => "ozon",
            Self::Wildberries => "wildberries",
            Self::YandexMarket => "yandex_market",
            Self::TikTokShop => "tiktok_shop",
            Self::Noon => "noon",
            Self::Custom(name) => name.as_str(),
        }
    }
}

/// 跨用例与仓储透传的多租户执行上下文（单机模式默认 `local/default/owner`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionContext {
    pub tenant_id: String,
    pub workspace_id: String,
    pub user_id: String,
    pub request_id: Option<String>,
}

impl ExecutionContext {
    /// 构建单机桌面版默认执行上下文。
    #[must_use]
    pub fn local_default() -> Self {
        Self {
            tenant_id: "local".to_string(),
            workspace_id: "default".to_string(),
            user_id: "owner".to_string(),
            request_id: None,
        }
    }

    /// 构造指定租户、工作空间与操作用户的执行上下文。
    #[must_use]
    pub fn new(
        tenant_id: impl Into<String>,
        workspace_id: impl Into<String>,
        user_id: impl Into<String>,
    ) -> Self {
        Self {
            tenant_id: tenant_id.into(),
            workspace_id: workspace_id.into(),
            user_id: user_id.into(),
            request_id: None,
        }
    }
}

impl Default for ExecutionContext {
    fn default() -> Self {
        Self::local_default()
    }
}
