import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import {
  buildTaskQuery,
  describeTaskError,
  emptyTaskFilters,
  formatTaskAmount,
  showTaskFee,
  taskHistoryEmptyText,
  taskListEmptyText,
} from './taskList'

describe('配送任务列表视图逻辑', () => {
  it('空态文案覆盖列表与交接历史', () => {
    expect(taskListEmptyText()).toBe('没有符合条件的配送任务')
    expect(taskHistoryEmptyText()).toBe('出库后自动生成')
  })

  it('409 读取顶层 current_status 与 allowed_actions 并刷新', () => {
    const error = new ApiError({
      status: 409,
      code: 'TRANSFER_NOT_ALLOWED',
      message: '存在待确认转单',
      requestId: 'req-task-409',
      currentStatus: 'pending_assign',
      allowedActions: ['assign'],
    })
    const result = describeTaskError(error)
    expect(result.kind).toBe('conflict')
    expect(result.refresh).toBe(true)
    expect(result.currentStatus).toBe('pending_assign')
    expect(result.allowedActions).toEqual(['assign'])
  })

  it('金额统一走 formatCent', () => {
    expect(formatTaskAmount(4800)).toBe('48.00')
    expect(formatTaskAmount(123456)).toBe('1,234.56')
  })

  it('配送费列双条件隐藏（can_view_cost 与 cost.view 缺一不可）', () => {
    expect(showTaskFee(true, true)).toBe(true)
    expect(showTaskFee(false, true)).toBe(false)
    expect(showTaskFee(true, false)).toBe(false)
  })

  it('筛选空值不下发，非法 id 丢弃', () => {
    expect(buildTaskQuery(emptyTaskFilters(), 1)).toEqual({
      status: undefined,
      courier_id: undefined,
      warehouse_id: undefined,
      delivery_area_id: undefined,
      cod_only: undefined,
      abnormal_only: undefined,
      page: 1,
      page_size: 20,
    })
    const query = buildTaskQuery(
      {
        ...emptyTaskFilters(),
        status: 'delivering',
        courierId: '7',
        warehouseId: 'abc',
        abnormalOnly: true,
      },
      2,
      20,
    )
    expect(query.status).toBe('delivering')
    expect(query.courier_id).toBe(7)
    expect(query.warehouse_id).toBeUndefined()
    expect(query.abnormal_only).toBe(true)
    expect(query.page).toBe(2)
  })
})
