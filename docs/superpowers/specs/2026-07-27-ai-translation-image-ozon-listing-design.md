# AI 翻译/改图与 Ozon 商品上架模块设计

> 版本：MVP
> 日期：2026-07-27
> 架构方案：方案 A（纯 Rust 后端扩展）

---

## 1. 背景与目标

当前系统已具备采集、定价、货源管理、店铺管理等基础能力，但缺少两条关键链路：

1. **AI 内容优化**：把中文采集信息转化为符合 Ozon 平台习惯的俄语内容，并支持图片翻译/换主体/生成。
2. **Ozon 商品上架**：把准备好的商品信息通过 `POST /v3/product/import` 批量发布到 Ozon，并跟踪导入结果。

本文档为这两个模块提供完整设计，确保与现有 Rust + Axum + SQLite 架构保持一致。

---

## 2. 范围边界

### 2.1 本版本包含

- **AI 翻译/改图**
  - 标题/描述/卖点中→俄翻译 + 关键词反推优化。
  - 图片处理：翻译图中文字、替换主体/背景、按提示生成新图。
  - 用户手动触发，结果回显确认后采用。
- **Ozon 商品上架**
  - 从 `collected_products` 生成 `listing_drafts` 草稿。
  - 编辑页支持修改标题、描述、图片、类目、属性、价格。
  - 类目自动推荐 + 人工修正。
  - 批量提交到 Ozon `/v3/product/import`，跟踪成功/失败/部分成功。
  - 失败项支持重试。
- **采集增强**
  - 扩展采集脚本，抓取完整描述、多张图片、规格属性、重量尺寸、源类目。
  - 采集货源参考图，用于 AI 生成差异化图片。
- **配置管理改进**
  - 新增 `app_config` 表，将 `config.json` 中的敏感/运行时配置迁移到数据库。

### 2.2 本版本不包含

- 本地 PowerPaint/Stable Diffusion 推理。
- 商品差评采集与差异化卖点反推（已记录为后续需求）。
- 自动定时上架、自动跟价、库存同步。
- 多语言站点（仅俄语）。

---

## 3. 总体架构

两个模块沿用现有分层：

```
前端 (React + Vite)
    │
    ▼
api/handlers.rs
    │
    ├───────────────┬───────────────┐
    ▼               ▼               ▼
application/   application/      application/
ai_service.rs  listing_draft     collection_enricher
               _service.rs
    │               │
    ▼               ▼
adapter_port/   adapter_port/
ai_port.rs      image_host_port.rs
                ozon_port.rs
    │               │
    ▼               ▼
外部 LLM/图像 API  OSS/图床        Ozon Seller API
    │               │               │
    ▼               ▼               ▼
persistence/    persistence/      persistence/
ai_prompt_logs  listing_drafts    listing_upload_logs
                category_mappings
                shops
                collected_products
                sources
```

- **AI 模块**只读/写 `collected_products`，产出优化后的文本或图片 URL。
- **上架模块**以 `listing_drafts` 作为持久化队列，隔离“内容准备”和“平台 API 调用”。
- **店铺维度**：`listing_drafts.shop_id` 绑定目标店铺，批量提交时按店铺分组。

---

## 4. AI 翻译/改图模块

### 4.1 功能定义

| 功能 | 说明 |
|---|---|
| 标题优化 | 结合商品信息反推关键词，输出俄语高转化标题 |
| 描述/要点优化 | 中→俄翻译 + 卖点提炼 |
| 图片翻译 | 识别图中文字并替换为俄语 |
| 图片换主体/背景 | 保留商品，替换背景或主体场景 |
| 图片生成 | 根据 prompt + 参考图生成新图 |

所有 AI 操作均为**手动触发**，结果回显后用户确认才生效。

### 4.2 接口设计

