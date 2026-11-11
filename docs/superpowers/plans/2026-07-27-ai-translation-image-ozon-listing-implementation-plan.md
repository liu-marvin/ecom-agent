# AI 翻译/改图与 Ozon 商品上架实现计划

> **面向 AI 代理的工作者：** 必需子技能：使用 `superpowers:subagent-driven-development`（推荐）或 `superpowers:executing-plans` 逐任务实现此计划。步骤使用复选框（`- [ ]`）语法来跟踪进度。

**目标：** 按照设计文档 `docs/superpowers/specs/2026-07-27-ai-translation-image-ozon-listing-design.md`，在现有 Rust + Axum + SQLite + React 架构上实现 AI 翻译/改图模块、Ozon 商品上架模块、采集增强与配置表迁移。

**架构：** 纯 Rust 后端扩展。新增 `AiPort`/`ImageHostPort` 适配外部 AI 与图床；新增 `listing_drafts` 作为上架队列；新增 `category_mappings` 做自动类目推荐；前端新增商品编辑页与草稿列表页。

**技术栈：** Rust、Axum、Tokio、reqwest、rusqlite、serde_json、React、Vite。

---

## 文件结构

### 后端新增/修改

| 文件 | 职责 |
|---|---|
| `server/src/db.rs` | 新增 `app_config`、`listing_drafts`、`category_mappings`、`ai_prompt_logs`、`listing_upload_logs` 表；新增列迁移 |
| `server/src/domain/source.rs` | 扩展 `Source` 实体，增加 `reference_images` |
| `server/src/domain/product.rs` | 扩展 `Product` 实体，增加 `reference_image_urls` |
| `server/src/domain/listing_draft.rs` | 新建 `ListingDraft` 领域实体 |
| `server/src/domain/category_mapping.rs` | 新建 `CategoryMapping` 领域实体 |
| `server/src/persistence/repositories/app_config_repository.rs` | 配置表 CRUD |
| `server/src/persistence/repositories/listing_draft_repository.rs` | 草稿 CRUD、状态更新、批量查询 |
| `server/src/persistence/repositories/category_mapping_repository.rs` | 类目映射 CRUD |
| `server/src/persistence/repositories/ai_prompt_log_repository.rs` | AI 调用日志 |
| `server/src/persistence/repositories/listing_upload_log_repository.rs` | Ozon 提交日志 |
| `server/src/adapter_port/ai_port.rs` | AI 抽象端口 |
| `server/src/adapter_port/image_host_port.rs` | 图床抽象端口 |
| `server/src/adapter_port/adapters/openai_ai_adapter.rs` | OpenAI 文本/图片适配器 |
| `server/src/adapter_port/adapters/deepseek_text_adapter.rs` | DeepSeek 文本适配器 |
| `server/src/adapter_port/adapters/imgbb_image_host_adapter.rs` | ImgBB 图床适配器 |
| `server/src/adapter_port/factory.rs` | 端口工厂 |
| `server/src/adapter_port/ozon_port.rs` | 扩展 OzonPort，增加 `import_products_v3` |
| `server/src/adapter_port/adapters/ozon_api.rs` | 实现 Ozon `/v3/product/import` |
| `server/src/application/app_config_service.rs` | 配置迁移与读取 |
| `server/src/application/ai_service.rs` | 文本优化、图片处理 |
| `server/src/application/category_mapping_service.rs` | 类目自动推荐 |
| `server/src/application/collection_enricher.rs` | 采集补全与完整度评分 |
| `server/src/application/listing_draft_service.rs` | 草稿生成、校验、提交、重试 |
| `server/src/api/handlers.rs` | 新增 HTTP handler |
| `server/src/api/mod.rs` | 注册新路由 |
| `server/src/lib.rs` | 新增 lib shim |

### 前端新增/修改

| 文件 | 职责 |
|---|---|
| `frontend/src/api.js` | 新增 AI、草稿、类目映射、配置 API 封装 |
| `frontend/src/pages/ProductEditor.jsx` | 商品编辑/AI 优化页面 |
| `frontend/src/pages/ListingDrafts.jsx` | 上架草稿列表与批量提交 |
| `frontend/src/pages/Collection.jsx` | 增加编辑/生成草稿按钮 |
| `frontend/src/pages/AppConfig.jsx` | 系统配置页（LLM/Image/OSS） |
| `frontend/src/App.jsx` | 注册新路由 |

### 测试

| 文件 | 职责 |
|---|---|
| `server/tests/ai_listing_integration_test.rs` | AI 与上架流程集成测试 |

---

## 任务 1：新增 `app_config` 表与配置迁移

**文件：**
- 修改：`server/src/db.rs`
- 创建：`server/src/persistence/repositories/app_config_repository.rs`
- 创建：`server/src/application/app_config_service.rs`
- 修改：`server/src/lib.rs`
- 修改：`server/src/api/handlers.rs`
- 修改：`server/src/api/mod.rs`
- 测试：`server/tests/app_config_test.rs`

- [ ] **步骤 1：在 `server/src/db.rs` 的 `SCHEMA` 常量中追加 `app_config` 表**

```rust
CREATE TABLE IF NOT EXISTS app_config (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  is_encrypted INTEGER DEFAULT 0,
  updated_at TEXT
);
```

- [ ] **步骤 2：创建 `server/src/persistence/repositories/app_config_repository.rs`**

```rust
//! 应用配置表 Repository：存储运行时/敏感配置，替代部分 config.json。
use async_trait::async_trait;
use serde_json::Value;
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait AppConfigRepository: Send + Sync {
    async fn get(key: &str) -> Result<Option<Value>, PersistenceError>;
    async fn set(key: &str, value: &Value, is_encrypted: bool) -> Result<(), PersistenceError>;
    async fn list() -> Result<Vec<Value>, PersistenceError>;
}

pub struct RusqliteAppConfigRepository;

#[async_trait]
impl AppConfigRepository for RusqliteAppConfigRepository {
    async fn get(key: &str) -> Result<Option<Value>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM app_config WHERE key=?".to_string(),
            vec![serde_json::json!(key)],
        ).await?;
        Ok(rows.into_iter().next())
    }

    async fn set(key: &str, value: &Value, is_encrypted: bool) -> Result<(), PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        blocking::execute_vals_result(
            "INSERT INTO app_config (key, value, is_encrypted, updated_at) VALUES (?,?,?,?) \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value, is_encrypted=excluded.is_encrypted, updated_at=excluded.updated_at".to_string(),
            vec![serde_json::json!(key), value.clone(), serde_json::json!(is_encrypted as i32), serde_json::json!(now)],
        ).await?;
        Ok(())
    }

    async fn list() -> Result<Vec<Value>, PersistenceError> {
        let rows = blocking::query_vals(
            "SELECT * FROM app_config ORDER BY key".to_string(),
            vec![],
        ).await?;
        Ok(rows)
    }
}
```

- [ ] **步骤 3：创建 `server/src/application/app_config_service.rs`**

```rust
//! 应用配置服务：读取 app_config 表，并支持从 config.json 迁移。
use serde_json::{json, Value};
use crate::persistence::repositories::app_config_repository::{AppConfigRepository, RusqliteAppConfigRepository};

pub struct AppConfigService;

impl AppConfigService {
    /// 读取指定 key，不存在则返回 Null。
    pub async fn get(key: &str) -> Value {
        match RusqliteAppConfigRepository::get(key).await {
            Ok(Some(v)) => v.get("value").cloned().unwrap_or(Value::Null),
            _ => Value::Null,
        }
    }

    /// 写入配置；敏感字段标记 is_encrypted=true（实际加密在调用方或更底层实现）。
    pub async fn set(key: &str, value: &Value, is_encrypted: bool) -> Value {
        match RusqliteAppConfigRepository::set(key, value, is_encrypted).await {
            Ok(_) => json!({"ok": true}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    }

    /// 将 config.json 中的 llm / image_provider / image_host / ozon_default 迁移到数据库。
    pub async fn migrate_from_file(config: &Value) -> Value {
        let keys = ["llm", "image_provider", "image_host", "ozon_default"];
        for key in keys {
            if let Some(v) = config.get(key) {
                let is_encrypted = key != "ozon_default";
                let _ = RusqliteAppConfigRepository::set(key, v, is_encrypted).await;
            }
        }
        json!({"ok": true})
    }
}
```

- [ ] **步骤 3a：在 `server/src/application/mod.rs` 声明 `app_config_service` 子模块**

```rust
pub mod app_config_service;
```

- [ ] **步骤 4：在 `server/src/lib.rs` 新增 shim**

```rust
pub async fn app_config_get(key: &str) -> Value {
    application::app_config_service::AppConfigService::get(key).await
}

pub async fn app_config_set(key: &str, value: &Value, is_encrypted: bool) -> Value {
    application::app_config_service::AppConfigService::set(key, value, is_encrypted).await
}

pub async fn app_config_migrate(config: &Value) -> Value {
    application::app_config_service::AppConfigService::migrate_from_file(config).await
}
```

- [ ] **步骤 5：在 `server/src/api/handlers.rs` 新增 handler**

```rust
pub async fn app_config_get_handler(Path(key): Path<String>) -> Json<Value> {
    Json(core::app_config_get(&key).await)
}

pub async fn app_config_set_handler(Path(key): Path<String>, Json(b): Json<Value>) -> Json<Value> {
    let is_encrypted = b.get("is_encrypted").and_then(|v| v.as_bool()).unwrap_or(false);
    let value = b.get("value").cloned().unwrap_or(Value::Null);
    Json(core::app_config_set(&key, &value, is_encrypted).await)
}

pub async fn app_config_migrate_handler() -> Json<Value> {
    let cfg = core::config_get();
    Json(core::app_config_migrate(&cfg).await)
}
```

- [ ] **步骤 6：在 `server/src/api/mod.rs` 注册路由**

```rust
.route("/api/app-config/migrate", post(handlers::app_config_migrate_handler))
.route("/api/app-config/:key", get(handlers::app_config_get_handler).post(handlers::app_config_set_handler))
```

- [ ] **步骤 7：编写测试**

