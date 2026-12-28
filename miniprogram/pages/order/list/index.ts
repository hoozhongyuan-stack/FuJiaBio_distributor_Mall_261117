/**
 * 我的订单列表（MP-P11 / W-09）：
 * - 6 个状态 Tab：全部 / 待付款 / 待发货 / 配送中 / 已完成 / 已取消（「全部」不传 customer_status）；
 * - 筛选条：下单日期区间 date_from/date_to + 关键词 keyword（`GET /orders` 既有能力，设计稿疑点 #15 按后端真实能力补齐）；
 * - 分页与数据按 Tab 分开保存；切 Tab 不丢各自页码；下拉刷新重置当前 Tab；上拉继续加载当前 Tab；
 * - 空态区分 E1（正常无数据）与 E2（筛选无结果，清空筛选条件）；
 * - 订单卡口径（D5 选 A / V2-B-07）：保持「N 款 · M 件」摘要，不展开 `items` 商品明细行，
 *   明细行缺商品/规格 ID，仅供订单详情页展示。
 */

import { fetchOrders, OrderSummary } from '../../../utils/api'
import { DatasetEvent, InputEvent } from '../../../utils/events'
import {
  channelText,
  customerStatusText,
  customerStatusTone,
  formatDateTime,
  paymentMethodText,
} from '../../../utils/format'
import { fenTextOrDash } from '../../../utils/money'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../utils/request'
import { getActingCustomerProfile, getIdentityKind } from '../../../utils/session'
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
  summary_text: string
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
  errorKind: string
  backLabel: string
  requestId: string
  emptyText: string
  filteredEmpty: boolean
  hasActiveFilters: boolean
  dateFrom: string
  dateTo: string
  keyword: string
  finished: boolean
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
  staffEntry: boolean
}

const TABS = [
  { key: '', label: '全部' },
  { key: 'pending_payment', label: '待付款' },
  { key: 'pending_shipment', label: '待发货' },
  { key: 'shipping', label: '配送中' },
  { key: 'completed', label: '已完成' },
  { key: 'cancelled', label: '已取消' },
]

function emptyTextFor(tabKey: string, label: string): string {
  return tabKey === '' ? '还没有订单' : `还没有${label}订单`
}

