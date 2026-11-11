# ai-product-tool 增量需求 · 系统架构设计 + 任务分解

> 模块：Rust / Axum Ozon 选品采集器（服务端 `ai_tool_core` lib + `ai-tool-server` bin）
> 增量目标：G1 消除尺寸/重量默认值（三级兜底）→ P0-1/P0-2；G2 独立货源采集模块（1688 图片搜同款→详情页→真实采购价/运费/尺寸/重量→回写）→ P1；G3 修复滚动懒加载（采够 target_count）→ P0-3。
> 语言：中文。本文档为设计文档，不含实现代码，供工程师落地。

---

## 1. 实现方案 + 框架选型

### 1.1 技术难点

| 难点 | 根因（已核实） | 对策 |
|------|------|------|
| **G3 滚动只采到 ~8 个** | `STAGE1_SCROLL_JS` 用 `window.scrollTo` / `window.pageYOffset` 滚 `document.body`；Ozon 内容在内部滚动容器（`#contentScrollPaginator` 或其可滚动祖先），导致 `window.scrollY` 恒 0、`maxY` 极小，第一次滚动即判 `bottom=true`，`for _ in 0..50` 立即退出。 | 改为滚动**真实容器**（找 `#contentScrollPaginator` / 其可滚动祖先，设 `scrollTop`）；lib 循环用「候选数 ≥ `target_count` 或连续 ≥3 次滚动无新增」作为停止条件；必要时补 CDP `Input.dispatchMouseWheelEvent` 兜底虚拟滚动。 |
| **G1 尺寸/重量被写成 0** | `RawOzonItem::build_item` 默认 0.0；`insert_product` 直接写 0 与 `it.length_cm` 等；缺值未标记。 | 缺失值一律写 **NULL**（DB 层 `to_sql_val` 已支持 `Value::Null`）；引入 `source_status`（pending/partial/complete）标记待补充，永不写 0。 |
| **G1 重量拿不到** | `sku3` 是 MaoziERP 后端代理（需 token），裸 Chrome 不可用；Ozon 详情页 `widgetStates` 无重量字段。 | 按 Q7：**Ozon 侧重量永远标记待补充**，重量只能通过货源模块（1688 详情页）补全。类目/尺寸已能从详情页正确提取（实测创可贴 15/13/0.3 正常），保留为二级兜底。 |
| **G2 货源数据不可信** | 现有 `collect_1688` 是**关键词 HTTP 搜索**列表页解析，列表页数据不可作最终（P1-2）；且不稳。 | 新增**独立货源模块** `source_collector.rs`：复用本项目 CDP 浏览器控制，走「下载 Ozon 主图→1688 图片搜同款→进详情页→evaluate 探针抽真实采购价/运费/尺寸/重量→回写」。不引入 Electron（Q4）。 |

### 1.2 框架 / 库选型

- **不引入新重型框架**：沿用现有 `Rust + Axum 0.7 + tokio(full) + rusqlite(bundled) + tokio-tungstenite(CDP) + reqwest + serde_json + scraper + url`。
- **复用 CDP 基础设施**：`source_collector` 直接复用 `browser::Browser` / `browser::Page`，与 Ozon 采集共用同一套 Chrome 启动 / Cookie 注入 / CDP 调用机制（仅 `open_page` 的 cookie `domain` 改为 `.1688.com`）。
- **不引入 Electron**（主理人决策 Q4）：货源模块就是「另一个用 CDP 驱动的 Chrome tab」，与 Ozon 采集对等，无独立 runtime。
- **架构模式**：保持现有「模块分层 + `lib.rs` 编排」结构，**不重写主采集主体**。四阶段流程（列表提取→sku3→跟卖→详情页）保持不变；本增量作为**局部修改 + 新增独立模块**嵌入：
  - G3 滚动：仅改 `STAGE1_SCROLL_JS` 常量 + `lib.rs` 滚动循环（停止条件）。
  - G1 三级兜底：仅改 `insert_product` 的写入语义 + 新增 `resolve_source_status` 辅助。
  - G2 货源：新增 `source_collector` 模块（解耦），由 `run_source_collection` 编排，既可在 `run_task` 末尾自动触发，也可经新路由 `POST /api/tasks/:id/source` 手动触发（不阻断主流程）。

### 1.3 滚动方案论证（二选一 → 选「真实容器 scrollTop」）

