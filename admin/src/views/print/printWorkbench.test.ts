import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import {
  canConfirmPrint,
  describeWorkbenchError,
  workbenchEmptyText,
} from './printWorkbench'

describe('打印工作台视图逻辑', () => {
  it('空态文案', () => {
    expect(workbenchEmptyText()).toBe('选择订单开始打印')
  })

  it('仅待核实出纸且勾选「我已核对实际出纸」才可确认', () => {
    expect(canConfirmPrint('pending', true, false)).toBe(true)
    expect(canConfirmPrint('pending', false, false)).toBe(false)
    expect(canConfirmPrint('pending', true, true)).toBe(false)
    expect(canConfirmPrint('printed', true, false)).toBe(false)
    expect(canConfirmPrint('failed', true, false)).toBe(false)
    expect(canConfirmPrint(undefined, true, false)).toBe(false)
  })

  it('409 读取顶层 current_status/allowed_actions 并要求刷新', () => {
    const error = new ApiError({
      status: 409,
      code: 'NOTE_VERSION_VOID',
      message: '版本已作废',
      requestId: 'req-wb-409',
      currentStatus: 'void',
      allowedActions: ['reprint'],
    })
    const result = describeWorkbenchError(error)
    expect(result.kind).toBe('conflict')
    expect(result.refresh).toBe(true)
    expect(result.currentStatus).toBe('void')
    expect(result.allowedActions).toEqual(['reprint'])
    expect(result.message).toContain('void')
  })

  it('403 统一为「无打印权限」', () => {
    const error = new ApiError({
      status: 403,
      code: 'FORBIDDEN',
      message: '无权限',
      requestId: 'req-wb-403',
    })
    expect(describeWorkbenchError(error)).toMatchObject({
      kind: 'forbidden',
      message: '无打印权限',
      refresh: false,
    })
  })
})
