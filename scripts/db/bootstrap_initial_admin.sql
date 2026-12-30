-- 一次性初始管理员 / 权限组引导 + 首登改密（带外口令轮换）/ 停用受控 SQL（安全评审稿）
--
-- 不直接手工调用，统一经包装入口执行（口令只在本地内存计算 Argon2id 摘要，摘要经 0600 临时文件传入）：
--   bash scripts/db/bootstrap_initial_admin.sh create --login-name admin --generate-password-to /secure/init.pw
--   bash scripts/db/bootstrap_initial_admin.sh rotate-password --login-name admin --password-file /secure/new.pw
--   bash scripts/db/bootstrap_initial_admin.sh activate --login-name admin --password-file /secure/new.pw
--   bash scripts/db/bootstrap_initial_admin.sh disable --login-name admin
--
-- 安全不变量：
--   1) 禁止 b2b_login / b2b_ro 应用角色连接执行（需库属主/超级用户/专用运维角色）；URL 层亦拒绝。
--   2) 口令绝不落 SQL 明文：仅接受 Argon2id v=19 m=19456 t=2 p=1 PHC 摘要；审计/outbox 不写口令或摘要。
--   3) create 严格一次性：staff_credentials 非空或已有 bootstrap.initial_admin 成功审计即拒绝；
--      并发与竞争由 R3 既有最后管理员 advisory lock（0x6232_6200_0000_0001）在事务内串行化，先于一切行锁。
--   4) 权限码闭集 = crates/modules/src/identity.rs PERMISSION_CODES（测试自动比对防漂移）；
--      settings.credentials.manage 永不通过本脚本授予（只能走 scripts/db/run_p1_credential_grant.sh）。
--   5) rotate-password / activate 强制新口令（包装层先验 Argon2id 不与旧口令相同，SQL 再核摘要串不同），
--      并同事务 bump principal_auth_version + 撤销未失效 sessions（旧会话下一次请求即 401）；
--      disable 走 R3 最后管理员守卫，写 identity.disable 审计 + identity.disabled outbox（与用例层一致）。
--   6) 首登改密能力边界说明（供安全评审核实）：当前 schema/登录链路无 must_change_password 列，
--      本脚本不伪造应用内强制改密标志；通过 INITIAL_STATUS=disabled（默认停用）→ activate（改密后启用）
--      或 active 初始口令 + rotate-password（首次交接改密）实现可验证的改密与停用闭环。

\set ON_ERROR_STOP on
\set QUIET on

\if :{?action}
\else
  \set action ''
\endif
\if :{?login_name}
\else
  \set login_name ''
\endif
\if :{?group_name}
\else
  \set group_name ''
\endif
\if :{?initial_status}
\else
  \set initial_status 'active'
\endif
\if :{?permissions_csv}
\else
  \set permissions_csv ''
\endif
\if :{?change_ticket}
\else
  \set change_ticket ''
\endif
\if :{?approved_by}
\else
  \set approved_by ''
\endif
\if :{?password_hash}
\else
  \set password_hash ''
\endif
\if :{?actor_user_id}
\else
  \set actor_user_id ''
\endif

BEGIN;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '60s';
SET LOCAL client_min_messages = warning;

CREATE TEMP TABLE _boot_params (
  action         text NOT NULL,
  login_name     text NOT NULL,
  group_name     text NOT NULL,
  initial_status text NOT NULL,
  permissions_csv text NOT NULL,
  change_ticket  text NOT NULL,
  approved_by    text NOT NULL,
  actor_user_id  text NOT NULL,
  password_hash  text NOT NULL
) ON COMMIT PRESERVE ROWS;

INSERT INTO _boot_params (
  action, login_name, group_name, initial_status, permissions_csv,
  change_ticket, approved_by, actor_user_id, password_hash
) VALUES (
  :'action', :'login_name', :'group_name', :'initial_status', :'permissions_csv',
  :'change_ticket', :'approved_by', :'actor_user_id', :'password_hash'
);

CREATE TEMP TABLE _boot_outcome (
  outcome                  text NOT NULL,
  action                   text NOT NULL,
  group_id                 bigint,
  user_id                  bigint,
  identity_id              bigint,
  login_name               text NOT NULL,
  status                   text NOT NULL,
  auth_version             bigint NOT NULL,
  changed                  boolean NOT NULL,
  password_reset_required  boolean NOT NULL
) ON COMMIT PRESERVE ROWS;