- **首选：滚真实滚动容器的 `scrollTop`**。Ozon 列表为 SPA，商品卡片挂在 `#contentScrollPaginator`（或其后代/祖先的可滚动元素）内，懒加载由该容器滚动触发。脚本内定位该容器（`querySelector('#contentScrollPaginator')` → 向上回溯到第一个 `scrollHeight > clientHeight` 的祖先），用 `requestAnimationFrame` 平滑置 `scrollTop += step`，并 `await` 渲染缓冲。优点：直接、可控、能精确拿到 `scrollHeight/clientHeight/newCount`。
- **兜底（必要时补）：CDP `Input.dispatchMouseWheelEvent`**。当 Ozon 用「视口级虚拟滚动」（容器 scrollTop 不变但内容变化）时，前述 scrollTop 可能无效。此时在视口中心派发原生 wheel 事件（`deltaY>0`）触发其滚动监听。该能力在 `browser.rs` 新增 `Page::dispatch_mouse_wheel`，由 `scroll_once` 在「连续 2 次 scrollTop 无新增」时启用。
- **结论**：优先实现真实容器 scrollTop；mouseWheel 作为同任务的补充分支，二者共用同一「无新增计数」停止判定。

---

## 2. 文件列表及相对路径（均为 `server/` 下）

| 文件 | 动作 | 说明 |
|------|------|------|
| `src/db.rs` | 修改 | `ensure_columns` 增加 6 个 ALTER（见 §3.3）；无需改 SCHEMA 常量（仅增量迁移）。 |
| `src/collectors.rs` | 修改 | ① 重写 `STAGE1_SCROLL_JS`（真实容器 scrollTop）；② `Collector::scroll_once` 返回 `ScrollResult{bottom,new_count}`；③ 新增 `ScrollResult` 结构；④ `RawOzonItem` 增加 `source_status` 字段 + `resolve_source_status()` 辅助（或把判定放在 `lib.rs`）；⑤ `Raw1688Source` 演进为 `SourceProduct`（见 §3.2）。 |
| `src/browser.rs` | 修改 | 新增 `Page::set_file_input_files(selector, paths)`（`DOM.setFileInputFiles`）、`Page::dispatch_mouse_wheel(delta_y)`（`Input.dispatchMouseWheelEvent`）、`open_page` 里 `Input.enable`；`SourceCollector` 的 1688 版 `open` 复用 cookie 注入（domain 参数化）。 |
| `src/source_collector.rs` | **新增** | `SourceCollector` 结构体 + `SourceProduct` 结构；图片下载、文件上传、进详情页、evaluate 探针抽取、多货源平台扩展点。 |
| `src/lib.rs` | 修改 | ① 滚动循环改用新停止条件（候选≥target_count 或 连续≥3 次无新增）；② `insert_product` 缺失值写 NULL + 写 `source_status`/`source_freight_price`；③ 新增 `run_source_collection(task_id, product_ids, platform)`；④ `insert_source` 写新列；⑤ `run_task` 末尾按 `source_1688_config.cookie` 自动触发货源补全。 |
| `src/main.rs` | 修改 | 新增路由 `POST /api/tasks/:id/source`（调用 `run_source_collection`）；其余路由不变。 |
| `Cargo.toml` | 修改（可选） | 不强制加依赖；若需更强临时文件生命周期管理可加 `tempfile`（非必需）。 |
| `docs/system_design.md` | 新增 | 本设计文档。 |
| `docs/class-diagram.mermaid` | 新增 | 类图。 |
| `docs/sequence-diagram.mermaid` | 新增 | 时序图。 |

---

## 3. 数据结构和接口

### 3.1 类图（详见 `docs/class-diagram.mermaid`）

关键类型：
- `RawOzonItem`（现有，变更：新增 `source_status: SourceStatus` 字段 + `resolve_source_status(&self) -> SourceStatus`）
- `SourceStatus`（新增枚举：`Pending` / `Partial` / `Complete`）
- `SourceTier`（新增枚举，可选：记录每个属性的来源 `Link` / `DetailPage` / `Pending`）
- `SourceProduct`（新增，**取代/统一** `Raw1688Source`：含 `freight_price` / `weight_kg` / `length_cm` / `width_cm` / `height_cm` / `platform`）
- `SourceCollector`（新增：复用 `Browser` / `Page`）
- `Collector`（现有，变更：`scroll_once` → 返回 `ScrollResult`）
- `ScrollResult`（新增：`bottom: bool`, `new_count: i64`）
- `Browser` / `Page`（现有，变更：新增 `set_file_input_files` / `dispatch_mouse_wheel`）
- `CollectedProducts` / `ProductSources`（`<<Table>>`，列变更见 §3.3）