#### HTTP API

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/ai/text/optimize` | 标题/描述/要点优化 |
| POST | `/api/ai/image/edit` | 图片翻译/替换/生成 |
| GET | `/api/ai/prompt-logs?product_id=xxx` | 查询 AI 调用记录 |

#### `POST /api/ai/text/optimize` 请求体

```json
{
  "product_id": 123,
  "field": "title",
  "context": {
    "original_title": "夏季男士纯棉T恤",
    "category": "男装/T恤",
    "attributes": {"material": "棉", "style": "休闲"},
    "target_keywords": ["хлопок", "футболка", "мужская"]
  }
}
```

#### `POST /api/ai/image/edit` 请求体

```json
{
  "product_id": 123,
  "mode": "replace_subject",
  "image_urls": ["https://example.com/1.jpg"],
  "reference_image_urls": ["https://example.com/ref1.jpg"],
  "prompt": "white background, studio lighting, no watermark",
  "count": 2
}
```

`mode` 取值：

- `translate_text`：翻译图中文字。
- `replace_subject`：按 prompt 替换主体/背景。
- `generate`：基于 prompt 和参考图生成新图。

### 4.3 数据流程

1. 前端在商品编辑页点击 AI 按钮。
2. `ai_service` 从 `collected_products` 读取上下文。
3. 调用 `AiPort`：文本走 LLM，图片走图像生成/编辑 API。
4. 图片生成后，经 `ImageHostPort` 上传到 OSS/图床，得到稳定公开 URL。
5. 结果回显到编辑页，用户确认后写入 `listing_drafts`。

### 4.4 适配层端口

```rust
#[async_trait]
pub trait AiPort: Send + Sync {
    async fn optimize_text(&self, request: TextOptimizeRequest) -> Result<String, AiError>;
    async fn edit_image(&self, request: ImageEditRequest) -> Result<Vec<String>, AiError>;
}

#[async_trait]
pub trait ImageHostPort: Send + Sync {
    async fn upload_image(&self, bytes: &[u8], filename: &str) -> Result<String, ImageHostError>;
}
```

- 文本 AI 默认复用现有 DeepSeek 配置；图片 AI 默认使用 OpenAI（DALL·E 3 / GPT-4o Image）。
- 如文本与图片需不同 provider，可将 `AiPort` 拆分为 `TextAiPort` 与 `ImageAiPort`。
- `ImageHostPort` 默认提供 ImgBB 参考实现；生产环境建议接入阿里云 OSS / AWS S3 / Cloudflare R2。

### 4.5 错误处理

| 错误类型 | 处理 |
|---|---|
| 外部 API 5xx/超时 | 指数退避重试 3 次 |
| 内容安全拦截 | 返回 `content_policy_violation`，提示换 prompt |
| 图片 URL 不可访问 | 返回 `image_unreachable`，让用户换图 |
| 图床上传失败 | 返回 `image_host_error`，记录日志 |
| Provider 配置缺失 | 启动时校验，缺失则拒绝服务 |

### 4.6 性能考虑

- 文本调用并发上限 10。
- 图片调用并发上限 3，单用户同时只能有 1 个图片任务。
- 图片下载/上传超时 120s，大于 10MB 先压缩。
- 相同请求可基于 `(product_id, field, hash)` 做 5 分钟内存缓存，降低重复调用成本。

### 4.7 安全考虑

- API key 仅存在于服务端 `app_config` 表或环境变量。
- Prompt 过滤系统指令注入字符（`<<<`、`system:` 等）。
- 图片 URL 仅允许 `http(s)`，可配置域名白名单。
- 所有调用写入 `ai_prompt_logs` 审计。

---

## 5. Ozon 商品上架模块

### 5.1 功能定义

| 功能 | 说明 |
|---|---|
| 生成草稿 | 从 `collected_products` 一键生成 `listing_drafts` |
| 编辑草稿 | 修改标题、描述、图片、类目、属性、价格、offer_id |
| 类目映射 | 根据源类目自动推荐 Ozon `description_category_id` + `type_id`，人工可修正 |
| 批量提交 | 批量调 Ozon `/v3/product/import`，每批最多 100 个 |
| 状态跟踪 | 草稿状态机 + 失败重试 |
| 多店铺 | 草稿绑定 `shop_id`，按店铺分组提交 |

### 5.2 采集增强

为支持上架，采集阶段必须补全以下字段：

- 标题、完整描述、卖点/要点。
- 多张图片（最多 15 张，主图 + 附图）。
- SKU、规格属性、重量、尺寸。
- 源类目名。
- 货源参考图（用于 AI 生成差异化图片）。

实现方式：

1. 扩展 `server/shared/js/extract_detail.js`，抓取详情页全部图片和属性。
2. 扩展 `sources` 表，新增 `reference_images` JSON 字段。
3. 后端 `collection_enricher` 对采集结果二次清洗：图片去重、尺寸单位统一、价格清洗。
4. `collected_products` 新增 `reference_image_urls` 字段，聚合去重后的参考图。

### 5.3 草稿状态机

```
pending   → 刚生成，未编辑
ready     → 已编辑/优化，可提交
queued    → 已加入提交队列
importing → 正在调用 Ozon API
success   → Ozon 返回成功
partial   → 部分成功（仅批量提交时）
error     → 失败，可重试
```

### 5.4 接口设计

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/collection/enrich` | 对指定商品做二次采集补全 |
| GET | `/api/collection/{id}/completeness` | 字段完整度评分 |
| POST | `/api/listing-drafts/generate` | 从采集商品生成草稿 |
| GET | `/api/listing-drafts` | 草稿列表 |
| GET | `/api/listing-drafts/{id}` | 草稿详情 |
| PUT | `/api/listing-drafts/{id}` | 保存草稿 |
| POST | `/api/listing-drafts/{id}/submit` | 单个提交 |
| POST | `/api/listing-drafts/batch-submit` | 批量提交 |
| POST | `/api/listing-drafts/{id}/retry` | 失败重试 |
| GET | `/api/category-mappings` | 查询类目映射 |
| POST | `/api/category-mappings` | 创建/修正映射 |

