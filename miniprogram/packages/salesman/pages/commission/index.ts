/**
 * 我的提成：`GET /salesman/commission?month=YYYY-MM`（仅业务员本人）。
 *
 * 口径：按已签收订单、扣除退货冲减后按月结算；金额单位为分，页面展示转元。
 * 空数据 E1 只说明口径、不给跳转动作；月份切换通过顶部 picker（88rpx 触控区）。
 * 切月只替换列表区：汇总卡与月份行保持可点，列表区独立骨架/E6，不整页盖住筛选条。
 */

import {
  fetchSalesmanCommission,
  SalesmanCommissionItem,
  SalesmanCommissionReversal,
} from '../../../../utils/api'
import { commissionKindText, formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError, isSessionTerminated } from '../../../../utils/request'
import { beginRequest, settleFailure, settleSuccess } from '../../../../utils/requestGuard'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

interface CommissionItemView {
  order_item_id: number
  order_no: string
  product_line: string
  qty_text: string
  signed_at_text: string
  commission_text: string
  status_text: string
  status_tone: string
  settled: boolean
  rule_text: string
}

type ItemFilter = 'all' | 'pending' | 'settled'

const FILTER_TABS: Array<{ key: ItemFilter; label: string }> = [
  { key: 'all', label: '全部' },
  { key: 'pending', label: '待结算' },
  { key: 'settled', label: '已结算' },
]

interface CommissionReversalView {
  after_sale_item_id: number
  after_sale_no: string
  order_no: string
  product_line: string
  qty_text: string
  reversal_at_text: string
  reversal_text: string
}