DO $bootstrap$
DECLARE
  -- 与 sessions.rs ADMIN_GUARD_LOCK_KEY 一致（AGENTS.md R3：停用身份守卫锁，先于身份行写入，提交释放）
  c_admin_guard_lock_key constant bigint := 7075825716691992577; -- 0x6232_6200_0000_0001
  -- 与 crates/modules/src/identity.rs PERMISSION_CODES 完全一致（闭集顺序一致，测试核对）
  c_permission_codes constant text[] := ARRAY[
      'order.view', 'order.edit', 'order.approve', 'refund.execute', 'commission.settle',
      'delivery_fee.settle', 'export.execute', 'cost.view', 'admin.identity', 'admin.permission',
      'customer.view', 'customer.approve', 'customer.edit', 'price.view', 'price.edit',
      'catalog.edit', 'import.execute', 'sales.edit', 'marketing.view', 'marketing.edit',
      'marketing.decorate', 'outbound.confirm', 'print.execute', 'delivery.manage', 'collection.confirm',
      'receipt.confirm', 'after_sale.view', 'after_sale.manage', 'after_sale.receive', 'invoice.manage',
      'purchase.view', 'purchase.manage', 'purchase.pay', 'stock.operate', 'finance.reconcile',
      'file.upload', 'notification.manage', 'report.view', 'report.manage', 'archive.manage',
      'archive.view', 'audit.view', 'salesman.manage', 'settings.manage', 'agreement.manage',
      'material.manage', 'settings.credentials.manage'
  ]::text[];
  c_forbidden_code constant text := 'settings.credentials.manage';

  v_action                 text;
  v_login_name             text;
  v_group_name             text;
  v_initial_status         text;
  v_permissions_csv        text;
  v_change_ticket          text;
  v_approved_by            text;
  v_actor_user_id_txt      text;
  v_new_hash               text;
  v_actor_user_id          bigint;
  v_actor_identity         text;
  v_request_id             text;

  v_permissions            text[];
  v_group_id               bigint;
  v_user_id                bigint;
  v_identity_id            bigint;
  v_before_status          text;
  v_old_hash               text;
  v_group_permissions      text[];
  v_is_admin_holder        boolean;
  v_remaining_admins       bigint;
  v_before_version         bigint;
  v_new_version            bigint;
  v_revoked_sessions       integer;
