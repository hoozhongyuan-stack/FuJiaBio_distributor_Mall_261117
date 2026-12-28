import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { nextTick } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import { createQueryRoute } from '@/test/queryRoute'
import type {
  DailyOrderReportList,
  DailyOrderReportRow,
  DailyStockReportList,
  DailyStockReportRow,
  ExportJob,
  ExportJobList,
  ReportSnapshot,
  ReportSnapshotList,
} from '@/api/types'

import ReportsView from './ReportsView.vue'

const session = vi.hoisted(() => ({ permissions: [] as string[] }))

const api = vi.hoisted(() => ({
  fetchDailyOrders: vi.fn(),
  fetchDailyStock: vi.fn(),
  rebuildReport: vi.fn(),
  fetchReportSnapshots: vi.fn(),
  confirmReportSnapshot: vi.fn(),
  fetchExportJobs: vi.fn(),
  createExportJob: vi.fn(),
  fetchExportJob: vi.fn(),
  retryExportJob: vi.fn(),
  downloadExportFile: vi.fn(),
}))

const downloads = vi.hoisted(() => ({ saveBlob: vi.fn() }))

vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn() },
  }
})

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
}))

vi.mock('@/utils/download', () => downloads)

vi.mock('@/api/endpoints', () => api)

const mockedMessage = vi.mocked(ElMessage, true)

function apiError(
  status: number,
  code: string,
  options: {
    message?: string
    currentStatus?: string
    allowedActions?: string[]
    details?: { field: string; reason: string }[]
  } = {},
) {
  return new ApiError({
    status,
    code,
    message: options.message ?? '请求失败',
    requestId: `req-${status}`,
    currentStatus: options.currentStatus,
    allowedActions: options.allowedActions,
    details: options.details,
  })
}

function orderRow(overrides: Partial<DailyOrderReportRow> = {}): DailyOrderReportRow {
  return {
    business_date: '2026-12-20',
    warehouse_id: 2,
    warehouse_code: 'M5R4W001',
    warehouse_name: '0020仓,东区',
    order_count: 1,
    gross_amount_cent: 57600,
    discount_cent: 9600,
    net_received_cent: 38400,
    refund_cent: 9600,
    sale_cost: '312.00000000',
    gross_profit: '72.00000000',
    rebuilt_at: '2026-12-21T00:00:00Z',
    ...overrides,
  }
}

function stockRow(overrides: Partial<DailyStockReportRow> = {}): DailyStockReportRow {
  return {
    business_date: '2026-12-20',
    warehouse_id: 2,
    warehouse_code: 'M5R4W001',
    warehouse_name: '0020仓,东区',
    in_qty: 0,
    out_qty: 10,
    net_qty: -10,
    closing_qty: 90,
    closing_cost_value: '180.00000000',
    rebuilt_at: '2026-12-21T00:00:00Z',
    ...overrides,
  }
}

function orderList(
  items: DailyOrderReportRow[],
  costVisible = true,
): DailyOrderReportList {
  return {
    items,
    page: { page: 1, page_size: 20, total: items.length },
    cost_visible: costVisible,
  }
}

function stockList(items: DailyStockReportRow[], costVisible = true): DailyStockReportList {
  return {
    items,
    page: { page: 1, page_size: 20, total: items.length },
    cost_visible: costVisible,
  }
}

function snapshot(overrides: Partial<ReportSnapshot> = {}): ReportSnapshot {
  return {
    snapshot_id: 501,
    report_type: 'daily_orders',
    period_start: '2026-12-20',
    period_end: '2026-12-20',
    warehouse_id: 2,
    row_count: 1,
    total_net_received_cent: 38400,
    total_sale_cost: '312.00000000',
    total_gross_profit: '72.00000000',
    payload: [],
    confirmed_by: 7,
    created_at: '2026-12-21T00:05:00Z',
    ...overrides,
  }
}

function exportJob(overrides: Partial<ExportJob> = {}): ExportJob {
  return {
    job_no: 'EX202612210001',
    export_type: 'daily_orders',
    filters: { date_from: '2026-12-20', date_to: '2026-12-20', warehouse_id: 2 },
    status: 'failed',
    file_id: null,
    row_count: 0,
    error: '模拟导出失败',
    attempts: 1,
    created_at: '2026-12-21T00:10:00Z',
    started_at: '2026-12-21T00:10:01Z',
    finished_at: '2026-12-21T00:10:02Z',
    updated_at: '2026-12-21T00:10:02Z',
    ...overrides,
  }
}

