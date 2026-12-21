import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'

import { dashboardYuanText, describeDashboardError, scopeText } from './dashboard'

describe('dashboard 纯逻辑（M5-05）', () => {
  it('四维范围文案：全仓 / 空范围 fail-closed / 指定仓库 / 近 N 月 / 客户归属', () => {
    expect(scopeText({ warehouse_ids: null, owner_salesperson: null, months_limit: null })).toBe(
      '仓库：全店 · 不限时间',
    )
    expect(
      scopeText({ warehouse_ids: [], owner_salesperson: null, months_limit: null }),
    ).toContain('无授权仓库（空范围）')
    expect(
      scopeText({ warehouse_ids: [2, 5], owner_salesperson: 9, months_limit: 6 }),
    ).toBe('仓库：#2、#5 · 近 6 个月 · 客户归属业务员 #9')
  })

  it('成本/毛利 numeric 字符串展示两位小数；null 为 —', () => {
    expect(dashboardYuanText(null)).toBe('—')
    expect(dashboardYuanText('312.00000000')).toBe('312.00')
    expect(dashboardYuanText('372.5')).toBe('372.50')
    expect(dashboardYuanText('-12.345')).toBe('-12.345')
  })

  it('错误文案：403 提示仅登录员工可用；其他透传 message', () => {
    const forbidden = new ApiError({
      status: 403,
      code: 'FORBIDDEN',
      message: '无权限',
      requestId: 'req-1',
    })
    expect(describeDashboardError(forbidden)).toContain('仅登录员工可用')
    expect(describeDashboardError(new Error('网络错误'))).toBe('网络错误')
  })
})
