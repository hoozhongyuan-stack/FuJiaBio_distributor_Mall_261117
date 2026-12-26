/**
 * 我的配送费：`GET /couriers/me/delivery-fees?month=YYYY-MM`。
 *
 * 展示本月签收单量、配送费、已结/待结与逐单计费依据；当前仅展示计提、不结算，
 * `settled_cent` 恒为 0，结算入口暂未开放（置灰提示）。
 */

import { fetchDeliveryFees } from '../../../../utils/api'
import { DatasetEvent } from '../../../../utils/events'
import { deliveryTaskStatusText, formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isSessionTerminated } from '../../../../utils/request'
import { beginRequest, settleFailure, settleSuccess } from '../../../../utils/requestGuard'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

type FeeTabKey = 'all' | 'pending_settle' | 'settled' | 'pending_sign'

interface FeeTabItem {
  key: FeeTabKey
  label: string
}

const FEE_TABS: FeeTabItem[] = [
  { key: 'all', label: '全部' },
  { key: 'pending_settle', label: '待结算' },
  { key: 'settled', label: '已结算' },
  { key: 'pending_sign', label: '待签收' },
]

interface FeeItemView {
  task_no: string
  order_no: string
  signed_at_text: string
  fee_text: string
  settled: boolean
  settled_text: string
  settled_tone: string
  company: string
  warehouse: string
}

interface PendingFeeView {
  task_no: string
  order_no: string
  status_text: string
  fee_text: string
  company: string
  warehouse: string
}

interface FeesData {
  month: string
  loading: boolean
  loaded: boolean
  loadSeq: number
  tabs: FeeTabItem[]
  activeTab: FeeTabKey
  count: number
  totalText: string
  settledText: string
  unsettledText: string
  pendingSignText: string
  pendingSignCount: number
  items: FeeItemView[]
  visibleItems: FeeItemView[]
  pendingItems: PendingFeeView[]
  errorMessage: string
  requestId: string
  errorKind: string
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

function filterFeeItems(items: FeeItemView[], tab: FeeTabKey): FeeItemView[] {
  if (tab === 'pending_settle') return items.filter((item) => !item.settled)
  if (tab === 'settled') return items.filter((item) => item.settled)
  return tab === 'all' ? items : items
}

function feeTextOf(cent: number | null): string {
  return cent === null ? '—' : `¥${fenToYuan(cent)}`
}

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

Page({
  data: {
    month: currentMonth(),
    loading: true,
    loaded: false,
    loadSeq: 0,
    tabs: FEE_TABS,
    activeTab: 'all',
    count: 0,
    totalText: '¥0.00',
    settledText: '¥0.00',
    unsettledText: '¥0.00',
    pendingSignText: '¥0.00',
    pendingSignCount: 0,
    items: [],
    visibleItems: [],
    pendingItems: [],
    errorMessage: '',
    requestId: '',
    errorKind: '',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as FeesData,

  onLoad() {
    this.setData({ reduceMotion: getReduceMotion() })
    void this.load()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  onMonthChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    const month = event.detail.value
    if (month === '' || month === this.data.month) return
    this.setData({
      month,
      items: [],
      visibleItems: [],
      pendingItems: [],
      pendingSignCount: 0,
      loaded: false,
      errorMessage: '',
      requestId: '',
    })
    void this.load()
  },

  onTabTap(event: DatasetEvent<{ key: FeeTabKey }>) {
    const raw = event.currentTarget.dataset.key
    const tab: FeeTabKey =
      raw === 'pending_settle' || raw === 'settled' || raw === 'pending_sign' ? raw : 'all'
    if (tab === this.data.activeTab) return
    this.setData({
      activeTab: tab,
      visibleItems: filterFeeItems(this.data.items, tab),
    })
  },

  clearFeeFilter() {
    this.setData({ activeTab: 'all', visibleItems: this.data.items })
  },

  onOpenTask(event: DatasetEvent<{ taskNo: string }>) {
    const taskNo = event.currentTarget.dataset.taskNo
    if (taskNo === undefined || taskNo === '') return
    wx.navigateTo({
      url: `/packages/delivery/pages/task/detail/index?task_no=${encodeURIComponent(taskNo)}`,
    })
  },

  async load() {
    const request = beginRequest(this.data.loadSeq)
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        // 仅成功退场才置 loaded：失败/超时后保持 E6，重试时重新进入骨架。
        if (this.data.errorMessage === '' && !this.data.timedOut) {
          this.setData({ loading: false, loaded: true })
        } else {
          this.setData({ loading: false })
        }
      },
    )
    if (showSkeleton) {
      gate.start()
    } else {
      gate.cancel()
      this.setData({ skeletonState: 'done' })
    }
    this.setData({
      loadSeq: request.seq,
      loading: true,
      timedOut: false,
      skeletonSlow: false,
      errorKind: '',
      errorMessage: '',
      requestId: '',
    })
    try {
      const fees = await fetchDeliveryFees(this.data.month)
      if (showSkeleton && gate.isTimedOut()) return
      const settled = settleSuccess(request.seq, this.data.loadSeq)
      if (settled === null) return
      const items: FeeItemView[] = fees.items.map((item) => {
        const settled = item.settled === true
        return {
          task_no: item.task_no,
          order_no: item.order_no,
          signed_at_text: formatDateTime(item.signed_at),
          fee_text: feeTextOf(item.courier_fee_cent),
          settled,
          settled_text: settled ? '已结算' : '待结算',
          settled_tone: settled ? 'completed' : 'commission-pending',
          company: item.customer_company === undefined ? '' : item.customer_company,
          warehouse: item.warehouse_name === undefined ? '' : item.warehouse_name,
        }
      })
      const pendingSource = fees.pending_items === undefined ? [] : fees.pending_items
      const pendingItems: PendingFeeView[] = pendingSource.map((item) => ({
        task_no: item.task_no,
        order_no: item.order_no,
        status_text: deliveryTaskStatusText(item.status),
        fee_text: feeTextOf(item.courier_fee_cent),
        company: item.customer_company,
        warehouse: item.warehouse_name,
      }))
      const pendingSettleCent =
        fees.pending_settle_cent === undefined
          ? fees.total_cent - fees.settled_cent
          : fees.pending_settle_cent
      const pendingSignCent = fees.pending_sign_cent === undefined ? 0 : fees.pending_sign_cent
      const pendingSignCount =
        fees.pending_sign_count === undefined ? pendingItems.length : fees.pending_sign_count
      const patch = {
        count: fees.items.length,
        totalText: `¥${fenToYuan(fees.total_cent)}`,
        settledText: `¥${fenToYuan(fees.settled_cent)}`,
        unsettledText: `¥${fenToYuan(pendingSettleCent)}`,
        pendingSignText: `¥${fenToYuan(pendingSignCent)}`,
        pendingSignCount,
        items,
        visibleItems: filterFeeItems(items, this.data.activeTab),
        pendingItems,
      }
      if (showSkeleton) {
        this.setData(patch)
        gate.finish()
      } else {
        this.setData({ ...patch, loading: false, loaded: true })
      }
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (showSkeleton && gate.isTimedOut()) return
      const settled = settleFailure(request.seq, this.data.loadSeq)
      if (settled === null) return
      const view = describeError(error)
      const errorKind = isOfflineError(error) ? 'offline' : 'failed'
      if (showSkeleton) {
        gate.cancel()
        this.setData({
          loading: false,
          loaded: false,
          skeletonState: 'done',
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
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

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  onSettle() {
    wx.showToast({ title: '结算入口暂未开放', icon: 'none' })
  },
})