interface CommissionData {
  month: string
  summaryMonth: string
  pendingMonth: string
  loading: boolean
  loaded: boolean
  listLoading: boolean
  loadSeq: number
  count: number
  reversalCount: number
  totalText: string
  accrualText: string
  reversalText: string
  items: CommissionItemView[]
  filteredItems: CommissionItemView[]
  filterTabs: Array<{ key: ItemFilter; label: string }>
  activeFilter: ItemFilter
  expandedItemId: number
  reversals: CommissionReversalView[]
  errorMessage: string
  requestId: string
  errorKind: string
  listError: string
  listRequestId: string
  listErrorKind: string
  forbidden: boolean
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

type LoadMode = 'initial' | 'refresh' | 'month'

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

function currentMonth(): string {
  const now = new Date()
  return `${now.getFullYear()}-${(now.getMonth() + 1).toString().padStart(2, '0')}`
}

function productLine(productName: string, specText: string): string {
  return specText === '' ? productName : `${productName} · ${specText}`
}

function toView(item: SalesmanCommissionItem): CommissionItemView {
  return {
    order_item_id: item.order_item_id,
    order_no: item.order_no,
    product_line: productLine(item.product_name, item.spec_text),
    qty_text: `${item.qty}${item.unit_name}`,
    signed_at_text: formatDateTime(item.signed_at),
    commission_text: `¥${fenToYuan(item.commission_cent)}`,
    status_text: item.settled ? '已结算' : '待结算',
    status_tone: item.settled ? 'completed' : 'commission-pending',
    settled: item.settled,
    rule_text: commissionKindText(item.commission_kind),
  }
}

function filterItems(items: CommissionItemView[], filter: ItemFilter): CommissionItemView[] {
  if (filter === 'pending') return items.filter((item) => !item.settled)
  if (filter === 'settled') return items.filter((item) => item.settled)
  return items
}

function toReversalView(item: SalesmanCommissionReversal): CommissionReversalView {
  return {
    after_sale_item_id: item.after_sale_item_id,
    after_sale_no: item.after_sale_no,
    order_no: item.order_no,
    product_line: productLine(item.product_name, item.spec_text),
    qty_text: `${item.qty}${item.unit_name}`,
    reversal_at_text: formatDateTime(item.reversal_at),
    reversal_text: `-¥${fenToYuan(item.reversal_cent)}`,
  }
}

Page({
  data: {
    month: currentMonth(),
    summaryMonth: currentMonth(),
    pendingMonth: '',
    loading: true,
    loaded: false,
    listLoading: false,
    loadSeq: 0,
    count: 0,
    reversalCount: 0,
    totalText: '¥0.00',
    accrualText: '¥0.00',
    reversalText: '¥0.00',
    items: [],
    filteredItems: [],
    filterTabs: FILTER_TABS,
    activeFilter: 'all',
    expandedItemId: 0,
    reversals: [],
    errorMessage: '',
    requestId: '',
    errorKind: '',
    listError: '',
    listRequestId: '',
    listErrorKind: '',
    forbidden: false,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as CommissionData,

  onLoad() {
    this.setData({ reduceMotion: getReduceMotion() })
    void this.load('initial')
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onPullDownRefresh() {
    const mode: LoadMode = this.data.loaded ? 'refresh' : 'initial'
    void this.load(mode).then(() => wx.stopPullDownRefresh())
  },

  onMonthChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    const month = event.detail.value
    if (month === '') return
    const hasListError = this.data.listError !== '' || this.data.timedOut
    // 同月重选：正常态无操作；失败/超时后允许同月重选绕过早退重新加载。
    if (month === this.data.month && !hasListError) return
    // 切月保留上一月汇总与列表（不先写 ¥0.00、不出骨架），仅显示列表遮罩；
    // 响应成功后再整体替换，失败时保留旧内容 + 回退 month 到 summaryMonth + 列表区错误提示。
    this.setData({
      month,
      pendingMonth: month,
      listError: '',
      listRequestId: '',
      listErrorKind: '',
      timedOut: false,
      errorMessage: '',
      requestId: '',
      errorKind: '',
      expandedItemId: 0,
    })
    void this.load('month', month)
  },

  async load(mode: LoadMode = 'initial', targetMonth?: string) {
    const request = beginRequest(this.data.loadSeq)
    const monthMode = mode === 'month'
    const requestedMonth = targetMonth ?? this.data.month
    const showFullSkeleton = mode === 'initial' && !this.data.loaded
    // skeletonGateFor 按页面实例复用首个 gate 的钩子：钩子内按当前 loaded 状态分流，
    // 首屏（loaded=false）与切月（loaded=true，只替换列表区）共用同一 gate。
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        if (this.data.loaded) {
          // 切月超时：回退 picker 到已加载月份，保留旧汇总/旧列表 + 列表区超时提示。
          this.setData({
            loading: false,
            listLoading: false,
            timedOut: true,
            month: this.data.summaryMonth,
          })
        } else {
          this.setData({ loading: false, timedOut: true })
        }
      },
      () => {
        if (this.data.loaded) {
          this.setData({ listLoading: false })
          return
        }
        // 仅成功退场才置 loaded：失败/超时后保持 E6，重试时重新进入骨架。
        if (this.data.errorMessage === '' && !this.data.timedOut && !this.data.forbidden) {
          this.setData({ loading: false, loaded: true })
        } else {
          this.setData({ loading: false })
        }
      },
    )
    if (showFullSkeleton || monthMode) {
      gate.start()
    } else {
      gate.cancel()
      this.setData({ skeletonState: 'done' })
    }
    if (monthMode) {
      // 切月不出骨架：只显示列表遮罩，旧汇总/旧列表保持可见。
      this.setData({
        loadSeq: request.seq,
        loading: false,
        listLoading: true,
        timedOut: false,
        skeletonSlow: false,
        listError: '',
        listRequestId: '',
        listErrorKind: '',
        errorKind: '',
        errorMessage: '',
        requestId: '',
        forbidden: false,
      })
    } else {
      this.setData({
        loadSeq: request.seq,
        loading: mode === 'initial',
        listLoading: false,
        timedOut: false,
        skeletonSlow: false,
        errorKind: '',
        errorMessage: '',
        requestId: '',
        listError: '',
        listRequestId: '',
        listErrorKind: '',
        forbidden: false,
      })
    }
    try {
      const commission = await fetchSalesmanCommission(requestedMonth)
      if ((showFullSkeleton || monthMode) && gate.isTimedOut()) return
      const settled = settleSuccess(request.seq, this.data.loadSeq)
      if (settled === null) return
      const items = commission.items.map(toView)
      const patch = {
        month: commission.month,
        summaryMonth: commission.month,
        pendingMonth: '',
        count: commission.items.length,
        reversalCount: commission.reversals.length,
        totalText: `¥${fenToYuan(commission.total_cent)}`,
        accrualText: `¥${fenToYuan(commission.accrual_cent)}`,
        reversalText: `¥${fenToYuan(commission.reversal_cent)}`,
        items,
        filteredItems: filterItems(items, this.data.activeFilter),
        expandedItemId: 0,
        reversals: commission.reversals.map(toReversalView),
      }
      if (showFullSkeleton) {
        this.setData(patch)
        gate.finish()
      } else if (monthMode) {
        gate.cancel()
        this.setData({
          ...patch,
          loading: false,
          loaded: true,
          listLoading: false,
          timedOut: false,
          listError: '',
          listRequestId: '',
          listErrorKind: '',
        })
      } else {
        this.setData({ ...patch, loading: false, loaded: true, listLoading: false })
      }
    } catch (error) {
      if (isSessionTerminated(error)) return
      if ((showFullSkeleton || monthMode) && gate.isTimedOut()) return
      const settled = settleFailure(request.seq, this.data.loadSeq)
      if (settled === null) return
      if (isApiError(error) && error.status === 403) {
        if (showFullSkeleton || monthMode) gate.cancel()
        this.setData({
          loading: false,
          listLoading: false,
          loaded: false,
          forbidden: true,
          skeletonState: showFullSkeleton || monthMode ? 'done' : this.data.skeletonState,
          errorKind: '',
          errorMessage: '',
          requestId: '',
          listError: '',
          listRequestId: '',
          listErrorKind: '',
        })
        return
      }
      const view = describeError(error)
      const errorKind = isOfflineError(error) ? 'offline' : 'failed'
      if (showFullSkeleton) {
        gate.cancel()
        this.setData({
          loading: false,
          loaded: false,
          skeletonState: 'done',
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      } else if (monthMode) {
        // 保留上一月汇总与列表，回退 picker 到已加载月份，仅追加列表区错误提示；
        // pendingMonth 保留失败月份供「重试」继续请求，同月重选也可重新加载。
        gate.cancel()
        this.setData({
          loading: false,
          listLoading: false,
          loaded: true,
          month: this.data.summaryMonth,
          listError: view.message,
          listRequestId: view.request_id,
          listErrorKind: errorKind,
        })
      } else {
        // 有缓存内容时静默刷新失败：保留汇总与明细 + 顶部提示条。
        this.setData({
          loading: false,
          loaded: true,
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  onFilterTap(event: { currentTarget: { dataset: { key?: string } } }) {
    const raw = event.currentTarget.dataset.key
    const filter: ItemFilter =
      raw === 'pending' || raw === 'settled' ? raw : 'all'
    if (filter === this.data.activeFilter) return
    this.setData({
      activeFilter: filter,
      filteredItems: filterItems(this.data.items, filter),
      expandedItemId: 0,
    })
  },

  clearItemFilter() {
    this.setData({
      activeFilter: 'all',
      filteredItems: this.data.items,
      expandedItemId: 0,
    })
  },

  onToggleItem(event: { currentTarget: { dataset: { id?: number } } }) {
    const id = Number(event.currentTarget.dataset.id)
    if (id <= 0) return
    this.setData({ expandedItemId: this.data.expandedItemId === id ? 0 : id })
  },

  copyRequestId() {
    const requestId = this.data.requestId || this.data.listRequestId
    if (requestId === '') return
    wx.setClipboardData({ data: requestId })
  },

  retry() {
    void this.load(this.data.loaded ? 'refresh' : 'initial')
  },

  retryList() {
    const target = this.data.pendingMonth || this.data.month
    void this.load('month', target)
  },

  goWorkbench() {
    wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
  },
})
