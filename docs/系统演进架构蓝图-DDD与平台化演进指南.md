# 系统演进架构蓝图：务实模块化单体与多平台 SaaS 演进指南

> **文档定位**：本仓库最高级别架构宪法与演进路线图（面向人类工程师与所有 AI Coding Agents）。  
> **战略原则**：**业务上走路径 A（不停产、尽快交付 Ozon 选品去幻觉闭环），架构上定路径 B 终局（多平台 + 多租户 SaaS + PostgreSQL 商业化）**。**本项目明确不采用 DDD（不做聚合根、领域事件总线、限界上下文等重型 DDD 概念与分层套娃）**，而是采用 **「务实模块化单体 + 垂直切片 + FCIS（纯函数核心/命令式外壳）+ 平台适配器」** 配合绞杀者模式逐步演进（拒绝过早微服务化与过度分层，详见 [ADR-0007](./adr/ADR-0007-pragmatic-modular-monolith-fcis-and-vertical-slices.md)）。  
> **配套方案**：[选品系统去幻觉与系统化优化技术方案.md](./选品系统去幻觉与系统化优化技术方案.md)（v2）｜ [Phase 2～4 开发计划与工单](./选品系统v2-Phase2至Phase4开发计划与工单.md)  
> **最后更新**：2026-12-17

---

## 1. 现状架构诊断与演进战略

### 1.1 存量系统 7 大核心架构病灶（实证清单）

当前代码库经历了单机脚本野蛮生长与多轮局部重构（M1/M4/M5/M6），形成了新旧三代混居的“伪分层大泥球”：

1. **弱类型穿透全栈**：[domain/product.rs](../server/src/domain/product.rs) 实质是 50+ 列表结构镜像 + `raw: serde_json::Value` 兜底袋；[db/query.rs](../server/src/db/query.rs) 运行时猜测 JSON 解析，令 Rust 丧失编译期类型保护（直接导致漏写字段、卢布/人民币混算、读不存在键等线上 Bug）。
2. **假依赖倒置与全局单例泛滥**：[product_repository.rs](../server/src/persistence/repositories/product_repository.rs) Trait 无 `&self` 且接受裸 `where_sql: String` 拼接；全仓存在 **30+ 处进程级全局单例**（`OnceLock<Mutex<Connection>>`、全局汇率/物流缓存、全局任务取消表、全局单人 Session 与验证码接管锁），默认单进程单用户。
3. **分层失守与根目录巨石**：`server/src/` 根目录下堆放 15+ 核心大文件（如 `pdd_source_collector.rs` 2,293 行、`electron_collector.rs`、`profit.rs`、`lib.rs`），且部分 `application` 模块绕过 `persistence` 直调 `rusqlite`。
4. **Ozon + 卢布 + 毛子插件焊死全栈（零防腐层）**：`ozon_url`、`maozi_*`、`rub_to_cny`、`IMPORT_VAT_RATE = 0.1803`、`RawOzonItem` 贯穿 DB、Domain、Port、利润引擎与前端。
5. **业务口径多处分叉（SSOT 失守）**：VAT 存在 `0.1803` 与 `0.1667` 两套口径；核价逻辑分散在 4 条路径；采集驱动混杂已退役注释与真实强依赖。
6. **数据库底层静默吞错与串行锁**：`db/query.rs` 查写失败只打印日志并返回空数组/`0`，掩盖真实故障；单把 `Mutex<Connection>` 无法支撑高并发。
7. **前端无类型契约与巨型上帝组件**：纯 JS 无静态类型约束，`ProductEditor.jsx`（4,135 行）与 `Collection.jsx`（2,233 行）耦合请求、业务公式与视图渲染。

### 1.2 演进总战略：模块化单体 + 绞杀者模式

```mermaid
flowchart LR
    subgraph NOW["阶段 1：当前演进态（单机桌面优先交付）"]
        NEW["新核心域（Cargo Workspace 物理隔离）<br/>platform-spi / selection-core / selection-store"]
        ACL["平台适配器（Translator / FeeEngine）<br/>OzonMaoziTranslator + OzonRussiaFeeEngine"]
        LEG["存量遗留宿主（server/ legacy）<br/>Ozon采集 / 1688找源 / 刊登草稿 / rusqlite"]
        NEW <--> ACL <--> LEG
    end

    subgraph NEXT["阶段 2：多平台扩展态"]
        NEW2["统一核心域（零改动复用）"]
        AD2["多平台插件适配器<br/>Ozon | Wildberries | Yandex | TikTok | Noon"]
        NEW2 <--> AD2
    end

    subgraph SAAS["阶段 3：商业化多租户 SaaS 态"]
        CLOUD["云端控制面（Axum + Auth/RBAC + sqlx/PostgreSQL）<br/>选品引擎 / 策略市场 / 租户工作空间 / 计费"]
        EDGE["边缘采集节点（本地桌面 Agent / 浏览器插件 / 隔离浏览器池）<br/>回传标准化 MarketSnapshot"]
        CLOUD <--> EDGE
    end

    NOW --> NEXT --> SAAS
```

