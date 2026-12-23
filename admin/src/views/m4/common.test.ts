import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import {
  actionEnabled,
  costColumnVisible,
  describeActionError,
  labelOf,
  money,
  rowDecimalText,
} from './common'

function apiError(init: Partial<ConstructorParameters<typeof ApiError>[0]>): ApiError {
  return new ApiError({
    status: 409,
    code: 'STATE_CONFLICT',
    message: '状态冲突',
    requestId: 'req-m4',
    ...init,
  })
}

describe('M4 页面共用逻辑', () => {
  it('409 读顶层 current_status / allowed_actions 并要求刷新', () => {
    const result = describeActionError(
      apiError({ currentStatus: 'confirmed', allowedActions: ['void_settlement'] }),
      '无权限',
    )
    expect(result.kind).toBe('conflict')
    expect(result.currentStatus).toBe('confirmed')
    expect(result.allowedActions).toEqual(['void_settlement'])
    expect(result.refresh).toBe(true)
    expect(result.message).toContain('confirmed')
  })

  it('403 只提示无权限，不刷新、不跳登录', () => {
    const result = describeActionError(apiError({ status: 403, code: 'FORBIDDEN' }), '无结算权限')
    expect(result.kind).toBe('forbidden')
    expect(result.message).toBe('无结算权限')
    expect(result.refresh).toBe(false)
  })

  it('401 提示登录失效', () => {
    const result = describeActionError(
      apiError({ status: 401, code: 'AUTH_REQUIRED' }),
      '无权限',
    )
    expect(result.kind).toBe('unauthenticated')
  })

  it('422 展示业务错误码，非 ApiError 兜底文案', () => {
    const business = describeActionError(
      apiError({ status: 422, code: 'VALIDATION_FAILED', message: '金额非法' }),
      '无权限',
    )
    expect(business.kind).toBe('error')
    expect(business.message).toContain('VALIDATION_FAILED')
    expect(describeActionError(new Error('boom'), '无权限').message).toBe('请求失败，请稍后重试')
  })

  it('金额统一走 formatCent，空值显示 —', () => {
    expect(money(9600)).toBe('96.00')
    expect(money(-400)).toBe('-4.00')
    expect(money(null)).toBe('—')
    expect(money(undefined)).toBe('—')
  })

  it('numeric(18,8) 十进制字符串按元展示两位小数', () => {
    expect(rowDecimalText({ loss_value: '12.50000000' }, 'loss_value')).toBe('12.50')
    expect(rowDecimalText({ loss_value: '1234567.89000000' }, 'loss_value')).toBe('1,234,567.89')
    expect(rowDecimalText({ loss_value: null }, 'loss_value')).toBe('—')
    expect(rowDecimalText({}, 'loss_value')).toBe('—')
  })

  it('成本列必须双条件：can_view_cost 且 cost.view', () => {
    expect(costColumnVisible(true, true)).toBe(true)
    expect(costColumnVisible(true, false)).toBe(false)
    expect(costColumnVisible(false, true)).toBe(false)
    expect(costColumnVisible(undefined, true)).toBe(false)
  })

  it('动作按钮需授权项与 allowed_actions 同时满足', () => {
    expect(actionEnabled(['confirm_settlement'], 'confirm_settlement', true)).toBe(true)
    expect(actionEnabled(['confirm_settlement'], 'confirm_settlement', false)).toBe(false)
    expect(actionEnabled([], 'confirm_settlement', true)).toBe(false)
    expect(actionEnabled(undefined, 'confirm_settlement', true)).toBe(false)
  })

  it('未知状态原样回显，不在前端拼装', () => {
    const map = { draft: '草稿' }
    expect(labelOf(map, 'draft')).toBe('草稿')
    expect(labelOf(map, 'weird_state')).toBe('weird_state')
    expect(labelOf(map, null)).toBe('—')
  })
})
