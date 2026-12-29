/**
 * 配送工作台（今日/待办入口）。
 *
 * 未开通配送身份（当前激活身份不是 `courier`）整页 E3；
 * 已开通拉 `GET /delivery-tasks?scope=mine` 与本月 `GET /couriers/me/delivery-fees`，
 * 汇总今日签收与待办数量，并给出抢单大厅 / 我的配送 / 我的配送费入口。
 */

import {
  CourierCashCollectionItem,
  DeliveryTask,
  fetchCourierCashCollections,
  fetchDeliveryFees,
  fetchDeliveryTasks,
  fetchIncomingTransfers,
  fetchMe,
} from '../../../../utils/api'
import { cashCollectionStatusText } from '../../../../utils/delivery'
import { formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isSessionTerminated } from '../../../../utils/request'
import { clearActingScope, clearDevMockToken, clearToken } from '../../../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'
import { setCartBadge } from '../../../../utils/tabbar'

interface CashItemView {
  task_no: string
  order_no: string
  signed_at_text: string
  receivable_text: string
  confirmed_text: string
  outstanding_text: string
  status_text: string
}

interface HomeData {
  checking: boolean
  loading: boolean
  notCourier: boolean
  loaded: boolean
  pendingDelivery: number
  delivering: number
  completed: number
  todaySigned: number
  pendingCount: number
  monthTotalText: string
  todayFeeText: string
  todayFeeCount: number
  transferCount: number
  transferLoaded: boolean
  transferError: string
  transferCountText: string
  cashLoaded: boolean
  cashOutstandingText: string
  cashItems: CashItemView[]
  cashError: string
  errorMessage: string
  requestId: string
  errorKind: string
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

function currentMonth(): string {
  const now = new Date()
  const month = (now.getMonth() + 1).toString().padStart(2, '0')
  return `${now.getFullYear()}-${month}`
}

/** 店铺时区固定北京时间（契约 §2.3「全部北京时间」），不跟随设备本地时区。 */
const SHOP_TZ_OFFSET_MINUTES = 8 * 60

function shopBusinessDate(date: Date): string {
  const shifted = new Date(date.getTime() + SHOP_TZ_OFFSET_MINUTES * 60 * 1000)
  return shifted.toISOString().slice(0, 10)
}

function isTodayInShopTz(value: string | null, now: Date): boolean {
  if (value === null || value === '') return false
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return false
  return shopBusinessDate(date) === shopBusinessDate(now)
}

function toCashView(item: CourierCashCollectionItem): CashItemView {
  return {
    task_no: item.task_no,
    order_no: item.order_no,
    signed_at_text: formatDateTime(item.signed_at),
    receivable_text: `¥${fenToYuan(item.receivable_cent)}`,
    confirmed_text: `¥${fenToYuan(item.confirmed_cent)}`,
    outstanding_text: `¥${fenToYuan(item.outstanding_cent)}`,
    status_text: cashCollectionStatusText(item.status),
  }
}

/** 分页拉取全部本人任务后再按状态计数（口径与「我的配送」全部任务一致）。 */
async function fetchAllMineTasks(): Promise<DeliveryTask[]> {
  const pageSize = 100
  const tasks: DeliveryTask[] = []
  let page = 1
  for (;;) {
    const data = await fetchDeliveryTasks({ scope: 'mine', page, page_size: pageSize })
    tasks.push(...data.items)
    if (data.items.length === 0 || data.meta.page * data.meta.page_size >= data.meta.total) {
      break
    }
    page = data.meta.page + 1
  }
  return tasks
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
    checking: true,
    loading: false,
    notCourier: false,
    loaded: false,
    pendingDelivery: 0,
    delivering: 0,
    completed: 0,
    todaySigned: 0,
    pendingCount: 0,
    monthTotalText: '¥0.00',
    todayFeeText: '¥0.00',
    todayFeeCount: 0,
    transferCount: 0,
    transferLoaded: false,
    transferError: '',
    transferCountText: '—',
    cashLoaded: false,
    cashOutstandingText: '¥0.00',
    cashItems: [],
    cashError: '',
    errorMessage: '',
    requestId: '',
    errorKind: '',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as HomeData,

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    void this.load()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load() {
    const showSkeleton = !this.data.loaded && !this.data.notCourier
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ checking: false, loading: false, timedOut: true })
      },
      () => {
        // 仅成功退场才置 loaded：失败/超时后保持 E6，重试时重新进入骨架。
        if (this.data.errorMessage === '' && !this.data.timedOut && !this.data.notCourier) {
          this.setData({ checking: false, loaded: true })
        } else {
          this.setData({ checking: false })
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
      checking: true,
      loading: true,
      timedOut: false,
      skeletonSlow: false,
      errorMessage: '',
      requestId: '',
      errorKind: '',
    })
    try {
      const me = await fetchMe()
      if (showSkeleton && gate.isTimedOut()) return
      if (me.identity_kind !== 'courier') {
        if (showSkeleton) gate.cancel()
        this.setData({
          checking: false,
          loading: false,
          notCourier: true,
          loaded: false,
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
        })
        return
      }
      const [tasks, fees] = await Promise.all([
        fetchAllMineTasks(),
        fetchDeliveryFees(currentMonth()),
      ])
      if (showSkeleton && gate.isTimedOut()) return
      const now = new Date()
      const pendingDelivery = tasks.filter((task) => task.status === 'pending_delivery').length
      const delivering = tasks.filter((task) => task.status === 'delivering').length
      const completed = tasks.filter((task) => task.status === 'completed').length
      const todayItems = fees.items.filter((item) => isTodayInShopTz(item.signed_at, now))
      const todayFeeCent = todayItems.reduce(
        (sum, item) => sum + (item.courier_fee_cent === null ? 0 : item.courier_fee_cent),
        0,
      )
      this.setData({
        checking: false,
        notCourier: false,
        pendingDelivery,
        delivering,
        completed,
        todaySigned: todayItems.length,
        pendingCount: pendingDelivery + delivering,
        monthTotalText: `¥${fenToYuan(fees.total_cent)}`,
        todayFeeText: `¥${fenToYuan(todayFeeCent)}`,
        todayFeeCount: todayItems.length,
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
      void this.loadExtras()
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      if (isSessionTerminated(error)) return
      const view = describeError(error)
      const errorKind = isOfflineError(error) ? 'offline' : 'failed'
      if (showSkeleton) {
        gate.cancel()
        this.setData({
          checking: false,
          loading: false,
          skeletonState: 'done',
          loaded: false,
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      } else {
        // 有缓存内容时静默刷新失败：保留内容 + 顶部提示条。
        this.setData({
          checking: false,
          loading: false,
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  async loadExtras() {
    await Promise.all([this.loadCashCollections(), this.loadTransferCount()])
  },

  async loadCashCollections() {
    try {
      const data = await fetchCourierCashCollections()
      this.setData({
        cashLoaded: true,
        cashOutstandingText: `¥${fenToYuan(data.outstanding_cent)}`,
        cashItems: (data.items === undefined ? [] : data.items).map(toCashView),
        cashError: '',
      })
    } catch (error) {
      if (isSessionTerminated(error)) return
      this.setData({
        cashLoaded: false,
        cashError: describeError(error).message,
      })
    }
  },

  async loadTransferCount() {
    try {
      const rows = await fetchIncomingTransfers()
      this.setData({
        transferCount: rows.length,
        transferLoaded: true,
        transferError: '',
        transferCountText: `${rows.length} 单待确认`,
      })
    } catch (error) {
      if (isSessionTerminated(error)) return
      // 失败不伪装为 0 单：保留占位「—」+ 错误文案与重试入口，不阻断工作台。
      this.setData({
        transferLoaded: false,
        transferError: describeError(error).message,
        transferCountText: '—',
      })
    }
  },

  retryTransferCount() {
    void this.loadTransferCount()
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  goPool() {
    wx.navigateTo({ url: '/packages/delivery/pages/pool/index' })
  },

  goTasks() {
    wx.navigateTo({ url: '/packages/delivery/pages/tasks/index' })
  },

  goTransferRequests() {
    wx.navigateTo({ url: '/packages/delivery/pages/transfer/index' })
  },

  goFees() {
    wx.navigateTo({ url: '/packages/delivery/pages/fees/index' })
  },

  retryExtras() {
    void this.loadExtras()
  },

  goBack() {
    wx.reLaunch({ url: '/pages/index/index' })
  },

  /** 退出登录：二次确认后清理真实/开发期令牌与代客范围，回首页。 */
  onLogout() {
    wx.showModal({
      title: '退出登录',
      content: '退出后需要重新登录才能使用工作台',
      confirmText: '退出',
      cancelText: '取消',
      success: (res) => {
        if (!res.confirm) return
        clearToken()
        clearDevMockToken()
        clearActingScope()
        setCartBadge(0)
        wx.showToast({ title: '已退出登录', icon: 'none' })
        wx.reLaunch({ url: '/pages/index/index' })
      },
    })
  },
})