BEGIN
  SELECT p.action, p.login_name, p.group_name, p.initial_status, p.permissions_csv,
         p.change_ticket, p.approved_by, btrim(p.actor_user_id), p.password_hash
    INTO v_action, v_login_name, v_group_name, v_initial_status, v_permissions_csv,
         v_change_ticket, v_approved_by, v_actor_user_id_txt, v_new_hash
    FROM _boot_params p;

  -- 1) 连接角色守卫（含 SET ROLE 后的 current_user，防止绕行）
  IF session_user IN ('b2b_login', 'b2b_ro') OR current_user IN ('b2b_login', 'b2b_ro') THEN
    RAISE EXCEPTION '引导拒绝：禁止 b2b_login / b2b_ro 应用角色执行（session_user=% current_user=%）',
      session_user, current_user;
  END IF;

  IF to_regclass('public.staff_credentials') IS NULL
     OR to_regclass('public.permission_groups') IS NULL
     OR to_regclass('public.identities') IS NULL
     OR to_regclass('public.users') IS NULL
     OR to_regclass('public.principal_auth_version') IS NULL
     OR to_regclass('public.sessions') IS NULL
     OR to_regclass('public.audit_logs') IS NULL
     OR to_regclass('public.outbox_events') IS NULL THEN
    RAISE EXCEPTION '引导拒绝：目标库尚未完成迁移（缺少必需业务表），请先执行 b2b-migrate';
  END IF;

  IF NOT (has_table_privilege(current_user, 'public.users', 'INSERT')
      AND has_table_privilege(current_user, 'public.identities', 'INSERT')
      AND has_table_privilege(current_user, 'public.identities', 'UPDATE')
      AND has_table_privilege(current_user, 'public.staff_credentials', 'INSERT')
      AND has_table_privilege(current_user, 'public.staff_credentials', 'UPDATE')
      AND has_table_privilege(current_user, 'public.permission_groups', 'INSERT')
      AND has_table_privilege(current_user, 'public.principal_auth_version', 'INSERT')
      AND has_table_privilege(current_user, 'public.principal_auth_version', 'UPDATE')
      AND has_table_privilege(current_user, 'public.sessions', 'UPDATE')
      AND has_table_privilege(current_user, 'public.audit_logs', 'INSERT')
      AND has_table_privilege(current_user, 'public.outbox_events', 'INSERT')) THEN
    RAISE EXCEPTION '引导拒绝：当前角色 % 权限不足，需库属主/超级用户/已授权运维角色', current_user;
  END IF;

  -- 2) 公共参数校验（不回显口令或摘要）
  IF v_action NOT IN ('create', 'rotate-password', 'activate', 'disable') THEN
    RAISE EXCEPTION '参数拒绝：action 必须为 create / rotate-password / activate / disable，实际为 %', v_action;
  END IF;
  IF v_login_name <> btrim(v_login_name) OR v_login_name !~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$' THEN
    RAISE EXCEPTION '参数拒绝：login_name 须为 1..64 位 ASCII 字母/数字/._-，字母或数字开头且不含首尾空格';
  END IF;
  IF v_change_ticket !~ '^[A-Za-z0-9._-]{1,64}$' THEN
    RAISE EXCEPTION '参数拒绝：change_ticket 须为 1..64 位 [A-Za-z0-9._-]（用于审计追溯与变更单号关联）';
  END IF;
  IF btrim(v_approved_by) = '' OR char_length(v_approved_by) > 128 OR v_approved_by ~ '[[:cntrl:]]' THEN
    RAISE EXCEPTION '参数拒绝：approved_by 须为 1..128 字符的非控制字符文本（批准人/操作人标识）';
  END IF;

  IF v_actor_user_id_txt <> '' THEN
    IF v_actor_user_id_txt !~ '^[0-9]+$' OR v_actor_user_id_txt::bigint <= 0 THEN
      RAISE EXCEPTION '参数拒绝：actor_user_id 必须为正整数（users.id）';
    END IF;
    v_actor_user_id := v_actor_user_id_txt::bigint;
    IF NOT EXISTS (SELECT 1 FROM public.users u WHERE u.id = v_actor_user_id) THEN
      RAISE EXCEPTION '参数拒绝：actor_user_id=% 在 users 中不存在', v_actor_user_id;
    END IF;
  END IF;

  v_actor_identity := 'ops:' || btrim(v_approved_by);
  v_request_id     := left('bootstrap:' || v_change_ticket, 200);

  -- 3) R3 锁序：第一把锁即最后管理员守卫 advisory lock（本脚本所有动作共用），再锁业务行，提交释放
  PERFORM pg_advisory_xact_lock(c_admin_guard_lock_key);

  IF v_action = 'create' THEN
    -- 3a) 严格一次性：员工凭据非空 或 已有成功引导审计标记，二者任一命中即拒绝
    IF EXISTS (SELECT 1 FROM public.staff_credentials) THEN
      RAISE EXCEPTION '一次性守卫拒绝：staff_credentials 已存在员工凭据，初始管理员引导只能执行一次';
    END IF;
    IF EXISTS (SELECT 1 FROM public.audit_logs
                WHERE action = 'bootstrap.initial_admin' AND result = 'ok') THEN
      RAISE EXCEPTION '一次性守卫拒绝：已存在 bootstrap.initial_admin 成功审计记录，拒绝重复初始引导';
    END IF;

    IF v_initial_status NOT IN ('active', 'disabled') THEN
      RAISE EXCEPTION '参数拒绝：initial_status 仅接受 active 或 disabled，实际为 %', v_initial_status;
    END IF;
    IF v_group_name = '' OR v_group_name <> btrim(v_group_name)
       OR char_length(v_group_name) > 64 OR v_group_name ~ '[[:cntrl:]]' THEN
      RAISE EXCEPTION '参数拒绝：group_name 须为 1..64 字符且不含首尾空格/控制字符';
    END IF;
    IF EXISTS (SELECT 1 FROM public.permission_groups WHERE name = v_group_name) THEN
      RAISE EXCEPTION '参数拒绝：权限组名称已存在（拒绝占用既有组）：%', v_group_name;
    END IF;
    IF v_new_hash NOT LIKE '$argon2id$v=19$m=19456,t=2,p=1$%' OR v_new_hash ~ '[[:space:]]' THEN
      RAISE EXCEPTION '安全拒绝：仅接受 Argon2id (v=19, m=19456, t=2, p=1) PHC 摘要';
    END IF;

    IF btrim(v_permissions_csv) = '' THEN
      v_permissions := ARRAY(
        SELECT unnest(c_permission_codes) EXCEPT SELECT unnest(ARRAY[c_forbidden_code])
      );
    ELSE
      IF v_permissions_csv !~ '^[a-z0-9.,]+$' THEN
        RAISE EXCEPTION '参数拒绝：permissions_csv 只允许小写字母/数字/点/逗号';
      END IF;
      v_permissions := string_to_array(v_permissions_csv, ',');
    END IF;

    IF cardinality(v_permissions) = 0 THEN
      RAISE EXCEPTION '参数拒绝：初始管理员权限组 permissions 不得为空';
    END IF;
    IF EXISTS (SELECT 1 FROM unnest(v_permissions) AS p(code)
                WHERE p.code IS NULL OR p.code <> btrim(p.code) OR NOT (p.code = ANY(c_permission_codes))) THEN
      RAISE EXCEPTION '参数拒绝：permissions 含 PERMISSION_CODES 闭集之外的授权码';
    END IF;
    IF c_forbidden_code = ANY(v_permissions) THEN
      RAISE EXCEPTION '安全拒绝：% 不得经初始引导授予；请走 scripts/db/run_p1_credential_grant.sh', c_forbidden_code;
    END IF;
    IF cardinality(v_permissions) <> cardinality(ARRAY(SELECT DISTINCT unnest(v_permissions))) THEN
      RAISE EXCEPTION '参数拒绝：permissions 含重复授权码';
    END IF;
    IF NOT ('admin.identity' = ANY(v_permissions) AND 'admin.permission' = ANY(v_permissions)) THEN
      RAISE EXCEPTION '安全拒绝：初始管理员权限组必须同时持有 admin.identity 与 admin.permission（防后台失管）';
    END IF;

    INSERT INTO public.permission_groups (
      name, warehouse_ids, all_warehouses, salesperson_scope, customer_scope,
      months_limit, can_view_cost, permissions
    ) VALUES (
      v_group_name, '{}'::bigint[], true, 'all', 'all',
      NULL, ('cost.view' = ANY(v_permissions)), v_permissions
    )
    RETURNING id INTO v_group_id;

    -- openid 前缀 staff-local: 不可能与微信真实 openid 冲突；code 由自增 id 派生保证唯一
    INSERT INTO public.users (openid)
    VALUES ('staff-local:' || lower(v_login_name))
    RETURNING id INTO v_user_id;

    INSERT INTO public.identities (user_id, kind, status, code)
    VALUES (v_user_id, 'staff', v_initial_status, NULL)
    RETURNING id INTO v_identity_id;

    UPDATE public.identities
       SET code = 'ST' || lpad(v_identity_id::text, 6, '0')
     WHERE id = v_identity_id;

    INSERT INTO public.staff_credentials (identity_id, login_name, password_hash, group_id)
    VALUES (v_identity_id, v_login_name, v_new_hash, v_group_id);

    INSERT INTO public.principal_auth_version (identity_id, auth_version)
    VALUES (v_identity_id, 1)
    ON CONFLICT (identity_id) DO NOTHING;
    v_new_version := 1;

    INSERT INTO public.audit_logs (
      actor_user_id, actor_identity, action, object_type, object_id,
      before_data, after_data, result, request_id
    ) VALUES (
      v_actor_user_id, v_actor_identity, 'bootstrap.initial_admin', 'identity', v_identity_id,
      NULL,
      jsonb_build_object(
        'kind', 'bootstrap_initial_admin',
        'change_ticket', v_change_ticket,
        'approved_by', btrim(v_approved_by),
        'login_name', v_login_name,
        'group_id', v_group_id,
        'group_name', v_group_name,
        'permissions', v_permissions,
        'status', v_initial_status,
        'auth_version', v_new_version,
        'password_reset_required', true,
        'hash_alg', 'argon2id'
      ),
      'ok', v_request_id
    );

    INSERT INTO _boot_outcome (
      outcome, action, group_id, user_id, identity_id, login_name,
      status, auth_version, changed, password_reset_required
    ) VALUES (
      'created', 'create', v_group_id, v_user_id, v_identity_id, v_login_name,
      v_initial_status, v_new_version, true, true
    );
    RETURN;
  END IF;

  -- 非 create：按 login_name 定位并锁定目标 staff 身份（锁序：advisory lock 已持有 → 目标行 FOR UPDATE）
  SELECT i.id, i.user_id, i.status, sc.password_hash, sc.group_id, COALESCE(pg.permissions, '{}'::text[])
    INTO v_identity_id, v_user_id, v_before_status, v_old_hash, v_group_id, v_group_permissions
    FROM public.staff_credentials sc
    JOIN public.identities i ON i.id = sc.identity_id
    LEFT JOIN public.permission_groups pg ON pg.id = sc.group_id
   WHERE sc.login_name = v_login_name AND i.kind = 'staff'
   FOR UPDATE OF i, sc;

  IF NOT FOUND THEN
    RAISE EXCEPTION '目标拒绝：login_name=% 对应的 staff 身份/凭据不存在', v_login_name;
  END IF;

  SELECT COALESCE((
    SELECT pav.auth_version FROM public.principal_auth_version pav WHERE pav.identity_id = v_identity_id
  ), 1)
    INTO v_before_version;

  IF v_action = 'disable' THEN
    IF v_before_status = 'disabled' THEN
      INSERT INTO _boot_outcome (
        outcome, action, group_id, user_id, identity_id, login_name,
        status, auth_version, changed, password_reset_required
      ) VALUES (
        'already_disabled', 'disable', v_group_id, v_user_id, v_identity_id, v_login_name,
        'disabled', v_before_version, false, false
      );
      RETURN;
    END IF;

    v_is_admin_holder := ('admin.identity' = ANY(v_group_permissions));
    v_remaining_admins := 0;
    IF v_is_admin_holder THEN
      -- 与 sessions.rs active_permission_holder_count 完全一致的口径（守卫 advisory lock 已持有）
      SELECT count(*)
        INTO v_remaining_admins
        FROM public.identities i
        JOIN public.staff_credentials sc ON sc.identity_id = i.id
        JOIN public.permission_groups pg ON pg.id = sc.group_id
       WHERE i.status = 'active'
         AND 'admin.identity' = ANY (pg.permissions)
         AND i.id <> v_identity_id;
      IF v_remaining_admins <= 0 THEN
        RAISE EXCEPTION 'LAST_ADMIN 拒绝：不允许停用最后一个启用中的 admin.identity 持有人（identity_id=%）',
          v_identity_id;
      END IF;
    END IF;

    UPDATE public.identities SET status = 'disabled' WHERE id = v_identity_id AND status <> 'disabled';

    INSERT INTO public.principal_auth_version (identity_id, auth_version) VALUES (v_identity_id, 2)
    ON CONFLICT (identity_id) DO UPDATE
       SET auth_version = principal_auth_version.auth_version + 1,
           updated_at  = now()
    RETURNING auth_version INTO v_new_version;

    IF v_new_version IS NULL OR v_new_version <= v_before_version THEN
      RAISE EXCEPTION '内部校验失败：identity_id=% auth_version 未递增（before=% after=%）',
        v_identity_id, v_before_version, v_new_version;
    END IF;

    UPDATE public.sessions
       SET revoked_at = now()
     WHERE active_identity_id = v_identity_id AND revoked_at IS NULL;
    GET DIAGNOSTICS v_revoked_sessions = ROW_COUNT;

    INSERT INTO public.audit_logs (
      actor_user_id, actor_identity, action, object_type, object_id,
      before_data, after_data, result, request_id
    ) VALUES (
      v_actor_user_id, v_actor_identity, 'identity.disable', 'identity', v_identity_id,
      jsonb_build_object('status', v_before_status),
      jsonb_build_object(
        'status', 'disabled',
        'change_ticket', v_change_ticket,
        'approved_by', btrim(v_approved_by),
        'auth_version', v_new_version,
        'revoked_sessions', v_revoked_sessions,
        'via', 'bootstrap_controlled_script'
      ),
      'ok', v_request_id
    );

    INSERT INTO public.outbox_events (
      event_type, aggregate_type, aggregate_id, payload, dedupe_key
    ) VALUES (
      'identity.disabled', 'identity', v_identity_id,
      jsonb_build_object('identity_id', v_identity_id, 'auth_version', v_new_version),
      'identity.disabled:' || v_identity_id::text || ':' || v_new_version::text
    );

    INSERT INTO _boot_outcome (
      outcome, action, group_id, user_id, identity_id, login_name,
      status, auth_version, changed, password_reset_required
    ) VALUES (
      'disabled', 'disable', v_group_id, v_user_id, v_identity_id, v_login_name,
      'disabled', v_new_version, true, false
    );
    RETURN;
  END IF;

  -- rotate-password / activate 均属于口令轮换：强制 Argon2id PHC 且摘要不同于旧摘要
  IF v_new_hash NOT LIKE '$argon2id$v=19$m=19456,t=2,p=1$%' OR v_new_hash ~ '[[:space:]]' THEN
    RAISE EXCEPTION '安全拒绝：仅接受 Argon2id (v=19, m=19456, t=2, p=1) PHC 摘要';
  END IF;
  IF v_new_hash = v_old_hash THEN
    RAISE EXCEPTION '安全拒绝：新口令摘要与当前摘要完全相同，改密必须更换口令';
  END IF;

  IF v_action = 'activate' AND v_before_status <> 'disabled' THEN
    RAISE EXCEPTION '状态拒绝：activate 仅允许用于当前 disabled 的身份（当前 status=%），防止误重置启用账号口令',
      v_before_status;
  END IF;

  UPDATE public.staff_credentials SET password_hash = v_new_hash WHERE identity_id = v_identity_id;

  IF v_action = 'activate' THEN
    UPDATE public.identities SET status = 'active' WHERE id = v_identity_id;
  END IF;

  INSERT INTO public.principal_auth_version (identity_id, auth_version) VALUES (v_identity_id, 2)
  ON CONFLICT (identity_id) DO UPDATE
     SET auth_version = principal_auth_version.auth_version + 1,
         updated_at  = now()
  RETURNING auth_version INTO v_new_version;

  IF v_new_version IS NULL OR v_new_version <= v_before_version THEN
    RAISE EXCEPTION '内部校验失败：identity_id=% auth_version 未递增（before=% after=%）',
      v_identity_id, v_before_version, v_new_version;
  END IF;

  UPDATE public.sessions
     SET revoked_at = now()
   WHERE active_identity_id = v_identity_id AND revoked_at IS NULL;
  GET DIAGNOSTICS v_revoked_sessions = ROW_COUNT;

  IF v_action = 'activate' THEN
    INSERT INTO public.audit_logs (
      actor_user_id, actor_identity, action, object_type, object_id,
      before_data, after_data, result, request_id
    ) VALUES (
      v_actor_user_id, v_actor_identity, 'identity.enable', 'identity', v_identity_id,
      jsonb_build_object('status', v_before_status),
      jsonb_build_object(
        'status', 'active',
        'change_ticket', v_change_ticket,
        'approved_by', btrim(v_approved_by),
        'password_rotated', true,
        'password_reset_required', false,
        'auth_version', v_new_version,
        'via', 'bootstrap_controlled_script'
      ),
      'ok', v_request_id
    );

    INSERT INTO _boot_outcome (
      outcome, action, group_id, user_id, identity_id, login_name,
      status, auth_version, changed, password_reset_required
    ) VALUES (
      'activated_with_password_rotation', 'activate', v_group_id, v_user_id, v_identity_id, v_login_name,
      'active', v_new_version, true, false
    );
  ELSE
    INSERT INTO public.audit_logs (
      actor_user_id, actor_identity, action, object_type, object_id,
      before_data, after_data, result, request_id
    ) VALUES (
      v_actor_user_id, v_actor_identity, 'auth.password_reset', 'identity', v_identity_id,
      jsonb_build_object('status', v_before_status, 'password_reset_required', true),
      jsonb_build_object(
        'status', v_before_status,
        'change_ticket', v_change_ticket,
        'approved_by', btrim(v_approved_by),
        'password_rotated', true,
        'password_reset_required', false,
        'auth_version', v_new_version,
        'revoked_sessions', v_revoked_sessions,
        'via', 'bootstrap_controlled_script'
      ),
      'ok', v_request_id
    );

    INSERT INTO _boot_outcome (
      outcome, action, group_id, user_id, identity_id, login_name,
      status, auth_version, changed, password_reset_required
    ) VALUES (
      'password_rotated', 'rotate-password', v_group_id, v_user_id, v_identity_id, v_login_name,
      v_before_status, v_new_version, true, false
    );
  END IF;
END
$bootstrap$;

COMMIT;

SELECT row_to_json(t)::text FROM _boot_outcome t;