**演进铁律**：
- **不推倒重写**：存量可工作的 Ozon 采集、1688/PDD 找源、草稿刊登先保持稳定运行；
- **划清隔离带**：所有新增核心决策与平台能力（从本次选品系统优化开始）**必须按业务模块边界物理落入独立 Cargo Crate**；
- **务实二八分治（ADR-0007）**：仅将占系统约 **25%** 的核心算法/规则/状态机以 **FCIS（无副作用纯函数内核）** 放入 `*-core` Crate；占约 **75%** 的列表分页、漏斗聚合、CSV 导出、参数读写等 I/O 切片直接走 **垂直切片 + 轻量强类型读路径**，禁止为简单 CRUD 硬造多层套娃抽象，禁止过早拆微服务；
- **机械强制防漂移**：不依赖人的自觉或 AI 的记忆，通过 **Cargo Workspace 依赖图 + `clippy` + `cargo-deny` + `tsc` + `biome` + `arch_guard` 守护测试 + Git Hook** 让任何违规代码在编译/提交阶段直接失败。

---

## 2. 模块化边界与统一术语

### 2.1 5 大业务模块划分

| 业务模块 | 定位 | 职责边界 | 目标 Crate / 模块归属 | 当前阶段状态 |
| :--- | :---: | :--- | :--- | :--- |
| **`selection`（选品决策）** | **核心规则引擎** | 真实成交价解析、策略包（`SelectionPolicy`）评估、两段硬门禁、可解释蓝海评分、隔离拦截池与人工捞回审计 | `server/crates/selection-core`<br>`server/crates/selection-store` | **Phase 0～4 率先按终局标准落地** |
| **`marketplace`（平台与情报 SPI）** | **共享契约与适配边界** | 平台无关契约（`Money`、`MarketSnapshot`、`MarketplaceConnector`、`MarketIntelProvider`、`PlatformFeeEngine`）及各电商平台/情报源适配器 | `server/crates/platform-spi`<br>未来按平台拆 `crates/adapter-*` | **Phase 0 建 SPI 契约；Phase 1 落 Ozon+毛子适配器** |
| **`sourcing`（供应链找源）** | **支撑模块** | 1688 / 拼多多 / 工厂库搜同款、视觉与语义相关性闸门、货源候选池管理（天然跨平台复用） | 现留 `server/src/application/sourcing_service/`，未来迁 `crates/sourcing-core` | 经适配器桥接新选品核心，暂不动筋骨 |
| **`listing`（商品刊登与履约）** | **支撑模块** | 草稿编辑、AI 六段优化、发布净化护栏、模板导出、平台 API 发布与反馈回写 | 现留 `server/src/application/listing_*`，未来拆平台刊登适配器 | 维持现状稳定运行，后续按平台绞杀 |
| **`identity`（租户、账号与配置）** | **通用支撑** | 多租户（`Tenant`）、工作空间（`Workspace`）、用户/RBAC、租户级加密凭据库、系统与策略配置 | `platform-spi::ExecutionContext`（接缝），未来扩 `crates/identity-core` | **现阶段预留上下文透传与表列，不写登录 UI** |

### 2.2 模块调用边界图

```mermaid
flowchart TD
    EXT_OZ["外部：Ozon 页面 / Seller API / 毛子插件"] -->|原始脏数据| ACL_OZ["平台适配器<br/>OzonMaoziTranslator + OzonRussiaFeeEngine"]
    EXT_TT["外部（未来）：TikTok / WB / Yandex / Noon + FastMoss / MPStats"] -.->|原始脏数据| ACL_TT["平台适配器<br/>Platform Adapters"]

    ACL_OZ -->|标准契约:<br/>MarketSnapshot + FeeBreakdown| SPI["crates/platform-spi<br/>共享接口契约（严格极小稳定契约）"]
    ACL_TT -.->|MarketSnapshot + FeeBreakdown| SPI

    SPI --> SEL["crates/selection-core<br/>选品纯函数计算内核（零 I/O）"]
    SEL -->|仓储 Trait 接口| STORE["crates/selection-store<br/>强类型持久层 + 编号迁移"]

    SEL <-->|找源请求与报价| SRC["sourcing 模块<br/>1688 / 拼多多找源"]
    SEL -->|入库达标品 / 捞回品| LIST["listing 模块<br/>采集箱 / 草稿 / 上架"]
    ID["identity 模块<br/>ExecutionContext (tenant/workspace/user)"] -->|横切注入| SEL
    ID -->|横切注入| STORE
```

### 2.3 统一术语词汇表

所有代码符号、数据库列名、API 字段、测试与文档必须严格统一术语，**严禁同义词混用或语义漂移**：

