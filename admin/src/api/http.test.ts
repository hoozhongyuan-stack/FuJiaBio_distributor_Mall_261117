import { describe, expect, it } from 'vitest'

import { toApiError } from './http'

describe('toApiError', () => {
  it('409 的状态字段在顶层，原样读出来给页面', () => {
    const error = toApiError(
      409,
      {
        code: 'STATE_CONFLICT',
        message: '状态冲突：当前状态 closed',
        request_id: 'req-1',
        current_status: 'closed',
        allowed_actions: ['requote'],
        details: [],
      },
      'hdr-1',
    )
    expect(error.status).toBe(409)
    expect(error.code).toBe('STATE_CONFLICT')
    expect(error.currentStatus).toBe('closed')
    expect(error.allowedActions).toEqual(['requote'])
    // 追踪号优先取响应体（契约保证与响应头一致）
    expect(error.requestId).toBe('req-1')
  })

  it('422 的 details 是字段数组，按 field 定位控件', () => {
    const error = toApiError(
      422,
      {
        code: 'VALIDATION_FAILED',
        message: '参数校验失败',
        request_id: 'req-2',
        details: [
          { field: 'face_cent', reason: '面额必须大于零' },
          { field: 'level_ids', reason: '至少选择一个适用等级' },
        ],
      },
      '',
    )
    expect(error.details.map((item) => item.field)).toEqual(['face_cent', 'level_ids'])
    expect(error.requestId).toBe('req-2')
  })

  it('details 放在 details 里的状态字段不被当顶层读（放进 details 算违规）', () => {
    const error = toApiError(
      409,
      {
        code: 'STATE_CONFLICT',
        message: '状态冲突',
        request_id: 'req-3',
        details: [{ field: 'current_status', reason: 'closed' }],
      },
      '',
    )
    expect(error.currentStatus).toBeUndefined()
    expect(error.allowedActions).toEqual([])
  })

  it('非 JSON 响应按状态码兜底，不抛解析异常', () => {
    const error = toApiError(502, null, 'hdr-9')
    expect(error.code).toBe('HTTP_502')
    expect(error.requestId).toBe('hdr-9')
    expect(error.message).toContain('502')
  })
})
