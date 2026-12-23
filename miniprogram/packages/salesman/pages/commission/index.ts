/**
 * 我的提成：`GET /salesman/commission?month=YYYY-MM`（仅业务员本人）。
 *
 * 口径：按已签收订单、扣除退货冲减后按月结算；金额单位为分，页面展示转元。
 * 空数据 E1 只说明口径、不给跳转动作；月份切换通过顶部 picker（88rpx 触控区）。
 */

import {
  fetchSalesmanCommission,
  SalesmanCommissionItem,
  SalesmanCommissionReversal,
} from '../../../../utils/api'
import { formatDateTime } from '../../../../utils/format'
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
}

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
  loading: boolean
  loaded: boolean
  loadSeq: number
  count: number
  reversalCount: number
  totalText: string
  accrualText: string
  reversalText: string
  items: CommissionItemView[]
  reversals: CommissionReversalView[]
  errorMessage: string
  requestId: string
  errorKind: string
  forbidden: boolean
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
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
    status_tone: item.settled ? 'completed' : 'to-ship',
  }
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
    loading: true,
    loaded: false,
    loadSeq: 0,
    count: 0,
    reversalCount: 0,
    totalText: '¥0.00',
    accrualText: '¥0.00',
    reversalText: '¥0.00',
    items: [],
    reversals: [],
    errorMessage: '',
    requestId: '',
    errorKind: '',
    forbidden: false,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as CommissionData,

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
      reversals: [],
      count: 0,
      reversalCount: 0,
      totalText: '¥0.00',
      accrualText: '¥0.00',
      reversalText: '¥0.00',
      loaded: false,
      errorMessage: '',
      requestId: '',
      forbidden: false,
    })
    void this.load()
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
        if (this.data.errorMessage === '' && !this.data.timedOut && !this.data.forbidden) {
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
      forbidden: false,
    })
    try {
      const commission = await fetchSalesmanCommission(this.data.month)
      if (showSkeleton && gate.isTimedOut()) return
      const settled = settleSuccess(request.seq, this.data.loadSeq)
      if (settled === null) return
      const patch = {
        count: commission.items.length,
        reversalCount: commission.reversals.length,
        totalText: `¥${fenToYuan(commission.total_cent)}`,
        accrualText: `¥${fenToYuan(commission.accrual_cent)}`,
        reversalText: `¥${fenToYuan(commission.reversal_cent)}`,
        items: commission.items.map(toView),
        reversals: commission.reversals.map(toReversalView),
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
      if (isApiError(error) && error.status === 403) {
        if (showSkeleton) gate.cancel()
        this.setData({
          loading: false,
          loaded: false,
          forbidden: true,
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
          errorKind: '',
          errorMessage: '',
          requestId: '',
        })
        return
      }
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

  goHome() {
    wx.reLaunch({ url: '/pages/index/index' })
  },
})