### 3.2 核心结构定义（示意，非代码）

```rust
// 枚举
pub enum SourceStatus { Pending, Partial, Complete }   // 对应 DB 文本 pending/partial/complete
pub enum SourceTier  { Link, DetailPage, Pending }     // 三级兜底来源

// Ozon 商品（阶段1~4 采集后）；变更点：新增 source_status 字段
pub struct RawOzonItem {
    // —— 现有字段保持不变 ——
    pub sku: i64, pub title: String, pub url: String, pub image: String,
    pub images: Vec<String>, pub price: f64, pub old_price: f64,
    pub rating: f64, pub review_count: i64, pub seo_url: String,
    pub has_list_carousel: bool, pub follow_lowest: f64, pub follow_sellers: i64,
    pub weight_kg: f64, pub category_id: i64, pub description_category_id: i64,
    pub category_name: String, pub length_cm: f64, pub width_cm: f64, pub height_cm: f64,
    pub brand: String, pub shipping_mode: String,
    // —— 新增：本增量写入 collected_products.source_status ——
    pub source_status: SourceStatus,
}
impl RawOzonItem {
    /// 三级兜底判定（写库前调用）：
    /// - Ozon 详情页能拿到的：类目(category_name)、尺寸(length/width/height)（实测可行）
    /// - Ozon 永远拿不到的：weight（Q7）→ 恒待补充
    /// 规则：weight 恒缺 → 至少 partial；尺寸/类目也缺 → pending；
    ///       仅当货源模块补全了采购价+运费+尺寸+重量才 complete（见 run_source_collection）。
    pub fn resolve_source_status(&self) -> SourceStatus { /* ... */ }
}

// 货源商品（取代 Raw1688Source；统一 1688/PDD 等多平台）
pub struct SourceProduct {
    pub platform: String,        // "1688" | "pdd"（扩展点）
    pub spec: String,            // 标题/规格
    pub image: String,
    pub monthly_sales: i64,
    pub price: f64,              // 真实采购价 = source_price
    pub stock: i64,
    pub link: String,            // 货源详情页链接
    pub freight_price: f64,      // 运费（区别于采购价）
    pub weight_kg: f64,          // 货源侧真实重量
    pub length_cm: f64, pub width_cm: f64, pub height_cm: f64,  // 货源侧真实尺寸
}

// 滚动结果（替代现有 scroll_once 的 bool）
pub struct ScrollResult { pub bottom: bool, pub new_count: i64 }

// 货源采集器（新增独立模块）
pub struct SourceCollector { browser: browser::Browser, page: browser::Page }
impl SourceCollector {
    /// 启动一个 1688 会话：launch_new + 注入 1688 cookie(domain=.1688.com) + 导航到图片搜同款入口
    pub async fn open(image_search_url: &str, cookie: &str) -> Result<SourceCollector>;
    /// 把本地主图喂给文件输入框触发图片搜同款（DOM.setFileInputFiles）
    pub async fn search_by_image(&self, local_image_path: &str) -> Result<bool>;
    /// 进入搜索结果第一条的详情页
    pub async fn open_top_result(&self) -> Result<()>;
    /// 在详情页用 evaluate 探针抽取真实采购价/运费/尺寸/重量 → SourceProduct
    pub async fn extract_detail(&self) -> Result<SourceProduct>;
    pub async fn close(self);
}
```

### 3.3 DB 列变更（增量迁移，写在 `db.rs::ensure_columns`）

`collected_products` 新增：
```sql
ALTER TABLE collected_products ADD COLUMN source_status TEXT DEFAULT 'pending';
ALTER TABLE collected_products ADD COLUMN source_freight_price REAL DEFAULT NULL;
```
（注：`weight_kg/length_cm/width_cm/height_cm/category_name/source_price/ozon_url/sku` 已存在；本增量将「缺失即写 NULL」语义应用于这些列，不再写 0。）

