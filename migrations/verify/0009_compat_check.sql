-- =============================================================================
-- 0009 兼容核对（M4-01）
--
-- 用法：psql -v ON_ERROR_STOP=1 -d <db> -f migrations/verify/0009_compat_check.sql
-- 判定：看退出码；任何违反 0009 新约束的历史/存量行都会 RAISE EXCEPTION。
-- 只读、可重复执行；空库（0 行）与升级库（含 AS0009UP/TK0009UP 种子）均必须通过。
--
-- 核对项：
--   1) after_sales 收货信息：received_at 非空必须有 received_by + warehouse_id
--   2) after_sales 渠道配对：staff → admin；customer → miniprogram
--   3) after_sales 状态时间：closed/cancelled 必须有对应时间
--   4) refunds 线下目标：offline 且 processing/succeeded/unknown 必须有退款人 + 收款方
--   5) refunds 成功时间：succeeded 必须有 finished_at；attempt_no > 0
--   6) order_coupons 回退额度：0 ≤ restored_cent ≤ min(face_cent, discount_cent) 且三态一致
--   7) M3-09 待办退款（after_sale_id IS NULL, pending）仍存在且未被 0009 约束误伤（仅提示）
-- =============================================================================
\set ON_ERROR_STOP on
\set QUIET on

DO $$
DECLARE
  v_bad bigint;
  v_legacy_refunds bigint;
BEGIN
  SELECT count(*) INTO v_bad
    FROM after_sales
   WHERE received_at IS NOT NULL
     AND (received_by IS NULL OR warehouse_id IS NULL);
  IF v_bad > 0 THEN
    RAISE EXCEPTION '0009 兼容核对失败：% 行售后有 received_at 但缺收货人/仓库（历史数据需先人工回填）', v_bad;
  END IF;

  SELECT count(*) INTO v_bad
    FROM after_sales
   WHERE (initiated_by = 'staff' AND initiated_channel <> 'admin')
      OR (initiated_by = 'customer' AND initiated_channel <> 'miniprogram');
  IF v_bad > 0 THEN
    RAISE EXCEPTION '0009 兼容核对失败：% 行售后发起渠道与 initiated_by 不配对', v_bad;
  END IF;

  SELECT count(*) INTO v_bad
    FROM after_sales
   WHERE (status = 'cancelled' AND cancelled_at IS NULL)
      OR (status = 'closed' AND closed_at IS NULL);
  IF v_bad > 0 THEN
    RAISE EXCEPTION '0009 兼容核对失败：% 行售后终态缺少 cancelled_at/closed_at', v_bad;
  END IF;

  SELECT count(*) INTO v_bad
    FROM refunds
   WHERE channel = 'offline'
     AND status IN ('processing', 'succeeded', 'unknown')
     AND (btrim(COALESCE(refund_person, '')) = '' OR btrim(COALESCE(payee, '')) = '');
  IF v_bad > 0 THEN
    RAISE EXCEPTION '0009 兼容核对失败：% 行线下退款缺退款人/收款方', v_bad;
  END IF;

  SELECT count(*) INTO v_bad
    FROM refunds
   WHERE (status = 'succeeded' AND finished_at IS NULL)
      OR attempt_no <= 0;
  IF v_bad > 0 THEN
    RAISE EXCEPTION '0009 兼容核对失败：% 行退款成功缺 finished_at 或 attempt_no 非正', v_bad;
  END IF;

  SELECT count(*) INTO v_bad
    FROM order_coupons
   WHERE restored_cent < 0
      OR restored_cent > LEAST(face_cent, discount_cent)
      OR (restored_cent = 0) <> (restored_status IS NULL)
      OR (restored_cent = 0) <> (restored_at IS NULL);
  IF v_bad > 0 THEN
    RAISE EXCEPTION '0009 兼容核对失败：% 行订单券回退额/状态不一致', v_bad;
  END IF;

  SELECT count(*) INTO v_bad
    FROM after_sales
   WHERE status IN ('approved', 'awaiting_goods', 'rejected')
     AND (reviewed_by IS NULL OR reviewed_at IS NULL
          OR (reviewed_by IS NULL) <> (reviewed_at IS NULL));
  IF v_bad > 0 THEN
    RAISE EXCEPTION '0009/0010 兼容核对失败：% 行已审核售后缺审核人/时间', v_bad;
  END IF;

  SELECT count(*) INTO v_legacy_refunds
    FROM refunds
   WHERE after_sale_id IS NULL AND status = 'pending';
  RAISE NOTICE '0009 兼容核对通过：M3-09 待办退款 % 行保持 pending，未被新约束误伤', v_legacy_refunds;
END $$;