### 5.5 数据流程

1. 采集阶段：JS 脚本抓全字段 → 写入 `collected_products`。
2. 生成草稿：`listing_draft_service` 读取商品 + 定价结果 + 类目映射 → 生成 `listing_drafts`，状态 `pending`。
3. 编辑/AI 优化：用户在编辑页修改字段，调用 AI 优化，保存后状态变为 `ready`。
4. 提交：`batch-submit` 校验 → 按 `shop_id` 分组 → 每批 ≤100 → 调 Ozon `/v3/product/import`。
5. 结果处理：Ozon 返回每个 `offer_id` 的状态，回写 `listing_drafts.status` 和 `error_message`。
6. 成功项：更新 `collected_products.listing_status = listed`。

### 5.6 Ozon `/v3/product/import` 调用要点

- 幂等键：使用 `offer_id`，建议在单个店铺内唯一（可用 `source_url` 的确定性 hash 或用户指定）。
- 每请求最多 100 个商品。
- `images` 数组最多 15 张；如使用 `primary_image`，则 `images` 最多 14 张。
- 价格 `currency_code` 必须与店铺后台设置一致（默认 RUB）。
- 必填字段：`name`、`offer_id`、`description_category_id`、`type_id`、`price`、`currency_code`、`images`、`depth/width/height/dimension_unit`、`weight/weight_unit`、`attributes`。
- Ozon 返回 `task_id` 后，如需查询最终导入结果，可调用 `/v1/product/import/info` 轮询。

### 5.7 错误处理

| 错误类型 | 处理 |
|---|---|
| Ozon `item_limit_exceeded` | 自动拆分更小批次重试 |
| 网络超时/Ozon 5xx | 指数退避重试 3 次 |
| 字段校验失败 | 标记 `error`，等待用户修复 |
| 图片 URL 不可访问 | 预校验时标记，不上传 Ozon |
| 部分成功 | 状态 `partial`，失败项单独重试 |
| 店铺凭据失效 | 返回 `shop_auth_error`，停止该店铺提交 |

### 5.8 性能考虑

- Ozon API 并发限制为 2，避免触发限流。
- 提交前预校验图片 URL 可访问性，减少 Ozon 侧失败。
- 批量任务拆分为 ≤100 的批次，每批次独立记录日志。
- 采集增强对同一商品幂等，避免重复抓取。

---

## 6. 数据模型与数据库变更

### 6.1 新增表

#### `listing_drafts`