| 标准术语 | 代码标识符 | 严格定义（禁止混淆） |
| :--- | :--- | :--- |
| **挂牌基准价** | `listing_price` | 商品在前端页面展示的标价或报价分布基准（采集价 / P25 / P50 / Lowest） |
| **真实成交价** | `deal_price` | 由真实成交额 ÷ 真实销量折算并经异常清洗后的市场实际成交均价（带来源追踪枚举） |
| **盈亏平衡价** | `breakeven_price` | 覆盖全部固定成本与变动费率、净利润恰好为 0 的最低保本售价 |
| **预期利润（@成交价）** | `expected_profit` / `expected_margin` | 以 `deal_price` 为售价口径算出的真实预期销售利润额与销售利润率 |
| **假设利润（@挂牌基准）** | `hypothetical_profit` / `hypothetical_margin` | 以挂牌/报价基准价算出的对照利润，仅用于暴露价格幻觉差额，**严禁用于新引擎准入** |
| **市场快照** | `MarketSnapshot` | 经平台适配器翻译后的平台无关标准化单品市场情报快照（需求、价格、竞争、履约、风险） |
| **选品策略包** | `SelectionPolicy` | 可版本化、可导入导出、可插拔的声明式选品策略定义（含降级链、门禁链、评分模型） |
| **两段门禁裁决** | `GateVerdict` | `PreSource`（搜货源前）或 `PostSource`（搜货源后）硬门禁执行结论（放行 / 拦截 + 结构化拒因） |
| **蓝海评分** | `BlueOceanScore` | 0～100 分 + S/A/B/C 分级 + 5 维可解释拆解，**仅作排序与分级，不做准入否决** |
| **拦截记录与人工否决** | `RejectionRecord` / `ManualOverride` | 写入独立隔离表的被拦商品审计记录，及人工填写理由推翻系统拦截的捞回动作 |
| **已废弃概念（禁新增）** | ~~`competitor_profit`~~ / ~~`compete_ok`~~ / ~~`tail_logistics`~~ | 概念错误或恒为 0 的历史脏字段，新代码严禁引用或新增 |

### 2.4 SaaS ERP 全生命周期运营模块横向扩展矩阵

合格的跨境电商 SaaS ERP 除选品外，必须覆盖店铺、订单、履约、售后与广告投放全链路。为避免新功能再次侵入选品内核或制造大泥球，后续每新增一个运营模块，必须遵循 **「`platform-spi` 按 ISP 拆分细粒度能力端口 + 独立模块对（`<ctx>-core` + `<ctx>-store`）+ 标准化事件/接口异步协同」** 模式横向挂载：

| 运营模块 | 目标模块 | `platform-spi` 细粒度能力端口（ISP） | 独立 Crate 对 | 商业化前端形态（瘦前端） |
| :--- | :--- | :--- | :--- | :--- |
| **店铺数据获取** | `store-analytics` | `StoreAnalyticsPort`（销量/流量/资金/店铺健康指标同步） | `crates/store-analytics-core` + `-store` | 仅渲染看板图表与触发后端 `/api/analytics/*` 同步 |
| **订单管理** | `orders` | `OrderManagementPort`（拉单/审单/合单/拆单/异常拦截） | `crates/orders-core` + `-store` | 仅展示订单状态机并调用后端状态流转动作 |
| **物流跟踪** | `logistics-tracking` | `LogisticsTrackingPort`（面单获取/轨迹订阅/超时告警） | `crates/logistics-core` + `-store` | 仅展示轨迹时间线，预警规则与状态计算全部在后端 |
| **售后维护** | `aftersales` | `AfterSalesPort`（退货/纠纷/差评回访/退款赔付归因） | `crates/aftersales-core` + `-store` | 仅录入客服裁决操作，赔付判定与工单流转在后端 |
| **广告策略** | `ads-bidding` | `AdsStrategyPort`（活动同步/ACOS 核算/自动调价规则） | `crates/ads-core` + `-store` | 仅配置策略包与查看投放建议，出价决策引擎在后端 |

**横向扩展红线**：
1. 严禁为图方便将订单、物流、售后、广告逻辑直接塞入 `selection-core` 或现有 `listing` 宽表；
2. 跨模块通信必须通过 `platform-spi` 的标准契约或异步事件通知（如 `OrderFulfilled`、`ReturnOpened`），不得直接跨 Crate 联表查询别国私有表；
3. 各运营端口在未实现前仅以细粒度 Trait 定义在 `platform-spi` 中，按业务优先级分批落地，**不阻塞、不破坏当前在途选品与刊登业务迭代**。

---

## 3. Cargo Workspace 物理编译隔离架构

### 3.1 目录与 Workspace 拓扑（100% 兼容现有打包脚本）

为确保 [build-app.sh](../build-app.sh)（`cd server && cargo build --release`）与 [deploy_fast.sh](../deploy_fast.sh)（`server/target/release/ai-tool-server`）**零破坏**，以 `server/Cargo.toml` 作为 Rust Workspace 根（`src-tauri/` 保持独立桌面壳包）：

```text
server/
├── Cargo.toml                     # [workspace] 根 + ai-product-tool-server 主装配壳
├── deny.toml                      # cargo-deny 依赖/协议/禁令白名单配置
├── rustfmt.toml                   # 全局统一格式化配置（或仓库根共享）
├── clippy.toml                    # 复杂度/函数长度/禁令阈值
├── migrations/                    # 编号版 ANSI SQL 迁移目录（0001_*.sql ...）
├── crates/
│   ├── platform-spi/              # 【契约层】零 I/O：Money、Currency、ExecutionContext、MarketSnapshot、3大SPI Trait
│   │   ├── Cargo.toml             # 仅允许：serde, serde_json, rust_decimal, chrono, thiserror, async-trait
│   │   └── src/
│   ├── selection-core/            # 【核心域】零 I/O：DealPrice、SelectionPolicy、GateEngine、BlueOceanScorer、Repo Traits
│   │   ├── Cargo.toml             # 仅允许：platform-spi + 纯计算/序列化依赖；物理禁引 DB/HTTP/框架/Ozon
│   │   └── src/
│   └── selection-store/           # 【持久层适配器】实现 selection-core 定义的 Repository Traits + Migration Runner
│       ├── Cargo.toml             # 依赖：selection-core, platform-spi, rusqlite(首期) / 未来 feature = ["sqlx-postgres"]
│       └── src/
└── src/                           # Composition Root（AppState 装配）+ API 路由 + ACL 适配器 + Legacy 绞杀宿主
    ├── adapters/
    │   └── ozon_russia/           # Ozon + 毛子 ACL 翻译器与俄罗斯跨境费率引擎实现
    ├── api/
    ├── application/               # 渐进收敛，新用例通过 AppState 注入 Trait
    └── ...（存量 legacy 模块逐步迁出）
```

