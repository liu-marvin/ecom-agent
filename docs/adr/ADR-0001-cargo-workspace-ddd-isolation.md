# ADR-0001：采用 `server/` 根 Cargo Workspace 实现 DDD 核心域物理编译隔离

- **状态**：已采纳（Accepted）
- **日期**：2026-12-16
- **关联蓝图**：[系统演进架构蓝图-DDD与平台化演进指南.md](../系统演进架构蓝图-DDD与平台化演进指南.md#L108-L154)

## 背景与问题
1. 存量系统所有后端代码混杂在单一 crate `server/` 内，`domain`、`application`、`persistence`、`collectors` 之间缺乏编译器级依赖约束，极易退化为循环依赖和跨层直调（例如 `application` 直接写 `rusqlite` SQL，Ozon 硬编码渗透全栈）。
2. 在多 AI 智能体协同开发场景下，仅靠文档要求“不要在领域层引入数据库或 HTTP 依赖”约束力极弱。
3. 同时，仓库既有的构建与部署脚本（`build-app.sh`、`deploy_fast.sh`、`src-tauri`）强依赖在 `server/` 目录执行 `cargo build --release` 并产出 `server/target/release/ai-tool-server`。

## 决策
将 `server/Cargo.toml` 升级为 **Cargo Workspace** 根（`resolver = "2"`），主包 `.`（`ai-product-tool-server`）保持为唯一的应用装配壳与遗留宿主，并在 `server/crates/` 下拆分独立子 Crate：
1. `crates/platform-spi`：平台无关最小共享契约（`Money`、`Currency`、`ExecutionContext`、`MarketSnapshot`、细粒度业务 SPI Trait）。
2. `crates/selection-core`：选品核心领域逻辑（纯无状态/聚合逻辑，零 I/O）。
3. `crates/selection-store`：强类型仓储实现与 ANSI 编号迁移执行器。

依赖方向强制单向：`server` → `selection-core` / `selection-store` / `platform-spi`；`selection-store` → `selection-core` + `platform-spi`；`selection-core` → `platform-spi`。

## 后果与约束
- **正向后果**：任何智能体若试图在 `platform-spi` 或 `selection-core` 中引入 `rusqlite`、`sqlx`、`axum`、`reqwest` 或 `tokio`，会直接被 Cargo 编译阻断；同时 `server/target/release/ai-tool-server` 产物路径 100% 不变，打包部署脚本零破坏。
- **渐进演进约束**：主包暂不强制开启严苛 workspace lint，保证存量业务迭代不被阻塞；3 个新 Crate 强制开启 `[lints] workspace = true`。

## 校验方式
- `cd server && cargo check --workspace --all-targets`
- `cargo test --test arch_guard` 校验纯核心 Crate 的 `Cargo.toml` 不含基础设施依赖。