| 字段 | 类型 | 说明 |
|---|---|---|
| `id` | INTEGER PK | |
| `product_id` | INTEGER | 关联 `collected_products.id` |
| `shop_id` | INTEGER | 目标店铺 |
| `offer_id` | TEXT | 幂等键 |
| `name` | TEXT | 俄语标题 |
| `description` | TEXT | 俄语描述 |
| `bullets` | TEXT(JSON) | 卖点要点数组 |
| `description_category_id` | INTEGER | Ozon 类目 ID |
| `type_id` | INTEGER | Ozon 类型 ID |
| `price` | REAL | 最终售价 |
| `currency_code` | TEXT | RUB/CNY 等 |
| `images` | TEXT(JSON) | 公开图片 URL 数组 |
| `primary_image` | TEXT | 主图 URL |
| `attributes` | TEXT(JSON) | Ozon 属性 |
| `dimensions` | TEXT(JSON) | 长宽高/重量 |
| `status` | TEXT | pending/ready/queued/importing/success/partial/error |
| `error_message` | TEXT | 失败原因 |
| `ozon_task_id` | TEXT | Ozon 返回的任务 ID |
| `created_at` | TEXT | |
| `updated_at` | TEXT | |

#### `category_mappings`

| 字段 | 类型 | 说明 |
|---|---|---|
| `id` | INTEGER PK | |
| `source_category` | TEXT | 采集到的类目名 |
| `description_category_id` | INTEGER | Ozon category id |
| `type_id` | INTEGER | Ozon type id |
| `confidence` | REAL | 自动映射置信度 |
| `manual_confirmed` | BOOLEAN | 是否人工确认 |

#### `ai_prompt_logs`

| 字段 | 类型 | 说明 |
|---|---|---|
| `id` | INTEGER PK | |
| `product_id` | INTEGER | |
| `field` | TEXT | title/description/image 等 |
| `provider` | TEXT | openai/deepseek 等 |
| `model` | TEXT | |
| `request_prompt` | TEXT | |
| `response_text` | TEXT | 文本结果 |
| `response_image_urls` | TEXT(JSON) | 图片结果 |
| `duration_ms` | INTEGER | |
| `status` | TEXT | success/error |
| `error` | TEXT | |
| `created_at` | TEXT | |

#### `listing_upload_logs`

| 字段 | 类型 | 说明 |
|---|---|---|
| `id` | INTEGER PK | |
| `draft_id` | INTEGER | |
| `shop_id` | INTEGER | |
| `offer_id` | TEXT | |
| `request_payload` | TEXT(JSON) | |
| `response_payload` | TEXT(JSON) | |
| `status` | TEXT | |
| `error_code` | TEXT | |
| `created_at` | TEXT | |

#### `app_config`

| 字段 | 类型 | 说明 |
|---|---|---|
| `key` | TEXT PK | 配置键 |
| `value` | TEXT(JSON) | 配置值 |
| `is_encrypted` | BOOLEAN | 是否加密 |
| `updated_at` | TEXT | |

### 6.2 现有表变更

- `collected_products`
  - 新增 `listing_status` TEXT，默认 `unlisted`。
  - 新增 `reference_image_urls` TEXT(JSON)。
- `sources`
  - 新增 `reference_images` TEXT(JSON)。

### 6.3 索引

- `listing_drafts(product_id, shop_id, status)`
- `category_mappings(source_category)`
- `ai_prompt_logs(product_id, field)`
- `listing_upload_logs(draft_id, status)`

---

## 7. 前端集成

### 7.1 采集箱列表页（`Collection.jsx`）

每行操作栏新增：

- **编辑/上架准备**：进入商品编辑页。
- **生成上架草稿**：把当前商品生成 `listing_draft`（不自动调 AI）。

### 7.2 商品编辑页（新增 `ProductEditor.jsx`）

左侧展示商品信息：

- 标题、描述、要点、图片列表、类目、属性、价格。
- 缺失字段标红，提示“需要重新采集”或“手动补录”。

右侧 AI 工具栏：

- **AI 优化标题**
- **AI 优化描述**
- **AI 处理图片**：选择图片 + 模式 + prompt，结果回显后用户可采用或放弃。

底部操作：

- **保存草稿**：校验后写入 `listing_drafts`，状态变为 `ready`。
- **直接提交**：完整度 100% 时可用。

### 7.3 上架草稿列表页（新增 `ListingDrafts.jsx`）

- 表格展示：标题、目标店铺、状态、失败原因、操作。
- 操作：编辑、提交、重试、删除。
- 顶部：批量勾选 + 批量提交。

