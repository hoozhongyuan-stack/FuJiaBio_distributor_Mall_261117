/**
 * M5-00 定向发放批次的后台表单逻辑（可单测，不依赖 DOM）。
 *
 * 口径（docs/M5-方案与验收用例.md D-M5-02/D-M5-05）：
 * - 目标三选一：customers（显式客户名单，去重后 ≥1）、level（等级 id）、group（客户分组名）；
 * - 批次状态由 withdrawn_at 派生：issued / withdrawn；只有 issued 可撤回；
 * - 前端只做表单校验与参数拼装，券状态/余量/权限/幂等全部以后端判定为准。
 */

import type { CouponBatch } from '@/api/types'

export type CouponBatchTargetType = 'customers' | 'level' | 'group'

export interface CouponBatchForm {
  couponId: number | null
  targetType: CouponBatchTargetType
  customerIdsText: string
  targetRef: string
}

export interface CouponBatchPayload {
  coupon_id: number
  target_type: CouponBatchTargetType
  target_ref?: string
  customer_ids?: number[]
}

export interface FieldIssue {
  field: string
  reason: string
}

export interface CouponBatchBuildResult {
  payload: CouponBatchPayload | null
  issues: FieldIssue[]
}

export function emptyCouponBatchForm(): CouponBatchForm {
  return {
    couponId: null,
    targetType: 'customers',
    customerIdsText: '',
    targetRef: '',
  }
}

/** 解析客户名单（逗号/空格/换行分隔；仅保留正整数并去重，非法片段单独返回）。 */
export function parseCustomerIdList(text: string): { ids: number[]; invalid: string[] } {
  const ids: number[] = []
  const invalid: string[] = []
  const seen = new Set<number>()
  for (const token of text.split(/[\s,，;；]+/)) {
    const trimmed = token.trim()
    if (trimmed === '') continue
    if (!/^[1-9][0-9]*$/.test(trimmed)) {
      invalid.push(trimmed)
      continue
    }
    const value = Number(trimmed)
    if (!Number.isSafeInteger(value)) {
      invalid.push(trimmed)
      continue
    }
    if (!seen.has(value)) {
      seen.add(value)
      ids.push(value)
    }
  }
  return { ids, invalid }
}

/** 组装创建批次请求体；返回定位到字段的问题列表（为空才可提交）。 */
export function buildCouponBatchPayload(form: CouponBatchForm): CouponBatchBuildResult {
  const issues: FieldIssue[] = []
  if (form.couponId === null || !Number.isSafeInteger(form.couponId) || form.couponId <= 0) {
    issues.push({ field: 'coupon_id', reason: '请选择要发放的券' })
  }
  if (!['customers', 'level', 'group'].includes(form.targetType)) {
    issues.push({ field: 'target_type', reason: '目标类型只支持客户名单 / 等级 / 分组' })
  }
  if (form.targetType === 'customers') {
    const { ids, invalid } = parseCustomerIdList(form.customerIdsText)
    if (invalid.length > 0) {
      issues.push({
        field: 'customer_ids',
        reason: `存在非法客户 id：${invalid.slice(0, 5).join('、')}`,
      })
    }
    if (ids.length === 0) {
      issues.push({ field: 'customer_ids', reason: '请至少填写一个客户 id' })
    }
    if (form.targetRef.trim() !== '') {
      issues.push({ field: 'target_ref', reason: '按客户名单发放时无需填写目标值' })
    }
    if (issues.length > 0 || form.couponId === null) {
      return { payload: null, issues }
    }
    return {
      payload: { coupon_id: form.couponId, target_type: 'customers', customer_ids: ids },
      issues,
    }
  }
  const targetRef = form.targetRef.trim()
  if (targetRef === '') {
    issues.push({
      field: 'target_ref',
      reason: form.targetType === 'level' ? '请填写等级 id' : '请填写客户分组名',
    })
  } else if (form.targetType === 'level' && !/^[1-9][0-9]*$/.test(targetRef)) {
    issues.push({ field: 'target_ref', reason: '等级 id 必须为正整数' })
  }
  if (issues.length > 0 || form.couponId === null) {
    return { payload: null, issues }
  }
  return {
    payload: { coupon_id: form.couponId, target_type: form.targetType, target_ref: targetRef },
    issues,
  }
}

export function batchStatusLabel(status: string | null | undefined): string {
  switch (status) {
    case 'issued':
      return '已发放'
    case 'withdrawn':
      return '已撤回'
    case undefined:
    case null:
      return '—'
    default:
      return status
  }
}

export function targetTypeLabel(targetType: string): string {
  switch (targetType) {
    case 'customers':
      return '客户名单'
    case 'level':
      return '客户等级'
    case 'group':
      return '客户分组'
    default:
      return targetType
  }
}

export function targetText(batch: Pick<CouponBatch, 'target_type' | 'target_ref'>): string {
  if (batch.target_type === 'customers') return '指定客户'
  const ref = batch.target_ref || '—'
  return `${targetTypeLabel(batch.target_type)} ${ref}`
}

export function canWithdrawBatch(batch: Pick<CouponBatch, 'status' | 'withdrawn_at'>): boolean {
  return batch.status === 'issued' && batch.withdrawn_at === null
}

/** 批次台账摘要：目标/成功/失败/回补/作废/跳过/已用。 */
export function batchCountsSummary(batch: CouponBatch): string {
  return `目标 ${batch.target_count} / 成功 ${batch.success_count} / 失败 ${batch.fail_count}`
}

export function batchWithdrawSummary(batch: CouponBatch): string {
  if (batch.withdrawn_at === null) return '—'
  return `回补 ${batch.restored_qty} / 作废 ${batch.voided_instances} / 跳过 ${batch.occupied_skipped} / 已用 ${batch.used_untouched}`
}

export function formatBatchTime(value: string | null): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}
