-- =============================================================================
-- B2B 采购商城 · 迁移 0002：M0 ② 会话 / ③ 权限组四维 / ⑥ 登录失败限频
--
-- 为什么新增而不是改 0001：
--   0001 已按「已合并迁移不得修改」口径冻结（AGENTS.md §5），本轮只做增量演进。
--
-- 内容：
--   1) sessions.auth_version —— 登录时把身份授权版本快照进会话；
--      每个请求与 principal_auth_version 比对，展平后不一致即判旧会话失效（ADR-003 D1/D6）。
--      ADR 里这份快照存在进程内缓存，M0 没有缓存层，落库等价且可测。
--   2) permission_groups.permissions —— 「角色 / 权限」维；四维数据范围沿用 0001 的列，
--      「仓库 / 业务员 / 客户归属 / 时间范围」缺一不可（C21、U35）。
--   3) rate_limit_counters —— 登录失败限频的 PG 固定窗口计数（ADR-002 D2/D5/D6）。
--      限流判定必须单独提交，不得与业务事务共用（ADR-002 P1/D3）。
--      M0 只按账号维度计数；来源 IP 维度未接线（需求来源不可信，见 README 已知偏差）。
--   4) idempotency_keys.actor_identity_id —— 幂等键按操作者隔离（评审 N2）：
--      唯一键从 (scope, key) 改为 (scope, key, actor_identity_id)，
--      A 的键被 B 复用时 B 拿不到 A 的响应；过期行按 actor 清理。
--
-- 执行方式：b2b-migrate（自带事务包裹的迁移文件，失败整体回滚）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- -----------------------------------------------------------------------------
-- 1. 会话授权版本快照（ADR-003 D6：撤销/停用/改权限共用同一套版本机制）
-- -----------------------------------------------------------------------------
ALTER TABLE sessions
  ADD COLUMN auth_version bigint NOT NULL DEFAULT 1 CHECK (auth_version > 0);

COMMENT ON COLUMN sessions.auth_version IS
  '登录时快照的 principal_auth_version.auth_version；每请求比对，不一致即旧会话失效';

-- -----------------------------------------------------------------------------
-- 2. 权限组授权项（角色维度 = 权限组；数据范围四维沿用 0001 的列）
--    取值集合由代码侧 PERMISSION_CODES 校验，库层不写死枚举，避免 M1 增项就要改迁移。
-- -----------------------------------------------------------------------------
ALTER TABLE permission_groups
  ADD COLUMN permissions text[] NOT NULL DEFAULT '{}';

COMMENT ON COLUMN permission_groups.permissions IS
  '授权项编码，如 order.approve / refund.execute / export.execute；空数组 = 无任何操作权限';

-- -----------------------------------------------------------------------------
-- 3. 登录失败限频计数（固定窗口 60s，键 = (subject, action, window_start)）
--    M0 subject 只用「登录名」（写成 login:<name>）；来源 IP 维度待网关注入可信 XFF 后接线。
-- -----------------------------------------------------------------------------
CREATE TABLE rate_limit_counters (
  subject      text NOT NULL,
  action       text NOT NULL,
  window_start timestamptz NOT NULL,
  hits         integer NOT NULL CHECK (hits > 0),
  PRIMARY KEY (subject, action, window_start)
);

CREATE INDEX ix_rate_limit_window_start ON rate_limit_counters (window_start);

-- 运行账号需要读写计数；只读账号仅用于排障。
GRANT SELECT, INSERT, UPDATE, DELETE ON rate_limit_counters TO b2b_app;
GRANT SELECT ON rate_limit_counters TO b2b_ro;

-- -----------------------------------------------------------------------------
-- 4. 幂等键按操作者隔离（评审 N2：A 的 key 被 B 复用不得拿到 A 的响应）
--    0001 的唯一键只有 (scope, key)；这里补 actor 维度并替换唯一约束。
--    过期清理按 (scope, key, actor) 就地删除后重新占位，查询一律带 expires_at > now()。
--
--    L4 升级路径（已有 0001 数据的库也能升级）：
--    直接 `ADD COLUMN ... NOT NULL` 在表里已有行时会 23502。0001 的这张表可能已有
--    M0 运行期的幂等记录，因此分四步：可空列 → 清空重放缓存 → SET NOT NULL → 补 FK/唯一约束。
--    幂等键只是 7 天重放缓存，不是业务事实：升级窗口停服（不接受请求），清空不影响正确性；
--    旧行也无法推断归属身份，留空会破坏 NOT NULL 与唯一约束，故整体清空。
-- -----------------------------------------------------------------------------
ALTER TABLE idempotency_keys
  ADD COLUMN actor_identity_id bigint;

DELETE FROM idempotency_keys;

ALTER TABLE idempotency_keys
  ALTER COLUMN actor_identity_id SET NOT NULL;

ALTER TABLE idempotency_keys
  ADD CONSTRAINT fk_idempotency_actor FOREIGN KEY (actor_identity_id)
    REFERENCES identities(id) ON DELETE CASCADE;

ALTER TABLE idempotency_keys
  DROP CONSTRAINT idempotency_keys_scope_key_key;

ALTER TABLE idempotency_keys
  ADD CONSTRAINT ux_idempotency_actor UNIQUE (scope, key, actor_identity_id);

-- 过期清理走此索引，避免全表扫。
CREATE INDEX ix_idempotency_expires ON idempotency_keys (expires_at);

COMMENT ON COLUMN idempotency_keys.actor_identity_id IS
  '发起请求的身份；幂等键按 (scope, key, actor) 隔离，跨用户不得重放他人响应';

COMMIT;