### 3.2 物理依赖方向图（编译器强制守卫）

```mermaid
flowchart BT
    SERVER["server (AppState 组合根 / Axum API / Ozon 适配器 / Legacy)"] --> CORE["crates/selection-core<br/>(选品纯函数计算内核 · 零 I/O)"]
    SERVER --> STORE["crates/selection-store<br/>(强类型仓储实现 · 编号迁移)"]
    SERVER --> SPI["crates/platform-spi<br/>(共享最小契约 · 零 I/O)"]
    STORE --> CORE
    STORE --> SPI
    CORE --> SPI
```

**物理编译铁律（任何智能体无法绕过）**：
1. `crates/platform-spi` 与 `crates/selection-core` 的 `Cargo.toml` **严禁**出现 `rusqlite`、`sqlx`、`sea-orm`、`axum`、`reqwest`、`tokio`、`scraper`；
2. `crates/selection-core` 内**严禁**出现任何平台专属硬编码（`ozon`、`maozi`、`rub`、`wildberries`、`tiktok`、`noon`、`yandex`）；
3. 所有外部依赖的实例化（数据库连接池、平台适配器、策略插件注册表、仓储实例）只能在 `server` 的 **Composition Root（`AppState`）** 完成，再通过 `Arc<dyn Trait>` 注入用例服务，**严禁在业务函数内部调全局静态单例**。

---

## 4. 跨范式多平台与多情报源 SPI 设计

### 4.1 核心值对象（`crates/platform-spi`）

```rust
/// 商业财务级金额值对象：编译期 + 运行期杜绝不同币种混算与 f64 浮点漂移
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    pub amount: rust_decimal::Decimal,
    pub currency: Currency,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Currency { CNY, RUB, USD, EUR, SAR, AED, MYR, THB, VND, IDR, GBP }

/// 支持的平台标识（开放枚举/新类型，便于插件注册）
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

/// 跨全链路透传的租户与执行上下文（单机默认 local / default / owner）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionContext {
    pub tenant_id: String,
    pub workspace_id: String,
    pub user_id: String,
    pub request_id: Option<String>,
}
```

### 4.2 跨范式标准市场快照 `MarketSnapshot`

不把货架跟卖模型的字段当全平台必填，而是抽象 5 组全电商通用信号 + 强类型扩展指标槽：

```rust
pub struct MarketSnapshot {
    pub platform: PlatformId,
    pub site: String,                            // 如 "RU", "US", "MY", "AE"
    pub item_id: String,                         // 平台唯一商品 ID（替代写死 i64 sku）
    pub intel_provider: String,                  // 如 "maozi", "mpstats", "fastmoss", "native"
    pub title: String,
    pub category_ref: String,
    pub listing_price: Money,                    // 页面标价
    pub demand: DemandSignal,                    // 销量、销售额(Money)、增长/周转率、浏览量
    pub pricing_signals: PricingSignals,         // 真实成交均价、报价分布 P25/P50/Lowest、折扣深度
    pub competition: CompetitionSignal,          // 竞争态枚举：FollowSell / CreatorContent / BuyBox / Direct
    pub fulfillment: FulfillmentSignal,          // 重量(g)、体积重(g)、尺寸、履约模式(FBS/FBO/FBN/Local)
    pub risk: RiskSignal,                        // 退货取消率、广告费占比、评分、评论数
    pub metrics: BTreeMap<String, MetricValue>,  // 平台扩展强类型指标（供声明式策略表达式读取）
}
```

### 4.3 三大平台可插拔 SPI

1. **`MarketplaceConnector`**：平台商品卡片读取、类目树、商品发布、状态回写。
2. **`MarketIntelProvider`**：第三方市场情报提供方（毛子 / MPStats / FastMoss / Kalodata / 平台原生），将外部原始 JSON 翻译为 `MarketSnapshot`（即**平台数据翻译适配器**）。
3. **`PlatformFeeEngine`**：按 `(PlatformId, site, fulfillment_mode)` 注册，输入 `Money` 售价 + 采购/物流参数，返回统一 `FeeBreakdown`（固定成本项列表 + 变动费率项列表 + 盈亏平衡价 `Money` + 净利与销售净利率），彻底替代写死俄罗斯税率的旧 `profit.rs`。

### 4.4 四大异构平台 SPI 压力测试矩阵

验证上述模型不会退化为“披着抽象外衣的 Ozon 模型”：