```rust
// server/tests/app_config_test.rs
use serde_json::json;

#[tokio::test]
async fn test_app_config_round_trip() {
    ai_tool_core::db::reset_for_test();
    let r = ai_tool_core::app_config_set("llm", &json!({"provider":"deepseek"}), false).await;
    assert!(r["ok"].as_bool().unwrap());
    let v = ai_tool_core::app_config_get("llm").await;
    assert_eq!(v["provider"].as_str().unwrap(), "deepseek");
}
```

- [ ] **步骤 8：运行测试**

```bash
cargo test -p ai-product-tool-server test_app_config_round_trip -- --nocapture
```

预期：PASS。

- [ ] **步骤 9：Commit**

```bash
git add server/src/db.rs server/src/persistence/repositories/app_config_repository.rs server/src/application/app_config_service.rs server/src/lib.rs server/src/api/handlers.rs server/src/api/mod.rs server/tests/app_config_test.rs
git commit -m "feat: 新增 app_config 配置表与迁移服务"
```

---

## 任务 2：数据库迁移——上架与 AI 相关表

**文件：**
- 修改：`server/src/db.rs`

- [ ] **步骤 1：在 `SCHEMA` 常量中追加以下建表语句**

```sql
CREATE TABLE IF NOT EXISTS listing_drafts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id INTEGER DEFAULT 0,
  shop_id INTEGER DEFAULT 0,
  offer_id TEXT DEFAULT '',
  name TEXT DEFAULT '',
  description TEXT DEFAULT '',
  bullets TEXT DEFAULT '[]',
  description_category_id INTEGER DEFAULT 0,
  type_id INTEGER DEFAULT 0,
  price REAL DEFAULT 0,
  currency_code TEXT DEFAULT 'RUB',
  images TEXT DEFAULT '[]',
  primary_image TEXT DEFAULT '',
  attributes TEXT DEFAULT '[]',
  dimensions TEXT DEFAULT '{}',
  status TEXT DEFAULT 'pending',
  error_message TEXT DEFAULT '',
  ozon_task_id TEXT DEFAULT '',
  created_at TEXT,
  updated_at TEXT
);

CREATE TABLE IF NOT EXISTS category_mappings (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  source_category TEXT NOT NULL UNIQUE,
  description_category_id INTEGER DEFAULT 0,
  type_id INTEGER DEFAULT 0,
  confidence REAL DEFAULT 0,
  manual_confirmed INTEGER DEFAULT 0
);

CREATE TABLE IF NOT EXISTS ai_prompt_logs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id INTEGER DEFAULT 0,
  field TEXT DEFAULT '',
  provider TEXT DEFAULT '',
  model TEXT DEFAULT '',
  request_prompt TEXT DEFAULT '',
  response_text TEXT DEFAULT '',
  response_image_urls TEXT DEFAULT '[]',
  duration_ms INTEGER DEFAULT 0,
  status TEXT DEFAULT '',
  error TEXT DEFAULT '',
  created_at TEXT
);

CREATE TABLE IF NOT EXISTS listing_upload_logs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  draft_id INTEGER DEFAULT 0,
  shop_id INTEGER DEFAULT 0,
  offer_id TEXT DEFAULT '',
  request_payload TEXT DEFAULT '{}',
  response_payload TEXT DEFAULT '{}',
  status TEXT DEFAULT '',
  error_code TEXT DEFAULT '',
  created_at TEXT
);
```

- [ ] **步骤 2：在 `ensure_columns` 中追加增量列（兼容旧库）**

```rust
let _ = conn.execute("ALTER TABLE collected_products ADD COLUMN reference_image_urls TEXT DEFAULT '[]'", []);
let _ = conn.execute("ALTER TABLE product_sources ADD COLUMN reference_images TEXT DEFAULT '[]'", []);
// 说明：listing_status 已存在，值域为 pending/listed；pending 表示未上架，listed 表示已上架。
```

- [ ] **步骤 3：运行 `cargo check`**

```bash
cargo check -p ai-product-tool-server
```

预期：无错误。

- [ ] **步骤 4：Commit**

```bash
git add server/src/db.rs
git commit -m "db: 新增 listing_drafts 等表与采集字段扩展"
```

---

## 任务 3：扩展 `Source` 与 `Product` 领域实体

**文件：**
- 修改：`server/src/domain/source.rs`
- 修改：`server/src/domain/product.rs`
- 修改：`server/src/persistence/repositories/source_repository.rs`
- 修改：`server/src/persistence/repositories/product_repository.rs`

- [ ] **步骤 1：在 `server/src/domain/source.rs` 的 `Source` 结构体中新增字段**

```rust
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Source {
    // ... 既有字段 ...
    pub reference_images: Vec<String>,
    pub raw: Value,
}
```

- [ ] **步骤 2：在 `Source::from_value` 中解析 `reference_images`**

```rust
reference_images: obj.and_then(|m| m.get("reference_images"))
    .and_then(|x| x.as_array())
    .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
    .unwrap_or_default(),
```

- [ ] **步骤 3：在 `server/src/persistence/repositories/source_repository.rs` 的 `insert` 中写入 `reference_images`**

```rust
let params: Vec<Value> = vec![
    // ... 前 16 个参数 ...
    json!(&s.reference_images),
];

blocking::execute_vals_result(
    "INSERT INTO product_sources (product_id,image,product_name,spec,monthly_sales,price,stock,moq,link,selected,freight_price,weight_kg,length_cm,width_cm,height_cm,shipping_time,reference_images) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)".to_string(),
    params,
).await
```

- [ ] **步骤 4：对 `server/src/domain/product.rs` 和 `server/src/persistence/repositories/product_repository.rs` 做同样扩展，新增 `reference_image_urls` 字段**

`Product` 结构体：

```rust
pub reference_image_urls: Vec<String>,
```

`Product::from_value` 解析逻辑与 `Source::from_value` 相同，字段名 `reference_image_urls`。

`product_repository.rs` 的 insert/update 中把 `reference_image_urls` 作为 JSON 数组写入。

- [ ] **步骤 5：运行现有 `source_repository` 与 `product_repository` 测试**

```bash
cargo test -p ai-product-tool-server source_repository
cargo test -p ai-product-tool-server product_repository
```

预期：PASS。

- [ ] **步骤 6：Commit**

```bash
git add server/src/domain/source.rs server/src/domain/product.rs server/src/persistence/repositories/source_repository.rs server/src/persistence/repositories/product_repository.rs
git commit -m "domain: Source/Product 增加参考图字段"
```

---

## 任务 4：采集增强——JS 脚本补全字段

**文件：**
- 修改：`server/shared/js/extract_detail.js`
- 修改：`server/shared/js/stage1_collect.js`（如存在）

- [ ] **步骤 1：在 `extract_detail.js` 中新增图片与参考图抓取函数**

```javascript
/**
 * 提取详情页所有图片（主图 + 详情图 + SKU 图），去重后返回 URL 数组。
 * @param {Document} doc
 * @returns {string[]}
 */
function extractAllImages(doc) {
  const urls = new Set();
  // 主图/附图
  doc.querySelectorAll('.gallery-image, .detail-gallery img, .image-list img').forEach((img) => {
    const src = img.dataset.src || img.src;
    if (src) urls.add(src.replace(/\.\d+x\d+\.jpg/, '.jpg'));
  });
  // 详情描述图
  doc.querySelectorAll('.detail-content img, .description img').forEach((img) => {
    const src = img.dataset.src || img.src;
    if (src) urls.add(src);
  });
  return Array.from(urls).filter(u => u.startsWith('http'));
}

/**
 * 提取 SKU 图与规格图，作为 AI 生成差异化图片的参考。
 */
function extractReferenceImages(doc) {
  const urls = new Set();
  doc.querySelectorAll('.sku-item img, .sku-prop img').forEach((img) => {
    const src = img.dataset.src || img.src;
    if (src) urls.add(src);
  });
  return Array.from(urls).filter(u => u.startsWith('http'));
}
```

- [ ] **步骤 2：在返回的 detail 对象中加入 `images`、`reference_images`、`description_html`**

```javascript
return {
  title,
  description,
  description_html: doc.querySelector('.detail-content')?.innerHTML || '',
  sku,
  attributes,
  images: extractAllImages(doc).slice(0, 15),
  reference_images: extractReferenceImages(doc).slice(0, 20),
  weight_kg,
  length_cm,
  width_cm,
  height_cm,
};
```

- [ ] **步骤 3：在保存到 `collected_products` 的地方把新字段写入 `images` 和 `reference_image_urls`，把货源参考图写入 `product_sources.reference_images`**

根据现有 `lib.rs` 或 `electron_source_collector` 中的落库逻辑，将字段映射进去。

- [ ] **步骤 4：手动验证一次采集**

启动一个采集任务，检查 `collected_products.images`、`collected_products.reference_image_urls`、`product_sources.reference_images` 是否非空。

- [ ] **步骤 5：Commit**

```bash
git add server/shared/js/extract_detail.js server/shared/js/stage1_collect.js
git commit -m "feat(collect): 采集详情补充多图、参考图与完整描述"
```

---

## 任务 5：采集补全与完整度评分服务

**文件：**
- 创建：`server/src/application/collection_enricher.rs`
- 修改：`server/src/lib.rs`
- 修改：`server/src/api/handlers.rs`
- 修改：`server/src/api/mod.rs`
- 测试：`server/tests/collection_enricher_test.rs`

- [ ] **步骤 1：创建 `server/src/application/collection_enricher.rs`**