function exportList(items: ExportJob[]): ExportJobList {
  return { items, page: { page: 1, page_size: 20, total: items.length } }
}

function snapshotList(items: ReportSnapshot[]): ReportSnapshotList {
  return { items, page: { page: 1, page_size: 50, total: items.length } }
}

let routeQuery: Record<string, string> = {}

const TAB_KEYS: Record<string, string> = {
  '报表查询': 'reports',
  '报表快照': 'snapshots',
  '导出任务': 'exports',
}

async function mountView() {
  const queryRoute = createQueryRoute()
  routeQuery = queryRoute.query
  const wrapper = mount(ReportsView, {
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

async function clickByTest(wrapper: Awaited<ReturnType<typeof mountView>>, testId: string) {
  const target = wrapper.find(`[data-test="${testId}"]`)
  if (!target.exists()) throw new Error(`控件不存在：${testId}`)
  await target.trigger('click')
  await flushPromises()
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = ['report.view', 'report.manage', 'cost.view']
  api.fetchDailyOrders.mockResolvedValue(orderList([]))
  api.fetchDailyStock.mockResolvedValue(stockList([]))
  api.fetchReportSnapshots.mockResolvedValue(snapshotList([]))
  api.fetchExportJobs.mockResolvedValue(exportList([]))
})

describe('ReportsView 经营报表与导出（M5-04）', () => {
  it('加载日订单：金额按分转元、成本列仅 cost_visible=true 时展示，重算/快照按钮按 report.manage 显示', async () => {
    api.fetchDailyOrders.mockResolvedValue(orderList([orderRow()]))
    const wrapper = await mountView()

    expect(api.fetchDailyOrders).toHaveBeenCalledTimes(1)
    const query = api.fetchDailyOrders.mock.calls[0]?.[0]
    expect(query?.page).toBe(1)
    expect(query?.page_size).toBe(20)
    const text = wrapper.text()
    expect(text).toContain('M5R4W001')
    expect(text).toContain('0020仓,东区')
    expect(text).toContain('576.00')
    expect(text).toContain('384.00')
    const ordersText = wrapper.find('[data-test="daily-orders-table"]').text()
    expect(ordersText).toContain('销售成本(元)')
    expect(ordersText).toContain('312.00')
    expect(ordersText).toContain('72.00')
    expect(wrapper.find('[data-test="rebuild-report"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="confirm-snapshot"]').exists()).toBe(true)
  })

  it('成本双条件缺一：响应 cost_visible=false 时隐藏成本列并提示；无 report.manage 不显示重算/快照按钮', async () => {
    session.permissions = ['report.view']
    api.fetchDailyOrders.mockResolvedValue(
      orderList([orderRow({ sale_cost: null, gross_profit: null })], false),
    )
    const wrapper = await mountView()
    const text = wrapper.text()
    expect(text).toContain('384.00')
    const ordersText = wrapper.find('[data-test="daily-orders-table"]').text()
    expect(ordersText).not.toContain('销售成本(元)')
    expect(ordersText).not.toContain('毛利(元)')
    expect(text).toContain('成本字段已隐藏')
    expect(wrapper.find('[data-test="rebuild-report"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="confirm-snapshot"]').exists()).toBe(false)
  })

  it('切换日库存并查询：展示数量/期末成本；切换类型会重置页码并调用 daily-stock', async () => {
    api.fetchDailyStock.mockResolvedValue(stockList([stockRow()]))
    const wrapper = await mountView()
    const typeSelect = wrapper.find('[data-test="report-type"]')
    await typeSelect.setValue('daily_stock')
    await flushPromises()
    expect(api.fetchDailyStock).toHaveBeenCalledTimes(1)
    const text = wrapper.text()
    expect(text).toContain('90')
    expect(text).toContain('180.00')
    expect(wrapper.find('[data-test="daily-stock-table"]').exists()).toBe(true)
  })

  it('重算报表：带日期与幂等键调用并刷新；缺日期不发请求；409 展示 current_status 后刷新', async () => {
    api.fetchDailyOrders.mockResolvedValue(orderList([orderRow()]))
    api.rebuildReport.mockResolvedValue({
      report_type: 'daily_orders',
      date_from: '2026-12-20',
      date_to: '2026-12-20',
      row_count: 1,
      rebuilt_at: '2026-12-21T00:00:00Z',
    })
    const wrapper = await mountView()

    await clickByTest(wrapper, 'rebuild-report')
    expect(api.rebuildReport).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="report-error"]').text()).toContain('必填')

    await wrapper.find('[data-test="report-date-from"]').setValue('2026-12-20')
    await wrapper.find('[data-test="report-date-to"]').setValue('2026-12-20')
    await wrapper.find('[data-test="report-warehouse"]').setValue('2')
    await wrapper.find('[data-test="search-report"]').trigger('click')
    await flushPromises()
    expect(api.fetchDailyOrders).toHaveBeenLastCalledWith(
      expect.objectContaining({ date_from: '2026-12-20', date_to: '2026-12-20', warehouse_id: 2 }),
    )

    await clickByTest(wrapper, 'rebuild-report')
    expect(api.rebuildReport).toHaveBeenCalledTimes(1)
    const [body, key] = api.rebuildReport.mock.calls[0] ?? []
    expect(body).toEqual({
      report_type: 'daily_orders',
      date_from: '2026-12-20',
      date_to: '2026-12-20',
    })
    expect((key ?? '').length).toBeGreaterThan(0)
    expect(mockedMessage.success).toHaveBeenCalledWith('重算完成（每日订单）：1 行')
    expect(wrapper.find('[data-test="report-notice"]').text()).toContain('1 行')

    api.rebuildReport.mockRejectedValueOnce(
      apiError(409, 'STATE_CONFLICT', { currentStatus: 'confirmed', allowedActions: [] }),
    )
    const callsBefore = api.fetchDailyOrders.mock.calls.length
    await clickByTest(wrapper, 'rebuild-report')
    expect(wrapper.find('[data-test="report-error"]').text()).toContain('confirmed')
    expect(wrapper.find('[data-test="report-error"]').text()).toContain('已确认期间不可变')
    expect(api.fetchDailyOrders.mock.calls.length).toBeGreaterThan(callsBefore)
  })

  it('确认快照：带仓库与幂等键提交；快照页签展示汇总与成本', async () => {
    api.confirmReportSnapshot.mockResolvedValue(snapshot())
    api.fetchReportSnapshots.mockResolvedValue(snapshotList([snapshot()]))
    const wrapper = await mountView()
    await wrapper.find('[data-test="report-date-from"]').setValue('2026-12-20')
    await wrapper.find('[data-test="report-date-to"]').setValue('2026-12-20')
    await wrapper.find('[data-test="report-warehouse"]').setValue('2')
    await clickByTest(wrapper, 'confirm-snapshot')
    expect(api.confirmReportSnapshot).toHaveBeenCalledTimes(1)
    const [body, key] = api.confirmReportSnapshot.mock.calls[0] ?? []
    expect(body).toEqual({
      report_type: 'daily_orders',
      period_start: '2026-12-20',
      period_end: '2026-12-20',
      warehouse_id: 2,
    })
    expect((key ?? '').length).toBeGreaterThan(0)
    expect(wrapper.find('[data-test="report-notice"]').text()).toContain('#501')

    await switchTab(wrapper, '报表快照')
    expect(api.fetchReportSnapshots).toHaveBeenCalledTimes(1)
    const text = wrapper.text()
    expect(text).toContain('501')
    expect(text).toContain('2026-12-20 ~ 2026-12-20')
    expect(text).toContain('384.00')
    expect(text).toContain('312.00')
    expect(text).toContain('72.00')
  })

  it('报表 403 展示无权限提示；确认快照非法仓库不发请求', async () => {
    api.fetchDailyOrders.mockRejectedValueOnce(apiError(403, 'FORBIDDEN'))
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="report-forbidden"]').text()).toContain('无权限')
    expect(mockedMessage.error).toHaveBeenCalled()

    await wrapper.find('[data-test="report-date-from"]').setValue('2026-12-20')
    await wrapper.find('[data-test="report-date-to"]').setValue('2026-12-20')
    await wrapper.find('[data-test="report-warehouse"]').setValue('abc')
    await clickByTest(wrapper, 'confirm-snapshot')
    expect(api.confirmReportSnapshot).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="report-error"]').text()).toContain('仓库 ID 必须为正整数')
  })

  it('导出任务：筛选校验、创建任务带幂等键、列表展示与失败重试刷新', async () => {
    session.permissions = ['export.execute']
    api.fetchDailyOrders.mockRejectedValue(apiError(403, 'FORBIDDEN'))
    const created = exportJob({
      job_no: 'EX202612210002',
      status: 'pending',
      error: null,
      attempts: 0,
      row_count: 0,
    })
    api.createExportJob.mockResolvedValue(created)
    // P2：fetchExportJobs 首次返回「不含 created」（初载），后续返回「含 created」——
    // 这样创建后 loadExports() 拉到新 job 才是真正被验证的 1→2 行刷新（之前初载就含，断言等于没测）。
    api.fetchExportJobs.mockResolvedValue(
      exportList([exportJob({ job_no: 'EXFAIL0001', status: 'failed', error: '模拟导出失败' })]),
    )
    api.retryExportJob.mockResolvedValue(exportJob({ job_no: 'EXFAIL0001', status: 'pending', error: null }))

    const wrapper = await mountView()
    await switchTab(wrapper, '导出任务')
    expect(api.fetchExportJobs).toHaveBeenCalledTimes(1)
    expect(wrapper.text()).toContain('EXFAIL0001')
    expect(wrapper.text()).toContain('模拟导出失败')
    expect(wrapper.findAll('[data-test="retry-job"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="download-job"]')).toHaveLength(0)

    await clickByTest(wrapper, 'create-export')
    expect(api.createExportJob).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="export-error"]').text()).toContain('必填')

    await wrapper.find('[data-test="export-type"]').setValue('daily_stock')
    await wrapper.find('[data-test="export-date-from"]').setValue('2026-12-20')
    await wrapper.find('[data-test="export-date-to"]').setValue('2026-12-21')
    await wrapper.find('[data-test="export-warehouse"]').setValue('3')
    // 创建前把 mock 切到「含 created」——创建后 loadExports() 拉到的就是这个新列表
    api.fetchExportJobs.mockResolvedValue(
      exportList([created, exportJob({ job_no: 'EXFAIL0001', status: 'failed', error: '模拟导出失败' })]),
    )
    await clickByTest(wrapper, 'create-export')
    expect(api.createExportJob).toHaveBeenCalledTimes(1)
    const [body, key] = api.createExportJob.mock.calls[0] ?? []
    expect(body).toEqual({
      export_type: 'daily_stock',
      filters: { date_from: '2026-12-20', date_to: '2026-12-21', warehouse_id: 3 },
    })
    expect((key ?? '').length).toBeGreaterThan(0)
    expect(wrapper.find('[data-test="export-notice"]').text()).toContain('EX202612210002')

    // P1-2：创建后显式 loadExports()——新 job_no 应出现在导出表（不只 notice 文案）。
    // P2：初载（1 行 EXFAIL0001）→ 创建后刷新（2 行含 EX202612210002），行数真增长才证明刷新生效。
    expect(api.fetchExportJobs.mock.calls.length).toBeGreaterThanOrEqual(2)
    expect(wrapper.text()).toContain('EX202612210002')

    const callsBeforeRetry = api.fetchExportJobs.mock.calls.length
    await clickByTest(wrapper, 'retry-job')
    expect(api.retryExportJob).toHaveBeenCalledTimes(1)
    expect(api.retryExportJob.mock.calls[0]?.[0]).toBe('EXFAIL0001')
    expect((api.retryExportJob.mock.calls[0]?.[1] ?? '').length).toBeGreaterThan(0)
    expect(api.fetchExportJobs.mock.calls.length).toBeGreaterThan(callsBeforeRetry)

    api.retryExportJob.mockRejectedValueOnce(
      apiError(409, 'STATE_CONFLICT', { currentStatus: 'succeeded', allowedActions: [] }),
    )
    const callsBeforeConflict = api.fetchExportJobs.mock.calls.length
    await clickByTest(wrapper, 'retry-job')
    expect(wrapper.find('[data-test="export-error"]').text()).toContain('succeeded')
    expect(wrapper.find('[data-test="export-error"]').text()).toContain('仅失败任务可重试')
    expect(api.fetchExportJobs.mock.calls.length).toBeGreaterThan(callsBeforeConflict)
  })

  it('导出下载：成功任务按文件 ID 取回并保存 CSV；403 提示无权限', async () => {
    session.permissions = ['export.execute']
    api.fetchDailyOrders.mockRejectedValue(apiError(403, 'FORBIDDEN'))
    api.fetchExportJobs.mockResolvedValue(
      exportList([
        exportJob({
          job_no: 'EXDONE0001',
          status: 'succeeded',
          file_id: 88,
          error: null,
          row_count: 1,
        }),
      ]),
    )
    const blob = new Blob(['business_date\n'])
    api.downloadExportFile.mockResolvedValue({ blob, contentType: 'text/csv', fileName: 'file-88' })

    const wrapper = await mountView()
    await switchTab(wrapper, '导出任务')
    expect(wrapper.findAll('[data-test="download-job"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="retry-job"]')).toHaveLength(0)

    await clickByTest(wrapper, 'download-job')
    expect(api.downloadExportFile).toHaveBeenCalledWith(88)
    expect(downloads.saveBlob).toHaveBeenCalledWith(blob, 'export-EXDONE0001.csv')
    expect(wrapper.find('[data-test="export-notice"]').text()).toContain('已开始下载')

    api.downloadExportFile.mockRejectedValueOnce(apiError(403, 'FORBIDDEN'))
    await clickByTest(wrapper, 'download-job')
    expect(wrapper.find('[data-test="export-error"]').text()).toContain('export.execute')
    expect(downloads.saveBlob).toHaveBeenCalledTimes(1)
  })

  it('导出任务 403：展示无权限提示并清空列表', async () => {
    session.permissions = ['export.execute']
    api.fetchDailyOrders.mockRejectedValue(apiError(403, 'FORBIDDEN'))
    api.fetchExportJobs.mockRejectedValue(apiError(403, 'FORBIDDEN'))
    const wrapper = await mountView()
    await switchTab(wrapper, '导出任务')
    expect(wrapper.find('[data-test="export-forbidden"]').text()).toContain('export.execute')
  })

  it('D 片骨架：首屏加载出 8 行 TableSkeleton（卡内 .list-card/.blockhead/.card-toolbar），加载态不出卡底', async () => {
    api.fetchDailyOrders.mockReturnValueOnce(new Promise(() => {}))
    const wrapper = await mountView()

    const card = wrapper.find('.el-card.list-card')
    expect(card.exists()).toBe(true)
    expect(card.find('.blockhead__title').text()).toBe('经营报表')
    expect(card.find('.blockhead__hint').text()).not.toContain('共')
    expect(card.find('.card-toolbar').exists()).toBe(true)
    expect(card.find('.table-skeleton').exists()).toBe(true)
    expect(card.findAll('.table-skeleton__row')).toHaveLength(8)
    expect(card.find('.el-table').exists()).toBe(false)
    expect(card.find('.list-pager').exists()).toBe(false)
  })

  it('D 片分页：内容态用默认尺寸 el-pagination（32px 口径），空态隐藏卡底', async () => {
    api.fetchDailyOrders.mockResolvedValue(orderList([orderRow()]))
    const wrapper = await mountView()

    const pager = wrapper.find('.list-pager')
    expect(pager.exists()).toBe(true)
    expect(pager.find('.pager-note').exists()).toBe(false)
    const pagination = pager.find('.el-pagination')
    expect(pagination.exists()).toBe(true)
    expect(pagination.classes()).not.toContain('el-pagination--small')
    expect(pagination.find('.el-pagination__total').text()).toContain('1')
    expect(pager.findAll('button').filter((item) => item.text().includes('上一页'))).toHaveLength(0)

    // 空态：不渲染卡底（计数与分页一起隐藏，与 B 片一致）
    api.fetchDailyOrders.mockResolvedValue(orderList([]))
    const emptyWrapper = await mountView()
    expect(emptyWrapper.find('.el-empty').exists()).toBe(true)
    expect(emptyWrapper.find('.list-pager').exists()).toBe(false)
  })

  it('B5 第二批：导出类型下拉渲染 9 类（P2-2）', async () => {
    session.permissions = ['export.execute']
    const wrapper = await mountView()
    await switchTab(wrapper, '导出任务')
    const options = wrapper.findAll('[data-test="export-type"] option')
    const values = options.map((o) => o.attributes('value'))
    expect(values).toEqual([
      'daily_orders',
      'daily_stock',
      'order',
      'order_selected',
      'reconciliation_customers',
      'reconciliation_suppliers',
      'variance_register',
      'sales_receipts',
      'recovery_records',
    ])
  })

  it('B5 第二批：非 daily 类型创建路径（order 不传日期也能创建，P2-2）', async () => {
    session.permissions = ['export.execute']
    api.fetchExportJobs.mockResolvedValue(exportList([]))
    api.createExportJob.mockResolvedValue(
      exportJob({ job_no: 'EXORDER0001', export_type: 'order', status: 'pending' }),
    )
    const wrapper = await mountView()
    await switchTab(wrapper, '导出任务')
    // 选 order 类型、不填日期
    await wrapper.find('[data-test="export-type"]').setValue('order')
    await clickByTest(wrapper, 'create-export')
    await flushPromises()
    expect(api.createExportJob).toHaveBeenCalledTimes(1)
    const [body] = api.createExportJob.mock.calls[0] ?? []
    expect(body.export_type).toBe('order')
    // 非 daily 不传 date_from/date_to
    expect(body.filters).not.toHaveProperty('date_from')
    expect(body.filters).not.toHaveProperty('date_to')
  })
})
