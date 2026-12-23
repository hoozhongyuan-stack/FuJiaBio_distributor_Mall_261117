/**
 * 我的配送费：`GET /couriers/me/delivery-fees?month=YYYY-MM`。
 *
 * 展示本月签收单量、配送费、已结/待结与逐单计费依据；当前仅展示计提、不结算，
 * `settled_cent` 恒为 0，结算入口暂未开放（置灰提示）。
 */

import { fetchDeliveryFees } from '../../../../utils/api'
import { formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isSessionTerminated } from '../../../../utils/request'
import { beginRequest, settleFailure, settleSuccess } from '../../../../utils/requestGuard'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

interface FeeItemView {
  task_no: string
  order_no: string
  signed_at_text: string
  fee_text: string
}

interface FeesData {
  month: string
  loading: boolean
  loaded: boolean
  loadSeq: number
  count: number
  totalText: string
  settledText: string
  unsettledText: string
  items: FeeItemView[]
  errorMessage: string
  requestId: string
  errorKind: string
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

Page({
  data: {
    month: currentMonth(),
    loading: true,
    loaded: false,
    loadSeq: 0,
    count: 0,
    totalText: '¥0.00',
    settledText: '¥0.00',
    unsettledText: '¥0.00',
    items: [],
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
    this.setData({ month, items: [], loaded: false, errorMessage: '', requestId: '' })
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
      const patch = {
        count: fees.items.length,
        totalText: `¥${fenToYuan(fees.total_cent)}`,
        settledText: `¥${fenToYuan(fees.settled_cent)}`,
        unsettledText: `¥${fenToYuan(fees.total_cent - fees.settled_cent)}`,
        items: fees.items.map((item) => ({
          task_no: item.task_no,
          order_no: item.order_no,
          signed_at_text: formatDateTime(item.signed_at),
          fee_text:
            item.courier_fee_cent === null ? '—' : `¥${fenToYuan(item.courier_fee_cent)}`,
        })),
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
