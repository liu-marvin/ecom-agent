-- 选品演进架构编号迁移基线标记（Phase 0 占位）。
-- 纪律（ADR-0003）：
-- 1. 本目录所有 SQL 必须严格遵循 ANSI 兼容子集，禁止 INSERT OR REPLACE / INSERT OR IGNORE / datetime('now', 'localtime')。
-- 2. 所有新业务表必须包含 tenant_id TEXT NOT NULL DEFAULT 'local' 与 workspace_id TEXT NOT NULL DEFAULT 'default'。
-- 3. 金额统一存 NUMERIC / TEXT Decimal 规范串，时间统一存 UTC RFC3339 字符串。

SELECT 1;