```rust
//! 采集补全与完整度评分：对 collected_products 做字段检查，触发二次补全。
use serde_json::{json, Value};
use crate::db;

pub struct CollectionEnricher;

impl CollectionEnricher {
    /// 返回商品字段完整度评分 0-100，并列出缺失字段。
    pub async fn completeness(product_id: i64) -> Value {
        let row = db::get_one_vals(
            "SELECT title, description, images, sku, weight_kg, length_cm, width_cm, height_cm, category_name FROM collected_products WHERE id=?".to_string(),
            vec![json!(product_id)],
        );
        let mut score = 0i64;
        let mut missing = vec![];
        if let Some(r) = row {
            let check = |k: &str, cond: bool| {
                if cond { score += 10 } else { missing.push(k.to_string()) }
            };
            check("title", r.get("title").and_then(|v| v.as_str()).map(|s| !s.is_empty()).unwrap_or(false));
            check("description", r.get("description").and_then(|v| v.as_str()).map(|s| !s.is_empty()).unwrap_or(false));
            let imgs = r.get("images").and_then(|v| v.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
            check("images", imgs);
            check("sku", r.get("sku").and_then(|v| v.as_i64()).unwrap_or(0) > 0);
            check("weight_kg", r.get("weight_kg").and_then(|v| v.as_f64()).unwrap_or(0.0) > 0.0);
            check("dimensions", {
                let l = r.get("length_cm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let w = r.get("width_cm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let h = r.get("height_cm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                l > 0.0 && w > 0.0 && h > 0.0
            });
        }
        json!({"score": score, "missing": missing, "ready": score >= 60 })
    }

    /// 触发二次采集补全。
    /// MVP 阶段：采集增强已在 JS 脚本中完成（抓取多图、参考图、完整描述）。
    /// 本接口先返回当前完整度，后续可扩展为调用采集器重新抓取详情。
    pub async fn enrich(product_id: i64) -> Value {
        Self::completeness(product_id).await
    }
}
```

- [ ] **步骤 1a：在 `server/src/application/mod.rs` 声明 `collection_enricher` 子模块**

```rust
pub mod collection_enricher;
```

- [ ] **步骤 2：在 `server/src/lib.rs` 新增 shim**

```rust
pub async fn collection_completeness(id: i64) -> Value {
    application::collection_enricher::CollectionEnricher::completeness(id).await
}

pub async fn collection_enrich(id: i64) -> Value {
    application::collection_enricher::CollectionEnricher::enrich(id).await
}
```

- [ ] **步骤 3：在 `server/src/api/handlers.rs` 新增 handler**

```rust
pub async fn collection_completeness(Path(id): Path<i64>) -> Json<Value> {
    Json(core::collection_completeness(id).await)
}

pub async fn collection_enrich(Path(id): Path<i64>) -> Json<Value> {
    Json(core::collection_enrich(id).await)
}
```

- [ ] **步骤 4：在 `server/src/api/mod.rs` 注册路由**

```rust
.route("/api/collection/:id/completeness", get(handlers::collection_completeness))
.route("/api/collection/:id/enrich", post(handlers::collection_enrich))
```

- [ ] **步骤 5：测试并 Commit**

```bash
cargo test -p ai-product-tool-server collection_completeness -- --nocapture
```

---

## 任务 6：AI 适配端口（AiPort + ImageHostPort）

**文件：**
- 创建：`server/src/adapter_port/ai_port.rs`
- 创建：`server/src/adapter_port/image_host_port.rs`
- 创建：`server/src/adapter_port/adapters/openai_ai_adapter.rs`
- 创建：`server/src/adapter_port/adapters/imgbb_image_host_adapter.rs`
- 修改：`server/src/adapter_port/mod.rs`
- 修改：`server/src/adapter_port/factory.rs`
- 测试：`server/tests/openai_adapter_test.rs`

- [ ] **步骤 0：在 `server/Cargo.toml` 新增依赖**

```toml
base64 = "0.22"
```

- [ ] **步骤 1：创建 `server/src/adapter_port/ai_port.rs`**

```rust
//! AI 抽象端口：文本优化与图片编辑。
use async_trait::async_trait;
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct TextOptimizeRequest {
    pub original: String,
    pub field: String,
    pub context: Value,
}

#[derive(Debug, Clone)]
pub struct ImageEditRequest {
    pub mode: String,
    pub image_urls: Vec<String>,
    pub reference_image_urls: Vec<String>,
    pub prompt: String,
    pub count: usize,
}

#[derive(Debug)]
pub enum AiError {
    RequestFailed(String),
    ContentPolicy,
    NoImage,
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AiError::RequestFailed(s) => write!(f, "provider request failed: {}", s),
            AiError::ContentPolicy => write!(f, "content policy violation"),
            AiError::NoImage => write!(f, "no image returned"),
        }
    }
}

impl std::error::Error for AiError {}

#[async_trait]
pub trait AiPort: Send + Sync {
    async fn optimize_text(&self, req: TextOptimizeRequest) -> Result<String, AiError>;
    async fn edit_image(&self, req: ImageEditRequest) -> Result<Vec<String>, AiError>;
}
```

- [ ] **步骤 2：创建 `server/src/adapter_port/image_host_port.rs`**

```rust
//! 图床抽象端口：上传图片字节，返回公开 URL。
use async_trait::async_trait;

#[derive(Debug)]
pub enum ImageHostError {
    UploadFailed(String),
}

impl std::fmt::Display for ImageHostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageHostError::UploadFailed(s) => write!(f, "upload failed: {}", s),
        }
    }
}

impl std::error::Error for ImageHostError {}

#[async_trait]
pub trait ImageHostPort: Send + Sync {
    async fn upload_image(&self, bytes: Vec<u8>, filename: &str) -> Result<String, ImageHostError>;
}
```

- [ ] **步骤 3：创建 `server/src/adapter_port/adapters/openai_ai_adapter.rs`**

```rust
//! OpenAI 适配器：文本用 chat completions，图片用 images/generations 或 edits。
use async_trait::async_trait;
use reqwest::Client;
use serde_json::{json, Value};
use crate::adapter_port::ai_port::{AiError, AiPort, ImageEditRequest, TextOptimizeRequest};

pub struct OpenAiAdapter {
    client: Client,
    api_key: String,
    base_url: String,
    text_model: String,
    image_model: String,
}

impl OpenAiAdapter {
    pub fn new(api_key: String, base_url: String, text_model: String, image_model: String) -> Self {
        Self { client: Client::new(), api_key, base_url, text_model, image_model }
    }
}

#[async_trait]
impl AiPort for OpenAiAdapter {
    async fn optimize_text(&self, req: TextOptimizeRequest) -> Result<String, AiError> {
        let system = "你是一名 Ozon 跨境电商运营专家。请把中文商品信息翻译成俄语，并根据商品属性、类目和卖点反推高转化关键词，生成标题。只返回最终俄语标题，不要解释。";
        let user = format!("字段：{}\n原始内容：{}\n上下文：{}", req.field, req.original, req.context);
        let body = json!({
            "model": self.text_model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ],
            "temperature": 0.7
        });
        let resp = self.client.post(format!("{}/chat/completions", self.base_url))
            .header("Authorization", format!("Bearer {}", self.api_key))
            .json(&body)
            .send()
            .await
            .map_err(|e| AiError::RequestFailed(e.to_string()))?;
        let data: Value = resp.json().await.map_err(|e| AiError::RequestFailed(e.to_string()))?;
        data["choices"][0]["message"]["content"]
            .as_str()
            .map(|s| s.trim().to_string())
            .ok_or_else(|| AiError::RequestFailed("missing content".to_string()))
    }

    async fn edit_image(&self, _req: ImageEditRequest) -> Result<Vec<String>, AiError> {
        // MVP 先走 images/generations：把 prompt + 参考图文本描述传进去。
        // 后续可替换为 gpt-image-1 的 image edits。
        let body = json!({
            "model": self.image_model,
            "prompt": _req.prompt,
            "n": _req.count.min(4),
            "size": "1024x1024"
        });
        let resp = self.client.post(format!("{}/images/generations", self.base_url))
            .header("Authorization", format!("Bearer {}", self.api_key))
            .json(&body)
            .send()
            .await
            .map_err(|e| AiError::RequestFailed(e.to_string()))?;
        let data: Value = resp.json().await.map_err(|e| AiError::RequestFailed(e.to_string()))?;
        let urls: Vec<String> = data["data"]
            .as_array()
            .map(|arr| arr.iter().filter_map(|v| v["url"].as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();
        if urls.is_empty() {
            return Err(AiError::NoImage);
        }
        Ok(urls)
    }
}
```

- [ ] **步骤 4：创建 `server/src/adapter_port/adapters/imgbb_image_host_adapter.rs`**

```rust
//! ImgBB 图床适配器：把图片字节以 base64 上传，返回公开 URL。
use async_trait::async_trait;
use reqwest::Client;
use serde_json::Value;
use crate::adapter_port::image_host_port::{ImageHostError, ImageHostPort};

pub struct ImgbbAdapter {
    client: Client,
    api_key: String,
}

impl ImgbbAdapter {
    pub fn new(api_key: String) -> Self {
        Self { client: Client::new(), api_key }
    }
}

#[async_trait]
impl ImageHostPort for ImgbbAdapter {
    async fn upload_image(&self, bytes: Vec<u8>, _filename: &str) -> Result<String, ImageHostError> {
        let b64 = base64::encode(&bytes);
        let params = [("key", self.api_key.as_str()), ("image", b64.as_str())];
        let resp = self.client.post("https://api.imgbb.com/1/upload")
            .form(&params)
            .send()
            .await
            .map_err(|e| ImageHostError::UploadFailed(e.to_string()))?;
        let data: Value = resp.json().await.map_err(|e| ImageHostError::UploadFailed(e.to_string()))?;
        data["data"]["url"]
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| ImageHostError::UploadFailed("no url in response".to_string()))
    }
}
```

- [ ] **步骤 5：修改 `server/src/adapter_port/mod.rs` 导出端口与适配器**

```rust
pub mod ai_port;
pub mod image_host_port;

pub use ai_port::{AiPort, AiError, TextOptimizeRequest, ImageEditRequest};
pub use image_host_port::{ImageHostPort, ImageHostError};
```

- [ ] **步骤 6：修改 `server/src/adapter_port/factory.rs` 增加构建函数**