`product_sources` 新增（Q5）：
```sql
ALTER TABLE product_sources ADD COLUMN freight_price REAL DEFAULT NULL;
ALTER TABLE product_sources ADD COLUMN weight_kg REAL DEFAULT NULL;
ALTER TABLE product_sources ADD COLUMN length_cm REAL DEFAULT NULL;
ALTER TABLE product_sources ADD COLUMN width_cm REAL DEFAULT NULL;
ALTER TABLE product_sources ADD COLUMN height_cm REAL DEFAULT NULL;
```

`tasks.source_1688_config` 与 `source_configs` 已存在（P2-1 复用，无需新增列）；`source_1688_config` JSON 形态约定：
```json
{ "cookie": "<1688 登录态 cookie>", "sort_by": "default|price_asc|sales_desc",
  "image_search_url": "https://s.1688.com/selloffer/offer_search.htm",
  "file_input_selector": "input[type=file]" }
```

### 3.4 新增 / 变更 API

| 接口 | 方法 | 说明 |
|------|------|------|
| `/api/tasks/:id/source` | POST | 触发货源补全。Body：`{ "product_ids": [可选], "platform": "1688" }`。无 `product_ids` 时对任务下 `source_status IN ('pending','partial')` 的商品全量补全。返回 `{ ok, collected, updated, skipped }`。 |
| （复用）`/api/tasks/:id/run` | POST | `run_task` 末尾在 `source_1688_config.cookie` 非空时**自动**调用 `run_source_collection`（不阻断主流程，失败仅记日志、保持 pending）。 |

---

## 4. 程序调用流程（Mermaid，详见 `docs/sequence-diagram.mermaid`）

### 4.1 滚动采集循环（修复后）

要点：① 每次 `collect_once` 后把新 sku 去重并入 `candidates`；② 若 `candidates.len() >= target_count` 立即停；③ 否则 `scroll_container_once`，记录本轮新增数；④ 连续 ≥3 次新增为 0 判定到底停；⑤ 容器 `scrollTop` 触底也停；⑥ mouseWheel 作为「scrollTop 无新增」时的补充分支。

### 4.2 货源采集回写流程

Ozon 商品（pending/partial）→ 下载主图到 `data/tmp/source_img/{pid}.jpg` → `SourceCollector.open`（注入 1688 cookie）→ `search_by_image`（本地文件上传）→ `open_top_result`（进详情页）→ `extract_detail`（evaluate 探针）→ `SourceProduct` → `INSERT product_sources(...,freight_price,weight_kg,length_cm,...)` + `UPDATE collected_products SET source_price=?, source_freight_price=?, weight_kg=?, length_cm=?, width_cm=?, height_cm=?, source_status='complete'`；无结果 → 保持 `pending`，不阻断。

---

## 5. 任务列表（有序、含依赖、按实现顺序）

> 说明：遵循主理人拍板的 T1..T8 拆分；每个任务的最小粒度 ≥3 个相关文件/关注点。

### T1 — DB 列演进（schema 迁移）
- **源文件**：`src/db.rs`（修改 `ensure_columns`）
- **依赖**：无
- **优先级**：P0/P1/P2 基础
- **内容**：新增 `collected_products.source_status` / `source_freight_price`；`product_sources.freight_price/weight_kg/length_cm/width_cm/height_cm`（§3.3）。

### T2 — 修复滚动懒加载（G3 / P0-3）
- **源文件**：`src/collectors.rs`（`STAGE1_SCROLL_JS`、`Collector::scroll_once` → `ScrollResult`）、`src/lib.rs`（滚动循环停止条件）、`src/browser.rs`（`dispatch_mouse_wheel`，可选兜底）
- **依赖**：无（T4 的 wheel 为可选补充）
- **优先级**：P0-3
- **内容**：真实容器 scrollTop；循环停止条件 = 候选≥`target_count` 或 连续≥3 次无新增；补 CDP wheel 分支。

### T3 — 三级兜底 + source_status 标记（G1 / P0-1,P0-2）
- **源文件**：`src/lib.rs`（`insert_product` 缺失写 NULL、`resolve_source_status` 判定、`RawOzonItem.source_status` 赋值）、`src/collectors.rs`（`RawOzonItem` 新增字段/辅助）
- **依赖**：T1（列必须存在）
- **优先级**：P0-1, P0-2
- **内容**：缺失值（weight 恒缺、尺寸详情页无）写 `Value::Null` 绝不 0；`source_status` 按 §7 规则标记 pending/partial/complete。

