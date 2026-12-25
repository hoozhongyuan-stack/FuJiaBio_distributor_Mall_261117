import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { createMemoryHistory, createRouter } from 'vue-router'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { PaperReceiptSummary } from '@/api/types'
import PaperReceiptListView from './PaperReceiptListView.vue'

const session = vi.hoisted(() => ({ permissions: [] as string[] }))

const financeApi = vi.hoisted(() => ({
  fetchPaperReceipts: vi.fn(),
  fetchPaperReceiptDetail: vi.fn(),
  receivePaperReceipt: vi.fn(),
  batchConfirmReceipts: vi.fn(),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
}))

// P2-f 引入 ElMessageBox.confirm——单测里默认「确认」通过，不阻塞批量动作。
// 注意：vi.mock 工厂被提升到文件顶部，不能引用顶部变量；用 vi.hoisted 共享 mock fn。
const { elMessageBoxConfirm } = vi.hoisted(() => ({ elMessageBoxConfirm: vi.fn() }))
vi.mock('element-plus', async () => {
  const actual = await vi.importActual<Record<string, unknown>>('element-plus')
  return {
    ...actual,
    default: actual.default,
    ElMessageBox: { confirm: elMessageBoxConfirm },
  }
})

vi.mock('@/api/finance', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/finance')>()),
  ...financeApi,
}))

function createTestRouter() {
  return createRouter({
    history: createMemoryHistory(),
    routes: [{ path: '/finance/paper-receipts', name: 'paper-receipts', component: PaperReceiptListView }],
  })
}

function summaryRow(overrides: Partial<PaperReceiptSummary> = {}): PaperReceiptSummary {
  return {
    note_no: 'SH202612250001',
    order_no: 'XS202612250001',
    courier_name: '王师傅',
    signed_at: null,
    expected_pages: 1,
    finance_received_pages: 0,
    returned_received_pages: 0,
    missing: [],
    receivable_cent: 1200,
    confirmed_cent: 0,
    diff_cent: 1200,
    status: 'pending',
    receipt_ids: [101, 102],
    ...overrides,
  }
}

function paged(items: PaperReceiptSummary[]) {
  return { items, meta: { page: 1, page_size: 20, total: items.length } }
}

