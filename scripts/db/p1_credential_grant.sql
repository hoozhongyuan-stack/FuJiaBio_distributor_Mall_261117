-- =============================================================================
-- P1 交付期临时授权 / 收尾（规格 v4.0 R1.3，H-T7 按目标组幂等）
--
-- 受控调用（需具备 permission_groups UPDATE、audit_logs/principal_auth_version INSERT/UPDATE 的
-- 管理员或属主连接，禁止 b2b_ro / b2b_login 普通角色）：
--   psql -X -v ON_ERROR_STOP=1 "$DATABASE_URL" \
--     -v group_id=<IMPL或目标组id> \
--     -v customer_owner_group_id=<CUSTOMER_OWNER组id> \
--     -v mode=grant|revoke \
--     -v change_ticket=<单号> \
--     -v expires_at='<ISO时间>' \
--     -v approved_by='<批准人>' \
--     -v actor_identity_id=<操作人identity_id或0> [-v actor_user_id=<users.id>] \
--     -f scripts/db/p1_credential_grant.sql
--
-- 基线事实（migrations/0001,0002 + 代码核对）：
--   - 权限组成员关系为 staff_credentials.group_id -> identities.id（无 identity_group_members 表）。
--   - permission_groups 仅有 created_at、无 updated_at，权限列 permissions text[] NOT NULL。
--   - audit_logs.object_id 为 bigint（写 v_group_id 数值，不写 text），actor_user_id 可空 FK users(id)。
--   - 授权版本 UPSERT 与 sessions.rs bump_auth_version 完全一致（主键 identity_id，无行插 2、有行 +1）。
--   - 成员快照基线取 COALESCE(principal_auth_version.auth_version, 1)，与 sessions.rs auth_version()
--     无行按 1 处理一致：首次 bump 插入 2，满足下一请求 is_stale -> 401 AUTH_REQUIRED。
-- =============================================================================

\set ON_ERROR_STOP on
\set QUIET on

-- 可选参数缺省置空串，保证未传 -v 时 :'var' 不会把未定义变量拼进 SQL
\if :{?group_id}
\else
  \set group_id ''
\endif
\if :{?customer_owner_group_id}
\else
  \set customer_owner_group_id ''
\endif
\if :{?mode}
\else
  \set mode 'grant'
\endif
\if :{?change_ticket}
\else
  \set change_ticket ''
\endif
\if :{?expires_at}
\else
  \set expires_at ''
\endif
\if :{?approved_by}
\else
  \set approved_by ''
\endif
\if :{?actor_user_id}
\else
  \set actor_user_id ''
\endif
\if :{?actor_identity_id}
\else
  \set actor_identity_id ''
\endif

BEGIN;
SET LOCAL lock_timeout = '3s';
SET LOCAL statement_timeout = '60s';
SET LOCAL client_min_messages = warning;

-- psql 参数经 :'...' 安全字面量转义落入临时表，PL/pgSQL 只读表值；COMMIT 自动清理临时表
DROP TABLE IF EXISTS _p1_params;
CREATE TEMP TABLE _p1_params (
  group_id                text NOT NULL,
  customer_owner_group_id text NOT NULL,
  mode                    text NOT NULL,
  change_ticket           text NOT NULL,
  expires_at              text NOT NULL,
  approved_by             text NOT NULL,
  actor_user_id           text NOT NULL,
  actor_identity_id       text NOT NULL
) ON COMMIT DROP;

INSERT INTO _p1_params (
  group_id, customer_owner_group_id, mode, change_ticket, expires_at,
  approved_by, actor_user_id, actor_identity_id
) VALUES (
  :'group_id', :'customer_owner_group_id', :'mode', :'change_ticket', :'expires_at',
  :'approved_by', :'actor_user_id', :'actor_identity_id'
);

DROP TABLE IF EXISTS _p1_summary;
CREATE TEMP TABLE _p1_summary (
  mode                    text NOT NULL,
  outcome                 text NOT NULL,
  group_id                bigint NOT NULL,
  customer_owner_group_id bigint NOT NULL,
  change_name             text,
  bumped_members          integer NOT NULL,
  audit_id                bigint,
  before_permissions      text[] NOT NULL,
  after_permissions       text[] NOT NULL
) ON COMMIT DROP;

DROP TABLE IF EXISTS _p1_auth_before;
CREATE TEMP TABLE _p1_auth_before (
  identity_id    bigint PRIMARY KEY,
  before_version bigint NOT NULL
) ON COMMIT DROP;

SET LOCAL client_min_messages = notice;

