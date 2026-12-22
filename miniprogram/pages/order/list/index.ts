/**
 * 我的订单列表：5 个客户侧状态各一 Tab，页码与数据按 Tab 分开保存。
 *
 * 切 Tab 不丢各自的页码；下拉刷新只重置当前 Tab；上拉继续加载当前 Tab。
 */

import { fetchOrders, OrderSummary } from '../../../utils/api'
import { DatasetEvent } from '../../../utils/events'
import {
  channelText,
  customerStatusText,
  customerStatusTone,
  formatDateTime,
  paymentMethodText,
} from '../../../utils/format'
import { fenTextOrDash } from '../../../utils/money'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError } from '../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'

const PAGE_SIZE = 10

interface OrderRowView {
  order_no: string
  status_text: string
  status_tone: string
  channel_text: string
  warehouse_name: string
  company_name: string
  payable_text: string
  paid_text: string
  placed_text: string
  payment_text: string
  cod_overdue: boolean
}

interface TabState {
  page: number
  items: OrderRowView[]
  finished: boolean
  loaded: boolean
}

type ListData = {
  tabs: Array<{ key: string; label: string }>
  activeIndex: number
  states: Record<string, TabState>
  items: OrderRowView[]
  loading: boolean
  errorMessage: string
  requestId: string
  emptyText: string
  finished: boolean
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

const TABS = [
  { key: 'pending_payment', label: '待付款' },
  { key: 'pending_shipment', label: '待发货' },
  { key: 'shipping', label: '配送中' },
  { key: 'completed', label: '已完成' },
  { key: 'cancelled', label: '已取消' },
]

function toRow(summary: OrderSummary): OrderRowView {
  return {
    order_no: summary.order_no,
    status_text: customerStatusText(summary.customer_status),
    status_tone: customerStatusTone(summary.customer_status),
    channel_text: channelText(summary.channel),
    warehouse_name: summary.warehouse_name,
    company_name: summary.company_name,
    payable_text: fenTextOrDash(summary.payable_cent),
    paid_text: fenTextOrDash(summary.paid_cent),
    placed_text: formatDateTime(summary.placed_at),
    payment_text: paymentMethodText(summary.payment_method),
    cod_overdue: summary.cod_overdue,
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
    emptyText: '还没有待付款订单',
    finished: false,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as ListData,

  onLoad() {
    void this.loadTab(0, true)
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    const tab = this.data.tabs[this.data.activeIndex]
    if (tab === undefined) return
    const state = this.data.states[tab.key]
    // 从详情/支付返回时刷新当前 Tab，首次进入由 onLoad 负责。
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
      emptyText: `还没有${tab.label}订单`,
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
    const showSkeleton = this.data.items.length === 0
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        this.setData({ loading: false })
      },
    )
    if (showSkeleton) {
      gate.start()
    } else {
      gate.cancel()
      this.setData({ skeletonState: 'done' })
    }
    this.setData({ loading: true, timedOut: false, skeletonSlow: false, errorMessage: '', requestId: '' })
    try {
      const response = await fetchOrders({
        customer_status: tab.key,
        page,
        page_size: PAGE_SIZE,
      })
      if (gate.isTimedOut()) return
      const rows = response.items.map(toRow)
      const merged = reset ? rows : state.items.concat(rows)
      const finished = rows.length === 0 || merged.length >= response.page.total
      const states: Record<string, TabState> = {
        ...this.data.states,
        [tab.key]: { page, items: merged, finished, loaded: true },
      }
      const isActive = this.data.activeIndex === index
      if (showSkeleton) {
        this.setData({
          states,
          items: isActive ? merged : this.data.items,
          finished: isActive ? finished : this.data.finished,
        })
        gate.finish()
      } else {
        this.setData({
          states,
          loading: false,
          items: isActive ? merged : this.data.items,
          finished: isActive ? finished : this.data.finished,
        })
      }
    } catch (error) {
      if (gate.isTimedOut()) return
      const view = describeError(error)
      if (showSkeleton) {
        this.setData({ errorMessage: view.message, requestId: view.request_id })
        gate.finish()
      } else {
        this.setData({ loading: false, errorMessage: view.message, requestId: view.request_id })
      }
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
    const orderNo = event.currentTarget.dataset.no
    if (orderNo === undefined || orderNo === '') return
    wx.navigateTo({ url: `/pages/order/detail/index?orderNo=${orderNo}` })
  },

  goIndex() {
    wx.reLaunch({ url: '/pages/index/index' })
  },
})
