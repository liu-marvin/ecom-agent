# AGENTS.md — 权威 AI 协作规范与工程架构宪法

> **唯一事实来源（SSOT）声明**：本文档是本仓库面向所有人类开发者与 AI Coding Agents（Antigravity / Gemini CLI / Claude Code / Codex / Cursor / CodeBuddy 等）的**唯一权威研发规范**。`CLAUDE.md`、`GEMINI.md`、`.cursor/rules/*` 均为指向本文档的薄指针。任何规则冲突一律以本文档及 [架构演进蓝图](./docs/系统演进架构蓝图-DDD与平台化演进指南.md)、[ADR 决策日志](./docs/adr/) 与 [Phase 2～4 开发计划与工单](./docs/选品系统v2-Phase2至Phase4开发计划与工单.md) 为准。

---

## 1. 仓库定位与渐进演进原则

`ai-product-tool`（桌面应用名称：**AI选品工具**）正在从单机本地 Ozon 选品与刊登工具，按 **「模块化单体（Modular Monolith） + 绞杀者模式（Strangler Fig）」** 稳步演进为支持**多平台（Ozon / Wildberries / Yandex / TikTok Shop / Noon）、多租户 SaaS 用户系统、全链路跨境 ERP 运营（选品 / 店铺 / 订单 / 物流 / 售后 / 广告）与可切换关系型数据库（SQLite ↔ PostgreSQL）** 的商业化产品。

**核心演进铁律（必读）**：
1. **分批渐进，禁止停产推倒重写**：日常业务功能（Ozon 采集、1688/拼多多找源、编辑与刊登等）必须稳定可交付；存量代码保持增量局部维护，禁止顺手全量格式化或推倒重写无关大文件。
2. **新功能按终局架构落地**：从选品 v2 起，所有新增核心业务域与平台能力必须落入 `server/crates/` 物理隔离 Crate 与 `frontend/src/{contracts,clients,components/selection}` 严格 TypeScript 模块，绝不再向旧“大泥球”宽表和巨型文件堆砌耦合代码。
3. **务实模块化单体原则（[ADR-0007](./docs/adr/ADR-0007-pragmatic-modular-monolith-fcis-and-vertical-slices.md)）**：**本项目明确不采用 DDD（不做聚合根、领域事件总线、限界上下文等重型 DDD 概念与分层套娃）**，采用「**模块化单体 + 垂直切片 + FCIS（纯函数核心/命令式外壳）+ 轻量读路径**」。复杂规则/计算/状态机以无副作用纯函数形式落入 `*-core` Crate；列表分页、漏斗统计、导出与简单配置走轻量强类型读路径，**严禁为简单 CRUD 硬造 5 层套娃抽象，严禁过早拆微服务**。
4. **语言规范**：全程使用**简体中文**编写代码注释、文档、日志、报错提示与架构说明（专有名词、代码标识符除外）。

---

## 2. 技术栈与 Cargo Workspace 目录边界

### 2.1 后端 Rust Workspace（`server/Cargo.toml` 为 Workspace 根）

