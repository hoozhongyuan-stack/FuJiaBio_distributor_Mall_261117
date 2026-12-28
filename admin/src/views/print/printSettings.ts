/**
 * 打印设置页的视图逻辑（可单测）：默认值、保存成功提示与 422 字段错误映射。
 */

import { ApiError } from '@/api/http'
import type { PrintSettings } from '@/api/types'

export const PRINT_SETTINGS_SAVED_TEXT = '已生效于下一次打印，不影响已打印版本'

export function emptyPrintSettings(): PrintSettings {
  return {
    shop_name: '',
    shop_phone: '',
    lines_per_page: 12,
    margin_mm: 12,
    footer_note: '',
    paper_size: 'A4',
  }
}

export interface SettingsSaveOutcome {
  kind: 'validation' | 'error'
  fields: Record<string, string>
  message: string
}

export function describeSettingsSaveError(error: unknown): SettingsSaveOutcome {
  if (error instanceof ApiError) {
    if (error.status === 422) {
      const fields: Record<string, string> = {}
      for (const item of error.details) {
        fields[item.field] = item.reason
      }
      return { kind: 'validation', fields, message: '请检查表单填写' }
    }
    return {
      kind: 'error',
      fields: {},
      message: `${error.message}（${error.code}）`,
    }
  }
  return { kind: 'error', fields: {}, message: '保存失败，请稍后重试' }
}
