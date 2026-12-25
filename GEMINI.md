# GEMINI.md — Gemini / Antigravity 入口指针

> **重要声明**：自 2026-12-16 起，本仓库的**唯一权威 AI 协作规范与工程宪法**已统一收口至根目录 [**AGENTS.md**](./AGENTS.md) 与架构蓝图 [**docs/系统演进架构蓝图-DDD与平台化演进指南.md**](./docs/系统演进架构蓝图-DDD与平台化演进指南.md)。  
> 请务必优先阅读 `AGENTS.md` 与 [docs/adr/](./docs/adr/) 中的全部架构决策记录，避免沿用已淘汰的「单 Crate」或「全仓纯 JS」旧约定。

---

## 与旧版 GEMINI.md 的关键演进变更速查（以 `AGENTS.md` 为准）

1. **后端 Workspace 隔离（ADR-0001）**：`server/Cargo.toml` 已升级为 Cargo Workspace 根；新增纯函数核心与多平台 SPI 必须落位于 `server/crates/{platform-spi,selection-core,selection-store}`，并严格遵守单向依赖与零平台/零 I/O 约束（采用务实模块化单体，不搞重型 DDD 分层套娃）。
2. **前端增量 TypeScript + Biome（ADR-0002）**：存量 `frontend/src/views/*.jsx` 等旧文件维持 JS 局部维护；**所有新增前端契约、API 客户端与业务组件目录（`src/contracts/`、`src/clients/`、`src/components/selection/` 等）强制使用 `.ts` / `.tsx`（严格模式，禁 `any`、禁 `!`）与 Biome 检查**。
3. **严格瘦前端铁律（ADR-0006）**：前端禁止包含任何利润/定价/VAT/策略公式或直连三方接口，全部业务运算收口后端。
4. **持久层演进纪律（ADR-0003）**：新表全部编号写入 `server/migrations/`（自带 `tenant_id`、`workspace_id`、ANSI SQL），禁止再往 `server/src/db/mod.rs` 塞新表。

---

## 高频运行、测试、部署与安全命令速查

```bash
# 全量机械门禁验证（提交前必跑）
bash scripts/check_all.sh

# 架构守护测试（验证依赖边界、无平台泄漏、无全局单例、瘦前端）
bash scripts/arch_guard.sh

# 开发态启动
cd server && cargo run --bin ai-tool-server
cd frontend && npm run dev

# 桌面端打包与部署（修改前后端后必须同步 /Applications/AI选品工具.app 并 Cmd+Q 重开）
cd frontend && npm run build
cd server && cargo build --release --bin ai-tool-server
bash deploy_fast.sh
```

**安全边界提醒**：
- 严禁读取或提交 `.env`、`server/data/config.json`、`data/app.db` 凭据，及 `server/tmp/run.log`、`.DS_Store`；
- 严禁破坏 `egress::enforce_direct_egress()` 或重新开启 `reqwest` 的 `system-proxy` / `macos-system-configuration`；
- 修改 `server/shared/js/*.js` 后必须重编 Rust 后端（`include_str!` 内联）；
- 不可删除 `archived/electron-app`（采集驱动仍实际依赖）。