| 平台 | 电商范式 | 典型情报源 | 货币与税费特征（`PlatformFeeEngine`） | `competition` 模型 | 平台专属 `metrics` 示例 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Ozon（首期实现）** | 货架 + 跨境跟卖 | 毛子 ERP / 原生报价 | RUB/CNY、俄罗斯进口 VAT 18.03%、OGL 电子服务费 2%(15~200₽) | `FollowSell { seller_count, cross_border_ratio, p25_price }` | `follow_sellers`, `cross_border_followable`, `shelf_days` |
| **Wildberries / Yandex** | 俄语货架 + 仓配 | MPStats / MarketGuru | RUB/CNY、SPP 平台补贴折扣、FBO/FBS/FBY 仓配费 | `FollowSell` / `Direct` | `spp_discount_rate`, `stock_turnover_days`, `warehouse_fee` |
| **TikTok Shop** | **内容 + 达人带货（无跟卖）** | FastMoss / Kalodata / EchoTik | USD/MYR/GBP/THB、达人分销佣金(10~20%)、平台佣金、广告 ROAS | `CreatorContent { active_creators, video_count_30d, top_creator_share }` | `affiliate_rate`, `gmv_30d`, `live_gmv_ratio`, `creator_count` |
| **Noon（中东）** | 货架 + BuyBox 竞争 | 平台数据 / 第三方插件 | SAR/AED、中东 VAT 5%、FBN/FBP 履约费与尾程 | `BuyBox { competitor_count, buybox_price, fbn_ratio }` | `buybox_win_price`, `fbn_seller_count` |

---

## 5. 可插拔与可导入导出的声明式策略引擎（`SelectionPolicy`）

策略不再是硬编码在 Rust `match` 里的 3 个枚举，而是 **`selection-core` 的一等公民数据结构**：

### 5.1 策略包 JSON Schema（v1）

```json
{
  "schema_version": "1.0",
  "policy_id": "ozon-balanced-v1",
  "name": "Ozon 跨境均衡策略",
  "platform": "ozon",
  "builtin": true,
  "description": "兼顾真实成交毛利与出单量，拦截高跟卖红海与贴成本线商品",
  "pricing_basis_chain": [
    "deal_price",
    "cross_border_p25",
    "listing_price"
  ],
  "gates": [
    {
      "id": "min_sales",
      "stage": "pre_source",
      "enabled": true,
      "metric": "demand.monthly_sales",
      "op": "gte",
      "value": 20,
      "reject_code": "low_monthly_sales",
      "reason_template": "月销量 {actual} < 策略下限 {expected}"
    },
    {
      "id": "max_follow_sellers",
      "stage": "pre_source",
      "enabled": true,
      "metric": "metrics.follow_sellers",
      "op": "lt",
      "value": 80,
      "reject_code": "red_ocean_sellers",
      "reason_template": "跟卖人数 {actual} ≥ 红海上限 {expected}"
    },
    {
      "id": "zero_source_floor",
      "stage": "pre_source",
      "enabled": true,
      "plugin": "zero_source_breakeven_floor",
      "params": {},
      "reject_code": "zero_source_unprofitable"
    },
    {
      "id": "red_ocean_squeeze",
      "stage": "post_source",
      "enabled": true,
      "plugin": "red_ocean_price_squeeze",
      "params": { "min_sellers": 40, "breakeven_multiplier": 1.20 },
      "reject_code": "red_ocean_price_squeeze"
    },
    {
      "id": "min_deal_margin",
      "stage": "post_source",
      "enabled": true,
      "metric": "profit.expected_margin",
      "op": "gte",
      "value": 0.25,
      "reject_code": "margin_below_target",
      "reason_template": "真实成交利润率 {actual_pct}% < 目标线 {expected_pct}%"
    }
  ],
  "scoring": {
    "plugin": "blue_ocean_v1",
    "missing_data_neutral_score": 50,
    "grade_thresholds": { "S": 80, "A": 65, "B": 50 },
    "dimensions": [
      { "key": "demand",      "weight": 25, "enabled": true },
      { "key": "price_space", "weight": 30, "enabled": true },
      { "key": "competition", "weight": 25, "enabled": true },
      { "key": "fulfillment", "weight": 10, "enabled": true },
      { "key": "risk_health", "weight": 10, "enabled": true }
    ]
  }
}
```

### 5.2 两级扩展机制（安全可控、无脚本沙箱风险）
1. **声明式算子层（零代码修改）**：支持 `gt / gte / lt / lte / eq / neq / between / in / exists` 安全算子，直接引用 `MarketSnapshot` 与 `FeeBreakdown` 的强类型指标路径；导入策略包时自动校验 `schema_version`、指标路径合法性、算子类型、权重合法性（非负且总和 > 0）。
2. **Rust Trait 插件注册表（复杂复合逻辑）**：定义 `GatePlugin` 与 `ScoreDimensionPlugin` Trait；启动时在 `AppState` 注册内置插件（如 `zero_source_breakeven_floor`、`red_ocean_price_squeeze`、`blue_ocean_v1`），未来接 TikTok 可新增 `tiktok_creator_saturation` 插件，策略 JSON 按 `plugin` 名称引用即可。
3. **内置档位零特权**：`保守 / 均衡 / 激进` 本质就是内置打包的 3 份只读 JSON 策略模板，UI 支持一键**导出 JSON / 导入 JSON / 克隆自定义策略**，新建任务时将最终合并高级覆盖后的 `SelectionPolicy` **快照固化**到任务行，杜绝后续改策略污染历史任务。

