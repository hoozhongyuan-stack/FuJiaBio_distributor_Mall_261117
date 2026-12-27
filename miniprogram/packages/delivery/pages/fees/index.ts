/**
 * 我的配送费：`GET /couriers/me/delivery-fees?month=YYYY-MM`。
 *
 * 展示本月签收单量、配送费、已结算/待结算/待签收预估与逐单计费依据；
 * 结算入口暂未开放（置灰提示）；403 非配送员走 E3 不落通用 E6。
 */

import { fetchDeliveryFees } from '../../../../utils/api'
import { DatasetEvent } from '../../../../utils/events'
import { deliveryTaskStatusText, formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError, isSessionTerminated } from '../../../../utils/request'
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
  forbidden: boolean
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
  /** 收入试算器——预计单量输入（单，整数）。 */
  calculatorOrders: string
  /** 收入试算器——预计单笔收益输入（元/单，口径沿用现有 courier_fee_cent 均值）。 */
  calculatorFeePerOrder: string
  /** 收入试算器——试算结果（元）；空串=未计算。 */
  calculatorResult: string
  /** 收入试算器——提示（如均值口径说明）。 */
  calculatorHint: string
  /** 收入试算器——用户是否已编辑输入（首次预填=false，编辑后=true）；下拉刷新不覆盖已编辑输入。 */
  calculatorDirty: boolean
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
    forbidden: false,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
    calculatorOrders: '',
    calculatorFeePerOrder: '',
    calculatorResult: '',
    calculatorHint: '',
    calculatorDirty: false,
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
      forbidden: false,
      calculatorOrders: '',
      calculatorFeePerOrder: '',
      calculatorResult: '',
      calculatorHint: '',
      calculatorDirty: false,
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
      forbidden: false,
      errorKind: '',
      errorMessage: '',
      requestId: '',
    })
    try {
      const fees = await fetchDeliveryFees(this.data.month)
      if (showSkeleton && gate.isTimedOut()) return
      const settled = settleSuccess(request.seq, this.data.loadSeq)
      if (settled === null) return
      const items: FeeItemView[] = (fees.items === undefined ? [] : fees.items).map((item) => {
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
      const pendingListProvided = fees.pending_items !== undefined
      const pendingSource = pendingListProvided ? fees.pending_items ?? [] : []
      const pendingItems: PendingFeeView[] = pendingSource.map((item) => ({
        task_no: item.task_no,
        order_no: item.order_no,
        status_text: deliveryTaskStatusText(item.status),
        fee_text: feeTextOf(item.courier_fee_cent),
        company: item.customer_company,
        warehouse: item.warehouse_name,
      }))
      // 兜底：pending_settle_cent 缺失时按未结算明细逐单求和（不依赖 total-settled 推导）。
      const pendingSettleCent =
        fees.pending_settle_cent !== undefined
          ? fees.pending_settle_cent
          : (fees.items === undefined ? [] : fees.items)
              .filter((item) => item.settled !== true)
              .reduce(
                (sum, item) => sum + (item.courier_fee_cent === null ? 0 : item.courier_fee_cent),
                0,
              )
      const pendingSignCent = fees.pending_sign_cent === undefined ? 0 : fees.pending_sign_cent
      // 一致性守卫：一旦下发 pending_items 就以明细列表长度为准；缺失列表再取服务端计数。
      const pendingSignCount = pendingListProvided
        ? pendingItems.length
        : fees.pending_sign_count === undefined
          ? 0
          : fees.pending_sign_count
      const patch = {
        count: items.length,
        totalText: `¥${fenToYuan(fees.total_cent)}`,
        settledText: `¥${fenToYuan(fees.settled_cent)}`,
        unsettledText: `¥${fenToYuan(pendingSettleCent)}`,
        pendingSignText: `¥${fenToYuan(pendingSignCent)}`,
        pendingSignCount,
        items,
        visibleItems: filterFeeItems(items, this.data.activeTab),
        pendingItems,
      }
      // 收入试算器——均值分母只用「有费用」的单数（courier_fee_cent > 0），
      // 杜绝 null 行（未配置/已取消）拉低均值。预填单笔费率 + 默认 30 单，即时出结果。
      // 预填结果由预填费率（rounded）单一数据源派生，消除费率框与结果跳变。
      // dirty 守卫：首次预填（calculatorDirty=false）或用户编辑过后（calculatorDirty=true），
      // 下拉刷新只更新费用列表与均值得参考值，不重置用户输入与结果。
      const pricedItems = (fees.items === undefined ? [] : fees.items).filter(
        (item) => item.courier_fee_cent !== null && item.courier_fee_cent > 0,
      )
      const pricedCount = pricedItems.length
      const pricedTotalCent = pricedItems.reduce(
        (sum, item) => sum + (item.courier_fee_cent ?? 0),
        0,
      )
      const avgFeeYuan = pricedCount > 0 ? pricedTotalCent / pricedCount / 100 : 0
      const prefillFee = avgFeeYuan > 0 ? avgFeeYuan.toFixed(2) : ''
      const hintText =
        pricedCount > 0
          ? `按本月 ${pricedCount} 笔有费用单数的单笔均值 ¥${prefillFee} 预填`
          : '本月还没有有费用的签收单，请输入预计单量与单笔收益'
      const patch2 = this.data.calculatorDirty
        ? {
            ...patch,
            calculatorHint: hintText,
          }
        : (() => {
            const DEFAULT_ORDERS = 30
            const prefillOrders = String(DEFAULT_ORDERS)
            // 结果由预填费率框的值（prefillFee）派生，与用户看到的费率框一致。
            const prefillResult =
              avgFeeYuan > 0 ? `¥${(DEFAULT_ORDERS * Number(prefillFee)).toFixed(2)}` : ''
            return {
              ...patch,
              calculatorOrders: prefillOrders,
              calculatorFeePerOrder: prefillFee,
              calculatorResult: prefillResult,
              calculatorHint: hintText,
            }
          })()
      if (showSkeleton) {
        this.setData(patch2)
        gate.finish()
      } else {
        this.setData({ ...patch2, loading: false, loaded: true })
      }
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (showSkeleton && gate.isTimedOut()) return
      const settled = settleFailure(request.seq, this.data.loadSeq)
      if (settled === null) return
      if (isApiError(error) && error.status === 403) {
        if (showSkeleton) gate.cancel()
        this.setData({
          forbidden: true,
          loading: false,
          loaded: false,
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

  goWorkbench() {
    wx.reLaunch({ url: '/packages/delivery/pages/home/index' })
  },

  onSettle() {
    wx.showToast({ title: '结算入口暂未开放', icon: 'none' })
  },

  /** 收入试算器——输入预计单量（整数化并加上限 200）。 */
  onCalculatorOrdersInput(event: WechatMiniprogram.Input) {
    const raw = event.detail.value
    // 整数化：只保留数字字符；超过 200 截断为 200。
    const digits = raw.replace(/\D/g, '')
    const capped = digits === '' ? '' : String(Math.min(parseInt(digits, 10), 200))
    this.setData({ calculatorOrders: capped, calculatorDirty: true })
    this.recalcCalculator()
  },

  /** 收入试算器——输入预计单笔收益（元/单，上限 999.99）。 */
  onCalculatorFeeInput(event: WechatMiniprogram.Input) {
    const raw = event.detail.value
    // 只允许数字与小数点；超过两位小数截断；上限 999.99。
    const cleaned = raw.replace(/[^\d.]/g, '')
    const capped = Number(cleaned) > 999.99 ? '999.99' : cleaned
    this.setData({ calculatorFeePerOrder: capped, calculatorDirty: true })
    this.recalcCalculator()
  },

  /** 收入试算器——即时重算预计收入 = 单量 × 单笔收益。 */
  recalcCalculator() {
    const orders = Number(this.data.calculatorOrders)
    const feePerOrder = Number(this.data.calculatorFeePerOrder)
    if (!Number.isFinite(orders) || orders <= 0) {
      this.setData({ calculatorResult: '' })
      return
    }
    if (!Number.isFinite(feePerOrder) || feePerOrder <= 0) {
      this.setData({ calculatorResult: '' })
      return
    }
    const result = orders * feePerOrder
    this.setData({ calculatorResult: `¥${result.toFixed(2)}` })
  },
})
