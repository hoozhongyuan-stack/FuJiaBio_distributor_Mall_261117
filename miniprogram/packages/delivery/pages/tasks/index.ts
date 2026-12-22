/**
 * 我的配送：待配送 / 配送中 / 异常 / 已签收 4 Tab。
 *
 * 数据来源 `GET /delivery-tasks?scope=mine&status=`；关键词搜索（订单号/任务号/门店/地址）
 * 在前端基于当前 Tab 已拉取数据完成；默认「待配送」无数据走 E1，按状态/关键词筛选无结果走 E2
 * （清空筛选条件回到待配送）。
 */

import { DeliveryTask, fetchDeliveryTasks } from '../../../../utils/api'
import { filterByKeyword } from '../../../../utils/delivery'
import { DatasetEvent, InputEvent } from '../../../../utils/events'
import { deliveryTaskStatusText, deliveryTaskStatusTone, slotText } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isSessionTerminated } from '../../../../utils/request'
import { beginRequest, settleFailure, settleSuccess } from '../../../../utils/requestGuard'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

type TabKey = 'pending_delivery' | 'delivering' | 'abnormal' | 'completed'

interface TabItem {
  key: TabKey
  label: string
}

const TABS: TabItem[] = [
  { key: 'pending_delivery', label: '待配送' },
  { key: 'delivering', label: '配送中' },
  { key: 'abnormal', label: '异常' },
  { key: 'completed', label: '已签收' },
]

interface TaskView {
  task_no: string
  customer_company: string
  receiver: string
  receiver_phone: string
  receiver_address: string
  status_text: string
  status_tone: string
  slot_text: string
  box_text: string
  weight_text: string
  estimated_fee_text: string
  receivable_text: string
  is_cod: boolean
  abnormal_reason: string
  search_text: string
}

interface TasksData {
  tabs: TabItem[]
  activeTab: TabKey
  emptyText: string
  keyword: string
  allItems: TaskView[]
  items: TaskView[]
  showFee: boolean
  loading: boolean
  loaded: boolean
  loadSeq: number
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

function emptyTitleOf(tab: TabKey): string {
  return tab === 'pending_delivery' ? '还没有待配送任务' : '没有符合条件的任务'
}

function toView(task: DeliveryTask): TaskView {
  const estimatedFeeText =
    task.estimated_delivery_fee_cent === undefined
      ? '—'
      : `¥${fenToYuan(task.estimated_delivery_fee_cent)}`
  return {
    task_no: task.task_no,
    customer_company: task.customer_company,
    receiver: task.receiver,
    receiver_phone: task.receiver_phone,
    receiver_address: task.receiver_address,
    status_text: deliveryTaskStatusText(task.status),
    status_tone: deliveryTaskStatusTone(task.status),
    slot_text: slotText(task.expected_slot),
    box_text: `${task.box_count} 件`,
    weight_text: task.estimated_weight_kg === null ? '—' : `${task.estimated_weight_kg} kg`,
    estimated_fee_text: estimatedFeeText,
    receivable_text:
      task.receivable_cent > 0 ? `¥${fenToYuan(task.receivable_cent)}` : '在线已付',
    is_cod: task.receivable_cent > 0,
    abnormal_reason: task.abnormal_reason === null ? '' : task.abnormal_reason,
    search_text: [
      task.task_no,
      task.order_no,
      task.customer_company,
      task.receiver,
      task.receiver_phone,
      task.receiver_address,
      task.warehouse_name,
      task.delivery_area === null ? '' : task.delivery_area,
    ].join(' '),
  }
}

Page({
  data: {
    tabs: TABS,
    activeTab: 'pending_delivery',
    emptyText: emptyTitleOf('pending_delivery'),
    keyword: '',
    allItems: [],
    items: [],
    showFee: false,
    loading: false,
    loaded: false,
    loadSeq: 0,
    errorMessage: '',
    requestId: '',
    errorKind: '',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as TasksData,

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    void this.load()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  onKeywordInput(event: InputEvent) {
    this.setData({ keyword: event.detail.value })
    this.applyKeyword()
  },

  onSearch() {
    this.applyKeyword()
  },

  applyKeyword() {
    this.setData({ items: filterByKeyword(this.data.allItems, this.data.keyword) })
  },

  onTab(event: DatasetEvent<{ tab: TabKey }>) {
    const tab = event.currentTarget.dataset.tab
    if (tab === this.data.activeTab) return
    // 切 Tab 即复位加载态并让在途旧请求失效（序号守卫），避免骨架卡死。
    this.setData({
      activeTab: tab,
      emptyText: emptyTitleOf(tab),
      allItems: [],
      items: [],
      loaded: false,
      errorMessage: '',
      requestId: '',
    })
    void this.load()
  },

  clearFilter() {
    const tab: TabKey = 'pending_delivery'
    this.setData({
      activeTab: tab,
      emptyText: emptyTitleOf(tab),
      keyword: '',
      allItems: [],
      items: [],
      loaded: false,
      errorMessage: '',
      requestId: '',
    })
    void this.load()
  },

  async load() {
    const tab = this.data.activeTab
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
      let tasks: DeliveryTask[]
      if (tab === 'abnormal') {
        const all = await fetchDeliveryTasks({ scope: 'mine' })
        tasks = all.filter((task) => task.abnormal_reason !== null && task.abnormal_reason !== '')
      } else if (tab === 'pending_delivery') {
        const rows = await fetchDeliveryTasks({ scope: 'mine', status: 'pending_delivery' })
        tasks = rows.filter((task) => task.abnormal_reason === null || task.abnormal_reason === '')
      } else {
        tasks = await fetchDeliveryTasks({ scope: 'mine', status: tab })
      }
      if (showSkeleton && gate.isTimedOut()) return
      const settled = settleSuccess(request.seq, this.data.loadSeq)
      if (settled === null || this.data.activeTab !== tab) return
      const allItems = tasks.map(toView)
      const rows = filterByKeyword(allItems, this.data.keyword)
      const showFee = tasks.some((task) => task.estimated_delivery_fee_cent !== undefined)
      if (showSkeleton) {
        this.setData({ allItems, items: rows, showFee })
        gate.finish()
      } else {
        this.setData({ allItems, items: rows, showFee, loading: false, loaded: true })
      }
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (showSkeleton && gate.isTimedOut()) return
      const settled = settleFailure(request.seq, this.data.loadSeq)
      if (settled === null || this.data.activeTab !== tab) return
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
        // 有缓存内容时静默刷新失败：保留列表 + 顶部提示条。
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

  goPool() {
    wx.navigateTo({ url: '/packages/delivery/pages/pool/index' })
  },

  onOpen(event: DatasetEvent<{ taskNo: string }>) {
    const taskNo = event.currentTarget.dataset.taskNo
    wx.navigateTo({
      url: `/packages/delivery/pages/task/detail/index?task_no=${encodeURIComponent(taskNo)}`,
    })
  },
})