---

## 6. 数据库无损演进架构（SQLite ↔ PostgreSQL / MySQL）

### 6.1 为什么不立刻混装 `sqlx-sqlite` 与 `rusqlite`？
当前 `server/Cargo.toml` 使用 `rusqlite 0.31 (features = ["bundled"])`。若在同一进程引入 `sqlx-sqlite`，两者同时链接 `libsqlite3-sys` 会引发 Cargo native links 冲突与双连接池写锁竞争。因此采用**“契约彻底解耦 + 单引擎零冲突 + 未来一键换后端”**策略：

### 6.2 持久层 6 条硬纪律（所有新表与新仓储必须遵守）
1. **带 `&self` 的强类型 Repository Trait**：Trait 定义在 `crates/selection-core::ports`，由 `crates/selection-store` 实现并通过 `Arc<dyn Trait>` 注入 `AppState`（彻底告别无 `&self` 静态方法与 `db::db()` 全局单例）。
2. **强类型查询对象**：入参只接受强类型 `RejectionFilter` / `PolicyFilter` / `PageRequest` / `SortSpec` 枚举，**严禁传 `where_sql: String` 或 `order_by: String`**。
3. **强类型领域对象返回**：**严禁返回 `serde_json::Value`**，行映射由仓储内部显式逐列解码并严格返回 `Result<T, StoreError>`（消灭静默吞错）。
4. **ANSI 兼容 SQL 子集**：
   - UPSERT 统一用 `INSERT INTO ... VALUES (...) ON CONFLICT(...) DO UPDATE SET ...`（**禁用 `INSERT OR REPLACE` / `INSERT OR IGNORE`**，SQLite 3.24+ 与 PostgreSQL 原生一致）；
   - 时间字段统一存 **UTC RFC3339 字符串**（应用层生成，**禁用 `datetime('now', 'localtime')`**）；
   - 金额统一存 `Decimal` 规范字符串或 `NUMERIC`（避免 `REAL` 浮点误差）；
   - JSON 载荷列明确命名为 `*_json`（SQLite 存 `TEXT`，切 PG 时映射 `JSONB`）；
   - 布尔值语义在仓储层显式映射（SQLite `0/1` ↔ PG `BOOLEAN`）；
   - 主键使用应用层可生成 ID 或标准自增（**禁用业务依赖 `last_insert_rowid()` 魔法**，优先 `RETURNING id`——SQLite 3.35+ 与 PostgreSQL 均支持）。
5. **编号版 SQL Migration 体系**：新建 `server/migrations/` 目录（如 `0001_selection_policies_and_rejections.sql`）+ `schema_migrations(version, checksum, applied_at)` 追踪表；新表严禁再塞进 `db/mod.rs` 的巨型字符串 `SCHEMA` 与手写 `ensure_columns()`。
6. **默认带租户隔离列**：所有新表必须包含 `tenant_id TEXT NOT NULL DEFAULT 'local'` 与 `workspace_id TEXT NOT NULL DEFAULT 'default'`，且所有查询/更新 `WHERE` 子句强制按 `ctx.tenant_id` 过滤。

### 6.3 未来切换 PostgreSQL / MySQL 的无损 4 步路径
1. 在 `crates/selection-store` 新增 `feature = "postgres"`（引入 `sqlx` + `PgPool`），为 `SelectionPolicyRepo` / `RejectionRepo` 等 Trait 实现 `SqlxPg*` 适配器；
2. 将 `server/migrations/` 下的 ANSI SQL 迁移脚本映射到 `migrations/postgres/`（仅调整类型声明：`TEXT` JSON → `JSONB`、`TEXT` RFC3339 → `TIMESTAMPTZ`、`TEXT` Decimal → `NUMERIC(18,4)`）；
3. 启动参数按 `DATABASE_URL` 协议头（`sqlite://` vs `postgres://`）在 Composition Root 装配对应 Repository 实现；
4. `crates/selection-core`、`crates/platform-spi` 与全部应用层用例代码**零行改动**。

---

## 7. 多租户用户系统与云/边拆分演进路径

### 7.1 现阶段零成本预留（不做登录页，但铺好管道）
- Axum 中间件注入默认 `Extension<ExecutionContext>`（单机版固定 `tenant_id="local", workspace_id="default", user_id="owner"`）；
- 所有新增 API handler 提取 `Extension<ExecutionContext>` 并作为第一参数透传给 Service 与 Repository；
- 所有新增状态（如策略缓存、任务状态）一律挂载在 `AppState` 内并按 `(tenant_id, workspace_id)` 隔离，**零新增全局 `static OnceLock/LazyLock` 可变状态**。

