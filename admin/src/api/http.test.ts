import { describe, expect, it, vi } from 'vitest'

import { clearToken, request, setToken, toApiError } from './http'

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

describe('request', () => {
  it('额外请求头（X-Acting-Customer-Id）与内置头合并', async () => {
    setToken('tok-1')
    const calls: Array<{ url: string; init: RequestInit }> = []
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string, init: RequestInit = {}) => {
        calls.push({ url, init })
        return new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { 'content-type': 'application/json' },
        })
      }),
    )
    try {
      await request('POST', '/orders/XS202612210001/after-sales', {
        body: { kind: 'refund_only' },
        idempotencyKey: 'key-1',
        headers: { 'X-Acting-Customer-Id': '5' },
      })
      expect(calls).toHaveLength(1)
      const headers = calls[0].init.headers as Record<string, string>
      expect(headers['X-Acting-Customer-Id']).toBe('5')
      expect(headers['Idempotency-Key']).toBe('key-1')
      expect(headers.Authorization).toBe('Bearer tok-1')
      expect(headers['Content-Type']).toBe('application/json')
    } finally {
      clearToken()
      vi.unstubAllGlobals()
    }
  })
})
