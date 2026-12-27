-- =============================================================================
-- B2B 采购商城 · 迁移 0031：转单申请凭证图片（配送员端 P2 收尾）
--
-- 范围：
--   1) `transfer_requests.proof_file_id` 增加可空列（转单申请凭证图片，
--      公开 file_id；详情页「交接历史」按公开文件 id 经 `GET /files/<id>` 回显）。
--   2) `proof_file_id` 增加可空唯一索引（部分唯一索引 `WHERE proof_file_id IS NOT NULL`），
--      与 0030 拜访照片同口径：同一文件最多绑定一条转单申请，防重复使用/复用旧图。
--
-- 明确不含：不改写 `transfer_requests` 任何存量列与约束；不动 0001–0030 本体；
--   不新增授权项、不改权限组；不上传/回填任何文件数据（存量行该列保持 NULL）。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

-- 先加可空列（存量行全 NULL，不会有重复）。
ALTER TABLE transfer_requests
  ADD COLUMN proof_file_id bigint
  REFERENCES files(id) ON DELETE RESTRICT;

COMMENT ON COLUMN transfer_requests.proof_file_id IS
  '转单申请凭证图片（0031）：公开 file_id；NULL 表示无凭证；详情页经 GET /files/<id> 回显';

-- 加唯一索引前，检测是否存在重复绑定（理论上 ADD COLUMN 后存量全 NULL，不会触发；
-- 但如果未来有人在 ADD COLUMN 后、建索引前手动回填了重复值，此处显式失败而不是静默建索引失败）。
DO $$
DECLARE
  v_duplicate_groups bigint;
BEGIN
  SELECT count(*) INTO v_duplicate_groups
    FROM (
      SELECT proof_file_id
        FROM transfer_requests
       WHERE proof_file_id IS NOT NULL
       GROUP BY proof_file_id
      HAVING count(*) > 1
    ) duplicated;
  IF v_duplicate_groups > 0 THEN
    RAISE EXCEPTION
      '0031 迁移中止：transfer_requests.proof_file_id 存在 % 个重复绑定（同一凭证被多条转单申请引用），请先人工处理后再迁移；本迁移不会删除任何数据',
      v_duplicate_groups;
  END IF;
END $$;

CREATE UNIQUE INDEX ux_transfer_request_proof_file
  ON transfer_requests (proof_file_id)
  WHERE proof_file_id IS NOT NULL;

COMMENT ON INDEX ux_transfer_request_proof_file IS
  '转单申请凭证图片唯一绑定（0031）：同一凭证 file_id 最多一条转单申请';

COMMIT;
