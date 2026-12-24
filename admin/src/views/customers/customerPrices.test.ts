import { describe, expect, it } from 'vitest'

import {
  BULK_PRICE_MODE_OPTIONS,
  bulkPriceFormIssues,
  bulkPriceModeHint,
  bulkPriceRequest,
  centToYuanInput,
  couponAllowedText,
  customerPriceSourceTagType,
  customerPriceSourceText,
} from './customerPrices'

describe('一客一价纯逻辑', () => {
  it('来源文案：专属价单列，其余回落显示「等级价/折扣」', () => {
    expect(customerPriceSourceText('customer')).toBe('专属价')
    expect(customerPriceSourceText('level_fixed')).toBe('等级价/折扣')
    expect(customerPriceSourceText('level_discount')).toBe('等级价/折扣')
    expect(customerPriceSourceText('base')).toBe('等级价/折扣')
    expect(customerPriceSourceText(null)).toBe('—')
    expect(customerPriceSourceTagType('customer')).toBe('warning')
    expect(customerPriceSourceTagType('level_discount')).toBe('success')
    expect(customerPriceSourceTagType('base')).toBe('info')
    expect(couponAllowedText(true)).toBe('可用券')
    expect(couponAllowedText(false)).toBe('禁券')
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