| 包 / 目录 | 角色边界 | 硬性依赖与禁令（由编译器 + `arch_guard` 强制守护） |
| :--- | :--- | :--- |
| `server/crates/platform-spi` | **共享最小契约与多平台 SPI** | **零 I/O**。仅允许 `serde`、`rust_decimal`、`chrono`、`thiserror`、`async-trait`。承载 `Money`、`Currency`、`PlatformId`、`ExecutionContext`、`MarketSnapshot` 及选品/ERP 细粒度 ISP 端口。**物理禁引 DB/HTTP/框架/具体平台** |
| `server/crates/selection-core` | **选品纯函数计算内核** | **零 I/O、零平台硬编码**。仅可依赖 `platform-spi` 与纯计算库。严禁出现 `ozon`、`maozi`、`wildberries`、`tiktok`、`noon`、`yandex`；严禁 `serde_json::Value` 充当业务字段或返回值；严禁任何全局静态单例 |
| `server/crates/selection-store` | **强类型仓储适配器与编号迁移** | 实现 `selection-core` 定义的 `&self` Repository Trait。严守 ANSI SQL 子集与 `server/migrations/` 编号迁移。**禁用 `INSERT OR REPLACE` / `INSERT OR IGNORE` / `localtime` / `where_sql` / 返回 `Value` / `db::db()` 单例** |
| `server/src/adapters/` | **平台适配层（Translator / FeeEngine）** | 外部平台/第三方插件（如 `ozon_russia` + 毛子）与 `platform-spi` 之间的唯一翻译边界 |
| `server/src/api/` | **Axum 网关层** | 只做路由、提取 `State<AppState>` + `ExecutionContext`、请求验证与响应装配。**严禁写业务逻辑或直接执行 SQL** |
| `server/src/lib.rs`<br>`server/src/application/`<br>`server/src/db/` 等 | **遗留宿主与装配壳** | 保留 `server/target/release/ai-tool-server` 输出路径以兼容 `build-app.sh` / `deploy_fast.sh`。存量 `server/src/**` 通过 `adapters` 桥接新核心，逐步绞杀收敛 |
| `src-tauri/` | **桌面外壳** | 仅负责窗口宿主、进程守护、数据目录重定向、清理代理环境变量与 `/api/health` 探测。严禁编写业务逻辑 |

### 2.2 前端技术栈（存量冻结 + 增量严格 TypeScript + Biome）

| 目录 | 技术栈 | 硬性规则 |
| :--- | :--- | :--- |
| `frontend/src/contracts/`<br>`frontend/src/clients/`<br>`frontend/src/components/selection/`<br>及所有**新增**功能模块 | **React 18 + 严格 TypeScript（`.ts` / `.tsx`）+ Biome** | **严禁使用 `.js`/`.jsx`**；`tsconfig.json` 开启 `strict: true` 与 `noUncheckedIndexedAccess: true`；**严禁 `any`、严禁非空断言 `!`**；必须通过 `npm run typecheck && npm run lint` |
| `frontend/src/views/*.jsx`<br>`frontend/src/api.js` 等存量文件 | **存量 React JSX** | 仅做最小局部集成（挂载新 TS 组件/调用新 client），保持 `allowJs: true` 正常编译，禁止顺手重写万行旧视图 |

---

## 3. 不可违背的架构红线（所有智能体通用铁律）

### 3.1 严格前后端分离与「瘦前端（Thin Client）」商业化铁律（ADR-0006）
- 前端**只允许包含**：UI 渲染、本地交互状态、表单基础格式校验、展示格式化、后端 API 调用。
- 前端**绝对禁止包含**：任何利润/佣金/VAT/汇损/物流公式、选品准入/蓝海分级判定、订单拆合或广告调价规则、直连 Ozon/1688/PDD/LLM 的三方业务请求。一切计算与业务决策结果必须由后端计算下发。

### 3.2 多平台 & 多 ERP 运营模块扩展纪律（ADR-0006）
- 未来新增 **店铺数据、订单管理、物流跟踪、售后维护、广告策略** 等 SaaS ERP 模块，必须按接口隔离原则（ISP）在 `platform-spi` 定义细粒度能力 Trait，并以独立模块对（`crates/<ctx>-core` + `crates/<ctx>-store`）通过标准化事件/接口异步协同横向挂载，**绝不允许侵入 `selection-core` 或耦合别国私有表**。
- 新业务接口涉及金额一律使用 **`Money(rust_decimal::Decimal, Currency)`**，严禁用裸 `f64` 混算不同币种。

