/**
 * 我的配送：待配送 / 配送中 / 异常 / 已签收 4 Tab。
 *
 * 数据来源 `GET /delivery-tasks?scope=mine&status=`；每个 Tab 独立空态，
 * 切 Tab 保留当前选中项；异常 Tab 展示带 `abnormal_reason` 的本人任务（如异常重派）。
 */

import { DeliveryTask, fetchDeliveryTasks } from '../../../../utils/api'
import { DatasetEvent } from '../../../../utils/events'
import { deliveryTaskStatusText, slotText } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { describeError, isSessionTerminated } from '../../../../utils/request'
import { beginRequest, settleFailure, settleSuccess } from '../../../../utils/requestGuard'

type TabKey = 'pending_delivery' | 'delivering' | 'abnormal' | 'completed'

interface TabItem {
  key: TabKey
  label: string
  empty: string
}

const TABS: TabItem[] = [
  { key: 'pending_delivery', label: '待配送', empty: '暂无待配送任务' },
  { key: 'delivering', label: '配送中', empty: '暂无配送中的任务' },
  { key: 'abnormal', label: '异常', empty: '暂无异常任务' },
  { key: 'completed', label: '已签收', empty: '暂无已签收任务' },
]

interface TaskView {
  task_no: string
  customer_company: string
  receiver: string
  receiver_phone: string
  receiver_address: string
  status_text: string
  slot_text: string
  box_text: string
  weight_text: string
  receivable_text: string
  is_cod: boolean
  abnormal_reason: string
}

interface TasksData {
  tabs: TabItem[]
  activeTab: TabKey
  emptyText: string
  items: TaskView[]
  loading: boolean
  loaded: boolean
  loadSeq: number
  errorMessage: string
  requestId: string
}

function emptyTextOf(tab: TabKey): string {
  const found = TABS.find((item) => item.key === tab)
  return found === undefined ? '' : found.empty
}

function toView(task: DeliveryTask): TaskView {
  return {
    task_no: task.task_no,
    customer_company: task.customer_company,
    receiver: task.receiver,
    receiver_phone: task.receiver_phone,
    receiver_address: task.receiver_address,
    status_text: deliveryTaskStatusText(task.status),
    slot_text: slotText(task.expected_slot),
    box_text: `${task.box_count} 件`,
    weight_text: task.estimated_weight_kg === null ? '暂无' : `${task.estimated_weight_kg} kg`,
    receivable_text:
      task.receivable_cent > 0 ? `¥${fenToYuan(task.receivable_cent)}` : '在线已付',
    is_cod: task.receivable_cent > 0,
    abnormal_reason: task.abnormal_reason === null ? '' : task.abnormal_reason,
  }
}

Page({
  data: {
    tabs: TABS,
    activeTab: 'pending_delivery',
    emptyText: emptyTextOf('pending_delivery'),
    items: [],
    loading: false,
    loaded: false,
    loadSeq: 0,
    errorMessage: '',
    requestId: '',
  } as TasksData,

  onShow() {
    void this.load()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  onTab(event: DatasetEvent<{ tab: TabKey }>) {
    const tab = event.currentTarget.dataset.tab
    if (tab === this.data.activeTab) return
    // 切 Tab 即复位加载态并让在途旧请求失效（序号守卫），避免骨架卡死。
    this.setData({
      activeTab: tab,
      emptyText: emptyTextOf(tab),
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
    this.setData({ loadSeq: request.seq, loading: true, errorMessage: '', requestId: '' })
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
      const settled = settleSuccess(request.seq, this.data.loadSeq)
      if (settled === null || this.data.activeTab !== tab) return
      this.setData({ items: tasks.map(toView), ...settled })
    } catch (error) {
      if (isSessionTerminated(error)) return
      const settled = settleFailure(request.seq, this.data.loadSeq)
      if (settled === null || this.data.activeTab !== tab) return
      const view = describeError(error)
      this.setData({ ...settled, errorMessage: view.message, requestId: view.request_id })
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  onOpen(event: DatasetEvent<{ taskNo: string }>) {
    const taskNo = event.currentTarget.dataset.taskNo
    wx.navigateTo({
      url: `/packages/delivery/pages/task/detail/index?task_no=${encodeURIComponent(taskNo)}`,
    })
  },
})
