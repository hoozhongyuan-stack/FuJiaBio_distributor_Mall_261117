import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { nextTick } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import { createQueryRoute } from '@/test/queryRoute'
import type { Invoice, InvoiceApplication } from '@/api/m4'
import InvoiceView from './InvoiceView.vue'

const session = vi.hoisted(() => ({ permissions: [] as string[] }))

const api = vi.hoisted(() => ({
  fetchInvoiceApplications: vi.fn(),
  fetchAdminInvoices: vi.fn(),
  fetchInvoiceApplicationDetail: vi.fn(),
  fetchInvoiceDetail: vi.fn(),
  reviewInvoiceApplication: vi.fn(),
  issueInvoice: vi.fn(),
  redFlushInvoice: vi.fn(),
  uploadAttachment: vi.fn(),
  downloadAttachment: vi.fn(),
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

function application(overrides: Partial<InvoiceApplication> = {}): InvoiceApplication {
  return {
    application_no: 'FP202612210001',
    order_no: 'XS202612210001',
    customer_id: 1,
    title_type: 'company',
    title_name: '测试公司',
    tax_no: '91310000MA1FL0XX9K',
    amount_requested_cent: 48_000,
    status: 'submitted',
    reject_reason: null,
    available_cent: 48_000,
    reviewed_at: null,
    ...overrides,
  }
}

function invoice(overrides: Partial<Invoice> = {}): Invoice {
  return {
    invoice_no: 'INV-001',
    application_no: 'FP202612210001',
    order_no: 'XS202612210001',
    invoice_type: 'normal',
    amount_cent: 48_000,
    red_flushed_cent: 0,
    status: 'issued',
    issued_date: '2026-12-21',
    file_id: 9,
    red_flushes: [],
    ...overrides,
  }
}

let routeQuery: Record<string, string> = {}

const TAB_KEYS: Record<string, string> = {
  '开票申请': 'applications',
  '发票': 'invoices',
}

async function mountView() {
  const queryRoute = createQueryRoute()
  routeQuery = queryRoute.query
  const wrapper = mount(InvoiceView, {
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
  session.permissions = ['invoice.manage']
  api.fetchInvoiceApplications.mockResolvedValue(paged([]))
  api.fetchAdminInvoices.mockResolvedValue(paged([]))
  api.fetchInvoiceApplicationDetail.mockResolvedValue(application())
  api.fetchInvoiceDetail.mockResolvedValue(invoice())
  api.downloadAttachment.mockResolvedValue({
    blob: new Blob(['x']),
    contentType: 'application/pdf',
    fileName: 'file-9',
  })
})

describe('发票页（组件）', () => {
  it('开票申请列表与动作按状态 + 授权项渲染', async () => {
    api.fetchInvoiceApplications.mockResolvedValue(
      paged([
        application(),
        application({ application_no: 'FP202612210002', status: 'accepted' }),
        application({ application_no: 'FP202612210003', status: 'issued' }),
      ]),
    )
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="applications-table"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('FP202612210001')
    expect(wrapper.findAll('[data-test="accept-application"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="reject-application"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="issue-application"]')).toHaveLength(1)
  })

  it('无 invoice.manage 授权项时动作按钮不渲染', async () => {
    session.permissions = []
    api.fetchInvoiceApplications.mockResolvedValue(paged([application()]))
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="accept-application"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="reject-application"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="issue-application"]').exists()).toBe(false)
  })

  it('退回必须填理由并带幂等键', async () => {
    api.fetchInvoiceApplications.mockResolvedValue(paged([application()]))
    api.reviewInvoiceApplication.mockResolvedValue(application({ status: 'rejected' }))
    const wrapper = await mountView()

    await wrapper.find('[data-test="reject-application"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="submit-reject"]').trigger('click')
    await flushPromises()
    expect(api.reviewInvoiceApplication).not.toHaveBeenCalled()

    await wrapper.find('[data-test="reject-reason"]').setValue('抬头信息有误')
    await wrapper.find('[data-test="submit-reject"]').trigger('click')
    await flushPromises()

    expect(api.reviewInvoiceApplication).toHaveBeenCalledTimes(1)
    const [no, decision, reason, key] = api.reviewInvoiceApplication.mock.calls[0]
    expect(no).toBe('FP202612210001')
    expect(decision).toBe('reject')
    expect(reason).toBe('抬头信息有误')
    expect(typeof key).toBe('string')
  })

  it('登记开票必须带附件 id，提交契约请求体与幂等键', async () => {
    api.fetchInvoiceApplications.mockResolvedValue(
      paged([application({ status: 'accepted' })]),
    )
    api.issueInvoice.mockResolvedValue(invoice())
    const wrapper = await mountView()

    await wrapper.find('[data-test="issue-application"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="issue-invoice-no"]').setValue('INV-002')
    await wrapper.find('[data-test="submit-issue"]').trigger('click')
    await flushPromises()
    // 没有附件：后端会 422，这里前置拦下不提交。
    expect(api.issueInvoice).not.toHaveBeenCalled()

    await wrapper.find('[data-test="attachment-id"]').setValue('9')
    await wrapper.find('[data-test="submit-issue"]').trigger('click')
    await flushPromises()

    expect(api.issueInvoice).toHaveBeenCalledTimes(1)
    const [no, body, key] = api.issueInvoice.mock.calls[0]
    expect(no).toBe('FP202612210001')
    expect(body).toEqual({
      invoice_no: 'INV-002',
      invoice_type: 'normal',
      amount_cent: 48_000,
      issued_date: body.issued_date,
      file_id: 9,
    })
    expect(typeof body.issued_date).toBe('string')
    expect(typeof key).toBe('string')
  })

  it('附件字段可按 id 鉴权下载', async () => {
    api.fetchInvoiceApplications.mockResolvedValue(
      paged([application({ status: 'accepted' })]),
    )
    const wrapper = await mountView()

    await wrapper.find('[data-test="issue-application"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="attachment-id"]').setValue('9')
    await flushPromises()
    await wrapper.find('[data-test="attachment-download"]').trigger('click')
    await flushPromises()

    expect(api.downloadAttachment).toHaveBeenCalledWith(9)
  })

  it('409 读顶层状态提示并刷新两个列表', async () => {
    api.fetchInvoiceApplications.mockResolvedValue(paged([application()]))
    api.reviewInvoiceApplication.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '申请已被并发受理',
        requestId: 'req-409',
        currentStatus: 'accepted',
        allowedActions: ['issue_invoice'],
      }),
    )
    const wrapper = await mountView()
    expect(api.fetchInvoiceApplications).toHaveBeenCalledTimes(1)

    await wrapper.find('[data-test="accept-application"]').trigger('click')
    await flushPromises()

    expect(api.reviewInvoiceApplication).toHaveBeenCalledTimes(1)
    expect(api.fetchInvoiceApplications).toHaveBeenCalledTimes(2)
  })

  it('红冲提交契约请求体并带幂等键', async () => {
    api.fetchAdminInvoices.mockResolvedValue(paged([invoice()]))
    api.redFlushInvoice.mockResolvedValue(invoice({ status: 'partially_red_flushed' }))
    const wrapper = await mountView()
    await switchTab(wrapper, '发票')

    expect(wrapper.find('[data-test="invoices-table"]').exists()).toBe(true)
    await wrapper.find('[data-test="red-flush"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="red-invoice-no"]').setValue('RED-001')
    await wrapper.find('[data-test="red-reason"]').setValue('开票有误')
    await wrapper.find('[data-test="attachment-id"]').setValue('11')
    await wrapper.find('[data-test="submit-red-flush"]').trigger('click')
    await flushPromises()

    expect(api.redFlushInvoice).toHaveBeenCalledTimes(1)
    const [no, body, key] = api.redFlushInvoice.mock.calls[0]
    expect(no).toBe('INV-001')
    expect(body).toEqual({
      red_invoice_no: 'RED-001',
      amount_cent: 48_000,
      reason: '开票有误',
      file_id: 11,
    })
    expect(typeof key).toBe('string')
  })

  it('发票详情抽屉渲染红冲记录', async () => {
    api.fetchAdminInvoices.mockResolvedValue(paged([invoice()]))
    api.fetchInvoiceDetail.mockResolvedValue(
      invoice({
        red_flushed_cent: 9_600,
        status: 'partially_red_flushed',
        red_flushes: [
          { red_invoice_no: 'RED-001', amount_cent: 9_600, reason: '开票有误', file_id: 11 },
        ],
      }),
    )
    const wrapper = await mountView()
    await switchTab(wrapper, '发票')

    await wrapper.find('[data-test="open-invoice"]').trigger('click')
    await flushPromises()

    expect(api.fetchInvoiceDetail).toHaveBeenCalledWith('INV-001')
    expect(wrapper.find('[data-test="red-flushes"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('RED-001')
  })

  it('403 只提示无权限，不刷新', async () => {
    api.fetchInvoiceApplications.mockRejectedValue(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-403' }),
    )
    const wrapper = await mountView()

    expect(wrapper.text()).toContain('无发票管理权限')
    expect(api.fetchInvoiceApplications).toHaveBeenCalledTimes(1)
  })

  // B 片（PC 轻列表页批）：页头 → 卡内筛选 → 块头 → 表 → 分页，两个页签同构
  it('B 片布局：PageHeader + 筛选在列表卡首行 + 块头随页签切换', async () => {
    api.fetchInvoiceApplications.mockResolvedValue(paged([application()]))
    api.fetchAdminInvoices.mockResolvedValue(paged([invoice()]))
    const wrapper = await mountView()

    expect(wrapper.find('.page-head--light .page-title').text()).toBe('发票管理')
    const card = wrapper.find('.list-card')
    expect(card.exists()).toBe(true)
    expect(card.find('.card-toolbar').exists()).toBe(true)
    expect(card.find('.blockhead__title').text()).toBe('开票申请')
    expect(card.find('.el-card__header').exists()).toBe(false)
    expect(card.find('.list-pager').exists()).toBe(true)

    await switchTab(wrapper, '发票')
    expect(wrapper.find('.list-card .blockhead__title').text()).toBe('发票列表')
  })
})
