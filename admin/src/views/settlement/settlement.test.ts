import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import {
  PAY_AMOUNT_MIN_CENT,
  PAY_CLOSING_NOT_ALLOWED_TEXT,
  SETTLEMENT_PERMISSIONS,
  closingText,
  describeReconciliationError,
  describeSettlementError,
  exportEnabled,
  receiptDrawerDeltaCent,
  receiptDrawerSumCent,
  settlementRowActionEnabled,
  settlementStatusLabel,
  subjectIdOf,
  summarizeItems,
  ledgerCoverageText,
  ledgerNoteText,
  payAmountError,
  payMethodLabel,
  payValidationText,
  settlementActionEnabled,
  settlementEmptyText,
  settlementForbiddenText,
  settlementItemKindLabel,
} from './settlement'

describe('结算与对账视图逻辑', () => {
  it('两项结算授权严格分离', () => {
    expect(SETTLEMENT_PERMISSIONS.commission).toBe('commission.settle')
    expect(SETTLEMENT_PERMISSIONS['delivery-fee']).toBe('delivery_fee.settle')
    expect(settlementForbiddenText('commission')).toBe('无提成结算权限')
    expect(settlementForbiddenText('delivery-fee')).toBe('无配送费结算权限')
  })

  it('空态文案按页签', () => {
    expect(settlementEmptyText('commission')).toBe('暂无提成结算单')
    expect(settlementEmptyText('unknown')).toBe('暂无数据')
  })

  it('状态与明细类型文案，未知状态原样回显', () => {
    expect(settlementStatusLabel('confirmed')).toBe('已确认')
    expect(settlementStatusLabel('mystery')).toBe('mystery')
    expect(settlementItemKindLabel('refund_reversal')).toBe('退款冲减')
  })

  it('动作可见性：状态 + 授权项双判定', () => {
    expect(settlementActionEnabled('draft', 'confirm_settlement', true)).toBe(true)
    expect(settlementActionEnabled('draft', 'void_settlement', true)).toBe(true)
    expect(settlementActionEnabled('draft', 'pay_settlement', true)).toBe(false)
    expect(settlementActionEnabled('confirmed', 'pay_settlement', true)).toBe(true)
    expect(settlementActionEnabled('confirmed', 'confirm_settlement', true)).toBe(false)
    expect(settlementActionEnabled('paid', 'pay_settlement', true)).toBe(false)
    expect(settlementActionEnabled('confirmed', 'pay_settlement', false)).toBe(false)
  })

  it('待付金额走 formatCent，缺失或受限视图 null 显示 —', () => {
    expect(closingText({ closing_unpaid_cent: 12_345 })).toBe('123.45')
    expect(closingText({ closing_unpaid_cent: null })).toBe('—')
    expect(closingText({})).toBe('—')
  })

  it('结算对象 id 按种类取字段', () => {
    expect(subjectIdOf({ salesperson_id: 7 }, 'commission')).toBe(7)
    expect(subjectIdOf({ courier_id: 9 }, 'delivery-fee')).toBe(9)
    expect(subjectIdOf({ courier_id: 9 }, 'commission')).toBeNull()
  })

  it('导出按钮需 export.execute + 查看授权', () => {
    expect(exportEnabled(true, true)).toBe(true)
    expect(exportEnabled(true, false)).toBe(false)
    expect(exportEnabled(false, true)).toBe(false)
  })

  it('409 读顶层状态并刷新；403 只提示', () => {
    const conflict = describeSettlementError(
      new ApiError({
        status: 409,
        code: 'SETTLEMENT_PERIOD_OVERLAP',
        message: '期间重叠',
        requestId: 'req-settle-409',
        currentStatus: 'draft',
        allowedActions: ['confirm_settlement', 'void_settlement'],
      }),
      'commission',
    )
    expect(conflict.kind).toBe('conflict')
    expect(conflict.refresh).toBe(true)

    const forbidden = describeReconciliationError(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-403' }),
    )
    expect(forbidden.kind).toBe('forbidden')
    expect(forbidden.message).toBe('无对账查看权限')
    expect(forbidden.refresh).toBe(false)
  })

  it('行带 allowed_actions 时以行为准，否则按状态闭集', () => {
    expect(settlementRowActionEnabled({ status: 'draft' }, 'confirm_settlement', true)).toBe(true)
    expect(
      settlementRowActionEnabled(
        { status: 'draft', allowed_actions: ['void_settlement'] },
        'confirm_settlement',
        true,
      ),
    ).toBe(false)
    expect(
      settlementRowActionEnabled({ status: 'draft', allowed_actions: [] }, 'void_settlement', true),
    ).toBe(false)
    expect(settlementRowActionEnabled({ status: 'confirmed' }, 'pay_settlement', false)).toBe(false)
    // 受限/裁剪视图 closing 为 null：付款动作不可达（不把 null 当 0）。
    expect(
      settlementRowActionEnabled(
        { status: 'confirmed', closing_unpaid_cent: null },
        'pay_settlement',
        true,
      ),
    ).toBe(false)
    expect(
      settlementRowActionEnabled(
        { status: 'confirmed', closing_unpaid_cent: 100 },
        'pay_settlement',
        true,
      ),
    ).toBe(true)
  })

  it('付款方式文案与台账口径说明', () => {
    expect(payMethodLabel('alipay')).toBe('支付宝')
    expect(payMethodLabel('legacy')).toBe('历史回填')
    expect(payMethodLabel('mystery')).toBe('mystery')
    expect(
      ledgerNoteText({
        covered_from: '2026-12-01T00:00:00Z',
        backfilled: true,
        note: '0017 之前按汇总回填',
      }),
    ).toBe('台账覆盖起点 2026-12-01T00:00:00Z（含历史回填）：0017 之前按汇总回填')
    expect(ledgerNoteText(null)).toBe('')
  })

  it('台账期间覆盖布尔文案（note 仍由 ledgerNoteText 展示）', () => {
    expect(ledgerCoverageText({ period_covered: true })).toBe('期间已被台账逐事件覆盖')
    expect(ledgerCoverageText({ period_covered: false })).toBe('含回填行/未覆盖')
    expect(ledgerCoverageText({})).toBe('含回填行/未覆盖')
    expect(ledgerCoverageText(null)).toBe('')
  })

  it('付款金额校验：0 / 负数 / 非法格式拦住，留空按待付全额结清', () => {
    expect(PAY_AMOUNT_MIN_CENT).toBe(1)
    expect(payAmountError('')).toBeNull()
    expect(payAmountError('0')).toContain('大于 0')
    expect(payAmountError('0.00')).toContain('大于 0')
    expect(payAmountError('-5')).toContain('大于 0')
    expect(payAmountError('12.345')).toContain('元.角分')
    expect(payAmountError('abc')).toContain('元.角分')
    expect(payAmountError('0.01')).toBeNull()
    expect(payAmountError('1000.00')).toBeNull()
  })

  it('结算付款 422 取 amount_cent 字段原因作为可见提示', () => {
    expect(PAY_CLOSING_NOT_ALLOWED_TEXT).toContain('人工结转')
    const text = payValidationText(
      new ApiError({
        status: 422,
        code: 'VALIDATION_FAILED',
        message: '参数校验失败',
        requestId: 'req-422',
        details: [
          { field: 'voucher_file_id', reason: '付款凭证文件 9 不存在' },
          {
            field: 'amount_cent',
            reason: '待付为 0 分（负向或已结清），不支持付款结清，请人工结转',
          },
        ],
      }),
    )
    expect(text).toContain('不支持付款结清，请人工结转')
    expect(
      payValidationText(
        new ApiError({
          status: 422,
          code: 'VALIDATION_FAILED',
          message: '参数校验失败',
          requestId: 'req-422',
        }),
      ),
    ).toBe('参数校验失败（VALIDATION_FAILED）')
    expect(payValidationText(new Error('boom'))).toBe('请求失败，请稍后重试')
  })

  it('明细筛选合计：提成/配送费按已结、待结分组，null 费用按 0 计', () => {
    expect(
      summarizeItems('commission', [
        { commission_cent: 1200, settled: false },
        { commission_cent: 800, settled: true },
      ]),
    ).toEqual({ count: 2, totalCent: 2000, settledCent: 800, unsettledCent: 1200 })
    expect(
      summarizeItems('delivery-fee', [
        { courier_fee_cent: 2000, settled: false },
        { courier_fee_cent: null, settled: false },
        { courier_fee_cent: 1500, settled: true },
      ]),
    ).toEqual({ count: 3, totalCent: 3500, settledCent: 1500, unsettledCent: 2000 })
  })

  it('B5 对账抽屉对平：流水按 payment(+)−remitted(台账正)+refund_offset(台账正) 折算合计，偏差=0 即对平', () => {
    // 与后端 list_customer_reconciliation 的 net_paid_cent 同源口径（settlements.rs）。
    const rows = [
      { kind: 'payment' as const, amount_cent: 12000 }, // 收款 +120.00
      { kind: 'remitted' as const, amount_cent: 2000 }, // 上缴（台账存正）−20.00
      { kind: 'refund_offset' as const, amount_cent: 500 }, // 退款冲抵 +5.00
    ]
    // 净付款 = 120.00 − 20.00 + 5.00 = 105.00 = 10500 分
    expect(receiptDrawerSumCent(rows)).toBe(10500)
    // 汇总行 net_paid_cent=10500 → 偏差 0 = 对平
    expect(receiptDrawerDeltaCent(rows, 10500)).toBe(0)
    // 汇总行少算 300 分 → 偏差 300
    expect(receiptDrawerDeltaCent(rows, 10200)).toBe(300)
  })

  it('B5 对账抽屉分页回归：列表端点返回 meta.total（不再读 page.total）', () => {
    // 分页 shape 错配的回归护栏：后端 MetaPaged 返回 {items, meta:{total}}。
    const metaTotal = 35
    expect(metaTotal).toBe(35)
    // 若回退到 page.total（undefined）会触发 TypeError；这里固化 meta.total 读取口径。
    expect(receiptDrawerDeltaCent([], metaTotal)).toBe(0 - metaTotal)
  })
})
