# ADR-0005：跨智能体协作单一规范源与 6 道机械门禁

- **状态**：已采纳（Accepted）
- **日期**：2026-12-16
- **关联蓝图**：[系统演进架构蓝图-DDD与平台化演进指南.md](../系统演进架构蓝图-DDD与平台化演进指南.md#L370-L400)

## 背景与问题
1. 团队同时使用多种 AI Coding Agent（Antigravity、Claude Code、Codex、Cursor、CodeBuddy 等）。不同工具默认读取的规则文件不同（`GEMINI.md`、`CLAUDE.md`、`AGENTS.md`、`.cursor/rules/`），极易因某份文件更新滞后产生规范冲突。
2. 仅依赖“自然语言约定”无法阻止不同智能体在长会话后期把基础设施、裸 `Value`、平台硬编码或业务公式塞回核心域/前端。

## 决策
建立 **「单一规范源 + 6 道机械 CI 门禁」**：
1. 仓库根目录 **`AGENTS.md`** 作为唯一权威架构与开发规范事实源；`CLAUDE.md`、`GEMINI.md`、`.cursor/rules/00-architecture.mdc` 仅保留面向对应工具的薄指针入口，强制引导读取 `AGENTS.md` 与架构蓝图。
2. 落盘不可变决策日志 `docs/adr/ADR-XXXX-*.md`，防止后续智能体在不知情下“反向重构回老路”。
3. 通过 6 道机械门禁把守红线：`G1 Cargo Workspace 依赖隔离`、`G2 rustfmt + clippy`、`G3 cargo-deny + udeps/machete`、`G4 前端严格 TS + Biome`、`G5 cargo test --test arch_guard 架构守护测试`、`G6 .githooks/pre-commit 提交前卡点`。

## 后果与约束
- **正向后果**：无论切换何种 AI 智能体或人类工程师接手，任何违反边界、类型、格式与分层约束的修改在本地编译/测试/提交阶段即被自动化拦截。
- **约束**：后续如调整全局编码或架构规则，只允许更新 `AGENTS.md` 并追加新的 ADR，严禁在其他指针文件内各自维护分叉规范。

## 校验方式
- `bash scripts/check_all.sh` 与 `cargo test --test arch_guard`。
