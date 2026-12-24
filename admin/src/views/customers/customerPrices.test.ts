import { describe, expect, it } from 'vitest'

import type { CustomerEffectivePrice } from '@/api/types'

import {
  BULK_PRICE_MODE_OPTIONS,
  PRICE_SOURCE_FILTER_OPTIONS,
  PRICE_STATE_FILTER_OPTIONS,
  bulkPriceFormIssues,
  bulkPriceModeHint,
  bulkPriceRequest,
  centToYuanInput,
  couponAllowedText,
  customerPriceSourceTagType,
  customerPriceSourceText,
  customerPriceUnits,
  emptyPriceFilters,
  filterCustomerPrices,
  hasActivePriceFilters,
  paginatePriceRows,
} from './customerPrices'

function row(overrides: Partial<CustomerEffectivePrice> = {}): CustomerEffectivePrice {
  return {
    sku_unit_id: 1,
    sku_code: 'SP001',
    unit_name: '箱',
    amount_cent: 4680,
    price_source: 'level_discount',
    coupon_allowed: true,
    has_customer_price: false,
    ...overrides,
  }
}

describe('一客一价纯逻辑', () => {
  it('来源文案：专属价单列，其余回落显示「等级价/折扣」', () => {
    expect(customerPriceSourceText('customer')).toBe('专属价')
    expect(customerPriceSourceText('level_fixed')).toBe('等级价/折扣')
    expect(customerPriceSourceText('level_discount')).toBe('等级价/折扣')
    expect(customerPriceSourceText('base')).toBe('等级价/折扣')
    expect(customerPriceSourceText(null)).toBe('—')
    // 语义色收敛：专属价用信息蓝、其余中性，共两种且不借 warning 橙
    expect(customerPriceSourceTagType('customer')).toBe('primary')
    expect(customerPriceSourceTagType('level_discount')).toBe('info')
    expect(customerPriceSourceTagType('base')).toBe('info')
    expect(couponAllowedText(true)).toBe('可用券')
    expect(couponAllowedText(false)).toBe('禁券')
  })

  it('客户端筛选：关键字 / 来源分类 / 单位 / 价格状态', () => {
    const items = [
      row(),
      row({ sku_unit_id: 2, sku_code: 'SP002', unit_name: '瓶', price_source: 'customer', has_customer_price: true }),
      row({ sku_unit_id: 3, sku_code: 'SP003', unit_name: '箱', price_source: 'customer' }),
    ]
    const ids = new Set([3])
    const base = emptyPriceFilters()
    expect(hasActivePriceFilters(base)).toBe(false)
    expect(PRICE_SOURCE_FILTER_OPTIONS.map((item) => item.value)).toEqual(['all', 'customer', 'level'])
    expect(PRICE_STATE_FILTER_OPTIONS.map((item) => item.value)).toEqual(['all', 'set', 'unset'])
    expect(customerPriceUnits(items)).toEqual(['瓶', '箱'])

    expect(filterCustomerPrices(items, base, ids)).toHaveLength(3)
    expect(filterCustomerPrices(items, { ...base, keyword: 'sp002' }, ids).map((i) => i.sku_unit_id)).toEqual([2])
    expect(filterCustomerPrices(items, { ...base, keyword: '箱' }, ids).map((i) => i.sku_unit_id)).toEqual([1, 3])
    expect(filterCustomerPrices(items, { ...base, source: 'customer' }, ids).map((i) => i.sku_unit_id)).toEqual([2, 3])
    expect(filterCustomerPrices(items, { ...base, source: 'level' }, ids).map((i) => i.sku_unit_id)).toEqual([1])
    expect(filterCustomerPrices(items, { ...base, unit: '箱' }, ids).map((i) => i.sku_unit_id)).toEqual([1, 3])
    expect(filterCustomerPrices(items, { ...base, status: 'set' }, ids).map((i) => i.sku_unit_id)).toEqual([2, 3])
    expect(filterCustomerPrices(items, { ...base, status: 'unset' }, ids).map((i) => i.sku_unit_id)).toEqual([1])
    expect(hasActivePriceFilters({ ...base, status: 'unset' })).toBe(true)
  })

  it('客户端分页：越界页码收敛到最后一页', () => {
    const rows = Array.from({ length: 12 }, (_, index) => index + 1)
    expect(paginatePriceRows(rows, 1, 10)).toEqual({
      rows: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
      page: 1,
      pageCount: 2,
      total: 12,
    })
    expect(paginatePriceRows(rows, 9, 10)).toEqual({
      rows: [11, 12],
      page: 2,
      pageCount: 2,
      total: 12,
    })
  })

  it('整数分 → 元输入：不引入浮点', () => {
    expect(centToYuanInput(4680)).toBe('46.8')
    expect(centToYuanInput(4605)).toBe('46.05')
    expect(centToYuanInput(1000)).toBe('10')
  })

  it('批量改价校验与 payload：discount 走 bps，decrease/fixed 走分', () => {
    expect(BULK_PRICE_MODE_OPTIONS.map((item) => item.value)).toEqual([
      'discount',
      'decrease',
      'fixed',
    ])
    expect(bulkPriceModeHint('discount')).toContain('折数')

    expect(bulkPriceFormIssues({ mode: 'discount', value: ' ', includeExisting: false })).toEqual([
      { field: 'value', reason: '请填写批量改价数值' },
    ])
    expect(bulkPriceFormIssues({ mode: 'discount', value: '9.5', includeExisting: false })).toEqual(
      [],
    )
    expect(bulkPriceFormIssues({ mode: 'discount', value: '10.01', includeExisting: false })).toEqual(
      [{ field: 'value', reason: '折扣须大于 0 且不超过 10，最多两位小数' }],
    )
    expect(bulkPriceFormIssues({ mode: 'decrease', value: '0', includeExisting: false })).toEqual([
      { field: 'value', reason: '金额必须大于 0 元' },
    ])
    expect(bulkPriceFormIssues({ mode: 'fixed', value: 'abc', includeExisting: false })).toEqual([
      { field: 'value', reason: '请输入合法金额（元，最多两位小数）' },
    ])
    expect(bulkPriceFormIssues({ mode: 'fixed', value: '46.80', includeExisting: true })).toEqual([])

    expect(bulkPriceRequest({ mode: 'discount', value: '9.5', includeExisting: false })).toEqual({
      mode: 'discount',
      value: 950,
      include_existing: false,
    })
    expect(bulkPriceRequest({ mode: 'decrease', value: '3', includeExisting: true })).toEqual({
      mode: 'decrease',
      value: 300,
      include_existing: true,
    })
    expect(bulkPriceRequest({ mode: 'fixed', value: '42.5', includeExisting: false })).toEqual({
      mode: 'fixed',
      value: 4250,
      include_existing: false,
    })
  })
})
