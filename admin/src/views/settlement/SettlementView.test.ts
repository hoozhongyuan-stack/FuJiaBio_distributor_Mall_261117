import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { nextTick } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import { createQueryRoute } from '@/test/queryRoute'
import SettlementView from './SettlementView.vue'

const session = vi.hoisted(() => ({ permissions: [] as string[] }))

const api = vi.hoisted(() => ({
  fetchCommissionSettlements: vi.fn(),
  fetchDeliveryFeeSettlements: vi.fn(),
  fetchCommissionItems: vi.fn(),
  fetchDeliveryFeeItems: vi.fn(),
  fetchCustomerReconciliation: vi.fn(),
  fetchCourierReconciliation: vi.fn(),
  fetchCommissionSettlementDetail: vi.fn(),
  fetchDeliveryFeeSettlementDetail: vi.fn(),
  createSettlement: vi.fn(),
  confirmSettlement: vi.fn(),
  paySettlement: vi.fn(),
  voidSettlement: vi.fn(),
  exportCommissionSettlements: vi.fn(),
  exportDeliveryFeeSettlements: vi.fn(),
}))

vi.mock('@/api/endpoints', () => ({
  createExportJob: vi.fn(async () => ({ job_no: 'EX0001' })),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
}))

vi.mock('@/api/m4', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/m4')>()),
  ...api,
}))

function paged<T>(items: T[]): { items: T[]; page: { page: number; page_size: number; total: number } } {
  return { items, page: { page: 1, page_size: 20, total: items.length } }
}

function settlement(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    settlement_no: 'JS202612210001',
    salesperson_id: 7,
    period_start: '2026-12-01',
    period_end: '2026-12-15',
    status: 'draft',
    accrual_cent: 100_000,
    reversal_cent: 0,
    adjustment_cent: 0,
    paid_cent: 0,
    closing_unpaid_cent: 100_000,
    items: [],
    ...overrides,
  }
}

let routeQuery: Record<string, string> = {}

const TAB_KEYS: Record<string, string> = {
  '提成结算': 'commission',
  '提成明细': 'commission-items',
  '配送费结算': 'delivery-fee',
  '配送费明细': 'delivery-fee-items',
  '客户净付款对账': 'customers',
  '配送员代收对账': 'couriers',
}

async function mountView() {
  const queryRoute = createQueryRoute()
  routeQuery = queryRoute.query
  const wrapper = mount(SettlementView, {
    global: { plugins: [ElementPlus], stubs: { teleport: true }, provide: queryRoute.provide },
  })
  await flushPromises()
  return wrapper
}

async function mountViewWithTab(tab: string) {
  const queryRoute = createQueryRoute({ tab })
  routeQuery = queryRoute.query
  const wrapper = mount(SettlementView, {
    global: { plugins: [ElementPlus], stubs: { teleport: true }, provide: queryRoute.provide },
  })
  await flushPromises()
  return wrapper
}

async function switchTab(_wrapper: Awaited<ReturnType<typeof mountView>>, label: string) {
  const key = TAB_KEYS[label]
  if (!key) throw new Error(`页签不存在：${label}`)
  routeQuery.tab = key
  await nextTick()
  await flushPromises()
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = ['commission.settle', 'delivery_fee.settle', 'finance.reconcile']
  api.fetchCommissionSettlements.mockResolvedValue(paged([]))
  api.fetchDeliveryFeeSettlements.mockResolvedValue(paged([]))
  api.fetchCommissionItems.mockResolvedValue(paged([]))
  api.fetchDeliveryFeeItems.mockResolvedValue(paged([]))
  api.fetchCustomerReconciliation.mockResolvedValue(paged([]))
  api.fetchCourierReconciliation.mockResolvedValue(paged([]))
  api.fetchCommissionSettlementDetail.mockResolvedValue(settlement())
  api.fetchDeliveryFeeSettlementDetail.mockResolvedValue(
    settlement({ settlement_no: 'JZ202612210001', courier_id: 9 }),
  )
  const csvBlob = new Blob(['a,b'])
  api.exportCommissionSettlements.mockResolvedValue({
    blob: csvBlob,
    contentType: 'text/csv',
    fileName: 'commission-settlements.csv',
  })
  api.exportDeliveryFeeSettlements.mockResolvedValue({
    blob: csvBlob,
    contentType: 'text/csv',
    fileName: 'delivery-fee-settlements.csv',
  })
  // 客户对账走异步（createExportJob 在 endpoints mock 中），不再 mock 同步函数
})

