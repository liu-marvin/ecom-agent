-- collected_products 补充 type_id 列（ANSI 兼容 SQL）。
-- pdp_field_service/mod.rs 查询 collected_products.type_id 做类目匹配；
-- 旧库升级时通过此迁移补齐，避免 "no such column: type_id" 导致详情页加载失败。
ALTER TABLE collected_products ADD COLUMN type_id INTEGER DEFAULT 0;