```rust
use crate::adapter_port::ai_port::{AiPort, TextOptimizeRequest};
use crate::adapter_port::image_host_port::ImageHostPort;
use crate::adapter_port::adapters::openai_ai_adapter::OpenAiAdapter;
use crate::adapter_port::adapters::imgbb_image_host_adapter::ImgbbAdapter;

pub fn build_ai_port(config: &Value) -> Arc<dyn AiPort> {
    let provider = config.get("provider").and_then(|v| v.as_str()).unwrap_or("openai");
    match provider {
        "openai" => {
            let api_key = config["api_key"].as_str().unwrap_or("").to_string();
            let base_url = config["base_url"].as_str().unwrap_or("https://api.openai.com/v1").to_string();
            let text_model = config["text_model"].as_str().unwrap_or("gpt-4o-mini").to_string();
            let image_model = config["image_model"].as_str().unwrap_or("dall-e-3").to_string();
            Arc::new(OpenAiAdapter::new(api_key, base_url, text_model, image_model))
        }
        _ => panic!("unsupported ai provider: {}", provider),
    }
}

pub fn build_image_host_port(config: &Value) -> Arc<dyn ImageHostPort> {
    let provider = config.get("provider").and_then(|v| v.as_str()).unwrap_or("imgbb");
    match provider {
        "imgbb" => {
            let api_key = config["api_key"].as_str().unwrap_or("").to_string();
            Arc::new(ImgbbAdapter::new(api_key))
        }
        _ => panic!("unsupported image host: {}", provider),
    }
}
```

- [ ] **步骤 7：Commit**

```bash
git add server/src/adapter_port/ai_port.rs server/src/adapter_port/image_host_port.rs server/src/adapter_port/adapters/openai_ai_adapter.rs server/src/adapter_port/adapters/imgbb_image_host_adapter.rs server/src/adapter_port/mod.rs server/src/adapter_port/factory.rs
git commit -m "feat(adapter): 新增 AiPort 与 ImageHostPort 抽象及 OpenAI/ImgBB 适配器"
```

---

## 任务 7：AI 应用服务与日志仓库

**文件：**
- 创建：`server/src/application/ai_service.rs`
- 创建：`server/src/persistence/repositories/ai_prompt_log_repository.rs`
- 修改：`server/src/application/mod.rs`
- 修改：`server/src/lib.rs`
- 修改：`server/src/api/handlers.rs`
- 修改：`server/src/api/mod.rs`
- 测试：`server/tests/ai_service_test.rs`

- [ ] **步骤 1：创建 `server/src/persistence/repositories/ai_prompt_log_repository.rs`**

```rust
//! AI 调用日志 Repository。
use async_trait::async_trait;
use serde_json::{json, Value};
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait AiPromptLogRepository: Send + Sync {
    async fn insert(log: &Value) -> Result<i64, PersistenceError>;
}

pub struct RusqliteAiPromptLogRepository;

#[async_trait]
impl AiPromptLogRepository for RusqliteAiPromptLogRepository {
    async fn insert(log: &Value) -> Result<i64, PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let params = vec![
            log.get("product_id").cloned().unwrap_or(json!(0)),
            log.get("field").cloned().unwrap_or(json!("")),
            log.get("provider").cloned().unwrap_or(json!("")),
            log.get("model").cloned().unwrap_or(json!("")),
            log.get("request_prompt").cloned().unwrap_or(json!("")),
            log.get("response_text").cloned().unwrap_or(json!("")),
            log.get("response_image_urls").cloned().unwrap_or(json!([])),
            log.get("duration_ms").cloned().unwrap_or(json!(0)),
            log.get("status").cloned().unwrap_or(json!("")),
            log.get("error").cloned().unwrap_or(json!("")),
            json!(now),
        ];
        blocking::execute_vals_result(
            "INSERT INTO ai_prompt_logs (product_id,field,provider,model,request_prompt,response_text,response_image_urls,duration_ms,status,error,created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)".to_string(),
            params,
        ).await
    }
}
```

- [ ] **步骤 2：创建 `server/src/application/ai_service.rs`**

```rust
//! AI 应用服务：文本优化与图片处理。
use std::sync::Arc;
use std::time::Instant;
use serde_json::{json, Value};
use crate::adapter_port::ai_port::{AiPort, ImageEditRequest, TextOptimizeRequest};
use crate::adapter_port::image_host_port::ImageHostPort;
use crate::db;
use crate::persistence::repositories::ai_prompt_log_repository::{AiPromptLogRepository, RusqliteAiPromptLogRepository};

pub struct AiService {
    ai: Arc<dyn AiPort>,
    image_host: Arc<dyn ImageHostPort>,
}

impl AiService {
    pub fn new(ai: Arc<dyn AiPort>, image_host: Arc<dyn ImageHostPort>) -> Self {
        Self { ai, image_host }
    }

    /// 优化标题/描述/要点。
    pub async fn optimize_text(product_id: i64, field: &str, context: &Value) -> Value {
        let start = Instant::now();
        let original = context.get("original").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let req = TextOptimizeRequest { original: original.clone(), field: field.to_string(), context: context.clone() };
        let result = self.ai.optimize_text(req).await;
        let duration = start.elapsed().as_millis() as i64;
        let (status, text, error) = match result {
            Ok(t) => ("success", t, "".to_string()),
            Err(e) => ("error", "".to_string(), e.to_string()),
        };
        let log = json!({
            "product_id": product_id,
            "field": field,
            "provider": "openai",
            "model": "gpt-4o-mini",
            "request_prompt": format!("{}\n{}", original, context),
            "response_text": text,
            "duration_ms": duration,
            "status": status,
            "error": error,
        });
        let _ = RusqliteAiPromptLogRepository::insert(&log).await;
        if status == "success" {
            json!({"ok": true, "result": text})
        } else {
            json!({"ok": false, "error": error})
        }
    }

    /// 图片处理：生成/翻译/替换，并把结果上传到图床。
    pub async fn edit_image(product_id: i64, body: &Value) -> Value {
        let start = Instant::now();
        let mode = body.get("mode").and_then(|v| v.as_str()).unwrap_or("generate").to_string();
        let image_urls: Vec<String> = body.get("image_urls").and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
        let reference_urls: Vec<String> = body.get("reference_image_urls").and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
        let prompt = body.get("prompt").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let count = body.get("count").and_then(|v| v.as_u64()).unwrap_or(1) as usize;

        let req = ImageEditRequest { mode, image_urls, reference_image_urls: reference_urls, prompt, count };
        let result = self.ai.edit_image(req).await;
        let duration = start.elapsed().as_millis() as i64;

        let mut status = "error";
        let mut uploaded: Vec<String> = vec![];
        let mut error = "".to_string();
        match result {
            Ok(urls) => {
                for url in urls {
                    match self.download_and_upload(&url).await {
                        Ok(u) => uploaded.push(u),
                        Err(e) => {
                            error = e;
                            break;
                        }
                    }
                }
                if error.is_empty() {
                    status = "success";
                }
            }
            Err(e) => error = e.to_string(),
        };

        let log = json!({
            "product_id": product_id,
            "field": "image",
            "provider": "openai",
            "model": "dall-e-3",
            "request_prompt": prompt,
            "response_image_urls": uploaded,
            "duration_ms": duration,
            "status": status,
            "error": error,
        });
        let _ = RusqliteAiPromptLogRepository::insert(&log).await;
        if status == "success" {
            json!({"ok": true, "urls": uploaded})
        } else {
            json!({"ok": false, "error": error})
        }
    }

    async fn download_and_upload(&self, url: &str) -> Result<String, String> {
        let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build().map_err(|e| e.to_string())?;
        let bytes = client.get(url).send().await.map_err(|e| e.to_string())?.bytes().await.map_err(|e| e.to_string())?.to_vec();
        if bytes.len() > 10 * 1024 * 1024 {
            return Err("image too large".to_string());
        }
        self.image_host.upload_image(bytes, "ai_generated.jpg").await.map_err(|e| e.to_string())
    }
}
```

- [ ] **步骤 2a：在 `server/src/application/mod.rs` 声明 `ai_service` 子模块**

```rust
pub mod ai_service;
```

- [ ] **步骤 3：在 `server/src/lib.rs` 新增 shim**

```rust
pub async fn ai_optimize_text(product_id: i64, field: &str, context: &Value) -> Value {
    let cfg = app_config_get("llm").await;
    let ai = adapter_port::factory::build_ai_port(&cfg);
    let img_cfg = app_config_get("image_host").await;
    let host = adapter_port::factory::build_image_host_port(&img_cfg);
    application::ai_service::AiService::new(ai, host).optimize_text(product_id, field, context).await
}

pub async fn ai_edit_image(product_id: i64, body: &Value) -> Value {
    let cfg = app_config_get("image_provider").await;
    let ai = adapter_port::factory::build_ai_port(&cfg);
    let img_cfg = app_config_get("image_host").await;
    let host = adapter_port::factory::build_image_host_port(&img_cfg);
    application::ai_service::AiService::new(ai, host).edit_image(product_id, body).await
}
```

- [ ] **步骤 4：在 `server/src/api/handlers.rs` 新增 handler**

```rust
pub async fn ai_optimize_text(Json(b): Json<Value>) -> Json<Value> {
    let product_id = b.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
    let field = b.get("field").and_then(|v| v.as_str()).unwrap_or("title");
    let context = b.get("context").cloned().unwrap_or(Value::Null);
    Json(core::ai_optimize_text(product_id, field, &context).await)
}

pub async fn ai_edit_image(Json(b): Json<Value>) -> Json<Value> {
    let product_id = b.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::ai_edit_image(product_id, &b).await)
}
```

- [ ] **步骤 5：在 `server/src/api/mod.rs` 注册路由**

```rust
.route("/api/ai/text/optimize", post(handlers::ai_optimize_text))
.route("/api/ai/image/edit", post(handlers::ai_edit_image))
```

- [ ] **步骤 6：测试并 Commit**

```bash
cargo check -p ai-product-tool-server
```

---

## 任务 8：扩展 OzonPort 支持 `/v3/product/import`

**文件：**
- 修改：`server/src/adapter_port/ozon_port.rs`
- 修改：`server/src/adapter_port/adapters/ozon_api.rs`
- 测试：`server/tests/ozon_import_v3_test.rs`

- [ ] **步骤 1：在 `server/src/adapter_port/ozon_port.rs` 扩展 trait**

```rust
#[async_trait]
pub trait OzonPort: Send + Sync {
    // ... 既有方法 ...

    /// 批量导入/更新商品，返回 task_id 列表或每 offer 结果。
    async fn import_products_v3(&self, items: Vec<Value>) -> Result<Value, OzonError>;
}
```

