/**
 * 抢单大厅：`GET /delivery-tasks?scope=pool`。
 *
 * 按 C17 不脱敏展示客户公司、收货人、电话与详细地址；抢单幂等键在同一次重试中复用，
 * 409 读响应体顶层 `current_status` / `allowed_actions` 刷新列表（不猜状态）。
 * 停用身份由请求层统一提示「配送身份已停用」并退出任务页。
 */

import { DeliveryTask, fetchDeliveryTasks, grabTask } from '../../../../utils/api'
import { DatasetEvent } from '../../../../utils/events'
import { deliveryTaskStatusText, slotText } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError, isSessionTerminated, newIdempotencyKey } from '../../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

interface PoolTaskView {
  task_no: string
  customer_company: string
  receiver: string
  receiver_phone: string
  receiver_address: string
  delivery_area: string
  slot_text: string
  box_text: string
  weight_text: string
  receivable_text: string
  is_cod: boolean
}

interface PoolData {
  items: PoolTaskView[]
  loading: boolean
  loaded: boolean
  grabbingTaskNo: string
  grabKey: string
  grabKeyTaskNo: string
  errorMessage: string
  requestId: string
  loadError: string
  noticeMessage: string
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

function toView(task: DeliveryTask): PoolTaskView {
  return {
    task_no: task.task_no,
    customer_company: task.customer_company,
    receiver: task.receiver,
    receiver_phone: task.receiver_phone,
    receiver_address: task.receiver_address,
    delivery_area: task.delivery_area === null ? '' : task.delivery_area,
    slot_text: slotText(task.expected_slot),
    box_text: `${task.box_count} 件`,
    weight_text: task.estimated_weight_kg === null ? '—' : `${task.estimated_weight_kg} kg`,
    receivable_text:
      task.receivable_cent > 0 ? `¥${fenToYuan(task.receivable_cent)}` : '在线已付',
    is_cod: task.receivable_cent > 0,
  }
}

Page({
  data: {
    items: [],
    loading: false,
    loaded: false,
    grabbingTaskNo: '',
    grabKey: '',
    grabKeyTaskNo: '',
    errorMessage: '',
    requestId: '',
    loadError: '',
    noticeMessage: '',
    errorKind: '',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as PoolData,

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    void this.load(true)
  },

  onPullDownRefresh() {
    void this.load(true).then(() => wx.stopPullDownRefresh())
  },

  async load(reset: boolean, keepError = false) {
    if (this.data.loading) return
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        // 仅成功退场才置 loaded：失败/超时后保持 E6，重试时重新进入骨架。
        if (this.data.loadError === '' && !this.data.timedOut) {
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
    this.setData(
      keepError
        ? { loading: true, timedOut: false, skeletonSlow: false, loadError: '', noticeMessage: '', errorKind: '' }
        : {
            loading: true,
            timedOut: false,
            skeletonSlow: false,
            loadError: '',
            noticeMessage: '',
            errorKind: '',
            errorMessage: '',
            requestId: '',
          },
    )
    try {
      const tasks = await fetchDeliveryTasks({ scope: 'pool' })
      if (showSkeleton && gate.isTimedOut()) return
      const rows = reset ? tasks.map(toView) : this.data.items.concat(tasks.map(toView))
      if (showSkeleton) {
        this.setData({ items: rows, loadError: '', noticeMessage: '' })
        gate.finish()
      } else {
        this.setData({
          items: rows,
          loading: false,
          loaded: true,
          loadError: '',
          noticeMessage: '',
          errorMessage: keepError ? this.data.errorMessage : '',
          requestId: keepError ? this.data.requestId : '',
        })
      }
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      const errorKind = isOfflineError(error) ? 'offline' : 'failed'
      if (showSkeleton) {
        gate.cancel()
        this.setData({
          loading: false,
          loaded: false,
          skeletonState: 'done',
          errorKind,
          loadError: view.message,
          requestId: view.request_id,
        })
      } else {
        // 有缓存内容时静默刷新失败：保留列表 + 顶部提示条。
        this.setData({
          loading: false,
          errorKind,
          noticeMessage: view.message,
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
    void this.load(true)
  },

  async onGrab(event: DatasetEvent<{ taskNo: string }>) {
    if (this.data.grabbingTaskNo !== '') return
    const taskNo = event.currentTarget.dataset.taskNo
    const key =
      this.data.grabKey !== '' && this.data.grabKeyTaskNo === taskNo
        ? this.data.grabKey
        : newIdempotencyKey('grab')
    this.setData({
      grabbingTaskNo: taskNo,
      grabKey: key,
      grabKeyTaskNo: taskNo,
      errorMessage: '',
      requestId: '',
    })
    try {
      await grabTask(taskNo, key)
      this.setData({ grabbingTaskNo: '', grabKey: '', grabKeyTaskNo: '' })
      wx.showToast({ title: '抢单成功', icon: 'success' })
      wx.navigateTo({
        url: `/packages/delivery/pages/task/detail/index?task_no=${encodeURIComponent(taskNo)}`,
      })
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        const current = error.current_status === undefined ? '' : error.current_status
        const allowed = error.allowed_actions === undefined ? [] : error.allowed_actions
        const stillGrabbable = allowed.indexOf('grab') >= 0
        this.setData({ grabbingTaskNo: '', grabKey: '', grabKeyTaskNo: '' })
        wx.showToast({
          title: stillGrabbable
            ? '任务状态已变更，请刷新后重试'
            : `任务状态已变为「${deliveryTaskStatusText(current)}」，已被他人抢走`,
          icon: 'none',
        })
        void this.load(true)
        return
      }
      if (isSessionTerminated(error)) return
      if (isApiError(error) && error.status === 422) {
        this.setData({ grabbingTaskNo: '', grabKey: '', grabKeyTaskNo: '' })
      } else {
        // 网络/5xx 保留幂等键，重试复用同一把键。
        this.setData({ grabbingTaskNo: '' })
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      if (isApiError(error) && error.status === 403) {
        // 业务 403 留在页面提示并刷新数据（不登出）。
        this.setData({ grabKey: '', grabKeyTaskNo: '' })
        void this.load(true, true)
      }
    }
  },
})