### 7.2 未来商业化 SaaS 演进架构
1. **鉴权替换**：将默认的单机 `LocalContextMiddleware` 替换为 JWT / OAuth2 鉴权中间件，从 Token 解析真实 `ExecutionContext` 与 `Role/Permissions`（RBAC）；
2. **凭据隔离**：拆分租户级加密凭据表 `tenant_credentials(tenant_id, workspace_id, provider, ciphertext_aes_gcm)`，彻底替代全局 `app_config` 单份明文凭据；
3. **云/边解耦采集**：控制面（选品库、策略引擎、任务编排、蓝海评分、漏斗、计费）部署云端；采集面通过轻量桌面 Agent / 浏览器扩展（携带用户本地登录态）长连接领任务，将采集到的原始数据经平台适配器转为 `MarketSnapshot` 上报云端执行选品决策。
4. **存量全局单例清零优先级**：
   - P1（上云前必清）：`db::DB` 全局连接、`handlers_ext::SESSION`、`TASK_CANCEL_FLAGS` / `ENRICH_CANCEL_FLAGS`、`ego_lite::HANDOFF_STATE`、`PDD_*` / `ALI_*` 全局熔断器；
   - P2（按需迁 `AppState`）：`exchange::CACHE`、`logistics::CACHE`、`tariff::CAT_TREE`、`ai::CIRCUIT_BREAKER_REGISTRY`。
5. **持久化作业队列（Durable Job Queue / Outbox，ADR-0007）**：
   - 上云前用数据库驱动的持久化作业队列（`SELECT ... FOR UPDATE SKIP LOCKED` / 幂等抢占 + 断点恢复 + 租户级并发配额）替代单机内存 `tokio::spawn` 与 `TASK_CANCEL_FLAGS`，彻底消除重启丢任务与多实例重复采集。
6. **Schema-First 自动契约派生（`ts-rs` / OpenAPI，ADR-0007）**：
   - 后续接入由后端 Rust DTO 自动导出 `frontend/src/contracts/*.ts`（或 OpenAPI codegen），消除多智能体手工同步接口字段导致的漂移。

---

## 8. 多智能体协同治理与防代码漂移体系（CI 级机械门禁）

**核心理念**：Prompt 规范只能管住“记得读文档的智能体”，**唯有编译器、Linter、架构守护测试和 Git Hook 才能 100% 管住任意智能体（Claude Code / Codex / Cursor / CodeBuddy / Antigravity / Gemini CLI）**。

### 8.1 规范单一事实源（消除多份规则文件打架）

| 文件 | 角色定位 | 维护纪律 |
| :--- | :--- | :--- |
| **`AGENTS.md`**（仓库根目录，Phase 0 新建） | **唯一权威 AI 协作与架构宪法** | 汇总目录边界、Workspace 依赖禁令、代码风格、前端 TS 要求、验证命令与安全红线；任何规则变更只改此文件 |
| `CLAUDE.md`、`GEMINI.md`、`.cursor/rules/00-architecture.mdc` | **薄指针 / 入口桥接** | 统一明确声明“本仓库权威规范见根目录 `AGENTS.md` 与 `docs/系统演进架构蓝图-DDD与平台化演进指南.md`，严禁违背其架构红线”，保留各自工具必需的极简提示 |
| `docs/adr/ADR-XXXX-*.md` | **不可变架构决策记录** | 记录为什么做该决定（如为什么多 Crate、为什么新前端强制 TS、为什么暂不混装 `sqlx-sqlite`），防止后续智能体“好心帮你改回去” |

### 8.2 六道机械强制门禁（全自动 CI 级卡点）

| 门禁编号 | 工具 / 载体 | 强制检查项 | 违反后果 |
| :---: | :--- | :--- | :--- |
| **G1** | **Cargo Workspace 依赖图** | `platform-spi` / `selection-core` 物理不依赖 DB/HTTP/框架/Ozon | `cargo check --workspace` 编译失败 |
| **G2** | **`rustfmt.toml` + `clippy.toml`** | 统一缩进格式；`clippy` 开启 `-D warnings`、新 Crate 禁用 `unwrap_used` / `expect_used`（生产代码）、限制函数认知复杂度与过长函数（`too-many-lines-threshold = 60`） | `cargo fmt --check` 或 `cargo clippy --workspace --all-targets -- -D warnings` 失败 |
| **G3** | **`server/deny.toml` (`cargo-deny`) + `cargo-udeps`** | 禁止引入重复 `libsqlite3-sys`、禁止开启 `reqwest/system-proxy` 或未审批重型依赖、许可证与安全漏洞检查、清理未用依赖 | `cargo deny check` / `cargo +nightly udeps` 失败 |
| **G4** | **前端增量 TypeScript + Biome** | `frontend/tsconfig.json`（`strict: true`, `allowJs: true`）：存量 `.jsx` 零破坏，**所有新增前端文件强制 `.ts/.tsx`**，禁 `any`、禁非空断言 `!`；统一 `frontend/biome.json` 格式与静态检查 | `npx tsc --noEmit` 或 `npx biome check` 失败 |
| **G5** | **架构守护测试（`arch_guard`）** | 集成进 `cargo test`（同时提供 `scripts/arch_guard.sh`）：自动扫描 `crates/selection-core`、`crates/platform-spi`、`crates/selection-store` 及 `frontend/src/{contracts,clients,components/selection}`：<br/>① 核心域禁止出现 `ozon` / `maozi` / `rub` 等平台标识符；<br/>② 新模块禁止出现 `serde_json::Value` 业务返回、`OnceLock/LazyLock` 可变全局单例、`where_sql`、`INSERT OR REPLACE`；<br/>③ 前端新目录禁止 `.js/.jsx`，且禁止出现利润/税率硬编码公式 | `cargo test --workspace` 直接红灯 |
| **G6** | **`.githooks/pre-commit`** | 提交前自动触发快速卡点（`cargo fmt --check` + `arch_guard` + 变更区 `clippy` + `tsc --noEmit` + `biome check`），通过 `scripts/install-hooks.sh` 一键启用 | 违规代码无法 `git commit` |

