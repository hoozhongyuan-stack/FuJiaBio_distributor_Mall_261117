/**
 * 我的售后列表（`GET /customers/me/after-sales`）。
 *
 * 状态筛选走后端闭集（`status` 传后端枚举，不合法会 422）；分页按 Tab 各自保存页码与数据，
 * 上拉加载更多、下拉刷新只重置当前 Tab；点击进详情，行内「申请售后」带订单号跳创建页。
 */

import { AfterSale, fetchMyAfterSales } from '../../../../utils/api'
import {
  AFTER_SALE_STATUSES,
  afterSaleKindText,
  afterSaleRefundTotalCent,
  afterSaleStatusText,
} from '../../../../utils/aftersale'
import { DatasetEvent } from '../../../../utils/events'
import { formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { describeError } from '../../../../utils/request'

const PAGE_SIZE = 10

interface Tab {
  key: string
  label: string
}

interface RowView {
  after_sale_no: string
  order_no: string
  kind_text: string
  status_text: string
  created_text: string
  refund_total_text: string
  items_text: string
}

interface TabState {
  page: number
  items: RowView[]
  finished: boolean
  loaded: boolean
}

type ListData = {
  tabs: Tab[]
  activeIndex: number
  states: Record<string, TabState>
  items: RowView[]
  loading: boolean
  errorMessage: string
  requestId: string
  emptyText: string
  finished: boolean
}

const TABS: Tab[] = [{ key: '', label: '全部' }].concat(
  AFTER_SALE_STATUSES.map((status) => ({ key: status, label: afterSaleStatusText(status) })),
)

function toRow(afterSale: AfterSale): RowView {
  return {
    after_sale_no: afterSale.after_sale_no,
    order_no: afterSale.order_no,
    kind_text: afterSaleKindText(afterSale.kind),
    status_text: afterSaleStatusText(afterSale.status),
    created_text: formatDateTime(afterSale.created_at),
    refund_total_text: fenToYuan(afterSaleRefundTotalCent(afterSale)),
    items_text:
      afterSale.items.length === 0
        ? '—'
        : afterSale.items.map((item) => `${item.product_name} × ${item.qty}`).join('、'),
  }
}

function emptyStates(): Record<string, TabState> {
  const states: Record<string, TabState> = {}
  TABS.forEach((tab) => {
    states[tab.key] = { page: 0, items: [], finished: false, loaded: false }
  })
  return states
}

Page({
  data: {
    tabs: TABS,
    activeIndex: 0,
    states: emptyStates(),
    items: [],
    loading: false,
    errorMessage: '',
    requestId: '',
    emptyText: '暂无售后申请',
    finished: false,
  } as ListData,

  onLoad() {
    void this.loadTab(0, true)
  },

  onShow() {
    const tab = this.data.tabs[this.data.activeIndex]
    if (tab === undefined) return
    const state = this.data.states[tab.key]
    // 从详情/创建返回时刷新当前 Tab，首次进入由 onLoad 负责。
    if (state !== undefined && state.loaded) {
      void this.loadTab(this.data.activeIndex, true)
    }
  },

  async onPullDownRefresh() {
    await this.loadTab(this.data.activeIndex, true)
    wx.stopPullDownRefresh()
  },

  onReachBottom() {
    void this.loadTab(this.data.activeIndex, false)
  },

  onTabTap(event: DatasetEvent<{ index: number }>) {
    const index = event.currentTarget.dataset.index
    const tab = this.data.tabs[index]
    if (tab === undefined || index === this.data.activeIndex) return
    const state = this.data.states[tab.key]
    this.setData({
      activeIndex: index,
      items: state === undefined ? [] : state.items,
      finished: state === undefined ? false : state.finished,
      emptyText: `暂无${tab.label}售后`,
      errorMessage: '',
      requestId: '',
    })
    if (state === undefined || !state.loaded) {
      void this.loadTab(index, true)
    }
  },

  async loadTab(index: number, reset: boolean) {
    const tab = this.data.tabs[index]
    if (tab === undefined) return
    const state = this.data.states[tab.key]
    if (state === undefined) return
    if (this.data.loading) return
    if (!reset && state.finished) return

    const page = reset ? 1 : state.page + 1
    this.setData({ loading: true, errorMessage: '', requestId: '' })
    try {
      const response = await fetchMyAfterSales({
        status: tab.key === '' ? undefined : tab.key,
        page,
        page_size: PAGE_SIZE,
      })
      const rows = response.items.map(toRow)
      const merged = reset ? rows : state.items.concat(rows)
      const finished = rows.length === 0 || merged.length >= response.page.total
      const states: Record<string, TabState> = {
        ...this.data.states,
        [tab.key]: { page, items: merged, finished, loaded: true },
      }
      const isActive = this.data.activeIndex === index
      this.setData({
        states,
        loading: false,
        items: isActive ? merged : this.data.items,
        finished: isActive ? finished : this.data.finished,
      })
    } catch (error) {
      const view = describeError(error)
      this.setData({ loading: false, errorMessage: view.message, requestId: view.request_id })
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.loadTab(this.data.activeIndex, true)
  },

  goDetail(event: DatasetEvent<{ no: string }>) {
    const afterSaleNo = event.currentTarget.dataset.no
    if (afterSaleNo === undefined || afterSaleNo === '') return
    wx.navigateTo({
      url: `/packages/aftersale/pages/detail/index?after_sale_no=${encodeURIComponent(afterSaleNo)}`,
    })
  },

  goCreate(event: DatasetEvent<{ order: string }>) {
    const orderNo = event.currentTarget.dataset.order
    if (orderNo === undefined || orderNo === '') return
    wx.navigateTo({
      url: `/packages/aftersale/pages/create/index?order_no=${encodeURIComponent(orderNo)}`,
    })
  },

  goOrders() {
    wx.navigateTo({ url: '/pages/order/list/index' })
  },
})