describe('结算与对账页（组件）', () => {
  it('结算单列表与动作按状态 + 授权项渲染', async () => {
    api.fetchCommissionSettlements.mockResolvedValue(
      paged([
        settlement(),
        settlement({ settlement_no: 'JS202612210002', status: 'confirmed' }),
        settlement({ settlement_no: 'JS202612210003', status: 'paid' }),
      ]),
    )
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="settlements-table"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('JS202612210001')
    expect(wrapper.findAll('[data-test="confirm-settlement"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="void-settlement"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="pay-settlement"]')).toHaveLength(1)
  })

  it('无对应授权项时动作与导出按钮不渲染', async () => {
    session.permissions = ['finance.reconcile']
    api.fetchCommissionSettlements.mockResolvedValue(paged([settlement()]))
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="confirm-settlement"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="open-create"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="export-settlements"]').exists()).toBe(false)
  })

  it('登记付款提交方式 / 账户 / 凭证 / 备注与幂等键', async () => {
    api.fetchCommissionSettlements.mockResolvedValue(
      paged([settlement({ status: 'confirmed' })]),
    )
    api.paySettlement.mockResolvedValue({
      ...settlement({ status: 'paid', paid_cent: 100_000, closing_unpaid_cent: 0 }),
      payment: {
        payment_no: 'JF202612210001',
        amount_cent: 100_000,
        method: 'bank',
        account: '6222 **** 1234',
        voucher_file_id: 42,
        paid_at: '2026-12-21T03:00:00Z',
        duplicate_suspect: true,
      },
    })
    const wrapper = await mountView()

    await wrapper.find('[data-test="pay-settlement"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="pay-account"]').setValue('6222 **** 1234')
    await wrapper.find('[data-test="attachment-id"]').setValue('42')
    await wrapper.find('[data-test="submit-pay"]').trigger('click')
    await flushPromises()

    expect(api.paySettlement).toHaveBeenCalledTimes(1)
    const [kind, no, body, key] = api.paySettlement.mock.calls[0]
    expect(kind).toBe('commission')
    expect(no).toBe('JS202612210001')
    expect(body).toEqual({
      amount_cent: 100_000,
      method: 'bank',
      account: '6222 **** 1234',
      voucher_file_id: 42,
      note: '',
    })
    expect(typeof key).toBe('string')
    // 付款成功后刷新列表。
    expect(api.fetchCommissionSettlements).toHaveBeenCalledTimes(2)
  })

  it('结算单详情抽屉渲染明细与付款记录', async () => {
    api.fetchCommissionSettlements.mockResolvedValue(
      paged([settlement({ status: 'confirmed' })]),
    )
    api.fetchCommissionSettlementDetail.mockResolvedValue(
      settlement({
        status: 'confirmed',
        items: [
          {
            kind: 'accrual',
            amount_cent: 100_000,
            source_type: 'order_item',
            source_id: 11,
            note: '',
            order_item_id: 11,
            task_id: null,
            qty_received_base: 24,
          },
        ],
        payments: [
          {
            payment_no: 'JF202612210001',
            amount_cent: 40_000,
            method: 'bank',
            account: '6222 **** 1234',
            voucher_file_id: 42,
            paid_at: '2026-12-21T03:00:00Z',
            paid_by: 3,
            note: '',
          },
        ],
      }),
    )
    const wrapper = await mountView()

    await wrapper.find('[data-test="open-detail"]').trigger('click')
    await flushPromises()

    expect(api.fetchCommissionSettlementDetail).toHaveBeenCalledWith('JS202612210001')
    expect(wrapper.find('[data-test="settlement-items"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="settlement-payments"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('JF202612210001')
  })

  it('409 读顶层状态提示并刷新列表', async () => {
    api.fetchCommissionSettlements.mockResolvedValue(paged([settlement()]))
    api.confirmSettlement.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '已被并发确认',
        requestId: 'req-409',
        currentStatus: 'confirmed',
        allowedActions: ['pay_settlement'],
      }),
    )
    const wrapper = await mountView()
    expect(api.fetchCommissionSettlements).toHaveBeenCalledTimes(1)

    await wrapper.find('[data-test="confirm-settlement"]').trigger('click')
    await flushPromises()

    expect(api.confirmSettlement).toHaveBeenCalledTimes(1)
    expect(api.fetchCommissionSettlements).toHaveBeenCalledTimes(2)
  })

  it('客户对账导出按钮走统一入口 createExportJob（B5 第二批）', async () => {
    session.permissions = ['finance.reconcile']
    api.fetchCustomerReconciliation.mockResolvedValue(paged([]))
    const hidden = await mountView()
    expect(hidden.find('[data-test="export-customers"]').exists()).toBe(false)

    session.permissions = ['finance.reconcile', 'export.execute']
    const wrapper = await mountViewWithTab('customers')
    await wrapper.find('[data-test="export-customers"]').trigger('click')
    await flushPromises()

    const { createExportJob } = await import('@/api/endpoints')
    expect(createExportJob).toHaveBeenCalledTimes(1)
    const [body] = (createExportJob as ReturnType<typeof vi.fn>).mock.calls[0] ?? []
    expect(body.export_type).toBe('reconciliation_customers')
  })

  it('提成/配送费结算导出按钮走同步下载（P1-1 拍板），不误走 createExportJob', async () => {
    session.permissions = ['commission.settle', 'export.execute']
    api.fetchCommissionSettlements.mockResolvedValue(paged([settlement()]))
    const wrapper = await mountView()
    await wrapper.find('[data-test="export-settlements"]').trigger('click')
    await flushPromises()
    // 走同步导出函数
    expect(api.exportCommissionSettlements).toHaveBeenCalledTimes(1)
    // 不误走异步入口
    const { createExportJob } = await import('@/api/endpoints')
    expect(createExportJob).not.toHaveBeenCalled()
  })

  it('配送费结算导出按钮走同步下载（delivery-fee）', async () => {
    session.permissions = ['delivery_fee.settle', 'export.execute']
    api.fetchDeliveryFeeSettlements.mockResolvedValue(paged([settlement()]))
    const wrapper = await mountViewWithTab('delivery-fee')
    await wrapper.find('[data-test="export-settlements"]').trigger('click')
    await flushPromises()
    expect(api.exportDeliveryFeeSettlements).toHaveBeenCalledTimes(1)
  })

  it('配送员对账展示结算付款列与台账口径说明', async () => {
    api.fetchCourierReconciliation.mockResolvedValue({
      items: [
        {
          courier_id: 9,
          name: '王五',
          collected_cent: 120_000,
          remitted_cent: 100_000,
          refund_offset_cent: 0,
          settlement_paid_cent: 30_000,
          outstanding_cent: 20_000,
        },
      ],
      page: { page: 1, page_size: 20, total: 1 },
      ledger: {
        covered_from: '2026-12-01T00:00:00Z',
        backfilled_at: '2026-12-21T00:00:00Z',
        backfilled: true,
        note: '0017 之前按汇总回填',
      },
    })
    const wrapper = await mountView()
    await switchTab(wrapper, '配送员代收对账')

    expect(wrapper.find('[data-test="couriers-table"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('结算付款')
    expect(wrapper.text()).toContain('300.00')
    expect(wrapper.find('[data-test="ledger-note"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('0017 之前按汇总回填')
  })

  it('配送费明细按 courier_fee_cent 展示，未配置为 null 显示 —', async () => {
    api.fetchDeliveryFeeItems.mockResolvedValue(
      paged([
        {
          task_id: 1,
          task_no: 'SH202612210001',
          order_no: 'XS202612210001',
          courier_id: 9,
          courier_fee_cent: 2_000,
          qty_received_base: 4,
          settled: false,
          signed_at: '2026-12-21T02:00:00Z',
        },
        {
          task_id: 2,
          task_no: 'SH202612210002',
          order_no: 'XS202612210002',
          courier_id: 9,
          courier_fee_cent: null,
          qty_received_base: 1,
          settled: false,
          signed_at: null,
        },
      ]),
    )
    const wrapper = await mountView()
    await switchTab(wrapper, '配送费明细')

    const text = wrapper.find('[data-test="delivery-fee-items-table"]').text()
    expect(text).toContain('SH202612210001')
    expect(text).toContain('20.00')
    expect(text).toContain('—')
    const summary = wrapper.find('[data-test="items-summary"]').text()
    expect(summary).toContain('工资 20.00')
    expect(summary).toContain('未结算 20.00')
    expect(summary).toContain('已结算 0.00')
    expect(summary).not.toContain('共 ')
    expect(wrapper.text()).toContain('未结算')
  })

  it('提成明细页签渲染可结算明细', async () => {
    api.fetchCommissionItems.mockResolvedValue(
      paged([
        {
          order_item_id: 11,
          order_no: 'XS202612210001',
          salesperson_id: 7,
          commission_kind: 'fixed',
          commission_cent: 1_200,
          settled: false,
          signed_at: '2026-12-20T02:00:00Z',
        },
      ]),
    )
    const wrapper = await mountView()
    await switchTab(wrapper, '提成明细')

    expect(wrapper.find('[data-test="commission-items-table"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('XS202612210001')
    expect(wrapper.text()).toContain('12.00')
    expect(wrapper.find('[data-test="items-summary"]').text()).toContain('提成 12.00')
  })

  it('行带 allowed_actions 时以行为准', async () => {
    api.fetchCommissionSettlements.mockResolvedValue(
      paged([settlement({ status: 'draft', allowed_actions: ['void_settlement'] })]),
    )
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="confirm-settlement"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="void-settlement"]').exists()).toBe(true)
  })

  it('403 只提示无权限，不刷新', async () => {
    api.fetchCommissionSettlements.mockRejectedValue(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-403' }),
    )
    const wrapper = await mountView()

    expect(wrapper.text()).toContain('无提成结算权限')
    expect(api.fetchCommissionSettlements).toHaveBeenCalledTimes(1)
  })

  it('付款金额必须 ≥ 1 分：0 / 负数禁用提交并给出提示', async () => {
    api.fetchCommissionSettlements.mockResolvedValue(paged([settlement({ status: 'confirmed' })]))
    const wrapper = await mountView()

    await wrapper.find('[data-test="pay-settlement"]').trigger('click')
    await flushPromises()
    const submit = () => wrapper.find('[data-test="submit-pay"]')
    expect((submit().element as HTMLButtonElement).disabled).toBe(false)

    await wrapper.find('[data-test="pay-amount"]').setValue('0')
    await flushPromises()
    expect((submit().element as HTMLButtonElement).disabled).toBe(true)
    expect(wrapper.find('[data-test="pay-amount-error"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('付款金额必须不小于 1 分')
    await submit().trigger('click')
    await flushPromises()
    expect(api.paySettlement).not.toHaveBeenCalled()

    await wrapper.find('[data-test="pay-amount"]').setValue('-5')
    await flushPromises()
    expect((submit().element as HTMLButtonElement).disabled).toBe(true)
    await submit().trigger('click')
    await flushPromises()
    expect(api.paySettlement).not.toHaveBeenCalled()

    await wrapper.find('[data-test="pay-amount"]').setValue('1000.00')
    await flushPromises()
    expect((submit().element as HTMLButtonElement).disabled).toBe(false)
  })

  it('待付 ≤ 0：弹窗先给提示，后端 422 原因在弹窗内可见', async () => {
    api.fetchCommissionSettlements.mockResolvedValue(
      paged([
        settlement({
          status: 'confirmed',
          accrual_cent: 100_000,
          paid_cent: 100_000,
          closing_unpaid_cent: 0,
        }),
      ]),
    )
    api.paySettlement.mockRejectedValue(
      new ApiError({
        status: 422,
        code: 'VALIDATION_FAILED',
        message: '参数校验失败',
        requestId: 'req-422',
        details: [
          {
            field: 'amount_cent',
            reason: '待付为 0 分（负向或已结清），不支持付款结清，请人工结转',
          },
        ],
      }),
    )
    const wrapper = await mountView()

    await wrapper.find('[data-test="pay-settlement"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="pay-closing-hint"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('待付 ≤ 0 不支持付款结清，请人工结转')

    await wrapper.find('[data-test="submit-pay"]').trigger('click')
    await flushPromises()

    expect(api.paySettlement).toHaveBeenCalledTimes(1)
    // 422 不关弹窗、不刷新，原因必须可见。
    expect(wrapper.find('[data-test="pay-error"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('不支持付款结清，请人工结转')
    expect(api.fetchCommissionSettlements).toHaveBeenCalledTimes(1)
  })

  it('对账区块展示台账期间覆盖布尔并保留 note', async () => {
    api.fetchCustomerReconciliation.mockResolvedValue({
      items: [],
      page: { page: 1, page_size: 20, total: 0 },
      ledger: {
        covered_from: '2026-12-01T00:00:00Z',
        backfilled_at: '2026-12-21T00:00:00Z',
        backfilled: true,
        period_covered: true,
        note: '0017 之前按汇总回填',
      },
    })
    const covered = await mountView()
    await switchTab(covered, '客户净付款对账')

    expect(covered.find('[data-test="ledger-coverage"]').exists()).toBe(true)
    expect(covered.text()).toContain('期间已被台账逐事件覆盖')
    expect(covered.text()).toContain('0017 之前按汇总回填')

    api.fetchCustomerReconciliation.mockResolvedValue({
      items: [],
      page: { page: 1, page_size: 20, total: 0 },
      ledger: {
        covered_from: '2026-12-01T00:00:00Z',
        backfilled_at: '2026-12-21T00:00:00Z',
        backfilled: true,
        period_covered: false,
        note: '0017 之前按汇总回填',
      },
    })
    const uncovered = await mountView()
    await switchTab(uncovered, '客户净付款对账')

    expect(uncovered.find('[data-test="ledger-coverage"]').exists()).toBe(true)
    expect(uncovered.text()).toContain('含回填行/未覆盖')
    expect(uncovered.text()).toContain('0017 之前按汇总回填')
  })

  it.each([
    ['commission', '暂无提成结算单', 'fetchCommissionSettlements'],
    ['delivery-fee', '暂无配送费结算单', 'fetchDeliveryFeeSettlements'],
    ['commission-items', '暂无提成明细', 'fetchCommissionItems'],
    ['delivery-fee-items', '暂无配送费明细', 'fetchDeliveryFeeItems'],
    ['customers', '暂无客户对账数据', 'fetchCustomerReconciliation'],
    ['couriers', '暂无配送员对账数据', 'fetchCourierReconciliation'],
  ])('URL ?tab=%s 真实驱动页面内容（%s）', async (tab, emptyText, apiName) => {
    const wrapper = await mountViewWithTab(tab)
    expect(wrapper.text()).toContain(emptyText)
    const calls = (api as unknown as Record<string, ReturnType<typeof vi.fn>>)[apiName]?.mock.calls.length
    expect(calls).toBe(1)
  })

  it('URL ?tab 变化时内容随 query 切换（不依赖页内第二行页签）', async () => {
    const wrapper = await mountViewWithTab('commission')
    expect(wrapper.text()).toContain('暂无提成结算单')

    routeQuery.tab = 'customers'
    await nextTick()
    await flushPromises()

    expect(wrapper.text()).toContain('暂无客户对账数据')
    expect(wrapper.text()).not.toContain('暂无提成结算单')
  })

  it('列表卡骨架：轻页头 / 块头 / 卡内首行工具栏 / 沉底分页', async () => {
    api.fetchCommissionSettlements.mockResolvedValue(paged([settlement()]))
    const wrapper = await mountView()

    expect(wrapper.find('.page-head--light').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .blockhead').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .card-toolbar').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .pager').exists()).toBe(false)
    expect(wrapper.find('.el-card.list-card .list-pager').exists()).toBe(true)
    // 块头只留页签名 + 说明，条数只由分页器承担
    expect(wrapper.find('.blockhead__hint').text()).not.toContain('共')
    expect(wrapper.find('.list-pager .el-pagination').exists()).toBe(true)
    // 筛选不再单开一张卡（改为列表卡首行）
    expect(wrapper.find('.el-card.filter-card').exists()).toBe(false)
  })

  it('明细合计与分页解耦：翻页只取当前页，不重扫全表', async () => {
    const makeItems = (count: number, offset = 0) =>
      Array.from({ length: count }, (_, index) => ({
        order_item_id: offset + index + 1,
        order_no: `XS${offset + index + 1}`,
        salesperson_id: 7,
        commission_kind: 'fixed',
        commission_cent: 100,
        settled: false,
        signed_at: '2026-12-20T02:00:00Z',
      }))
    api.fetchCommissionItems.mockImplementation(
      async (query: { page?: number; page_size?: number }) => {
        const page = query.page ?? 1
        const pageSize = query.page_size ?? 20
        const total = 21
        if (pageSize === 100) {
          return { items: makeItems(total), page: { page: 1, page_size: 100, total } }
        }
        const start = (page - 1) * pageSize
        const items = makeItems(Math.max(0, Math.min(pageSize, total - start)), start)
        return { items, page: { page, page_size: pageSize, total } }
      },
    )
    const wrapper = await mountView()
    await switchTab(wrapper, '提成明细')
    expect(api.fetchCommissionItems).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-test="items-summary"]').text()).toContain('提成 21.00')

    const callsBefore = api.fetchCommissionItems.mock.calls.length
    const pager = wrapper.findAll('.el-pager li')
    const page2 = pager.find((node) => node.text() === '2')
    expect(page2).toBeDefined()
    await page2!.trigger('click')
    await flushPromises()

    const calls = api.fetchCommissionItems.mock.calls.slice(callsBefore)
    expect(calls).toHaveLength(1)
    expect(calls[0]?.[0]).toMatchObject({ page: 2, page_size: 20 })
  })

  it('明细超过合计上限时显式提示已聚合条数 / 共条数', async () => {
    api.fetchCommissionItems.mockImplementation(
      async (query: { page?: number; page_size?: number }) => {
        const pageSize = query.page_size ?? 20
        const total = 5001
        if (pageSize === 100) {
          const count = 100
          const items = Array.from({ length: count }, (_, index) => ({
            order_item_id: index + 1,
            order_no: `XS${index + 1}`,
            salesperson_id: 7,
            commission_kind: 'fixed',
            commission_cent: 1,
            settled: false,
            signed_at: '2026-12-20T02:00:00Z',
          }))
          return { items, page: { page: query.page ?? 1, page_size: 100, total } }
        }
        return {
          items: Array.from({ length: pageSize }, (_, index) => ({
            order_item_id: index + 1,
            order_no: `XS${index + 1}`,
            salesperson_id: 7,
            commission_kind: 'fixed',
            commission_cent: 1,
            settled: false,
            signed_at: '2026-12-20T02:00:00Z',
          })),
          page: { page: 1, page_size: pageSize, total },
        }
      },
    )
    const wrapper = await mountView()
    await switchTab(wrapper, '提成明细')

    const warning = wrapper.find('[data-test="items-summary-truncated"]')
    expect(warning.exists()).toBe(true)
    expect(warning.text()).toContain('已聚合 5000 条 / 共 5001 条')
  })

  it('受限/裁剪视图：paid/closing/payments 为 null 时显示 — 且不按 0 计算', async () => {
    api.fetchCommissionSettlements.mockResolvedValue(
      paged([
        settlement({
          status: 'confirmed',
          paid_cent: null,
          closing_unpaid_cent: null,
          payments: null,
        }),
      ]),
    )
    api.fetchCommissionSettlementDetail.mockResolvedValue(
      settlement({
        status: 'confirmed',
        paid_cent: null,
        closing_unpaid_cent: null,
        payments: null,
        items: [
          {
            kind: 'accrual',
            amount_cent: 100_000,
            source_type: 'order_item',
            source_id: 11,
            note: '',
            order_item_id: 11,
            task_id: null,
            qty_received_base: null,
          },
        ],
      }),
    )
    const wrapper = await mountView()

    expect(wrapper.text()).toContain('—')
    // 打开付款弹窗：待付为 null 时金额留空（不按 0 预填）。
    await wrapper.find('[data-test="pay-settlement"]').trigger('click')
    await flushPromises()
    const amountInput = wrapper.find('[data-test="pay-amount"]')
    expect((amountInput.element as HTMLInputElement).value).toBe('')
    expect(wrapper.find('[data-test="pay-closing-hint"]').exists()).toBe(false)

    await wrapper.find('[data-test="open-detail"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="settlement-payments"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="settlement-payments-hidden"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="settlement-payments-hidden"]').text()).toBe('—')
  })

  it('金额/数量列全部右对齐且带 .num（含抽屉内展示表）', async () => {
    api.fetchCommissionSettlements.mockResolvedValue(paged([settlement()]))
    api.fetchCommissionSettlementDetail.mockResolvedValue(
      settlement({
        items: [
          {
            kind: 'accrual',
            amount_cent: 100_000,
            source_type: 'order_item',
            source_id: 11,
            note: '',
          },
        ],
        payments: [
          {
            payment_no: 'JF202612210001',
            amount_cent: 40_000,
            method: 'bank',
            account: '6222 **** 1234',
            voucher_file_id: 42,
            paid_at: '2026-12-21T03:00:00Z',
          },
        ],
      }),
    )
    const wrapper = await mountView()

    const rightCells = wrapper.findAll('td.el-table__cell.is-right')
    expect(rightCells.length).toBeGreaterThan(0)
    for (const cell of rightCells) {
      expect(cell.element.querySelector('.num'), cell.text()).not.toBeNull()
    }

    await wrapper.find('[data-test="open-detail"]').trigger('click')
    await flushPromises()

    const drawerRightCells = wrapper.findAll('.el-drawer td.el-table__cell.is-right')
    expect(drawerRightCells.length).toBeGreaterThan(0)
    for (const cell of drawerRightCells) {
      expect(cell.element.querySelector('.num'), cell.text()).not.toBeNull()
    }
  })
})
