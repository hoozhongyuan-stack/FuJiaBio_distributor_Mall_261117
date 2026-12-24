import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import type { CustomerLevel } from '@/api/types'

import {
  accountActionable,
  selectableForBulk,
  accountStatusText,
  assignableLevels,
  batchOutcomeSummary,
  commonPaymentMethods,
  customerStatusLabel,
  customerStatusTagType,
  describeCustomerActionError,
  discountInputValue,
  discountText,
  fieldErrorsOf,
  formatDateTime,
  levelFormIssues,
  levelPayload,
  parseDiscountBps,
  paymentMethodsText,
  positiveIdText,
  profileFormIssues,
  reviewFormIssues,
  salespersonText,
} from './customers'

describe('客户模块纯逻辑', () => {
  it('折扣折数与 bps 互转：9.5 折=950、10 折=1000，拒绝 0/超 10/三位小数', () => {
    expect(parseDiscountBps('9.5')).toBe(950)
    expect(parseDiscountBps('10')).toBe(1000)
    expect(parseDiscountBps('8.85')).toBe(885)
    expect(parseDiscountBps('0')).toBeNull()
    expect(parseDiscountBps('10.01')).toBeNull()
    expect(parseDiscountBps('9.555')).toBeNull()
    expect(parseDiscountBps('abc')).toBeNull()
    expect(discountText(1000)).toBe('不打折（10 折）')
    expect(discountText(950)).toBe('9.5 折')
    expect(discountText(900)).toBe('9 折')
    expect(discountInputValue(950)).toBe('9.5')
    expect(discountInputValue(1000)).toBe('10')
  })

  it('状态与支付方式文案：待审核/已通过/已驳回/已停用；空支付方式提示', () => {
    expect(customerStatusLabel('pending')).toBe('待审核')
    expect(customerStatusLabel('approved')).toBe('已通过')
    expect(customerStatusLabel('rejected')).toBe('已驳回')
    expect(customerStatusLabel('disabled')).toBe('已停用')
    expect(customerStatusLabel(null)).toBe('—')
    expect(accountStatusText('approved')).toBe('正常')
    expect(accountStatusText('disabled')).toBe('已停用')
    expect(accountStatusText('pending')).toBe('待审核')
    expect(customerStatusTagType('approved')).toBe('success')
    expect(customerStatusTagType('pending')).toBe('warning')
    expect(customerStatusTagType('rejected')).toBe('danger')
    expect(paymentMethodsText(['cod', 'online'])).toBe('货到付款、在线支付')
    expect(paymentMethodsText([])).toBe('暂无可用方式')
    expect(salespersonText({ salesperson_id: 7 })).toBe('#7')
    expect(salespersonText({ salesperson_id: null })).toBe('未分配')
    expect(formatDateTime(null)).toBe('—')
  })

  it('审核表单校验：通过需等级+支付方式；驳回需原因（本阶段不填业务员）', () => {
    expect(
      reviewFormIssues({
        decision: 'approve',
        levelId: null,
        paymentMethods: [],
        rejectReason: '',
      }).map((item) => item.field),
    ).toEqual(['level_id', 'payment_methods'])
    expect(
      reviewFormIssues({
        decision: 'approve',
        levelId: 2,
        paymentMethods: ['cod'],
        rejectReason: '',
      }),
    ).toEqual([])
    expect(
      reviewFormIssues({
        decision: 'reject',
        levelId: null,
        paymentMethods: [],
        rejectReason: '   ',
      }).map((item) => item.field),
    ).toEqual(['reject_reason'])
  })

  it('账号操作可用性：仅已通过/已停用可启停与调等级', () => {
    expect(accountActionable('approved')).toBe(true)
    expect(accountActionable('disabled')).toBe(true)
    expect(accountActionable('pending')).toBe(false)
    expect(accountActionable('rejected')).toBe(false)
    expect(accountActionable(null)).toBe(false)
    expect(selectableForBulk('approved')).toBe(true)
    expect(selectableForBulk('disabled')).toBe(false)
    expect(selectableForBulk('pending')).toBe(false)
    expect(selectableForBulk(null)).toBe(false)
  })

  it('等级表单校验与 payload：名称必填、折扣 0<折≤10、排序 0..99999', () => {
    expect(
      levelFormIssues({ name: ' ', discount: '0', sortNo: '-1' }).map((item) => item.field),
    ).toEqual(['name', 'discount_bps', 'sort_no'])
    expect(levelFormIssues({ name: 'VIP', discount: '9.5', sortNo: '1' })).toEqual([])
    expect(levelPayload({ name: ' VIP ', discount: '9.5', sortNo: '2' }, true)).toEqual({
      name: 'VIP',
      discount_bps: 950,
      sort_no: 2,
      active: true,
    })
    expect(levelPayload({ name: 'VIP', discount: '10', sortNo: '2' }, false, 5)).toEqual({
      level_id: 5,
      name: 'VIP',
      discount_bps: 1000,
      sort_no: 2,
      active: false,
    })
  })

  it('客户资料校验与 422 字段错误映射；可分配等级仅启用项', () => {
    expect(
      profileFormIssues({ companyName: '', contactName: '', phone: 'abc' }).map(
        (item) => item.field,
      ),
    ).toEqual(['company_name', 'contact_name', 'phone'])
    expect(
      profileFormIssues({ companyName: '甲公司', contactName: '张三', phone: '13700000000' }),
    ).toEqual([])
    const error = new ApiError({
      status: 422,
      code: 'VALIDATION_FAILED',
      message: '校验失败',
      requestId: 'req-1',
      details: [{ field: 'name', reason: '等级名称不可重复' }],
    })
    expect(fieldErrorsOf(error)).toEqual({ name: '等级名称不可重复' })
    expect(fieldErrorsOf(new Error('x'))).toEqual({})
    const levels: CustomerLevel[] = [
      {
        level_id: 1,
        name: 'A',
        discount_bps: 900,
        sort_no: 1,
        active: true,
        customer_count: 2,
        level_price_count: 1,
      },
      {
        level_id: 2,
        name: 'B',
        discount_bps: 950,
        sort_no: 2,
        active: false,
        customer_count: 0,
        level_price_count: 0,
      },
    ]
    expect(assignableLevels(levels).map((level) => level.level_id)).toEqual([1])
  })

  it('客户操作错误 403：提示缺少授权项', () => {
    const forbidden = new ApiError({
      status: 403,
      code: 'FORBIDDEN',
      message: '无权访问',
      requestId: 'req-403',
    })
    expect(describeCustomerActionError(forbidden)).toContain('无权')
  })

  it('客户操作错误 404：统一为范围提示而非资源不存在', () => {
    const notFound = new ApiError({
      status: 404,
      code: 'NOT_FOUND',
      message: '资源不存在',
      requestId: 'req-404',
    })
    const text = describeCustomerActionError(notFound)
    expect(text).toBe('客户不存在或已不在你的范围（可刷新列表确认）')
    expect(text).not.toContain('资源不存在')
  })

  it('批量支付方式取交集；目标业务员 id 仅接受正整数；批量结果摘要', () => {
    expect(
      commonPaymentMethods([
        { payment_methods: ['cod', 'online'] },
        { payment_methods: ['cod'] },
      ]),
    ).toEqual(['cod'])
    expect(commonPaymentMethods([])).toEqual([])
    expect(positiveIdText(' 12 ')).toBe(12)
    expect(positiveIdText('0')).toBeNull()
    expect(positiveIdText('-1')).toBeNull()
    expect(positiveIdText('abc')).toBeNull()
    expect(batchOutcomeSummary([{ label: '甲', ok: true }])).toEqual({
      okCount: 1,
      failures: [],
      text: '已处理 1 个客户',
    })
    const partial = batchOutcomeSummary([
      { label: '甲', ok: true },
      { label: '乙', ok: false, message: '不在范围' },
    ])
    expect(partial.text).toContain('成功 1 条，失败 1 条')
    expect(partial.text).toContain('乙：不在范围')
  })
})
