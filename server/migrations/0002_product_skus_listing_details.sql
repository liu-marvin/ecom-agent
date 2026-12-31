-- R3 多 SKU 结构化表 + 平台详情扩展表（ANSI 兼容 SQL，多租户内建）。
-- 纪律（ADR-0003）：
-- 1. ANSI 兼容子集，禁止 INSERT OR REPLACE / INSERT OR IGNORE / datetime('now', 'localtime')。
-- 2. 所有新业务表必须包含 tenant_id / workspace_id。
-- 3. 时间统一存 UTC RFC3339 字符串。

-- product_skus：每个 Ozon 变体（offer）一行，可按 (product_id, sku_id) 查询/比价。
-- 对应 ProductSkuRepository（persistence/repositories/product_sku_repository.rs）。
CREATE TABLE IF NOT EXISTS product_skus (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id INTEGER NOT NULL,
  sku_id TEXT,
  sku_name TEXT,
  barcode TEXT,
  image TEXT,
  images TEXT,
  purchase_price REAL,
  price REAL,
  old_price REAL,
  color_name TEXT,
  color TEXT,
  size TEXT,
  weight_g REAL,
  length_mm REAL,
  width_mm REAL,
  height_mm REAL,
  stock INTEGER,
  attributes TEXT,
  sort_order INTEGER DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  tenant_id TEXT NOT NULL DEFAULT 'local',
  workspace_id TEXT NOT NULL DEFAULT 'default'
);

CREATE INDEX IF NOT EXISTS idx_product_skus_product ON product_skus(product_id);

-- listing_details：平台相关详情按 (product_id, platform) 唯一挂接。
-- 对应 ListingDetailRepository（persistence/repositories/listing_detail_repository.rs）。
CREATE TABLE IF NOT EXISTS listing_details (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  product_id INTEGER NOT NULL,
  platform TEXT NOT NULL,
  data TEXT NOT NULL DEFAULT '{}',
  raw TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  tenant_id TEXT NOT NULL DEFAULT 'local',
  workspace_id TEXT NOT NULL DEFAULT 'default',
  UNIQUE(product_id, platform)
);

CREATE INDEX IF NOT EXISTS idx_listing_details_product ON listing_details(product_id);
