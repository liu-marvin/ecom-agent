# ADR-0002：前端增量 TypeScript 严格模式与 Biome 静态门禁

- **状态**：已采纳（Accepted，替代原 `GEMINI.md` 中的“全仓保持纯 JS/JSX”旧约定）
- **日期**：2026-12-16
- **关联蓝图**：[系统演进架构蓝图-DDD与平台化演进指南.md](../系统演进架构蓝图-DDD与平台化演进指南.md#L389-L395)

## 背景与问题
1. 存量前端（`frontend/src/views/Collection.jsx` 2,233 行、`ProductEditor.jsx` 4,135 行等）为纯 JavaScript/JSX，无类型检查与前后端契约校验，后端字段变更极易导致前端静默显示 `undefined` 或隐式 `NaN`。
2. 直接把数万行存量 `.jsx` 一次性改写为 `.tsx` 风险极高，会阻塞日常业务交付。

## 决策
采用 **增量 TypeScript + Biome 机械门禁** 策略：
1. 在 `frontend/tsconfig.json` 中开启 `strict: true`、`noUncheckedIndexedAccess: true`、`allowJs: true`、`checkJs: false`、`noEmit: true`，保持 Vite 正常构建，**存量 `.jsx`/`.js` 维持原样不报错**。
2. 所有新增前端目录（`frontend/src/contracts/`、`frontend/src/clients/`、`frontend/src/components/selection/` 以及未来新增业务模块目录）**强制使用 `.ts` / `.tsx`**，严禁 `any` 与非空断言 `!`。
3. 引入 `Biome`（`frontend/biome.json`），对所有 `.ts`/`.tsx` 新模块强制执行格式化与静态规则校验（`noExplicitAny: "error"`、`noNonNullAssertion: "error"`）。

## 后果与约束
- **正向后果**：零破坏存量页面，同时为全部新业务建立严格前后端 DTO 类型契约与自动化校验防线。
- **代价**：新增开发依赖 `typescript`、`@types/react`、`@types/react-dom`、`@biomejs/biome`（仅 devDependencies，不影响生产包运行时依赖）。

## 校验方式
- `cd frontend && npm run typecheck && npm run lint && npm run build`
- `cargo test --test arch_guard` 扫描新增前端目录，禁止出现 `.js` / `.jsx` 文件。
