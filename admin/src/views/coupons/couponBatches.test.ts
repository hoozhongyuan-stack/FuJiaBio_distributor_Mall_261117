import { describe, expect, it } from 'vitest'

import type { CouponBatch } from '@/api/types'

import {
  batchCountsSummary,
  batchStatusLabel,
  batchWithdrawSummary,
  buildCouponBatchPayload,
  canWithdrawBatch,
  emptyCouponBatchForm,
  formatBatchTime,
  parseCustomerIdList,
  targetText,
  targetTypeLabel,
} from './couponBatches'

function batch(overrides: Partial<CouponBatch> = {}): CouponBatch {
  return {
    batch_no: 'FF202612210001',
    coupon_id: 7,
    target_type: 'customers',
    target_ref: '',
    target_count: 3,
    deducted_qty: 3,
    success_count: 1,
    fail_count: 2,
    restored_qty: 0,
    voided_instances: 0,
    occupied_skipped: 0,
    used_untouched: 0,
    status: 'issued',
    issued_by: 1,
    created_at: '2026-12-21T02:00:00Z',
    withdrawn_at: null,
    ...overrides,
  }
}

describe('couponBatches 表单与展示口径（M5-00）', () => {
  it('解析客户名单：逗号/空格/换行分隔、去重、保留顺序并报告非法片段', () => {
    expect(parseCustomerIdList('3, 1\n3  2；abc，0 -5')).toEqual({
      ids: [3, 1, 2],
      invalid: ['abc', '0', '-5'],
    })
    expect(parseCustomerIdList('   ')).toEqual({ ids: [], invalid: [] })
  })

  it('客户名单目标：组装 customer_ids 并校验券/空名单/非法 id/多余 target_ref', () => {
    const ok = buildCouponBatchPayload({
      couponId: 9,
      targetType: 'customers',
      customerIdsText: '2, 5 2',
      targetRef: '',
    })
    expect(ok.issues).toEqual([])
    expect(ok.payload).toEqual({ coupon_id: 9, target_type: 'customers', customer_ids: [2, 5] })

    const empty = buildCouponBatchPayload({ ...emptyCouponBatchForm(), couponId: 9 })
    expect(empty.payload).toBeNull()
    expect(empty.issues.map((item) => item.field)).toEqual(['customer_ids'])

    const bad = buildCouponBatchPayload({
      couponId: null,
      targetType: 'customers',
      customerIdsText: 'abc',
      targetRef: 'x',
    })
    expect(bad.payload).toBeNull()
    expect(bad.issues.map((item) => item.field).sort()).toEqual([
      'coupon_id',
      'customer_ids',
      'customer_ids',
      'target_ref',
    ])
  })

  it('等级目标：target_ref 必须为正整数 id 且去空格', () => {
    const ok = buildCouponBatchPayload({
      couponId: 3,
      targetType: 'level',
      customerIdsText: '忽略',
      targetRef: '  12 ',
    })
    expect(ok.issues).toEqual([])
    expect(ok.payload).toEqual({ coupon_id: 3, target_type: 'level', target_ref: '12' })

    const bad = buildCouponBatchPayload({
      couponId: 3,
      targetType: 'level',
      customerIdsText: '',
      targetRef: 'abc',
    })
    expect(bad.payload).toBeNull()
    expect(bad.issues[0]?.field).toBe('target_ref')
  })

  it('分组目标：target_ref 必填且 trim 后提交', () => {
    const ok = buildCouponBatchPayload({
      couponId: 4,
      targetType: 'group',
      customerIdsText: '',
      targetRef: '  浦东一组  ',
    })
    expect(ok.payload).toEqual({ coupon_id: 4, target_type: 'group', target_ref: '浦东一组' })

    const empty = buildCouponBatchPayload({
      couponId: 4,
      targetType: 'group',
      customerIdsText: '',
      targetRef: '   ',
    })
    expect(empty.payload).toBeNull()
    expect(empty.issues).toEqual([{ field: 'target_ref', reason: '请填写客户分组名' }])
  })

  it('非法目标类型被拒绝', () => {
    const result = buildCouponBatchPayload({
      couponId: 1,
      targetType: 'all' as never,
      customerIdsText: '',
      targetRef: '',
    })
    expect(result.payload).toBeNull()
    expect(result.issues.some((item) => item.field === 'target_type')).toBe(true)
  })

  it('状态与目标文案：issued/withdrawn/未知原样回显', () => {
    expect(batchStatusLabel('issued')).toBe('已发放')
    expect(batchStatusLabel('withdrawn')).toBe('已撤回')
    expect(batchStatusLabel('other')).toBe('other')
    expect(batchStatusLabel(null)).toBe('—')
    expect(targetTypeLabel('customers')).toBe('客户名单')
    expect(targetTypeLabel('level')).toBe('客户等级')
    expect(targetTypeLabel('group')).toBe('客户分组')
    expect(targetTypeLabel('x')).toBe('x')
  })

  it('批次展示：目标摘要/撤回摘要/状态可撤回判定', () => {
    const issued = batch()
    expect(targetText(issued)).toBe('指定客户')
    expect(targetText(batch({ target_type: 'level', target_ref: '2' }))).toBe('客户等级 2')
    expect(targetText(batch({ target_type: 'group', target_ref: 'A组' }))).toBe('客户分组 A组')
    expect(batchCountsSummary(issued)).toBe('目标 3 / 成功 1 / 失败 2')
    expect(batchWithdrawSummary(issued)).toBe('—')
    expect(canWithdrawBatch(issued)).toBe(true)

    const withdrawn = batch({
      status: 'withdrawn',
      withdrawn_at: '2026-12-21T03:00:00Z',
      restored_qty: 2,
      voided_instances: 1,
      occupied_skipped: 4,
      used_untouched: 5,
    })
    expect(batchWithdrawSummary(withdrawn)).toBe('回补 2 / 作废 1 / 跳过 4 / 已用 5')
    expect(canWithdrawBatch(withdrawn)).toBe(false)
  })

  it('时间展示：空值显示 —', () => {
    expect(formatBatchTime(null)).toBe('—')
    expect(formatBatchTime('2026-12-21T02:00:00Z')).not.toBe('—')
  })
})