### T4 — browser.rs 增强 CDP 能力（G2 底座）
- **源文件**：`src/browser.rs`（`Page::set_file_input_files`、`Page::dispatch_mouse_wheel`、`open_page` 加 `Input.enable`；1688 cookie 注入 domain 参数化）
- **依赖**：无（T2 的 wheel、T5 的文件上传复用）
- **优先级**：P1 基础设施
- **内容**：`DOM.setFileInputFiles`（本地文件喂文件输入框）、`Input.dispatchMouseWheelEvent`（原生 wheel）。

### T5 — 独立货源采集模块（G2 / P1-1,P1-2, P2-2）
- **源文件**：`src/source_collector.rs`（新增）、`src/collectors.rs`（`Raw1688Source`→`SourceProduct` 演进）、`src/browser.rs`（被 T4 增强）
- **依赖**：T4（文件上传/wheel）、T1（product_sources 新列）
- **优先级**：P1-1, P1-2, P2-2
- **内容**：`SourceCollector` 复用 CDP；下载 Ozon 主图→`set_file_input_files` 上传→进详情页→evaluate 探针抽真实采购价/运费/尺寸/重量→`SourceProduct`；多货源平台扩展点（1688 实现，PDD 桩）。

### T6 — 路由 + 编排回写（G2 / P1-3, P2-1）
- **源文件**：`src/main.rs`（新增 `POST /api/tasks/:id/source`）、`src/lib.rs`（`run_source_collection`、调用 `SourceCollector`、`insert_source` 写新列、`run_task` 末尾自动触发）
- **依赖**：T3（source_status 语义）、T5（SourceCollector）、T1（列）
- **优先级**：P1-3, P2-1
- **内容**：取 pending/partial 商品→调 `SourceCollector`→`INSERT product_sources`(新列) + `UPDATE collected_products`(source_price/source_freight_price/weight/尺寸/source_status) ；无结果保持 pending 不阻断；从 `tasks.source_1688_config.cookie` 读登录态（P2-1 持久化落地）。

### T7 — 单元测试
- **源文件**：`src/collectors.rs`（补 weight=NULL / 扫描单测）、`src/source_collector.rs`（抽取探针单测，参考 `extract_detail.js` 思路构造样例）、`src/lib.rs`（滚动停止条件单测：模拟连续无新增）
- **依赖**：T2, T3, T5
- **优先级**：质量保障

### T8 — 端到端验证
- **源文件**：手动/脚本运行（不新增源文件，更新 `docs/` 验证记录）
- **依赖**：T6
- **优先级**：验收
- **内容**：真实目标链接 + `target_count` 运行，校验：采够 target_count、无 0/默认、source_status 正确、货源回写 complete。

### 依赖关系图（Mermaid，见 §9）

```
T1 ──▶ T3 ──▶ T6 ──▶ T8
T1 ──▶ T5 ──▶ T6
T1 ──▶ T6
T4 ──▶ T2(可选 wheel) ; T4 ──▶ T5
T2,T3,T5,T6 ──▶ T7 ──▶ T8
```

---

## 6. 依赖包列表

**本增量不引入新 crate。** 全部复用已有依赖：

| crate | 用途（本增量） | 是否新增 |
|-------|------|------|
| `tokio-tungstenite` 0.24 | CDP 通信（文件上传/鼠标滚轮均走 CDP） | 已有 |
| `reqwest` 0.12 | 下载 Ozon 主图到临时文件（`json`/`cookies`/`rustls-tls` 特性已开） | 已有 |
| `rusqlite` 0.31 | SQLite 读写（增量列迁移） | 已有 |
| `serde_json` 1 | 参数绑定 / `Value::Null` 缺失值 | 已有 |
| `scraper` 0.20 | （如需对 1688 详情页 HTML 兜底解析） | 已有 |
| `url` 2 | `form_urlencoded` 编码（货源关键词兜底） | 已有 |
| `base64` | **不需要**（采用本地文件上传，非 base64 内联） | 不引入 |
| `regex` | **不需要**（`collectors` 用字符串/字符级解析） | 不引入 |
| `tempfile`（可选） | 仅当需要更强临时文件生命周期管理时引入；否则用 `std::env::temp_dir()` / `data/tmp` | 可选，非必需 |