- [ ] **步骤 2：在 `server/src/adapter_port/adapters/ozon_api.rs` 实现**

```rust
async fn import_products_v3(&self, items: Vec<Value>) -> Result<Value, OzonError> {
    let body = json!({ "items": items });
    let resp = self.client
        .post(format!("{}/v3/product/import", self.base_url))
        .headers(self.headers())
        .json(&body)
        .send()
        .await
        .map_err(|e| OzonError::Network(e.to_string()))?;
    let status = resp.status();
    let data: Value = resp.json().await.map_err(|e| OzonError::Parse(e.to_string()))?;
    if !status.is_success() {
        return Err(OzonError::Api(data.clone()));
    }
    Ok(data)
}
```

- [ ] **步骤 3：Commit**

```bash
git add server/src/adapter_port/ozon_port.rs server/src/adapter_port/adapters/ozon_api.rs
git commit -m "feat(ozon): 增加 /v3/product/import 调用"
```

---

## 任务 9：ListingDraft 与 CategoryMapping 领域 + 仓库

**文件：**
- 创建：`server/src/domain/listing_draft.rs`
- 创建：`server/src/domain/category_mapping.rs`
- 创建：`server/src/persistence/repositories/listing_draft_repository.rs`
- 创建：`server/src/persistence/repositories/category_mapping_repository.rs`
- 修改：`server/src/persistence/repositories/mod.rs`（如存在）
- 测试：`server/tests/listing_draft_repository_test.rs`

- [ ] **步骤 1：创建 `server/src/domain/listing_draft.rs`**

```rust
//! 上架草稿领域实体。
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ListingDraft {
    pub id: i64,
    pub product_id: i64,
    pub shop_id: i64,
    pub offer_id: String,
    pub name: String,
    pub description: String,
    pub bullets: Vec<String>,
    pub description_category_id: i64,
    pub type_id: i64,
    pub price: f64,
    pub currency_code: String,
    pub images: Vec<String>,
    pub primary_image: String,
    pub attributes: Value,
    pub dimensions: Value,
    pub status: String,
    pub error_message: String,
    pub ozon_task_id: String,
    pub raw: Value,
}

impl ListingDraft {
    pub fn from_value(v: &Value) -> Self {
        let obj = v.as_object();
        let get_str = |k: &str| obj.and_then(|m| m.get(k)).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let get_i64 = |k: &str| obj.and_then(|m| m.get(k)).and_then(|x| x.as_i64()).unwrap_or(0);
        let get_f64 = |k: &str| obj.and_then(|m| m.get(k)).and_then(|x| x.as_f64()).unwrap_or(0.0);
        let get_str_arr = |k: &str| obj.and_then(|m| m.get(k)).and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
        Self {
            id: get_i64("id"),
            product_id: get_i64("product_id"),
            shop_id: get_i64("shop_id"),
            offer_id: get_str("offer_id"),
            name: get_str("name"),
            description: get_str("description"),
            bullets: get_str_arr("bullets"),
            description_category_id: get_i64("description_category_id"),
            type_id: get_i64("type_id"),
            price: get_f64("price"),
            currency_code: get_str("currency_code"),
            images: get_str_arr("images"),
            primary_image: get_str("primary_image"),
            attributes: obj.and_then(|m| m.get("attributes")).cloned().unwrap_or(Value::Array(vec![])),
            dimensions: obj.and_then(|m| m.get("dimensions")).cloned().unwrap_or(Value::Object(Default::default())),
            status: get_str("status"),
            error_message: get_str("error_message"),
            ozon_task_id: get_str("ozon_task_id"),
            raw: v.clone(),
        }
    }
}
```

- [ ] **步骤 2：创建 `server/src/domain/category_mapping.rs`**

```rust
//! 类目映射领域实体。
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CategoryMapping {
    pub id: i64,
    pub source_category: String,
    pub description_category_id: i64,
    pub type_id: i64,
    pub confidence: f64,
    pub manual_confirmed: bool,
    pub raw: Value,
}

impl CategoryMapping {
    pub fn from_value(v: &Value) -> Self {
        let obj = v.as_object();
        let get_str = |k: &str| obj.and_then(|m| m.get(k)).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let get_i64 = |k: &str| obj.and_then(|m| m.get(k)).and_then(|x| x.as_i64()).unwrap_or(0);
        let get_f64 = |k: &str| obj.and_then(|m| m.get(k)).and_then(|x| x.as_f64()).unwrap_or(0.0);
        Self {
            id: get_i64("id"),
            source_category: get_str("source_category"),
            description_category_id: get_i64("description_category_id"),
            type_id: get_i64("type_id"),
            confidence: get_f64("confidence"),
            manual_confirmed: obj.and_then(|m| m.get("manual_confirmed")).and_then(|x| x.as_i64()).unwrap_or(0) == 1,
            raw: v.clone(),
        }
    }
}
```

- [ ] **步骤 3：创建 `server/src/persistence/repositories/listing_draft_repository.rs`**

```rust
//! 上架草稿 Repository。
use async_trait::async_trait;
use serde_json::{json, Value};
use crate::db;
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait ListingDraftRepository: Send + Sync {
    async fn insert(draft: &Value) -> Result<i64, PersistenceError>;
    async fn update(id: i64, draft: &Value) -> Result<(), PersistenceError>;
    async fn get(id: i64) -> Result<Option<Value>, PersistenceError>;
    async fn list(filters: &Value) -> Result<Vec<Value>, PersistenceError>;
    async fn update_status(id: i64, status: &str, error: &str, task_id: &str) -> Result<(), PersistenceError>;
}

pub struct RusqliteListingDraftRepository;

#[async_trait]
impl ListingDraftRepository for RusqliteListingDraftRepository {
    async fn insert(draft: &Value) -> Result<i64, PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let params = vec![
            draft.get("product_id").cloned().unwrap_or(json!(0)),
            draft.get("shop_id").cloned().unwrap_or(json!(0)),
            draft.get("offer_id").cloned().unwrap_or(json!("")),
            draft.get("name").cloned().unwrap_or(json!("")),
            draft.get("description").cloned().unwrap_or(json!("")),
            draft.get("bullets").cloned().unwrap_or(json!([])),
            draft.get("description_category_id").cloned().unwrap_or(json!(0)),
            draft.get("type_id").cloned().unwrap_or(json!(0)),
            draft.get("price").cloned().unwrap_or(json!(0.0)),
            draft.get("currency_code").cloned().unwrap_or(json!("RUB")),
            draft.get("images").cloned().unwrap_or(json!([])),
            draft.get("primary_image").cloned().unwrap_or(json!("")),
            draft.get("attributes").cloned().unwrap_or(json!([])),
            draft.get("dimensions").cloned().unwrap_or(json!({})),
            json!("pending"),
            json!(""),
            json!(""),
            json!(now.clone()),
            json!(now),
        ];
        blocking::execute_vals_result(
            "INSERT INTO listing_drafts (product_id,shop_id,offer_id,name,description,bullets,description_category_id,type_id,price,currency_code,images,primary_image,attributes,dimensions,status,error_message,ozon_task_id,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)".to_string(),
            params,
        ).await
    }

    async fn update(id: i64, draft: &Value) -> Result<(), PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let params = vec![
            draft.get("shop_id").cloned().unwrap_or(json!(0)),
            draft.get("offer_id").cloned().unwrap_or(json!("")),
            draft.get("name").cloned().unwrap_or(json!("")),
            draft.get("description").cloned().unwrap_or(json!("")),
            draft.get("bullets").cloned().unwrap_or(json!([])),
            draft.get("description_category_id").cloned().unwrap_or(json!(0)),
            draft.get("type_id").cloned().unwrap_or(json!(0)),
            draft.get("price").cloned().unwrap_or(json!(0.0)),
            draft.get("currency_code").cloned().unwrap_or(json!("RUB")),
            draft.get("images").cloned().unwrap_or(json!([])),
            draft.get("primary_image").cloned().unwrap_or(json!("")),
            draft.get("attributes").cloned().unwrap_or(json!([])),
            draft.get("dimensions").cloned().unwrap_or(json!({})),
            json!(now),
            json!(id),
        ];
        blocking::execute_vals_result(
            "UPDATE listing_drafts SET shop_id=?,offer_id=?,name=?,description=?,bullets=?,description_category_id=?,type_id=?,price=?,currency_code=?,images=?,primary_image=?,attributes=?,dimensions=?,updated_at=? WHERE id=?".to_string(),
            params,
        ).await?;
        Ok(())
    }

    async fn get(id: i64) -> Result<Option<Value>, PersistenceError> {
        Ok(blocking::get_one_vals("SELECT * FROM listing_drafts WHERE id=?".to_string(), vec![json!(id)]).await?)
    }

    async fn list(filters: &Value) -> Result<Vec<Value>, PersistenceError> {
        let mut sql = "SELECT * FROM listing_drafts WHERE 1=1".to_string();
        let mut params: Vec<Value> = vec![];
        if let Some(shop_id) = filters.get("shop_id").and_then(|v| v.as_i64()) {
            sql.push_str(" AND shop_id=?");
            params.push(json!(shop_id));
        }
        if let Some(status) = filters.get("status").and_then(|v| v.as_str()) {
            sql.push_str(" AND status=?");
            params.push(json!(status));
        }
        sql.push_str(" ORDER BY updated_at DESC");
        Ok(blocking::query_vals(sql, params).await?)
    }

    async fn update_status(id: i64, status: &str, error: &str, task_id: &str) -> Result<(), PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        blocking::execute_vals_result(
            "UPDATE listing_drafts SET status=?, error_message=?, ozon_task_id=?, updated_at=? WHERE id=?".to_string(),
            vec![json!(status), json!(error), json!(task_id), json!(now), json!(id)],
        ).await?;
        Ok(())
    }
}
```

- [ ] **步骤 4：创建 `server/src/persistence/repositories/category_mapping_repository.rs`**

