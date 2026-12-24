import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import { createQueryRoute } from '@/test/queryRoute'
import type { SalesFollowUp, SalesVisit } from '@/api/types'
import SalesView from './SalesView.vue'

const api = vi.hoisted(() => ({
  fetchSalesVisits: vi.fn(),
  fetchSalesFollowUps: vi.fn(),
}))

vi.mock('@/api/endpoints', () => api)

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
    address_text: '湖里区枋湖路',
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

async function mountView(tab: 'visits' | 'follow-ups' = 'visits') {
  const queryRoute = createQueryRoute({ tab })
  const wrapper = mount(SalesView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
      provide: queryRoute.provide,
    },
  })
  await flushPromises()
  return wrapper
}

beforeEach(() => {
  vi.clearAllMocks()
  api.fetchSalesVisits.mockResolvedValue({ items: visits })
  api.fetchSalesFollowUps.mockResolvedValue({ items: followUps })
})

describe('拜访打卡列表（组件）', () => {
  it('展示打卡记录并按客户 / 业务员 / 地点前端筛选', async () => {
    const wrapper = await mountView('visits')
    expect(api.fetchSalesVisits).toHaveBeenCalledWith({ limit: 200 })
    const table = wrapper.find('[data-test="sales-visits-table"]')
    expect(table.exists()).toBe(true)
    expect(table.text()).toContain('厦门市思明区软件园')
    expect(table.text()).toContain('#7')
    expect(table.text()).toContain('文件 #99')

    await wrapper.find('[data-test="sales-visits-customer"]').setValue('11')
    await wrapper.find('[data-test="sales-visits-salesperson"]').setValue('7')
    await wrapper.find('[data-test="sales-visits-search"]').trigger('click')
    await flushPromises()
    expect(api.fetchSalesVisits).toHaveBeenLastCalledWith({
      limit: 200,
      customer_id: 11,
      salesperson_id: 7,
    })
    expect(wrapper.findAll('[data-test="sales-visits-table"] tbody tr')).toHaveLength(1)
    expect(wrapper.find('[data-test="sales-visits-table"]').text()).toContain('软件园')
    expect(wrapper.find('[data-test="sales-visits-table"]').text()).not.toContain('枋湖路')

    await wrapper.find('[data-test="sales-visits-reset"]').trigger('click')
    await flushPromises()
    expect(api.fetchSalesVisits).toHaveBeenLastCalledWith({ limit: 200 })
    expect(wrapper.findAll('[data-test="sales-visits-table"] tbody tr')).toHaveLength(2)
    expect(wrapper.find('.list-pager').text()).toContain('后端返回 2 条，地点关键词本地筛选')
  })

  it('轻页头 / 列表卡 / 块头 / 卡内工具栏 / 卡底计数', async () => {
    const wrapper = await mountView('visits')
    expect(wrapper.find('.page-head--light').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .blockhead').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .card-toolbar').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .list-pager').text()).toContain('共 2 条打卡记录')
  })

  it('空态 / 加载态 / 403 无权限', async () => {
    api.fetchSalesVisits.mockResolvedValueOnce({ items: [] })
    const empty = await mountView('visits')
    expect(empty.find('[data-test="sales-visits-empty"]').exists()).toBe(true)
    expect(empty.find('.list-pager').exists()).toBe(false)

    api.fetchSalesVisits.mockReturnValueOnce(new Promise(() => {}))
    const loading = await mountView('visits')
    expect(loading.find('.table-skeleton').exists()).toBe(true)

    api.fetchSalesVisits.mockRejectedValueOnce(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-403' }),
    )
    const forbidden = await mountView('visits')
    expect(forbidden.find('[data-test="sales-visits-forbidden"]').text()).toContain('sales.edit')
  })
})

describe('跟进记录列表（组件）', () => {
  it('展示跟进记录并按内容关键词前端筛选', async () => {
    const wrapper = await mountView('follow-ups')
    expect(api.fetchSalesFollowUps).toHaveBeenCalledWith({ limit: 200 })
    const table = wrapper.find('[data-test="sales-followups-table"]')
    expect(table.text()).toContain('客户反馈需要追加陈列')
    expect(table.text()).toContain('#8')

    await wrapper.find('[data-test="sales-followups-customer"]').setValue('11')
    await wrapper.find('[data-test="sales-followups-salesperson"]').setValue('7')
    await wrapper.find('[data-test="sales-followups-keyword"]').setValue('陈列')
    await wrapper.find('[data-test="sales-followups-search"]').trigger('click')
    await flushPromises()
    expect(api.fetchSalesFollowUps).toHaveBeenLastCalledWith({
      limit: 200,
      customer_id: 11,
      salesperson_id: 7,
    })
    expect(wrapper.findAll('[data-test="sales-followups-table"] tbody tr')).toHaveLength(1)
    expect(wrapper.find('[data-test="sales-followups-table"]').text()).toContain('陈列')
    expect(wrapper.find('[data-test="sales-followups-table"]').text()).not.toContain('周五回访')
    expect(wrapper.find('.list-pager').text()).toContain('后端返回 2 条，内容关键词本地筛选')
  })

  it('空态展示提示；403 展示无权限', async () => {
    api.fetchSalesFollowUps.mockResolvedValueOnce({ items: [] })
    const empty = await mountView('follow-ups')
    expect(empty.find('[data-test="sales-followups-empty"]').exists()).toBe(true)

    api.fetchSalesFollowUps.mockRejectedValueOnce(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-403' }),
    )
    const forbidden = await mountView('follow-ups')
    expect(forbidden.find('[data-test="sales-followups-forbidden"]').text()).toContain('sales.edit')
  })
})
