import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import {
  PRINT_SETTINGS_SAVED_TEXT,
  describeSettingsSaveError,
  emptyPrintSettings,
} from './printSettings'

describe('打印设置视图逻辑', () => {
  it('首次进入为契约默认值（A4）', () => {
    expect(emptyPrintSettings()).toEqual({
      shop_name: '',
      shop_phone: '',
      lines_per_page: 12,
      margin_mm: 12,
      footer_note: '',
      paper_size: 'A4',
    })
  })

  it('保存成功提示明确「下一次打印生效、不影响已打印版本」', () => {
    expect(PRINT_SETTINGS_SAVED_TEXT).toBe('已生效于下一次打印，不影响已打印版本')
  })

  it('422 按 details[].field 映射到表单字段', () => {
    const error = new ApiError({
      status: 422,
      code: 'VALIDATION_FAILED',
      message: '参数校验失败',
      requestId: 'req-settings-422',
      details: [
        { field: 'lines_per_page', reason: '单页明细行数必须在 1 到 40 之间' },
        { field: 'margin_mm', reason: '页边距必须在 0 到 30 毫米之间' },
      ],
    })
    const outcome = describeSettingsSaveError(error)
    expect(outcome.kind).toBe('validation')
    expect(outcome.fields).toEqual({
      lines_per_page: '单页明细行数必须在 1 到 40 之间',
      margin_mm: '页边距必须在 0 到 30 毫米之间',
    })
  })

  it('非 422 返回错误码文案', () => {
    const error = new ApiError({
      status: 403,
      code: 'FORBIDDEN',
      message: '无权限',
      requestId: 'req-settings-403',
    })
    const outcome = describeSettingsSaveError(error)
    expect(outcome.kind).toBe('error')
    expect(outcome.fields).toEqual({})
    expect(outcome.message).toBe('无权限（FORBIDDEN）')
  })
})
