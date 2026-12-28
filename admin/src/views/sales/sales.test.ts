import { describe, expect, it } from 'vitest'

import type { SalesFollowUp, SalesVisit } from '@/api/types'
import {
  emptyFollowUpFilters,
  emptyVisitFilters,
  filterFollowUps,
  filterVisits,
  formatSalesDateTime,
  visitCoordinateText,
  visitLocationText,
} from './sales'

const visits: SalesVisit[] = [
  {
    visit_id: 1,
    customer_id: 11,
    salesperson_id: 7,
    latitude: 24.4798,
    longitude: 118.0894,
    address_text: '厦门市思明区软件园',
    photo_file_id: 99,
    checked_in_at: '2026-12-21T02:00:00Z',
  },
  {
    visit_id: 2,
    customer_id: 12,
    salesperson_id: 8,
    latitude: 24.5,
    longitude: 118.1,
    address_text: '',
    photo_file_id: 100,
    checked_in_at: '2026-12-20T02:00:00Z',
  },
]

const followUps: SalesFollowUp[] = [
  {
    follow_up_id: 1,
    customer_id: 11,
    salesperson_id: 7,
    content: '客户反馈需要追加陈列',
    created_at: '2026-12-21T02:00:00Z',
  },
  {
    follow_up_id: 2,
    customer_id: 12,
    salesperson_id: 8,
    content: '约定周五回访',
    created_at: '2026-12-20T02:00:00Z',
  },
]

describe('业务员只读页纯逻辑', () => {
  it('打卡列表按客户 / 业务员 / 地点筛选', () => {
    expect(filterVisits(visits, emptyVisitFilters())).toHaveLength(2)
    expect(filterVisits(visits, { customerId: '11', salespersonId: '', address: '' })).toHaveLength(1)
    expect(filterVisits(visits, { customerId: '', salespersonId: '8', address: '' })).toHaveLength(1)
    expect(
      filterVisits(visits, { customerId: '', salespersonId: '', address: '软件园' }).map(
        (item) => item.visit_id,
      ),
    ).toEqual([1])
    expect(
      filterVisits(visits, { customerId: '', salespersonId: '', address: '24.5' }).map(
        (item) => item.visit_id,
      ),
    ).toEqual([2])
  })

  it('跟进记录按客户 / 业务员 / 内容筛选', () => {
    expect(filterFollowUps(followUps, emptyFollowUpFilters())).toHaveLength(2)
    expect(filterFollowUps(followUps, { customerId: '12', salespersonId: '', keyword: '' })).toHaveLength(1)
    expect(filterFollowUps(followUps, { customerId: '', salespersonId: '7', keyword: '' })).toHaveLength(1)
    expect(
      filterFollowUps(followUps, { customerId: '', salespersonId: '', keyword: '陈列' }).map(
        (item) => item.follow_up_id,
      ),
    ).toEqual([1])
  })

  it('地点为空显示 —；坐标固定 6 位小数；时间空值 —', () => {
    expect(visitLocationText(visits[1]!)).toBe('—')
    expect(visitLocationText(visits[0]!)).toBe('厦门市思明区软件园')
    expect(visitCoordinateText(visits[0]!)).toBe('24.479800, 118.089400')
    expect(formatSalesDateTime(null)).toBe('—')
  })
})