DO $p1$
DECLARE
  c_perm constant text := 'settings.credentials.manage';

  v_group_id_txt     text;
  v_cust_id_txt      text;
  v_mode_txt         text;
  v_ticket           text;
  v_expires_txt      text;
  v_approved_by      text;
  v_actor_uid_txt    text;
  v_actor_iid_txt    text;

  v_mode             text;
  v_group_id         bigint;
  v_cust_group_id    bigint;
  v_actor_user_id    bigint;
  v_actor_iid        bigint;
  v_ident_user_id    bigint;
  v_ident_kind       text;
  v_ident_code       text;
  v_actor_identity   text;

  v_target_before    text[];
  v_target_after     text[];
  v_cust_perms       text[];
  v_member_ids       bigint[] := '{}'::bigint[];
  v_unexpected_ids   bigint[];
  v_expires_ts       timestamptz;
  v_has_code         boolean;
  v_audit_id         bigint;
  v_outcome          text;
  v_bump_count       integer := 0;
  v_revoked_by       text;

  v_gid              bigint;
  v_iid              bigint;
  v_before_ver       bigint;
  v_new_ver          bigint;
BEGIN
  SELECT p.group_id, p.customer_owner_group_id, p.mode, p.change_ticket, p.expires_at,
         p.approved_by, p.actor_user_id, p.actor_identity_id
    INTO v_group_id_txt, v_cust_id_txt, v_mode_txt, v_ticket, v_expires_txt,
         v_approved_by, v_actor_uid_txt, v_actor_iid_txt
    FROM _p1_params p;

  v_mode        := lower(btrim(v_mode_txt));
  v_group_id_txt := btrim(v_group_id_txt);
  v_cust_id_txt := btrim(v_cust_id_txt);
  v_ticket      := btrim(v_ticket);
  v_expires_txt := btrim(v_expires_txt);
  v_approved_by := btrim(v_approved_by);

  IF v_mode NOT IN ('grant', 'revoke') THEN
    RAISE EXCEPTION 'P1 参数拒绝：mode 必须为 grant 或 revoke，实际为 %', v_mode_txt;
  END IF;

  IF v_group_id_txt !~ '^[0-9]+$' OR v_group_id_txt::bigint <= 0 THEN
    RAISE EXCEPTION 'P1 参数拒绝：group_id 必须为正整数，实际为 %', v_group_id_txt;
  END IF;
  IF v_cust_id_txt !~ '^[0-9]+$' OR v_cust_id_txt::bigint <= 0 THEN
    RAISE EXCEPTION 'P1 参数拒绝：customer_owner_group_id 必填且必须为正整数，实际为 %', v_cust_id_txt;
  END IF;
  v_group_id      := v_group_id_txt::bigint;
  v_cust_group_id := v_cust_id_txt::bigint;

  -- 解析并校验审计操作人（actor_user_id 可空 FK users；0 或空表示未提供）
  v_actor_uid_txt := btrim(v_actor_uid_txt);
  v_actor_iid_txt := btrim(v_actor_iid_txt);
  IF v_actor_uid_txt <> '' AND v_actor_uid_txt <> '0' THEN
    IF v_actor_uid_txt !~ '^[0-9]+$' THEN
      RAISE EXCEPTION 'P1 参数拒绝：actor_user_id 非法：%', v_actor_uid_txt;
    END IF;
    v_actor_user_id := v_actor_uid_txt::bigint;
    IF NOT EXISTS (SELECT 1 FROM users u WHERE u.id = v_actor_user_id) THEN
      RAISE EXCEPTION 'P1 参数拒绝：actor_user_id=% 在 users 中不存在', v_actor_user_id;
    END IF;
    v_actor_identity := 'user:' || v_actor_user_id::text;
  END IF;

  IF v_actor_iid_txt <> '' AND v_actor_iid_txt <> '0' THEN
    IF v_actor_iid_txt !~ '^[0-9]+$' THEN
      RAISE EXCEPTION 'P1 参数拒绝：actor_identity_id 非法：%', v_actor_iid_txt;
    END IF;
    v_actor_iid := v_actor_iid_txt::bigint;
    SELECT i.user_id, i.kind, i.code
      INTO v_ident_user_id, v_ident_kind, v_ident_code
      FROM identities i WHERE i.id = v_actor_iid;
    IF NOT FOUND THEN
      RAISE EXCEPTION 'P1 参数拒绝：actor_identity_id=% 在 identities 中不存在', v_actor_iid;
    END IF;
    IF v_actor_user_id IS NULL THEN
      v_actor_user_id := v_ident_user_id;
    ELSIF v_actor_user_id <> v_ident_user_id THEN
      RAISE EXCEPTION 'P1 参数拒绝：actor_user_id(%) 与 actor_identity_id(%) 所属 user(%) 不一致',
        v_actor_user_id, v_actor_iid, v_ident_user_id;
    END IF;
    v_actor_identity := v_ident_kind || ':' || COALESCE(v_ident_code, v_actor_iid::text);
  END IF;

  -- 按 id 排序锁定两个组行（组不存在或后续校验失败均整事务回滚，不写审计/bump/权限）
  PERFORM 1 FROM permission_groups pg
    WHERE pg.id IN (v_group_id, v_cust_group_id)
    ORDER BY pg.id
    FOR UPDATE;

  IF NOT EXISTS (SELECT 1 FROM permission_groups pg WHERE pg.id = v_group_id) THEN
    RAISE EXCEPTION 'P1 参数拒绝：目标权限组 group_id=% 不存在', v_group_id;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM permission_groups pg WHERE pg.id = v_cust_group_id) THEN
    RAISE EXCEPTION 'P1 参数拒绝：客户负责人组 customer_owner_group_id=% 不存在', v_cust_group_id;
  END IF;

  -- 两组均必须满足 R1.1/R1.3 纯 Staff 成员约束（成员关系在 staff_credentials.group_id）
  FOREACH v_gid IN ARRAY ARRAY[v_group_id, v_cust_group_id] LOOP
    IF EXISTS (
      SELECT 1
        FROM staff_credentials sc
        JOIN identities i ON i.id = sc.identity_id
       WHERE sc.group_id = v_gid
         AND i.kind <> 'staff'
    ) THEN
      RAISE EXCEPTION 'P1 纯 Staff 守卫拒绝：权限组 id=% 含非 Staff 成员身份，拒绝带外授权/收尾', v_gid;
    END IF;
  END LOOP;

  SELECT COALESCE(array_agg(m.identity_id ORDER BY m.identity_id), '{}'::bigint[])
    INTO v_member_ids
    FROM (
      SELECT DISTINCT sc.identity_id AS identity_id
        FROM staff_credentials sc
        JOIN identities i ON i.id = sc.identity_id
       WHERE sc.group_id = v_group_id
         AND i.kind = 'staff'
    ) AS m;

  SELECT pg.permissions INTO v_target_before FROM permission_groups pg WHERE pg.id = v_group_id;
  SELECT pg.permissions INTO v_cust_perms   FROM permission_groups pg WHERE pg.id = v_cust_group_id;
  v_target_before := COALESCE(v_target_before, '{}'::text[]);
  v_cust_perms    := COALESCE(v_cust_perms, '{}'::text[]);

  -- H-T7：非预期组（既非目标组也非客户负责人组）持码时中止排查；目标组自身幂等恢复放行。
  SELECT array_agg(pg.id ORDER BY pg.id) INTO v_unexpected_ids
    FROM permission_groups pg
   WHERE pg.id NOT IN (v_group_id, v_cust_group_id)
     AND c_perm = ANY(pg.permissions);
  IF v_unexpected_ids IS NOT NULL THEN
    RAISE EXCEPTION 'P1 非预期组持码中止：除目标组/客户负责人组 % 外，组 % 仍持有 %，中止带外操作',
      ARRAY[v_group_id, v_cust_group_id], v_unexpected_ids, c_perm;
  END IF;

  v_has_code := (c_perm = ANY(v_target_before));

  IF v_mode = 'grant' THEN
    IF v_ticket = '' THEN
      RAISE EXCEPTION 'P1 参数拒绝：mode=grant 时 change_ticket 必填且非空';
    END IF;
    IF v_expires_txt = '' THEN
      RAISE EXCEPTION 'P1 参数拒绝：mode=grant 时 expires_at 必填且非空';
    END IF;
    BEGIN
      v_expires_ts := v_expires_txt::timestamptz;
    EXCEPTION WHEN OTHERS THEN
      RAISE EXCEPTION 'P1 参数拒绝：expires_at 非法 ISO 时间 %', v_expires_txt;
    END;
    IF v_expires_ts <= now() THEN
      RAISE EXCEPTION 'P1 参数拒绝：expires_at 必须是未来时间，实际 %（now=%）', v_expires_txt, now();
    END IF;
    IF v_approved_by = '' THEN
      RAISE EXCEPTION 'P1 参数拒绝：mode=grant 时 approved_by 必填且非空';
    END IF;

    IF NOT v_has_code THEN
      INSERT INTO _p1_auth_before (identity_id, before_version)
      SELECT m.identity_id, COALESCE(pav.auth_version, 1)
        FROM unnest(v_member_ids) AS m(identity_id)
        LEFT JOIN principal_auth_version pav ON pav.identity_id = m.identity_id;

      -- R1.3-2 原文 SQL：不写不存在的 permission_groups.updated_at
      UPDATE permission_groups
         SET permissions = array_append(permissions, 'settings.credentials.manage')
       WHERE id = v_group_id
         AND NOT ('settings.credentials.manage' = ANY(permissions));

      SELECT pg.permissions INTO v_target_after FROM permission_groups pg WHERE pg.id = v_group_id;

      -- 标准 UPSERT bump 原语（与 sessions.rs bump_auth_version 一致，identity_id 主键）
      FOR v_iid IN SELECT ab.identity_id FROM _p1_auth_before ab ORDER BY ab.identity_id LOOP
        INSERT INTO principal_auth_version (identity_id, auth_version) VALUES (v_iid, 2)
        ON CONFLICT (identity_id) DO UPDATE
           SET auth_version = principal_auth_version.auth_version + 1,
               updated_at  = now()
        RETURNING auth_version INTO v_new_ver;

        SELECT ab.before_version INTO v_before_ver FROM _p1_auth_before ab WHERE ab.identity_id = v_iid;
        IF v_new_ver IS NULL OR v_new_ver <= v_before_ver THEN
          RAISE EXCEPTION 'P1 内部校验失败：identity_id=% auth_version 未递增（before=%, after=%）',
            v_iid, v_before_ver, v_new_ver;
        END IF;
      END LOOP;
      v_bump_count := cardinality(v_member_ids);

      INSERT INTO audit_logs (
        actor_user_id, actor_identity, action, object_type, object_id,
        before_data, after_data, result, request_id
      ) VALUES (
        v_actor_user_id, v_actor_identity, 'permission.change', 'permission_group', v_group_id,
        NULL,
        jsonb_build_object(
          'kind', 'permission.change',
          'payload_version', 1,
          'change', 'grant_temporary',
          'group_id', v_group_id,
          'permission_code', c_perm,
          'before_permissions', v_target_before,
          'after_permissions', v_target_after,
          'change_ticket', v_ticket,
          'expires_at', v_expires_txt,
          'reason_code', 'p1_breakglass_grant',
          'customer_owner_group_id', v_cust_group_id,
          'target_identity_ids', v_member_ids
        ),
        'ok', left('p1-grant:' || v_ticket, 200)
      )
      RETURNING id INTO v_audit_id;

      v_outcome := 'granted';
      RAISE NOTICE 'OK P1 grant_temporary 实际授权：group_id=% bump成员=% audit_id=% change_ticket=% approved_by=%',
        v_group_id, v_bump_count, v_audit_id, v_ticket, v_approved_by;
    ELSE
      -- H-T7：已持码 -> 核验不重复追加、跳过 array_append、成员 bump 与审计写入
      v_target_after := v_target_before;
      v_outcome := 'already_granted/skipped';
      RAISE NOTICE 'already_granted/skipped：group_id=% 已持码，跳过 array_append 与成员 bump', v_group_id;
    END IF;

  ELSE
    -- mode = 'revoke'
    IF NOT v_has_code THEN
      -- R1.3-4.1：IMPL_GROUP 已不持码 -> 幂等跳过撤回/审计并记录 already_revoked，不中止
      v_target_after := v_target_before;
      v_outcome := 'already_revoked';
      RAISE NOTICE 'already_revoked：group_id=% 已不持码，跳过撤回、成员 bump 与审计写入', v_group_id;
    ELSE
      IF v_ticket = '' THEN
        RAISE EXCEPTION 'P1 参数拒绝：revoke 收尾时 change_ticket 必填且非空';
      END IF;
      -- R1.3-4.1：客户负责人组仍持有该码才能撤实施组（两组同一 id 的单组撤销场景除外）
      IF v_cust_group_id <> v_group_id AND NOT (c_perm = ANY(v_cust_perms)) THEN
        RAISE EXCEPTION 'P1 收尾前置拒绝：CUSTOMER_OWNER_GROUP(%) 未持有 %，不得撤回 group_id(%)',
          v_cust_group_id, c_perm, v_group_id;
      END IF;

      INSERT INTO _p1_auth_before (identity_id, before_version)
      SELECT m.identity_id, COALESCE(pav.auth_version, 1)
        FROM unnest(v_member_ids) AS m(identity_id)
        LEFT JOIN principal_auth_version pav ON pav.identity_id = m.identity_id;

      UPDATE permission_groups
         SET permissions = array_remove(permissions, 'settings.credentials.manage')
       WHERE id = v_group_id;

      SELECT pg.permissions INTO v_target_after FROM permission_groups pg WHERE pg.id = v_group_id;
      IF c_perm = ANY(v_target_after) THEN
        RAISE EXCEPTION 'P1 收尾核对失败：group_id=% 仍残留 %', v_group_id, c_perm;
      END IF;

      FOR v_iid IN SELECT ab.identity_id FROM _p1_auth_before ab ORDER BY ab.identity_id LOOP
        INSERT INTO principal_auth_version (identity_id, auth_version) VALUES (v_iid, 2)
        ON CONFLICT (identity_id) DO UPDATE
           SET auth_version = principal_auth_version.auth_version + 1,
               updated_at  = now()
        RETURNING auth_version INTO v_new_ver;

        SELECT ab.before_version INTO v_before_ver FROM _p1_auth_before ab WHERE ab.identity_id = v_iid;
        IF v_new_ver IS NULL OR v_new_ver <= v_before_ver THEN
          RAISE EXCEPTION 'P1 内部校验失败：identity_id=% auth_version 未递增（before=%, after=%）',
            v_iid, v_before_ver, v_new_ver;
        END IF;
      END LOOP;
      v_bump_count := cardinality(v_member_ids);
      v_revoked_by := COALESCE(NULLIF(v_approved_by, ''), COALESCE(v_actor_identity, 'p1-operator'));

      -- R1.3-4.4：恰一条 permission.change 审计，change='revoke_temporary'
      INSERT INTO audit_logs (
        actor_user_id, actor_identity, action, object_type, object_id,
        before_data, after_data, result, request_id
      ) VALUES (
        v_actor_user_id, v_actor_identity, 'permission.change', 'permission_group', v_group_id,
        NULL,
        jsonb_build_object(
          'kind', 'permission.change',
          'payload_version', 1,
          'change', 'revoke_temporary',
          'group_id', v_group_id,
          'permission_code', c_perm,
          'before_permissions', v_target_before,
          'after_permissions', v_target_after,
          'change_ticket', v_ticket,
          'revoked_by', v_revoked_by,
          'customer_owner_group_id', v_cust_group_id,
          'reason_code', 'p1_revoke',
          'target_identity_ids', v_member_ids
        ),
        'ok', left('p1-revoke:' || v_ticket, 200)
      )
      RETURNING id INTO v_audit_id;

      v_outcome := 'revoked';
      RAISE NOTICE 'OK P1 revoke_temporary 收尾完成：group_id=% bump成员=% audit_id=% change_ticket=%',
        v_group_id, v_bump_count, v_audit_id, v_ticket;
    END IF;
  END IF;

  -- 同事务提交前最终核对（与 EVID-13② 口径一致，失败则整事务回滚）
  IF v_outcome IN ('granted', 'already_granted/skipped')
     AND NOT EXISTS (
       SELECT 1 FROM permission_groups pg WHERE pg.id = v_group_id
         AND c_perm = ANY(pg.permissions)
     ) THEN
    RAISE EXCEPTION 'P1 提交前核对失败：group_id=% 未持有 %', v_group_id, c_perm;
  END IF;
  IF v_outcome IN ('revoked', 'already_revoked') THEN
    IF EXISTS (
      SELECT 1 FROM permission_groups pg WHERE pg.id = v_group_id
        AND c_perm = ANY(pg.permissions)
    ) THEN
      RAISE EXCEPTION 'P1 提交前核对失败：group_id=% 仍残留 %', v_group_id, c_perm;
    END IF;
    IF v_group_id <> v_cust_group_id
       AND NOT EXISTS (
         SELECT 1 FROM permission_groups pg WHERE pg.id = v_cust_group_id
           AND c_perm = ANY(pg.permissions)
       ) THEN
      RAISE EXCEPTION 'P1 提交前核对失败：客户负责人组 customer_owner_group_id=% 未持有 %',
        v_cust_group_id, c_perm;
    END IF;
  END IF;

  INSERT INTO _p1_summary (
    mode, outcome, group_id, customer_owner_group_id, change_name,
    bumped_members, audit_id, before_permissions, after_permissions
  ) VALUES (
    v_mode, v_outcome, v_group_id, v_cust_group_id,
    CASE WHEN v_outcome IN ('granted', 'already_granted/skipped')
         THEN 'grant_temporary'
         ELSE 'revoke_temporary' END,
    v_bump_count, v_audit_id, v_target_before, v_target_after
  );
END $p1$;

SELECT mode, outcome, group_id, customer_owner_group_id, change_name,
       bumped_members, audit_id, before_permissions, after_permissions
FROM _p1_summary;

COMMIT;