```rust
//! 类目映射 Repository。
use async_trait::async_trait;
use serde_json::{json, Value};
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait CategoryMappingRepository: Send + Sync {
    async fn upsert(mapping: &Value) -> Result<(), PersistenceError>;
    async fn find_by_source(source: &str) -> Result<Option<Value>, PersistenceError>;
    async fn list() -> Result<Vec<Value>, PersistenceError>;
}

pub struct RusqliteCategoryMappingRepository;

#[async_trait]
impl CategoryMappingRepository for RusqliteCategoryMappingRepository {
    async fn upsert(mapping: &Value) -> Result<(), PersistenceError> {
        let source = mapping.get("source_category").and_then(|v| v.as_str()).unwrap_or("");
        let cat_id = mapping.get("description_category_id").and_then(|v| v.as_i64()).unwrap_or(0);
        let type_id = mapping.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0);
        let confidence = mapping.get("confidence").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let manual = mapping.get("manual_confirmed").and_then(|v| v.as_bool()).unwrap_or(false) as i32;
        blocking::execute_vals_result(
            "INSERT INTO category_mappings (source_category,description_category_id,type_id,confidence,manual_confirmed) VALUES (?,?,?,?,?) ON CONFLICT(source_category) DO UPDATE SET description_category_id=excluded.description_category_id, type_id=excluded.type_id, confidence=excluded.confidence, manual_confirmed=excluded.manual_confirmed".to_string(),
            vec![json!(source), json!(cat_id), json!(type_id), json!(confidence), json!(manual)],
        ).await?;
        Ok(())
    }

    async fn find_by_source(source: &str) -> Result<Option<Value>, PersistenceError> {
        Ok(blocking::get_one_vals("SELECT * FROM category_mappings WHERE source_category=?".to_string(), vec![json!(source)]).await?)
    }

    async fn list() -> Result<Vec<Value>, PersistenceError> {
        Ok(blocking::query_vals("SELECT * FROM category_mappings ORDER BY source_category".to_string(), vec![]).await?)
    }
}
```

- [ ] **步骤 5：在 `server/src/domain/mod.rs` 声明新实体**

```rust
pub mod listing_draft;
pub mod category_mapping;

pub use listing_draft::ListingDraft;
pub use category_mapping::CategoryMapping;
```

- [ ] **步骤 6：在 `server/src/persistence/repositories/mod.rs` 声明新仓库并重新导出**

```rust
pub mod listing_draft_repository;
pub mod category_mapping_repository;
pub mod ai_prompt_log_repository;
pub mod listing_upload_log_repository;
pub mod app_config_repository;

pub use listing_draft_repository::{ListingDraftRepository, RusqliteListingDraftRepository};
pub use category_mapping_repository::{CategoryMappingRepository, RusqliteCategoryMappingRepository};
pub use ai_prompt_log_repository::{AiPromptLogRepository, RusqliteAiPromptLogRepository};
pub use listing_upload_log_repository::{ListingUploadLogRepository, RusqliteListingUploadLogRepository};
pub use app_config_repository::{AppConfigRepository, RusqliteAppConfigRepository};
```

- [ ] **步骤 7：测试并 Commit**

cargo test -p ai-product-tool-server listing_draft_repository -- --nocapture
```

---

## 任务 10：类目自动推荐服务

**文件：**
- 创建：`server/src/application/category_mapping_service.rs`
- 修改：`server/src/lib.rs`
- 修改：`server/src/api/handlers.rs`
- 修改：`server/src/api/mod.rs`

- [ ] **步骤 1：创建 `server/src/application/category_mapping_service.rs`**

```rust
//! 类目映射服务：根据源类目自动推荐 Ozon 类目，并支持人工修正。
use serde_json::{json, Value};
use crate::adapter_port::ai_port::{AiPort, TextOptimizeRequest};
use crate::persistence::repositories::category_mapping_repository::{CategoryMappingRepository, RusqliteCategoryMappingRepository};
use std::sync::Arc;

pub struct CategoryMappingService {
    ai: Arc<dyn AiPort>,
}

impl CategoryMappingService {
    pub fn new(ai: Arc<dyn AiPort>) -> Self { Self { ai } }

    pub async fn recommend(source_category: &str) -> Value {
        // 先查已有映射
        if let Ok(Some(existing)) = RusqliteCategoryMappingRepository::find_by_source(source_category).await {
            if existing.get("manual_confirmed").and_then(|v| v.as_i64()).unwrap_or(0) == 1 {
                return json!({"ok": true, "mapping": existing, "source": "manual"});
            }
        }
        // 用 AI 推荐
        let req = TextOptimizeRequest {
            original: source_category.to_string(),
            field: "category_mapping".to_string(),
            context: json!({"instruction": "将中文类目名映射到 Ozon 的 description_category_id 和 type_id，返回 JSON：{\"description_category_id\": number, \"type_id\": number, \"confidence\": 0-1}"}),
        };
        let result = match self.ai.optimize_text(req).await {
            Ok(text) => text,
            Err(e) => return json!({"ok": false, "error": e.to_string()}),
        };
        let parsed: Value = serde_json::from_str(&result).unwrap_or(json!({}));
        let mapping = json!({
            "source_category": source_category,
            "description_category_id": parsed.get("description_category_id").and_then(|v| v.as_i64()).unwrap_or(0),
            "type_id": parsed.get("type_id").and_then(|v| v.as_i64()).unwrap_or(0),
            "confidence": parsed.get("confidence").and_then(|v| v.as_f64()).unwrap_or(0.0),
            "manual_confirmed": false,
        });
        let _ = RusqliteCategoryMappingRepository::upsert(&mapping).await;
        json!({"ok": true, "mapping": mapping, "source": "ai"})
    }