async function mountView() {
  const router = createTestRouter()
  await router.push('/finance/paper-receipts')
  await router.isReady()
  const wrapper = mount(PaperReceiptListView, {
    global: {
      plugins: [ElementPlus, router],
      // el-select 在 happy-dom 下渲染 options 会递归更新（已知问题），桩掉过滤用的下拉
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
  await flushPromises()
  return wrapper
}

/** 直接喂入选中行（绕过 el-table 在 happy-dom 下难以触发 selection-change 的问题）。 */
async function selectRows(wrapper: Awaited<ReturnType<typeof mountView>>, rows: PaperReceiptSummary[]) {
  const vm = wrapper.vm as unknown as { onSelectionChange: (rows: PaperReceiptSummary[]) => void }
  vm.onSelectionChange(rows)
  await flushPromises()
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = ['receipt.view', 'receipt.confirm']
  // 默认「确认」通过——不阻塞批量动作；取消场景可在单测内覆盖为 reject。
  elMessageBoxConfirm.mockResolvedValue('confirm')
  financeApi.fetchPaperReceipts.mockResolvedValue(paged([summaryRow(), summaryRow({ note_no: 'SH202612250002', receipt_ids: [103, 102] })]))
})

afterEach(() => {
  vi.restoreAllMocks()
})

describe('纸质回单批量核对（P1-1，组件）', () => {
  it('勾选后出现批量动作条，展示已选行数', async () => {
    const wrapper = await mountView()
    await selectRows(wrapper, [summaryRow()])
    expect(wrapper.find('[data-test="batch-bar"]').exists()).toBe(true)
    // P1-3：条上同时显示「送货单 X 张 / 待核对回单行 Y」两个单位
    expect(wrapper.find('[data-test="batch-bar"]').text()).toContain('已选 1 张送货单')
    expect(wrapper.find('[data-test="batch-bar"]').text()).toContain('待核对回单行 2')
  })

  it('展平去重：两行共享同一 receipt_id 时只传一次（receipt_ids=[101,102] + [103,102] → [101,102,103]）', async () => {
    financeApi.batchConfirmReceipts.mockResolvedValue({ total: 3, succeeded: [{ receipt_id: 101 }], failed: [] })
    const wrapper = await mountView()
    await selectRows(wrapper, [summaryRow(), summaryRow({ note_no: 'SH202612250002', receipt_ids: [103, 102] })])

    await wrapper.find('[data-test="batch-confirm"]').trigger('click')
    await flushPromises()

    expect(financeApi.batchConfirmReceipts).toHaveBeenCalledTimes(1)
    const [receiptIds] = financeApi.batchConfirmReceipts.mock.calls[0] ?? []
    expect([...(receiptIds as number[])].sort()).toEqual([101, 102, 103])
  })

  it('全成功：结果弹窗「成功 N / 失败 0」', async () => {
    financeApi.batchConfirmReceipts.mockResolvedValue({ total: 3, succeeded: [{ receipt_id: 101 }, { receipt_id: 102 }, { receipt_id: 103 }], failed: [] })
    const wrapper = await mountView()
    await selectRows(wrapper, [summaryRow(), summaryRow({ note_no: 'SH202612250002', receipt_ids: [103, 102] })])

    await wrapper.find('[data-test="batch-confirm"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-test="batch-result"]').text()).toContain('成功 3 / 失败 0')
  })

  it('部分成功：结果弹窗展示失败明细条数与原因', async () => {
    financeApi.batchConfirmReceipts.mockResolvedValue({
      total: 3,
      succeeded: [{ receipt_id: 101 }],
      failed: [{ receipt_id: 102, code: 'RECEIPT_NOT_PENDING', reason: '该页已交回，无需重复核对' }],
    })
    const wrapper = await mountView()
    await selectRows(wrapper, [summaryRow(), summaryRow({ note_no: 'SH202612250002', receipt_ids: [103, 102] })])

    await wrapper.find('[data-test="batch-confirm"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-test="batch-result"]').text()).toContain('成功 1 / 失败 1')
    expect(wrapper.text()).toContain('该页已交回，无需重复核对')
    expect(wrapper.text()).toContain('RECEIPT_NOT_PENDING')
  })

  it('超 200 行前端拦截：不调用批量接口', async () => {
    const rows = Array.from({ length: 201 }, (_, i) => summaryRow({ note_no: `SH20261225${String(i).padStart(4, '0')}`, receipt_ids: [i] }))
    const wrapper = await mountView()
    await selectRows(wrapper, rows)

    await wrapper.find('[data-test="batch-confirm"]').trigger('click')
    await flushPromises()

    expect(financeApi.batchConfirmReceipts).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="batch-result"]').exists()).toBe(false)
  })

  // P1-3 复核：≤200 张送货单但回单行 >200（60 单 × 4 行 = 240 行）。
  // 按「送货单行数」口径：60 < 200 不会拦截 → 调接口 → 后端 422。
  // 按「回单行数」口径：240 > 200 前端拦截 → 不调接口。这条用例防口径回退。
  it('≤200 张送货单但回单行 >200（60 单×4 行=240）：按回单行数拦截，不调接口', async () => {
    const rows = Array.from({ length: 60 }, (_, i) =>
      summaryRow({
        note_no: `SH20261225${String(i).padStart(4, '0')}`,
        // 每单 4 行回单 id，跨单不重叠
        receipt_ids: [i * 4 + 1, i * 4 + 2, i * 4 + 3, i * 4 + 4],
      }),
    )
    const wrapper = await mountView()
    await selectRows(wrapper, rows)
    expect(wrapper.find('[data-test="batch-bar"]').text()).toContain('已选 60 张送货单')
    expect(wrapper.find('[data-test="batch-bar"]').text()).toContain('待核对回单行 240')

    await wrapper.find('[data-test="batch-confirm"]').trigger('click')
    await flushPromises()

    // 回单行 240 > 200 → 前端拦截，不调接口
    expect(financeApi.batchConfirmReceipts).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="batch-result"]').exists()).toBe(false)
  })

  // P1-3 复核：接近上限（回单行 180）时条上出现警告文案。
  it('接近上限（回单行 180=200-20）：条上出现警告文案', async () => {
    // 45 单 × 4 行 = 180 行（≥180 触发 nearLimit）
    const rows = Array.from({ length: 45 }, (_, i) =>
      summaryRow({
        note_no: `SH20261225${String(i).padStart(4, '0')}`,
        receipt_ids: [i * 4 + 1, i * 4 + 2, i * 4 + 3, i * 4 + 4],
      }),
    )
    const wrapper = await mountView()
    await selectRows(wrapper, rows)

    const barText = wrapper.find('[data-test="batch-bar"]').text()
    expect(barText).toContain('待核对回单行 180')
    expect(barText).toContain('接近单次上限')
  })

  it('所选送货单全部收齐（receipt_ids 为空）：不调接口，提示无待核对行', async () => {
    const wrapper = await mountView()
    await selectRows(wrapper, [summaryRow({ receipt_ids: [] })])

    await wrapper.find('[data-test="batch-confirm"]').trigger('click')
    await flushPromises()

    expect(financeApi.batchConfirmReceipts).not.toHaveBeenCalled()
  })

  it('命中 5xx/锁超时整批中止：不展示成部分成功弹窗', async () => {
    financeApi.batchConfirmReceipts.mockRejectedValue(
      new ApiError({ status: 503, code: 'SERVICE_UNAVAILABLE', message: '繁忙，请重试', requestId: 'req-batch-503' }),
    )
    const wrapper = await mountView()
    await selectRows(wrapper, [summaryRow()])

    await wrapper.find('[data-test="batch-confirm"]').trigger('click')
    await flushPromises()

    expect(financeApi.batchConfirmReceipts).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-test="batch-result"]').exists()).toBe(false)
  })
})
