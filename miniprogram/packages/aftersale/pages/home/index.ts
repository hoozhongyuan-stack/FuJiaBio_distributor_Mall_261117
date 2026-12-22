/**
 * 我的售后列表（`GET /customers/me/after-sales`）。
 *
 * 状态筛选走后端闭集（`status` 传后端枚举，不合法会 422）；支持 `onLoad(query)` 的 `order_no`
 * 参数按订单过滤（显示「仅看该订单」提示，可清除）；分页按 Tab 各自保存页码与数据，
 * 上拉加载更多、下拉刷新只重置当前 Tab；点击进详情，行内「申请售后」带订单号跳创建页。
 *
 * 快速切 Tab 的竞态：每次请求带递增序号（`requestGuard`），只有最新序号能落地与退出 loading；
 * 旧 Tab 响应晚到直接忽略，不覆盖当前 Tab；失败的 Tab `loaded=false` 允许重试。
 */

import { AfterSale, fetchMyAfterSales } from '../../../../utils/api'
import {
  AFTER_SALE_STATUSES,
  afterSaleKindText,
  afterSaleRefundTotalCent,
  afterSaleStatusText,
  afterSaleStatusTone,
} from '../../../../utils/aftersale'
import { DatasetEvent } from '../../../../utils/events'
import { formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError } from '../../../../utils/request'
import { beginRequest, settleFailure, settleSuccess } from '../../../../utils/requestGuard'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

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
  status_tone: string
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
  /** 按订单过滤（来自 `onLoad` 的 `order_no` 参数）；空字符串表示不按订单过滤。 */
  orderNo: string
  /** 请求序号：只有最新序号能落地。 */
  requestSeq: number
  /** 当前 loading 所属的 Tab key，用于避免同一 Tab 重复加载更多。 */
  loadingKey: string
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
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
    status_tone: afterSaleStatusTone(afterSale.status),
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

function emptyTextFor(tab: Tab): string {
  return tab.key === '' ? '还没有售后申请' : `还没有${tab.label}售后`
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
    emptyText: '还没有售后申请',
    finished: false,
    orderNo: '',
    requestSeq: 0,
    loadingKey: '',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as ListData,

  onLoad(query?: Record<string, string | undefined>) {
    const raw = query === undefined || query.order_no === undefined ? '' : query.order_no
    const orderNo = raw === '' ? '' : decodeURIComponent(raw)
    this.setData({ orderNo })
    void this.loadTab(0, true)
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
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
    const needsLoad = state === undefined || !state.loaded
    this.setData({
      activeIndex: index,
      items: state === undefined ? [] : state.items,
      finished: state === undefined ? false : state.finished,
      emptyText: emptyTextFor(tab),
      errorMessage: '',
      requestId: '',
      loading: false,
      loadingKey: '',
      // 切到已加载 Tab 时不会发起新请求，主动推进序号使旧 Tab 的迟到响应失效。
      requestSeq: needsLoad ? this.data.requestSeq : this.data.requestSeq + 1,
    })
    if (needsLoad) {
      void this.loadTab(index, true)
    }
  },

  async loadTab(index: number, reset: boolean) {
    const tab = this.data.tabs[index]
    if (tab === undefined) return
    const state = this.data.states[tab.key]
    if (state === undefined) return
    if (!reset && state.finished) return
    if (!reset && this.data.loading && this.data.loadingKey === tab.key) return

    const page = reset ? 1 : state.page + 1
    const req = beginRequest(this.data.requestSeq)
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
    this.setData({
      requestSeq: req.seq,
      loadingKey: tab.key,
      loading: req.loading,
      timedOut: false,
      skeletonSlow: false,
      errorMessage: '',
      requestId: '',
    })
    try {
      const response = await fetchMyAfterSales({
        status: tab.key === '' ? undefined : tab.key,
        order_no: this.data.orderNo === '' ? undefined : this.data.orderNo,
        page,
        page_size: PAGE_SIZE,
      })
      // 超时后迟到的响应不再落地（等下拉/重试开启新一轮 gate）。
      if (showSkeleton && gate.isTimedOut()) return
      const settle = settleSuccess(req.seq, this.data.requestSeq)
      if (settle === null) return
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
        loading: settle.loading,
        loadingKey: '',
        items: isActive ? merged : this.data.items,
        finished: isActive ? finished : this.data.finished,
      })
      if (showSkeleton) {
        gate.finish()
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const settle = settleFailure(req.seq, this.data.requestSeq)
      if (settle === null) return
      const view = describeError(error)
      const latest = this.data.states[tab.key]
      // 加载失败：该 Tab 标为未加载，允许再次切换/重试时重新拉取。
      const states: Record<string, TabState> =
        latest === undefined
          ? this.data.states
          : { ...this.data.states, [tab.key]: { ...latest, loaded: false } }
      this.setData({
        states,
        loading: settle.loading,
        loadingKey: '',
        errorMessage: view.message,
        requestId: view.request_id,
      })
      if (showSkeleton) gate.finish()
    }
  },

  /** 清除按订单过滤，所有 Tab 重新按全量条件拉取当前 Tab。 */
  clearOrderFilter() {
    if (this.data.orderNo === '') return
    this.setData({
      orderNo: '',
      states: emptyStates(),
      items: [],
      finished: false,
      errorMessage: '',
      requestId: '',
      loading: false,
      loadingKey: '',
    })
    void this.loadTab(this.data.activeIndex, true)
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