---

## 7. 共享知识（跨文件约定）

1. **缺失值用 NULL 不用 0**：`insert_product` 对 `weight_kg`（Ozon 恒缺→NULL）、`length_cm/width_cm/height_cm`（详情页无→NULL）传 `Value::Null`；所有读取处（列表/核价/导出）用 `.as_f64().unwrap_or(0.0)` 兼容，显示层与 0 区分靠 `source_status`。
2. **`source_status` 取值与判定**（pending / partial / complete）：
   - `pending`：初始 Ozon 采集后，关键字段（重量恒缺；尺寸/类目若也缺）未补全，等待货源模块。
   - `partial`：已运行货源模块但仅部分取得真实值（如拿到采购价/运费但尺寸/重量仍缺，或 1688 无结果但 Ozon 侧已有尺寸）。
   - `complete`：货源模块成功补全 **采购价 + 运费 + 尺寸(3 维) + 重量** 全部真实值。
   - 初始插入统一先写 `pending`（重量必缺→必不全）；货源回写成功→`complete`，部分成功→`partial`。
3. **主图下载临时目录**：`data/tmp/source_img/{product_id}.jpg`（相对 server 运行 cwd）；`SourceCollector` 结束后保留供重试，定期清理（可选 `tempfile`）。
4. **1688 登录态**：从 `tasks.source_1688_config` JSON 的 `cookie` 字段读取；`SourceCollector::open` 用 `Network.setCookie` 注入 **domain=`.1688.com`**（复用 `open_page` 注入逻辑，domain 参数化）。
5. **图片搜同款入口（稳健方案，Q1/Q2）**：优先「下载 Ozon 主图→`DOM.setFileInputFiles` 喂本地文件」，比跨站 `imageId=URL` 直搜更可靠；默认入口 `https://s.1688.com/selloffer/offer_search.htm`，文件输入框选择器/结果卡片选择器**实现期用 `Page.evaluate` 探针动态确认**。
6. **1688 详情页选择器约定（探针）**：标题 `h1,.title-text,.d-title`；采购价 `.price-integer,.price,.unit-price,[data-current-price]`；运费 `[class*=freight],.freight-cost,.post-fee,.ship-fee`（待探针）；尺寸/重量 `.props-item,.offer-attr-item,.table-tr,.prop` 含「重量/净重/毛重/尺寸/规格」。
7. **货源侧真实值优先于列表页（P1-2）**：只进详情页取最终值，列表页数据仅作入口/排序参考，不作写库来源。
8. **多货源平台扩展点（P2-2）**：`SourceCollector` 以 `platform` 字段分流；本期实现 `1688`，`pdd` 留桩（返回 `Err` 或空，不阻断）。
9. **`target_count` 直接用 `tasks.target_count`**（Q6），不新增字段。

---

## 8. 待明确事项（仅架构层无法本阶段定）

1. **1688 图片搜同款页确切 DOM**：文件输入框选择器、`搜索结果卡片`选择器、点击进详情的交互细节——实现期用 `Page.evaluate` 探针动态确认（参考文档 §11 的 `offer_search.htm` 入口与 `FindSourceDrawer` 思路；已在 §7.5 约定默认入口）。**不阻断设计**。
2. **1688 详情页「运费(freight)」字段是否公开/如何定位**：若详情页无明确运费项，可暂取「包邮=0」或标记 `partial`，不阻断主流程（待探针）。
3. **1688 尺寸/重量文本单位与解析**：已有 `parse_volume` / `parse_grams` 风格解析器，需针对 1688 中文文案（克/千克/厘米/毫米）微调，实现期补。
4. **`sku3` 在裸 Chrome 不可用**（需 MaoziERP token）：重量恒走货源模块（Q7 已定，此处仅记录事实；不影响架构）。
5. **多货源（PDD）具体 DOM/API**：本期仅做扩展点，不实现，不探针。
6. **增量迁移幂等**：`ensure_columns` 用 `ALTER TABLE ... ADD COLUMN`（SQLite 重复执行忽略错误），保持现有「忽略失败」写法即可，无需版本化 migration 框架。

---

## 附：类图与时序图（同 `docs/*.mermaid`）

- 类图：`docs/class-diagram.mermaid`
- 时序图：`docs/sequence-diagram.mermaid`（含 4.1 滚动循环 + 4.2 货源回写）
