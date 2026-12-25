# CLAUDE.md

> **权威规范指针**：本仓库的唯一权威架构规范与 AI 协作宪法位于根目录 [AGENTS.md](./AGENTS.md)。

在修改任何代码、新建文件或执行重构前，**必须先阅读并严格遵守**：
1. [AGENTS.md](./AGENTS.md) — 唯一权威开发规范、依赖红线、瘦前端铁律与验证命令
2. [docs/系统演进架构蓝图-DDD与平台化演进指南.md](./docs/系统演进架构蓝图-DDD与平台化演进指南.md) — 模块边界、Cargo Workspace 拓扑与务实模块化单体演进路线（明确不采用 DDD 套娃）
3. [docs/adr/](./docs/adr/) — 不可违背的架构决策记录（ADR）

### 高频防踩坑红线速查
- **物理隔离**：`server/crates/platform-spi` 与 `server/crates/selection-core` 零 I/O，禁止引入 DB/HTTP/框架/Ozon 硬编码，禁止 `serde_json::Value` 与全局单例。
- **瘦前端**：所有新增前端文件必须用 `.ts` / `.tsx`（零 `any`、零 `!`），且**严禁包含利润公式、策略判定或直连三方业务 API**。
- **持久层**：新仓储必须带 `&self` Trait + 强类型 Filter + ANSI SQL + `tenant_id`/`workspace_id` + 写入 `server/migrations/`。
- **交付门禁**：修改后提交前必须执行 `bash scripts/check_all.sh`（包含 `cargo test --test arch_guard`、`tsc --noEmit`、`biome check` 等）。