### 3.3 多租户与全局状态禁令
- 所有新 API Handler、新 Service 与新 Repository 方法必须透传 **`&ExecutionContext { tenant_id, workspace_id, user_id, request_id }`**（单机桌面版由中间件默认注入 `local / default / owner`）。
- 所有新数据库表必须自带 `tenant_id TEXT NOT NULL DEFAULT 'local'` 与 `workspace_id TEXT NOT NULL DEFAULT 'default'`，且查询/更新必须过滤租户。
- **严禁在新 Crate 与新模块中新增进程级全局可变单例**（`OnceLock` / `LazyLock` / `lazy_static` / `static Mutex` / `static Atomic`）；状态与连接统一通过 `AppState` 依赖注入。

### 3.4 持久层与 SQL 可迁移纪律（ADR-0003）
- Repository Trait 必须带 `&self`、接受强类型 Filter/Page 结构体（禁传 `where_sql` / `order_by` 字符串）、返回强类型领域模型 `Result<T, StoreError>`（禁返 `serde_json::Value`、禁吞错误）。
- SQL 严守 ANSI 兼容子集：UPSERT 用 `ON CONFLICT(...) DO UPDATE`；时间用应用层生成 UTC RFC3339 字符串；JSON 列命名为 `*_json`；新迁移脚本编号放入 `server/migrations/`，严禁再向 `server/src/db/mod.rs` 塞新表。

### 3.5 代码粒度与 Rust / 安全工程红线
- **代码粒度**：新写单文件尽量 **≤ 300 行**，单函数尽量 **≤ 50 行**（`clippy.toml` 设 `too-many-lines-threshold = 60`）；新 Crate 生产代码**严禁 `.unwrap()` / `.expect()` / `panic!()`**。
- **严禁接触敏感凭据**：绝不读取、输出、硬编码或提交 `.env`、`server/data/config.json`、`data/app.db` 中的任何真实 API Key、Ozon/1688/PDD Cookie 或账号密码。
- **严禁破坏强制直连策略**：保持 `src-tauri/src/main.rs` 和 `server/src/egress.rs::enforce_direct_egress()` 对代理环境变量的入口清理；**严禁**在 `server/Cargo.toml` 为 `reqwest` 开启 `system-proxy` / `macos-system-configuration` 特性。
- **修改探针 JS 后必须重编后端**：`server/shared/js/*.js` 通过 `include_str!` 编译期内联至 Rust，仅改 JS 不重编 `ai-tool-server` 不会生效。
- **勿删 `archived/electron-app`**：当前 `collection_orchestrator`、`electron_driver`、`pdd_source_collector` 等仍实际依赖 Electron 采集驱动，擅自删除或破坏 stdio JSON-RPC 协议将导致采集不可用。
- **桌面端部署避坑**：仅跑 `build-app.sh` 不会替换 `/Applications/AI选品工具.app`；修改代码后必须依次构建 `frontend/dist` 与 `server/target/release/ai-tool-server`，再执行 `bash deploy_fast.sh` 并 `Cmd+Q` 完全退出重开 App。
- **保持仓库洁净**：严禁提交 `server/tmp/run.log`、临时导出文件、`.DS_Store` 或构建二进制；新表单元测试必须先设置临时 `DATA_DIR` / 内存库，严禁触碰本地运行库。

---

## 4. 验证与机械门禁命令（交付前必跑）

仓库配置了 `.githooks/pre-commit`（执行 `bash scripts/install-hooks.sh` 启用）与全量自检脚本：

```bash
# 一键运行全部机械门禁（G1 Workspace + G2 fmt/clippy + G3 deny/udeps + G4 前端 TS/Biome/单测/构建 + G5 全量测试含 arch_guard）
bash scripts/check_all.sh

# 单独运行架构守护测试（验证无跨层依赖、无平台泄漏、无裸 Value、无全局单例、瘦前端边界）
bash scripts/arch_guard.sh

# 分项常用命令
cd server && cargo fmt --all -- --check
cd server && cargo check --workspace --all-targets
cd server && cargo test --workspace
cd frontend && npm run typecheck && npm run lint && npm run test:unit && npm run build
node --test server/shared/js/test/*.test.js
```