### 8.3 首批 ADR（Phase 0 落盘清单）
- `ADR-0001-cargo-workspace-ddd-isolation.md`：采用 `server/` 根 Cargo Workspace 物理隔离核心域（兼顾打包脚本兼容）。
- `ADR-0002-incremental-typescript-and-biome.md`：更新原纯 JS 约束——存量 `.jsx` 冻结维护，新模块与 API 契约强制 TypeScript 严格模式 + Biome。
- `ADR-0003-database-port-isolation-before-sqlx.md`：先通过强类型 Repository Trait + ANSI SQL + 编号迁移实现可切换边界，规避同进程双 `libsqlite3-sys` 冲突。
- `ADR-0004-declarative-selection-policy.md`：声明式 JSON Schema 策略包 + Rust Trait 插件注册表替代硬编码档位枚举。
- `ADR-0005-multi-agent-governance-guardrails.md`：`AGENTS.md` 单一规范源 + 6 道机械门禁治理策略。
- `ADR-0006-thin-frontend-and-erp-context-expansion.md`：严格前后端分离「瘦前端」商业化铁律 + SaaS ERP 运营模块 ISP 细粒度端口横向扩展规范。
- `ADR-0007-pragmatic-modular-monolith-fcis-and-vertical-slices.md`：务实模块化单体定型——纯函数计算内核（FCIS）+ 平台适配器 + 强类型仓储 + 垂直切片 + 持久化作业与 Schema-First 演进（明确不采用重型 DDD 分层套娃，也不过早微服务化）。

### 8.4 严格前后端分离与「瘦前端（Thin Client）」商业化铁律

商业化 SaaS 产品的核心壁垒、计费边界、权限控制与策略资产必须100% 沉淀在后端，**前端只作为“操作与展示终端”存在**：

1. **禁止业务公式下沉前端**：严禁在前端出现利润/佣金/VAT/汇损/运费公式、选品准入门槛判定、蓝海评分计算、订单拆合规则或广告调价算法。前端所需的一切计算数值、状态徽章、预警标签（如 `deal_price`、`breakeven_price`、`expected_profit`、`pricing_warnings`）一律由后端 API 直接计算返回，前端只做格式化显示。
2. **禁止前端直连三方业务 API**：前端不得直接请求 Ozon、1688、拼多多、第三方选品插件或大模型接口；所有外部交互必须经后端统一网关转发与鉴权，确保多租户计费、审计与风控收口。
3. **禁止前端持久化业务策略真值**：策略包校验、合并覆盖、版本快照全部由后端完成，前端仅做表单收集与受控预览。
4. **存量轻微技术债登记**：现存 [frontend/src/ui.jsx](../frontend/src/ui.jsx#L44-L52) 中的 `moneyBoth2(cny, rate, profit_margin)` 存在 `cny * profit_margin` 的前端衍生乘法，待 Phase 1/2 后端在商品响应中直接下发 `profit_amount_cny` 后迁移清理；其余新开发功能从 Phase 0 起通过 `arch_guard` 严防任何业务公式进入前端。

---

## 9. 渐进式绞杀路线图（12 个月演进视角）

| 里程碑 | 阶段目标 | 业务交付 | 架构跃迁 |
| :--- | :--- | :--- | :--- |
| **Phase 0（治理与骨架 · ✅ 已完成）** | 建好护城河，锁死漂移 | 无业务中断 | Cargo Workspace 3 新 Crate、`AGENTS.md` + 指针、`rustfmt/clippy/deny`、TS/Biome、`arch_guard`、`.githooks`、6 份 ADR（提交 `b8cce4aa`） |
| **Phase 1（内核与适配器 · ✅ 已完成）** | P0/P1 核心去幻觉与 Ozon 适配器落地 | `deal_price`、策略引擎、两段门禁接入 `AI采集`、修复 3 个口径 Bug | `platform-spi` + `selection-core`（FCIS 纯核）+ `selection-store`（0001 迁移）+ `ozon_russia` 适配器（提交 `ebba2b18`） |
| **Phase 2～4（UI / 策略 / 蓝海与捞回 · 📋 工单就绪）** | 完成前端改版、策略管理、5 维蓝海评分与人工捞回闭环 | 双口径采集箱、策略导入导出、Tasks 极简重构、漏斗与捞回 | 按 [Phase 2～4 开发计划与工单](./选品系统v2-Phase2至Phase4开发计划与工单.md) 与 `ADR-0007` 分治执行 |
| **Phase 5（多平台首扩）** | 接入第二个平台（如 Wildberries 或 TikTok Shop） | 新平台选品上线 | 仅新增对应 `Connector` + `IntelProvider` + `FeeEngine` + 官方策略 JSON，验证核心域零改动 |
| **Phase 6（持久层、作业与租户升级）** | 上云与多用户商业化 | 注册登录、多工作空间、策略市场、云端同步 | `selection-store` 开启 `sqlx-postgres`，升级持久化作业队列与 Schema-First 契约，拆出边缘采集 Agent |