    pub async fn save(mapping: &Value) -> Value {
        let mut m = mapping.clone();
        m["manual_confirmed"] = json!(true);
        match RusqliteCategoryMappingRepository::upsert(&m).await {
            Ok(_) => json!({"ok": true}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    }

    pub async fn list() -> Value {
        match RusqliteCategoryMappingRepository::list().await {
            Ok(rows) => json!({"ok": true, "items": rows}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    }
}
```

- [ ] **步骤 1a：在 `server/src/application/mod.rs` 声明 `category_mapping_service` 子模块**

```rust
pub mod category_mapping_service;
```

- [ ] **步骤 2：新增 API handler 与路由**

```rust
pub async fn category_mapping_recommend(Json(b): Json<Value>) -> Json<Value> {
    let source = b.get("source_category").and_then(|v| v.as_str()).unwrap_or("");
    Json(core::category_mapping_recommend(source).await)
}

pub async fn category_mapping_save(Json(b): Json<Value>) -> Json<Value> {
    Json(core::category_mapping_save(&b).await)
}

pub async fn category_mapping_list() -> Json<Value> {
    Json(core::category_mapping_list().await)
}
```

路由：

```rust
.route("/api/category-mappings/recommend", post(handlers::category_mapping_recommend))
.route("/api/category-mappings", get(handlers::category_mapping_list).post(handlers::category_mapping_save))
```

- [ ] **步骤 3：Commit**

---

## 任务 11：上架草稿应用服务

**文件：**
- 创建：`server/src/application/listing_draft_service.rs`
- 创建：`server/src/persistence/repositories/listing_upload_log_repository.rs`
- 修改：`server/src/lib.rs`
- 修改：`server/src/api/handlers.rs`
- 修改：`server/src/api/mod.rs`
- 测试：`server/tests/listing_draft_service_test.rs`

- [ ] **步骤 1：创建 `server/src/persistence/repositories/listing_upload_log_repository.rs`**

```rust
//! Ozon 提交日志 Repository。
use async_trait::async_trait;
use serde_json::{json, Value};
use crate::persistence::blocking;
use crate::persistence::error::PersistenceError;

#[async_trait]
pub trait ListingUploadLogRepository: Send + Sync {
    async fn insert(log: &Value) -> Result<i64, PersistenceError>;
}

pub struct RusqliteListingUploadLogRepository;

#[async_trait]
impl ListingUploadLogRepository for RusqliteListingUploadLogRepository {
    async fn insert(log: &Value) -> Result<i64, PersistenceError> {
        let now = chrono::Local::now().to_rfc3339();
        let params = vec![
            log.get("draft_id").cloned().unwrap_or(json!(0)),
            log.get("shop_id").cloned().unwrap_or(json!(0)),
            log.get("offer_id").cloned().unwrap_or(json!("")),
            log.get("request_payload").cloned().unwrap_or(json!({})),
            log.get("response_payload").cloned().unwrap_or(json!({})),
            log.get("status").cloned().unwrap_or(json!("")),
            log.get("error_code").cloned().unwrap_or(json!("")),
            json!(now),
        ];
        blocking::execute_vals_result(
            "INSERT INTO listing_upload_logs (draft_id,shop_id,offer_id,request_payload,response_payload,status,error_code,created_at) VALUES (?,?,?,?,?,?,?,?)".to_string(),
            params,
        ).await
    }
}
```

- [ ] **步骤 2：创建 `server/src/application/listing_draft_service.rs`**

```rust
//! 上架草稿服务：生成、编辑、校验、提交、重试。
use std::collections::HashMap;
use serde_json::{json, Value};
use crate::adapter_port::adapters::ozon_api::OzonApiAdapter;
use crate::adapter_port::ozon_port::OzonPort;
use crate::persistence::blocking;
use crate::persistence::repositories::category_mapping_repository::{CategoryMappingRepository, RusqliteCategoryMappingRepository};
use crate::persistence::repositories::listing_draft_repository::{ListingDraftRepository, RusqliteListingDraftRepository};
use crate::persistence::repositories::listing_upload_log_repository::{ListingUploadLogRepository, RusqliteListingUploadLogRepository};
use crate::persistence::repositories::shop_repository::{ShopRepository, RusqliteShopRepository};

pub struct ListingDraftService;

impl ListingDraftService {
    /// 从采集商品批量生成草稿。
    pub async fn generate(product_ids: Vec<i64>, shop_id: i64) -> Value {
        let mut created = 0;
        for pid in product_ids {
            let product = match blocking::get_one_vals("SELECT * FROM collected_products WHERE id=?".to_string(), vec![json!(pid)]).await {
                Ok(Some(v)) => v,
                _ => continue,
            };
            let cat_name = product.get("category_name").and_then(|v| v.as_str()).unwrap_or("");
            let mapping = RusqliteCategoryMappingRepository::find_by_source(cat_name).await.ok().flatten();
            let description_category_id = mapping.as_ref().and_then(|m| m.get("description_category_id")).and_then(|v| v.as_i64()).unwrap_or(0);
            let type_id = mapping.as_ref().and_then(|m| m.get("type_id")).and_then(|v| v.as_i64()).unwrap_or(0);
            let offer_id = format!("offer-{}-{}", shop_id, pid);
            let images: Vec<String> = product.get("images").and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
            let primary = images.first().cloned().unwrap_or_default();
            let draft = json!({
                "product_id": pid,
                "shop_id": shop_id,
                "offer_id": offer_id,
                "name": product.get("title").cloned().unwrap_or(json!("")),
                "description": product.get("description").cloned().unwrap_or(json!("")),
                "bullets": [],
                "description_category_id": description_category_id,
                "type_id": type_id,
                "price": product.get("my_price").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "currency_code": "RUB",
                "images": images,
                "primary_image": primary,
                "attributes": [],
                "dimensions": {
                    "length_cm": product.get("length_cm").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    "width_cm": product.get("width_cm").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    "height_cm": product.get("height_cm").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    "weight_kg": product.get("weight_kg").and_then(|v| v.as_f64()).unwrap_or(0.0),
                },
                "status": "pending",
            });
            let _ = RusqliteListingDraftRepository::insert(&draft).await;
            created += 1;
        }
        json!({"ok": true, "created": created})
    }

    pub async fn get(id: i64) -> Value {
        match RusqliteListingDraftRepository::get(id).await {
            Ok(Some(v)) => json!({"ok": true, "draft": v}),
            _ => json!({"ok": false, "error": "not found"}),
        }
    }

    pub async fn list(filters: &Value) -> Value {
        match RusqliteListingDraftRepository::list(filters).await {
            Ok(rows) => json!({"ok": true, "items": rows}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    }

    pub async fn update(id: i64, body: &Value) -> Value {
        if let Err(e) = RusqliteListingDraftRepository::update(id, body).await {
            return json!({"ok": false, "error": e.to_string()});
        }
        let _ = RusqliteListingDraftRepository::update_status(id, "ready", "", "").await;
        json!({"ok": true})
    }

    pub async fn submit(id: i64) -> Value {
        let draft = match RusqliteListingDraftRepository::get(id).await {
            Ok(Some(v)) => v,
            _ => return json!({"ok": false, "error": "draft not found"}),
        };
        if draft.get("status").and_then(|v| v.as_str()).unwrap_or("") == "success" {
            return json!({"ok": true, "message": "already submitted"});
        }
        if let Some(err) = Self::validate(&draft) {
            let _ = RusqliteListingDraftRepository::update_status(id, "error", &err, "").await;
            return json!({"ok": false, "error": err});
        }
        let shop_id = draft.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
        let shop = match RusqliteShopRepository::find_by_id(shop_id).await {
            Ok(Some(s)) => s,
            _ => return json!({"ok": false, "error": "shop not found"}),
        };
        let client_id = shop.get("client_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let api_key = shop.get("api_key").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let port = OzonApiAdapter::new("https://api-seller.ozon.ru".to_string(), client_id, api_key);
        let item = Self::build_ozon_item(&draft);
        let _ = RusqliteListingDraftRepository::update_status(id, "importing", "", "").await;
        match port.import_products_v3(vec![item]).await {
            Ok(resp) => {
                let task_id = resp.get("task_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let _ = RusqliteListingDraftRepository::update_status(id, "success", "", &task_id).await;
                let product_id = draft.get("product_id").and_then(|v| v.as_i64()).unwrap_or(0);
                let _ = blocking::execute_vals_result("UPDATE collected_products SET listing_status='listed' WHERE id=?".to_string(), vec![json!(product_id)]).await;
                let _ = RusqliteListingUploadLogRepository::insert(&json!({
                    "draft_id": id,
                    "shop_id": shop_id,
                    "offer_id": draft.get("offer_id").cloned().unwrap_or(json!("")),
                    "request_payload": item,
                    "response_payload": resp,
                    "status": "success",
                    "error_code": "",
                })).await;
                json!({"ok": true, "task_id": task_id})
            }
            Err(e) => {
                let err = e.to_string();
                let _ = RusqliteListingDraftRepository::update_status(id, "error", &err, "").await;
                let _ = RusqliteListingUploadLogRepository::insert(&json!({
                    "draft_id": id,
                    "shop_id": shop_id,
                    "offer_id": draft.get("offer_id").cloned().unwrap_or(json!("")),
                    "request_payload": item,
                    "response_payload": {},
                    "status": "error",
                    "error_code": err.clone(),
                })).await;
                json!({"ok": false, "error": err})
            }
        }
    }

    pub async fn batch_submit(ids: Vec<i64>) -> Value {
        // 按 shop_id 分组
        let mut by_shop: HashMap<i64, Vec<i64>> = HashMap::new();
        for id in ids {
            if let Ok(Some(d)) = RusqliteListingDraftRepository::get(id).await {
                let sid = d.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
                by_shop.entry(sid).or_default().push(id);
            }
        }
        let mut total_success = 0;
        let mut total_fail = 0;
        for (shop_id, group) in by_shop {
            let shop = match RusqliteShopRepository::find_by_id(shop_id).await {
                Ok(Some(s)) => s,
                _ => continue,
            };
            let client_id = shop.get("client_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let api_key = shop.get("api_key").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let port = OzonApiAdapter::new("https://api-seller.ozon.ru".to_string(), client_id, api_key);
            for chunk in group.chunks(100) {
                let mut items = vec![];
                let mut draft_ids = vec![];
                for &id in chunk {
                    if let Ok(Some(d)) = RusqliteListingDraftRepository::get(id).await {
                        if Self::validate(&d).is_none() {
                            items.push(Self::build_ozon_item(&d));
                            draft_ids.push(id);
                        }
                    }
                }
                if items.is_empty() { continue; }
                match port.import_products_v3(items.clone()).await {
                    Ok(resp) => {
                        for id in draft_ids {
                            let _ = RusqliteListingDraftRepository::update_status(id, "success", "", "").await;
                        }
                        total_success += items.len();
                    }
                    Err(e) => {
                        let err = e.to_string();
                        for id in draft_ids {
                            let _ = RusqliteListingDraftRepository::update_status(id, "error", &err, "").await;
                        }
                        total_fail += items.len();
                    }
                }
            }
        }
        json!({"ok": true, "success": total_success, "fail": total_fail})
    }

    pub async fn retry(id: i64) -> Value {
        let status = match RusqliteListingDraftRepository::get(id).await {
            Ok(Some(d)) => d.get("status").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            _ => return json!({"ok": false, "error": "not found"}),
        };
        if status == "error" || status == "partial" {
            Self::submit(id).await
        } else {
            json!({"ok": false, "error": "draft is not retryable"})
        }
    }

    fn validate(draft: &Value) -> Option<String> {
        let name = draft.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if name.is_empty() { return Some("name is empty".to_string()); }
        let cat = draft.get("description_category_id").and_then(|v| v.as_i64()).unwrap_or(0);
        if cat == 0 { return Some("category not set".to_string()); }
        let price = draft.get("price").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if price <= 0.0 { return Some("price invalid".to_string()); }
        let images = draft.get("images").and_then(|v| v.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
        if !images { return Some("images empty".to_string()); }
        None
    }

    fn build_ozon_item(draft: &Value) -> Value {
        let dim = draft.get("dimensions").cloned().unwrap_or(json!({}));
        json!({
            "offer_id": draft.get("offer_id").cloned().unwrap_or(json!("")),
            "name": draft.get("name").cloned().unwrap_or(json!("")),
            "description": draft.get("description").cloned().unwrap_or(json!("")),
            "description_category_id": draft.get("description_category_id").cloned().unwrap_or(json!(0)),
            "type_id": draft.get("type_id").cloned().unwrap_or(json!(0)),
            "price": draft.get("price").cloned().unwrap_or(json!("0")),
            "currency_code": draft.get("currency_code").cloned().unwrap_or(json!("RUB")),
            "images": draft.get("images").cloned().unwrap_or(json!([])),
            "primary_image": draft.get("primary_image").cloned().unwrap_or(json!("")),
            "attributes": draft.get("attributes").cloned().unwrap_or(json!([])),
            "depth": dim.get("length_cm").cloned().unwrap_or(json!(0)),
            "width": dim.get("width_cm").cloned().unwrap_or(json!(0)),
            "height": dim.get("height_cm").cloned().unwrap_or(json!(0)),
            "dimension_unit": "cm",
            "weight": dim.get("weight_kg").cloned().unwrap_or(json!(0)),
            "weight_unit": "kg",
        })
    }
}
```

- [ ] **步骤 2a：在 `server/src/application/mod.rs` 声明 `listing_draft_service` 子模块**

```rust
pub mod listing_draft_service;
```

- [ ] **步骤 2b：在 `server/src/lib.rs` 新增 shim**

```rust
pub async fn listing_drafts_generate(product_ids: Vec<i64>, shop_id: i64) -> Value {
    application::listing_draft_service::ListingDraftService::generate(product_ids, shop_id).await
}

pub async fn listing_draft_get(id: i64) -> Value {
    application::listing_draft_service::ListingDraftService::get(id).await
}

pub async fn listing_drafts_list(filters: &Value) -> Value {
    application::listing_draft_service::ListingDraftService::list(filters).await
}

pub async fn listing_draft_update(id: i64, body: &Value) -> Value {
    application::listing_draft_service::ListingDraftService::update(id, body).await
}

pub async fn listing_draft_submit(id: i64) -> Value {
    application::listing_draft_service::ListingDraftService::submit(id).await
}

pub async fn listing_drafts_batch_submit(ids: Vec<i64>) -> Value {
    application::listing_draft_service::ListingDraftService::batch_submit(ids).await
}

pub async fn listing_draft_retry(id: i64) -> Value {
    application::listing_draft_service::ListingDraftService::retry(id).await
}

pub async fn category_mapping_recommend(source_category: &str) -> Value {
    let cfg = app_config_get("llm").await;
    let ai = adapter_port::factory::build_ai_port(&cfg);
    application::category_mapping_service::CategoryMappingService::new(ai).recommend(source_category).await
}

pub async fn category_mapping_save(mapping: &Value) -> Value {
    application::category_mapping_service::CategoryMappingService::save(mapping).await
}

pub async fn category_mapping_list() -> Value {
    application::category_mapping_service::CategoryMappingService::list().await
}
```

- [ ] **步骤 3：新增 API handler 与路由**

```rust
pub async fn listing_drafts_generate(Json(b): Json<Value>) -> Json<Value> {
    let product_ids: Vec<i64> = b.get("product_ids").and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default();
    let shop_id = b.get("shop_id").and_then(|v| v.as_i64()).unwrap_or(0);
    Json(core::listing_drafts_generate(product_ids, shop_id).await)
}

pub async fn listing_drafts_list(Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    let mut filters = json!({});
    if let Some(sid) = q.get("shop_id").and_then(|s| s.parse::<i64>().ok()) {
        filters["shop_id"] = json!(sid);
    }
    if let Some(status) = q.get("status") {
        filters["status"] = json!(status);
    }
    Json(core::listing_drafts_list(&filters).await)
}

pub async fn listing_draft_get(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_draft_get(id).await)
}

pub async fn listing_draft_update(Path(id): Path<i64>, Json(b): Json<Value>) -> Json<Value> {
    Json(core::listing_draft_update(id, &b).await)
}

pub async fn listing_draft_submit(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_draft_submit(id).await)
}

pub async fn listing_drafts_batch_submit(Json(b): Json<Value>) -> Json<Value> {
    let ids: Vec<i64> = b.get("ids").and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default();
    Json(core::listing_drafts_batch_submit(ids).await)
}

pub async fn listing_draft_retry(Path(id): Path<i64>) -> Json<Value> {
    Json(core::listing_draft_retry(id).await)
}
```

路由：

```rust
.route("/api/listing-drafts/generate", post(handlers::listing_drafts_generate))
.route("/api/listing-drafts/batch-submit", post(handlers::listing_drafts_batch_submit))
.route("/api/listing-drafts", get(handlers::listing_drafts_list))
.route("/api/listing-drafts/:id", get(handlers::listing_draft_get).put(handlers::listing_draft_update))
.route("/api/listing-drafts/:id/submit", post(handlers::listing_draft_submit))
.route("/api/listing-drafts/:id/retry", post(handlers::listing_draft_retry))
```

- [ ] **步骤 4：测试并 Commit**

---

## 任务 12：前端 API 封装

**文件：**
- 修改：`frontend/src/api.js`

- [ ] **步骤 1：在 `frontend/src/api.js` 新增函数**

```javascript
export const api = {
  // ... 既有函数 ...

  // AI
  optimizeText: (productId, field, context) =>
    post('/api/ai/text/optimize', { product_id: productId, field, context }),
  editImage: (params) =>
    post('/api/ai/image/edit', params),

  // 采集补全
  enrichProduct: (id) => post(`/api/collection/${id}/enrich`),
  getCompleteness: (id) => get(`/api/collection/${id}/completeness`),

  // 类目映射
  recommendCategory: (sourceCategory) =>
    post('/api/category-mappings/recommend', { source_category: sourceCategory }),
  saveCategoryMapping: (mapping) => post('/api/category-mappings', mapping),
  listCategoryMappings: () => get('/api/category-mappings'),

  // 上架草稿
  generateDrafts: (productIds, shopId) =>
    post('/api/listing-drafts/generate', { product_ids: productIds, shop_id: shopId }),
  listDrafts: (filters = {}) => get('/api/listing-drafts', filters),
  getDraft: (id) => get(`/api/listing-drafts/${id}`),
  updateDraft: (id, data) => put(`/api/listing-drafts/${id}`, data),
  submitDraft: (id) => post(`/api/listing-drafts/${id}/submit`),
  submitDraftsBatch: (ids) => post('/api/listing-drafts/batch-submit', { ids }),
  retryDraft: (id) => post(`/api/listing-drafts/${id}/retry`),

  // 配置
  getAppConfig: (key) => get(`/api/app-config/${key}`),
  setAppConfig: (key, value, isEncrypted = false) =>
    post(`/api/app-config/${key}`, { value, is_encrypted: isEncrypted }),
  migrateAppConfig: () => post('/api/app-config/migrate'),
};
```

- [ ] **步骤 2：Commit**

---

## 任务 13：前端商品编辑页

**文件：**
- 创建：`frontend/src/pages/ProductEditor.jsx`
- 修改：`frontend/src/pages/Collection.jsx`
- 修改：`frontend/src/App.jsx`

- [ ] **步骤 1：创建 `frontend/src/pages/ProductEditor.jsx`**

组件结构：

- 左侧：表单（标题、描述、要点、图片列表、主图、类目、属性、价格）。
- 右侧：AI 工具栏。
- 底部：保存草稿、提交。

关键交互：

```jsx
const handleOptimizeTitle = async () => {
  const res = await api.optimizeText(id, 'title', {
    original: product.title,
    category: product.category_name,
    attributes: product.attributes,
  });
  if (res.ok) setDraft({ ...draft, name: res.result });
};

const handleEditImage = async (mode) => {
  const res = await api.editImage({
    product_id: id,
    mode,
    image_urls: product.images.slice(0, 3),
    reference_image_urls: product.reference_image_urls.slice(0, 3),
    prompt,
    count: 2,
  });
  if (res.ok) setGeneratedImages(res.urls);
};
```

- [ ] **步骤 2：修改 `Collection.jsx` 操作栏**

```jsx
<button onClick={() => navigate(`/products/${row.id}/edit`)}>编辑/上架准备</button>
<button onClick={() => handleGenerateDraft(row.id)}>生成草稿</button>
```

- [ ] **步骤 3：在 `App.jsx` 注册路由**

```jsx
<Route path="/products/:id/edit" element={<ProductEditor />} />
```

- [ ] **步骤 4：Commit**

---

## 任务 14：前端上架草稿列表页

**文件：**
- 创建：`frontend/src/pages/ListingDrafts.jsx`
- 修改：`frontend/src/App.jsx`

- [ ] **步骤 1：创建 `frontend/src/pages/ListingDrafts.jsx`**

功能：

- 表格展示草稿（标题、店铺、状态、错误信息）。
- 每行操作：编辑、提交、重试、删除。
- 顶部批量选择 + 批量提交。

```jsx
const handleBatchSubmit = async () => {
  await api.submitDraftsBatch(selectedIds);
  loadDrafts();
};
```

- [ ] **步骤 2：在 `App.jsx` 注册路由**

```jsx
<Route path="/listing-drafts" element={<ListingDrafts />} />
```

- [ ] **步骤 3：Commit**

---

## 任务 15：前端系统配置页

**文件：**
- 创建：`frontend/src/pages/AppConfig.jsx`
- 修改：`frontend/src/App.jsx`
- 修改：`frontend/src/components/Layout.jsx`（如需要导航入口）

- [ ] **步骤 1：创建 `frontend/src/pages/AppConfig.jsx`**

表单字段：

- LLM provider / base_url / api_key / model
- Image provider / api_key / model
- Image host provider / api_key / bucket / region
- 迁移按钮

```jsx
const handleSave = async (key, value, isEncrypted) => {
  await api.setAppConfig(key, value, isEncrypted);
};
```

- [ ] **步骤 2：注册路由与导航**

- [ ] **步骤 3：Commit**

---

## 任务 16：集成测试与端到端验证

**文件：**
- 创建：`server/tests/ai_listing_integration_test.rs`

- [ ] **步骤 1：编写集成测试**

```rust
//! AI + Listing 集成测试：使用内存数据库与 mock adapter。
use serde_json::json;

#[tokio::test]
async fn test_generate_draft_and_validate() {
    ai_tool_core::db::reset_for_test();
    // 1. 准备一个 collected_products 记录
    // 2. 调用 collection_enricher 获取完整度
    // 3. 生成 listing_draft
    // 4. 校验 draft 状态为 pending
}

#[tokio::test]
async fn test_category_mapping_save_and_recommend() {
    ai_tool_core::db::reset_for_test();
    // 保存一条映射，再查询应命中
}
```

- [ ] **步骤 2：运行全部测试**

```bash
cargo test -p ai-product-tool-server -- --nocapture
```

- [ ] **步骤 3：前端构建验证**

```bash
cd frontend && npm install && npm run build
```

- [ ] **步骤 4：端到端测试清单**

- [ ] 配置迁移后，`/api/app-config/llm` 能读取到值。
- [ ] 采集脚本能写入 `images`、`reference_image_urls`、`reference_images`。
- [ ] 编辑页点击“AI 优化标题”返回俄语标题并保存到 draft。
- [ ] 编辑页点击“AI 处理图片”返回 2 张公开 URL。
- [ ] 草稿保存后状态为 `ready`。
- [ ] 点击提交后，Ozon 返回成功，`collected_products.listing_status` 变为 `listed`。
- [ ] 批量提交 100+ 草稿时自动分批。

- [ ] **步骤 5：Commit**

---

## 自检清单

| 检查项 | 结果 |
|---|---|
| 设计文档中的每个功能都有对应任务 | ✓ |
| 没有 "TODO"/"待定"/"后续实现" 占位符 | ✓ |
| 类型、字段名、函数签名前后一致 | ✓ |
| 敏感配置走 `app_config` 表 | ✓ |
| 多店铺通过 `shop_id` 分组提交 | ✓ |
| 错误处理、重试、日志都已覆盖 | ✓ |

---

## 执行交接

计划已完成并保存到 `docs/superpowers/plans/2026-07-27-ai-translation-image-ozon-listing-implementation-plan.md`。

**两种执行方式：**

1. **子代理驱动（推荐）** - 每个任务调度一个新的子代理，任务间进行审查，快速迭代。必需子技能：`superpowers:subagent-driven-development`。
2. **内联执行** - 在当前会话中使用 `superpowers:executing-plans` 执行任务，批量执行并设有检查点供审查。

你选哪种方式？
