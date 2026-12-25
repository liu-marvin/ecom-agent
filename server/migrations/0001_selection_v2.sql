-- 选品优化 v2 核心隔离表（ANSI 兼容 SQL，多租户内建）。
-- 说明：仅在新增表中引入 `tenant_id` / `workspace_id`，不动历史存量业务表数据。

CREATE TABLE IF NOT EXISTS selection_policies (
  id TEXT PRIMARY KEY,
  tenant_id TEXT NOT NULL DEFAULT 'local',
  workspace_id TEXT NOT NULL DEFAULT 'default',
  platform TEXT NOT NULL DEFAULT 'ozon',
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  schema_version TEXT NOT NULL DEFAULT '1.0',
  is_builtin INTEGER NOT NULL DEFAULT 0,
  policy_json TEXT NOT NULL,
  created_by TEXT NOT NULL DEFAULT 'owner',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sel_pol_tenant_platform
  ON selection_policies(tenant_id, workspace_id, platform);

CREATE TABLE IF NOT EXISTS selection_rejections (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  tenant_id TEXT NOT NULL DEFAULT 'local',
  workspace_id TEXT NOT NULL DEFAULT 'default',
  platform TEXT NOT NULL DEFAULT 'ozon',
  currency TEXT NOT NULL DEFAULT 'RUB',
  task_id INTEGER NOT NULL,
  task_name TEXT NOT NULL DEFAULT '',
  item_id TEXT NOT NULL,
  title TEXT NOT NULL DEFAULT '',
  image TEXT NOT NULL DEFAULT '',
  item_url TEXT NOT NULL DEFAULT '',
  category_name TEXT NOT NULL DEFAULT '',
  stage TEXT NOT NULL,
  reject_code TEXT NOT NULL,
  reject_reason TEXT NOT NULL,
  listing_price_amount TEXT NOT NULL DEFAULT '0',
  deal_price_amount TEXT,
  deal_price_cny TEXT,
  deal_price_source TEXT NOT NULL DEFAULT '',
  breakeven_price_cny TEXT,
  expected_margin_at_deal TEXT,
  hypothetical_margin TEXT,
  monthly_sales INTEGER NOT NULL DEFAULT 0,
  monthly_sales_amount TEXT NOT NULL DEFAULT '0',
  competition_count INTEGER NOT NULL DEFAULT 0,
  return_cancel_rate TEXT,
  weight_g INTEGER,
  blue_ocean_score TEXT,
  blue_ocean_grade TEXT NOT NULL DEFAULT '',
  blue_ocean_detail_json TEXT NOT NULL DEFAULT '{}',
  snapshot_json TEXT NOT NULL DEFAULT '{}',
  best_source_json TEXT NOT NULL DEFAULT '{}',
  overridden INTEGER NOT NULL DEFAULT 0,
  override_reason TEXT NOT NULL DEFAULT '',
  overridden_by TEXT NOT NULL DEFAULT '',
  overridden_at TEXT NOT NULL DEFAULT '',
  rescued_product_id INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_sel_rej_tenant_task_item
  ON selection_rejections(tenant_id, workspace_id, task_id, item_id);

CREATE INDEX IF NOT EXISTS idx_sel_rej_task_stage
  ON selection_rejections(tenant_id, workspace_id, task_id, stage, overridden);
