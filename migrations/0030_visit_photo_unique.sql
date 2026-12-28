-- =============================================================================
-- B2B 采购商城 · 迁移 0030：拜访照片唯一绑定（安全评审 B2）
--
-- 范围：
--   1) `customer_visit_checkins.photo_file_id` 增加可空唯一索引（部分唯一索引
--      `WHERE photo_file_id IS NOT NULL`），保证同一文件最多绑定一条拜访记录，
--      阻止旧照片被重新挂到新打卡绕过 `months_limit`。
--   2) 存量重复检测：若已有重复 photo_file_id，迁移显式失败并给出重复数，
--      不删除、不改写任何存量数据（需人工处理后再迁移）。
--
-- 明确不含：不修改 0001–0029 本体；不改列可空性/约束；不新增/回填授权项；
--   不改任何存量权限组；不删除任何拜访或文件数据。
-- =============================================================================

BEGIN;

SET client_min_messages = warning;

DO $$
DECLARE
  v_duplicate_groups bigint;
BEGIN
  SELECT count(*) INTO v_duplicate_groups
    FROM (
      SELECT photo_file_id
        FROM customer_visit_checkins
       WHERE photo_file_id IS NOT NULL
       GROUP BY photo_file_id
      HAVING count(*) > 1
    ) duplicated;
  IF v_duplicate_groups > 0 THEN
    RAISE EXCEPTION
      '0030 迁移中止：customer_visit_checkins.photo_file_id 存在 % 个重复绑定（同一照片被多条拜访引用），请先人工处理后再迁移；本迁移不会删除任何数据',
      v_duplicate_groups;
  END IF;
END $$;

CREATE UNIQUE INDEX ux_visit_checkins_photo_file
  ON customer_visit_checkins (photo_file_id)
  WHERE photo_file_id IS NOT NULL;

COMMENT ON INDEX ux_visit_checkins_photo_file IS
  '拜访照片唯一绑定（0030）：同一 photo_file_id 最多一条拜访记录，防旧照片重挂绕过 months_limit';

COMMIT;