### 7.4 API 封装（`frontend/src/api.js`）

新增：

```js
api.optimizeText(productId, field, context)
api.editImage(params)
api.enrichProduct(productId)
api.generateDrafts(productIds, shopId)
api.listDrafts(filters)
api.submitDrafts(draftIds)
api.retryDraft(draftId)
```

---

## 8. 配置管理改进

### 8.1 背景

当前 `server/data/config.json` 混合了敏感配置（API key、Cookie）和环境配置（browser 路径）。既不安全，也不便于前端动态管理。

### 8.2 方案

新增 `app_config` 表，迁移以下配置：

- `llm`：provider、base_url、api_key、model。
- `image_provider`：provider、api_key、model。
- `image_host`：provider、bucket、region、access_key/secret（加密）。
- `ozon_default`：默认店铺、默认币种。

保留在 `config.json`：

- `browser.driver`、`browser.electron_app_path`。
- `pricing`、`source` 等非敏感参数。

### 8.3 安全

- `is_encrypted = true` 的配置项使用 AES-256 加密存储，服务端内存中解密使用。
- 前端设置页只暴露可修改的字段，不展示解密后的密钥。
- 启动时校验必填配置，缺失则拒绝服务并给出明确错误。

---

## 9. 安全与性能总览

### 9.1 安全

- 所有外部 API key 仅存服务端，不暴露前端。
- 店铺凭据加密存储。
- Prompt 过滤系统指令注入。
- 图片 URL 校验。
- 全量审计日志：`ai_prompt_logs`、`listing_upload_logs`。

### 9.2 性能

- AI 文本并发 10，图片并发 3。
- Ozon API 并发 2，批量 ≤100。
- 图片大于 10MB 先压缩。
- 采集增强幂等，避免重复抓取。
- 相同 AI 请求 5 分钟内存缓存。

---

## 10. 实现路径

建议按以下顺序实现：

1. **配置迁移**：新增 `app_config` 表，迁移 LLM/Image/OSS/Ozon 配置。
2. **数据库变更**：新建 `listing_drafts`、`category_mappings`、`ai_prompt_logs`、`listing_upload_logs` 等表，修改 `collected_products`/`sources`。
3. **采集增强**：扩展 JS 采集脚本，补全描述、多图、属性、参考图。
4. **适配层**：
   - 扩展 `LlmPort` 为 `AiPort`，支持文本优化和图片编辑。
   - 新增 `ImageHostPort`。
   - 扩展 `OzonPort` 支持 `/v3/product/import`。
5. **应用层**：新增 `AiService`、`ListingDraftService`、`CollectionEnricher`。
6. **API 层**：新增 `/api/ai/*`、`/api/listing-drafts/*`、`/api/collection/enrich`、`/api/category-mappings`、`/api/app-config`。
7. **前端**：改造 `Collection.jsx`，新增 `ProductEditor.jsx`、`ListingDrafts.jsx`、设置页配置表单。
8. **测试**：
   - 单元测试：适配器、服务、仓库。
   - 集成测试：用 Ozon 沙盒或测试店铺做端到端提交验证。

---

## 11. 依赖与风险

| 风险 | 应对 |
|---|---|
| 采集器抓不到完整字段 | 编辑页提示缺失字段，支持手动补录；持续优化采集脚本 |
| Ozon API 限流/变更 | 按官方限流设置并发；抽象 `OzonPort` 便于适配接口变更 |
| AI 图片成本过高 | 手动触发、并发限制、缓存、默认只处理前 3 张图 |
| 图床 URL 失效 | 生产环境使用自有 OSS；定期巡检草稿中的图片 URL |
| 类目映射不准确 | 自动推荐 + 人工确认；置信度低于阈值时强制人工选择 |
| 图片审核不通过 | prompt 中加入平台合规约束；提交前预校验 |

---

## 12. 后续扩展

- **差评采集与差异化卖点**：采集竞品差评，从差评中提取用户痛点，反哺标题/描述/图片优化。
- **自动上架定时任务**：按规则自动生成草稿并提交。
- **库存与价格同步**：定时同步 Ozon 商品库存和价格。
- **本地图像模型**：接入 Stable Diffusion / PowerPaint，降低外部 API 成本。
