import { describe, expect, it } from 'vitest'

import {
  PRINT_QUEUE_TAB,
  dayEndIso,
  dayStartIso,
  emptyFilters,
  fromQuery,
  toQuery,
  toQueueRouteQuery,
  toRouteQuery,
} from './filters'

describe('order filters', () => {
  it('日期按北京时间取当天起止（不随浏览器时区漂移）', () => {
    expect(dayStartIso('2026-12-18')).toBe('2026-12-17T16:00:00.000Z')
    expect(dayEndIso('2026-12-18')).toBe('2026-12-18T15:59:59.999Z')
  })

  it('空值不下发，避免把「不限」变成空字符串筛选', () => {
    const query = toQuery(emptyFilters(), 2)
    expect(query).toEqual({ page: 2, page_size: 20 })
  })

  it('区间与数字字段按下发口径转换', () => {
    const filters = {
      ...emptyFilters(),
      orderNo: ' XS202612180001 ',
      dateRange: ['2026-12-01', '2026-12-18'],
      salespersonId: '12',
      warehouseId: 'abc',
      codOverdue: true,
      paymentMethod: 'cod',
    }
    const query = toQuery(filters, 1)
    expect(query.order_no).toBe('XS202612180001')
    expect(query.placed_from).toBe(dayStartIso('2026-12-01'))
    expect(query.placed_to).toBe(dayEndIso('2026-12-18'))
    expect(query.salesperson_id).toBe(12)
    expect(query.warehouse_id).toBeUndefined()
    expect(query.cod_overdue).toBe(true)
    expect(query.payment_method).toBe('cod')
  })

  it('URL query 往返后筛选与页码不变', () => {
    const filters = {
      ...emptyFilters(),
      company: '富佳',
      dateRange: ['2026-12-01', '2026-12-02'],
      status: 'pending_payment',
      codOverdue: true,
    }
    const routeQuery = toRouteQuery(filters, 3)
    expect(routeQuery).not.toHaveProperty('phone')
    const restored = fromQuery(routeQuery)
    expect(restored.filters).toEqual(filters)
    expect(restored.page).toBe(3)
  })

  it('页码非法时回到第一页', () => {
    expect(fromQuery({ page: '0' }).page).toBe(1)
    expect(fromQuery({}).page).toBe(1)
  })

  it('待打印队列 URL 往返保留 tab=to_print（查询/翻页/清空不掉回订单列表）', () => {
    const filters = {
      ...emptyFilters(),
      status: 'pending_print',
      printStatus: 'failed',
      orderNo: 'XS202612190001',
    }
    const routeQuery = toQueueRouteQuery(filters, 2)
    expect(routeQuery.tab).toBe(PRINT_QUEUE_TAB)
    expect(routeQuery.print_status).toBe('failed')
    expect(routeQuery.page).toBe('2')
    const restored = fromQuery(routeQuery)
    expect(restored.filters).toEqual(filters)
    expect(restored.page).toBe(2)
    // 清空筛选后仍保留 tab 与默认主状态。
    const cleared = toQueueRouteQuery(
      { ...emptyFilters(), status: 'pending_print' },
      1,
    )
    expect(cleared.tab).toBe(PRINT_QUEUE_TAB)
    expect(cleared.status).toBe('pending_print')
    expect(cleared.print_status).toBeUndefined()
  })
})
