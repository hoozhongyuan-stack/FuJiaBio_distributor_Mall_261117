/**
 * 销售业绩（MP-P16 / MP-P19 / W-16，接 B3/B-02 `GET /salesman/performance`）。
 *
 * 仅业务员本人可读；非业务员/缺少 `sales.edit` 403 走整页 E3。
 * 口径：销售额取归属订单快照、排除 cancelled/closed；金额分转元展示；无数据为 0 不是错误。
 */

import { fetchSalesmanPerformance } from '../../../../utils/api'
import { formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

interface PerformanceData {
  loading: boolean
  loaded: boolean
  forbidden: boolean
  month: string
  asOfText: string
  todaySalesText: string
  todayOrderCount: number
  todayNewCustomerCount: number
  monthSalesText: string
  monthOrderCount: number
  monthNewCustomerCount: number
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

Page({
  data: {
    loading: true,
    loaded: false,
    forbidden: false,
    month: '',
    asOfText: '',
    todaySalesText: '¥0.00',
    todayOrderCount: 0,
    todayNewCustomerCount: 0,
    monthSalesText: '¥0.00',
    monthOrderCount: 0,
    monthNewCustomerCount: 0,
    errorMessage: '',
    requestId: '',
    errorKind: '',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as PerformanceData,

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

  async load() {
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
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
      loading: true,
      timedOut: false,
      skeletonSlow: false,
      forbidden: false,
      errorMessage: '',
      requestId: '',
      errorKind: '',
    })
    try {
      const data = await fetchSalesmanPerformance()
      if (showSkeleton && gate.isTimedOut()) return
      const patch = {
        month: data.month,
        asOfText: formatDateTime(data.as_of),
        todaySalesText: `¥${fenToYuan(data.today_sales_cent)}`,
        todayOrderCount: data.today_order_count,
        todayNewCustomerCount: data.today_new_customer_count,
        monthSalesText: `¥${fenToYuan(data.month_sales_cent)}`,
        monthOrderCount: data.month_order_count,
        monthNewCustomerCount: data.month_new_customer_count,
      }
      if (showSkeleton) {
        this.setData(patch)
        gate.finish()
      } else {
        this.setData({ ...patch, loading: false, loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && error.status === 403) {
        if (showSkeleton) gate.cancel()
        this.setData({
          forbidden: true,
          loading: false,
          loaded: false,
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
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

  goWorkbench() {
    wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
  },
})