function toRow(summary: OrderSummary): OrderRowView {
  const kindCount = summary.item_kind_count === undefined ? 0 : summary.item_kind_count
  const totalQty = summary.total_qty === undefined ? 0 : summary.total_qty
  const summaryParts: string[] = []
  if (kindCount > 0) summaryParts.push(`${kindCount} 款`)
  if (totalQty > 0) summaryParts.push(`${totalQty} 件`)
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
    summary_text: summaryParts.join(' · '),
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
    errorKind: '',
    backLabel: '返回',
    requestId: '',
    emptyText: '还没有订单',
    filteredEmpty: false,
    hasActiveFilters: false,
    dateFrom: '',
    dateTo: '',
    keyword: '',
    finished: false,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
    staffEntry: false,
  } as ListData,

  onLoad(query?: Record<string, string | undefined>) {
    const status = query === undefined || query.status === undefined ? '' : query.status
    const index = TABS.findIndex((tab) => tab.key === status)
    const activeIndex = index >= 0 ? index : 0
    const tab = TABS[activeIndex]
    // D1（B-SEC-1）：staff=1 仅在 identity_kind==='salesperson' 时生效，导航栏标题切
    // 「名下客户订单」；普通客户手动带 ?staff=1 不改变任何标题/兜底目的地。
    // 代客态（acting）下标题再叠加客户标记。页内不重复 header，避免双标题。
    const fromStaff =
      query !== undefined && query.staff === '1' && getIdentityKind() === 'salesperson'
    if (fromStaff && typeof wx.setNavigationBarTitle === 'function') {
      const acting = this.resolveActingTitleSuffix()
      wx.setNavigationBarTitle({ title: acting === '' ? '名下客户订单' : `代客订单 · ${acting}` })
    }
    this.setData({
      activeIndex,
      emptyText: emptyTextFor(tab.key, tab.label),
      staffEntry: fromStaff,
    })
    void this.loadTab(activeIndex, true)
  },

  /** 代客态标题后缀：当前有代客客户时取其公司名，否则空（非代客时标题回到「名下客户订单」）。 */
  resolveActingTitleSuffix(): string {
    const profile = getActingCustomerProfile()
    return profile === null ? '' : String(profile.company_name ?? '').trim()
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
    const index = Number(event.currentTarget.dataset.index)
    const tab = this.data.tabs[index]
    if (tab === undefined || index === this.data.activeIndex) return
    const state = this.data.states[tab.key]
    this.setData({
      activeIndex: index,
      items: state === undefined ? [] : state.items,
      finished: state === undefined ? false : state.finished,
      emptyText: emptyTextFor(tab.key, tab.label),
      filteredEmpty: false,
      errorMessage: '',
      errorKind: '',
      requestId: '',
    })
    if (state === undefined || !state.loaded) {
      void this.loadTab(index, true)
    }
  },

  onDateFromChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    this.setData({ dateFrom: event.detail.value })
  },

  onDateToChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    this.setData({ dateTo: event.detail.value })
  },

  onKeywordInput(event: InputEvent) {
    this.setData({ keyword: event.detail.value })
  },

  /** 应用筛选：清空各 Tab 缓存后按当前筛选重载当前 Tab。 */
  onSearch() {
    this.resetTabsAndReload()
  },

  onClearFilters() {
    this.setData({ dateFrom: '', dateTo: '', keyword: '' })
    this.resetTabsAndReload()
  },

  resetTabsAndReload() {
    const tab = this.data.tabs[this.data.activeIndex]
    if (tab === undefined) return
    const hasActiveFilters = this.computeHasActiveFilters()
    this.setData({
      states: emptyStates(),
      items: [],
      finished: false,
      hasActiveFilters,
      filteredEmpty: false,
      errorMessage: '',
      errorKind: '',
      requestId: '',
      loading: false,
      emptyText: emptyTextFor(tab.key, tab.label),
    })
    void this.loadTab(this.data.activeIndex, true)
  },

  computeHasActiveFilters(): boolean {
    return this.data.dateFrom !== '' || this.data.dateTo !== '' || this.data.keyword.trim() !== ''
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
    const hasActiveFilters = this.computeHasActiveFilters()
    this.setData({
      loading: true,
      timedOut: false,
      skeletonSlow: false,
      errorMessage: '',
      errorKind: '',
      requestId: '',
      hasActiveFilters,
    })
    try {
      const response = await fetchOrders({
        customer_status: tab.key === '' ? undefined : tab.key,
        date_from: this.data.dateFrom,
        date_to: this.data.dateTo,
        keyword: this.data.keyword,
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
      const emptyNow = isActive ? merged.length === 0 : this.data.items.length === 0
      if (showSkeleton) {
        this.setData({
          states,
          items: isActive ? merged : this.data.items,
          finished: isActive ? finished : this.data.finished,
          filteredEmpty: emptyNow && hasActiveFilters,
        })
        gate.finish()
      } else {
        this.setData({
          states,
          loading: false,
          items: isActive ? merged : this.data.items,
          finished: isActive ? finished : this.data.finished,
          filteredEmpty: emptyNow && hasActiveFilters,
        })
      }
    } catch (error) {
      if (gate.isTimedOut()) return
      const view = describeError(error)
      const errorKind =
        isApiError(error) && error.status === 403
          ? 'forbidden'
          : isApiError(error) && error.status === 404
            ? 'notFound'
            : 'failed'
      const message = errorKind === 'failed' ? view.message : ''
      const backLabel = this.resolveBackLabel()
      if (showSkeleton) {
        this.setData({
          errorMessage: message,
          errorKind,
          backLabel,
          requestId: view.request_id,
          items: [],
          finished: false,
        })
        gate.finish()
      } else {
        this.setData({
          loading: false,
          errorMessage: message,
          errorKind,
          backLabel,
          requestId: view.request_id,
        })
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
    wx.switchTab({ url: '/pages/index/index' })
  },

  /** 空态主按钮：业务员入口回工作台（reLaunch），客户入口去下单（switchTab）。 */
  goEmptyAction() {
    if (this.data.staffEntry) {
      wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
      return
    }
    this.goIndex()
  },

  resolveBackLabel(): string {
    const pages =
      typeof getCurrentPages === 'function' ? getCurrentPages() : []
    if (pages.length > 1) return '返回上一页'
    // 无栈兜底：业务员入口回工作台，客户入口回首页（与目的地 resolveHomeUrl 一致）。
    return this.data.staffEntry ? '回到工作台' : '回到首页'
  },

  /** 403/404 专用态返回：有页面栈回上一页，无栈兜底（与按钮文案一致）。
   *  业务员入口（staff=1）无栈兜底回工作台，与 picker 兜底目的地统一；客户入口回客户首页。 */
  resolveHomeUrl(): string {
    return this.data.staffEntry ? '/packages/salesman/pages/home/index' : '/pages/index/index'
  },

  goBack() {
    const label = this.resolveBackLabel()
    if (label === '回到首页' || label === '回到工作台') {
      wx.reLaunch({ url: this.resolveHomeUrl() })
      return
    }
    wx.navigateBack({
      delta: 1,
      fail: () => {
        wx.reLaunch({ url: this.resolveHomeUrl() })
      },
    })
  },
})
