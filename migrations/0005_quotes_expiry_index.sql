-- =============================================================================
-- B2B 采购商城 · 迁移 0005：报价过期扫描索引（评审 N6）
--
-- 为什么新增而不是改 0004：
--   0004 已合并进 main 并冻结（AGENTS.md §5），变更走新迁移；本文件序号 0005。
--
-- 内容：
--   quotes (expires_at, status) 索引。报价过期口径是「时间到点 → QUOTE_EXPIRED」
--   （D-10），后续按 `expires_at <= now() AND status = 'open'` 扫描过期报价、
--   以及后台按状态统计时都走这条索引；0001 只有 (customer_id, created_at)，
--   过期扫描会退化为全表扫描。
--
-- 不变式：
--   - 只加索引，不动列、不动数据、不动已有索引；
--   - 幂等：`IF NOT EXISTS`，重复执行不报错（执行器另有 schema_migrations 去重）。
--
-- 执行方式：b2b-migrate（文件自带事务包裹，失败整体回滚）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

CREATE INDEX IF NOT EXISTS ix_quotes_expiry ON quotes (expires_at, status);

COMMENT ON INDEX ix_quotes_expiry IS
  '报价过期扫描：WHERE expires_at <= now() AND status = ''open''（D-10）；评审 N6';

COMMIT;
