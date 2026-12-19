import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import {
  canForceTransfer,
  describeTaskDetailError,
  missingPagesLabel,
} from './taskDetail'

describe('配送任务详情视图逻辑', () => {
  it('409 读取顶层 current_status/allowed_actions 并刷新', () => {
    const error = new ApiError({
      status: 409,
      code: 'TRANSFER_NOT_ALLOWED',
      message: '任务已由他人接手',
      requestId: 'req-detail-409',
      currentStatus: 'pending_grab',
      allowedActions: ['unpublish', 'grab'],
    })
    const result = describeTaskDetailError(error)
    expect(result.kind).toBe('conflict')
    expect(result.refresh).toBe(true)
    expect(result.currentStatus).toBe('pending_grab')
    expect(result.allowedActions).toEqual(['unpublish', 'grab'])
  })

  it('403 统一为「无配送管理权限」', () => {
    const error = new ApiError({
      status: 403,
      code: 'FORBIDDEN',
      message: '无权限',
      requestId: 'req-detail-403',
    })
    expect(describeTaskDetailError(error)).toMatchObject({
      kind: 'forbidden',
      message: '无配送管理权限',
    })
  })

  it('强制转单只认后端 can_force_transfer，不按任务状态推断', () => {
    expect(canForceTransfer({ can_force_transfer: true })).toBe(true)
    expect(canForceTransfer({ can_force_transfer: false })).toBe(false)
    expect(canForceTransfer({})).toBe(false)
    expect(canForceTransfer(null)).toBe(false)
  })

  it('缺联清单使用中文联次文案', () => {
    expect(missingPagesLabel(null)).toBe('—')
    expect(missingPagesLabel([])).toBe('—')
    expect(
      missingPagesLabel([
        { copy_kind: 'finance', page_no: 1 },
        { copy_kind: 'returned', page_no: 2 },
      ]),
    ).toBe('财务联第 1 页、回单联第 2 页')
  })
})
