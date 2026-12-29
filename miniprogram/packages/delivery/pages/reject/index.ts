/**
 * 拒收 / 无法送达登记（`POST /delivery-tasks/{task_no}/reject`）。
 *
 * 必填原因；`action=retry` 异常重派回到待配送，`action=return` 整单拒收退回仓库待验收。
 * 幂等键在同一次重试中复用；409 读顶层 `current_status` / `allowed_actions` 刷新状态。
 */

import { fetchCourierTask, rejectTask } from '../../../../utils/api'
import { fieldLabel } from '../../../../utils/customer'
import { composeIssueReason, DELIVERY_ISSUE_TYPES } from '../../../../utils/delivery'
import { DatasetEvent, InputEvent } from '../../../../utils/events'
import { deliveryTaskStatusText, deliveryTaskStatusTone } from '../../../../utils/format'
import {
  describeError,
  isApiError,
  isSessionTerminated,
  newIdempotencyKey,
} from '../../../../utils/request'

type RejectAction = 'retry' | 'return'

interface RejectResultView {
  title: string
  status_text: string
  status_tone: string
  return_inbound_no: string
}

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

interface RejectFieldError {
  field: string
  label: string
  reason: string
}

interface RejectData {
  taskNo: string
  loading: boolean
  detailLoaded: boolean
  /** 详情请求代际：并发刷新时丢弃旧响应，避免覆盖新结果或重置已填表单。 */
  loadSeq: number
  taskStatusText: string
  taskStatusTone: string
  loadError: string
  errorKind: string
  /** 403/404 独立态：'' | 'forbidden' | 'not_found' */
  noAccessKind: string
  requestId: string
  issueTypes: string[]
  issueType: string
  reason: string
  action: RejectAction
  submitting: boolean
  rejectKey: string
  result: RejectResultView | null
  errorMessage: string
  fieldErrors: RejectFieldError[]
}

Page({
  data: {
    taskNo: '',
    loading: true,
    detailLoaded: false,
    loadSeq: 0,
    taskStatusText: '',
    taskStatusTone: '',
    loadError: '',
    errorKind: '',
    noAccessKind: '',
    requestId: '',
    issueTypes: DELIVERY_ISSUE_TYPES,
    issueType: '',
    reason: '',
    action: 'retry',
    submitting: false,
    rejectKey: '',
    result: null,
    errorMessage: '',
    fieldErrors: [],
  } as RejectData,

  onLoad(query: Record<string, string | undefined>) {
    const taskNo = query.task_no === undefined ? '' : decodeURIComponent(query.task_no)
    this.setData({ taskNo })
    if (taskNo === '') {
      this.setData({ loading: false, loadError: '缺少任务号' })
      return
    }
    void this.load()
  },

  async load() {
    const seq = this.data.loadSeq + 1
    this.setData({
      loading: true,
      detailLoaded: false,
      loadSeq: seq,
      noAccessKind: '',
      loadError: '',
      errorKind: '',
      requestId: '',
    })
    try {
      const detail = await fetchCourierTask(this.data.taskNo)
      if (this.data.loadSeq !== seq) return
      this.setData({
        loading: false,
        detailLoaded: true,
        noAccessKind: '',
        errorKind: '',
        taskStatusText: deliveryTaskStatusText(detail.status),
        taskStatusTone: deliveryTaskStatusTone(detail.status),
      })
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (this.data.loadSeq !== seq) return
      if (isApiError(error) && (error.status === 403 || error.status === 404)) {
        this.setData({
          loading: false,
          detailLoaded: false,
          noAccessKind: error.status === 403 ? 'forbidden' : 'not_found',
          loadError: '',
          errorKind: '',
          requestId: '',
        })
        return
      }
      const view = describeError(error)
      this.setData({
        loading: false,
        detailLoaded: false,
        noAccessKind: '',
        errorKind: isOfflineError(error) ? 'offline' : 'failed',
        loadError: view.message,
        requestId: view.request_id,
      })
    }
  },

  async syncStatus() {
    try {
      const detail = await fetchCourierTask(this.data.taskNo)
      this.setData({
        taskStatusText: deliveryTaskStatusText(detail.status),
        taskStatusTone: deliveryTaskStatusTone(detail.status),
      })
    } catch {
      // 刷新状态失败不阻断错误提示，下一次进入会重新拉取。
    }
  },

  onReasonInput(event: InputEvent) {
    this.setData({ reason: event.detail.value })
  },

  onIssueType(event: DatasetEvent<{ type: string }>) {
    const type = event.currentTarget.dataset.type
    if (type === undefined) return
    this.setData({
      issueType: type === this.data.issueType ? '' : type,
      errorMessage: '',
      fieldErrors: [],
    })
  },

  onAction(event: DatasetEvent<{ action: RejectAction }>) {
    this.setData({ action: event.currentTarget.dataset.action })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  async onSubmit() {
    if (this.data.loading || !this.data.detailLoaded) return
    if (this.data.submitting) return
    const composed = composeIssueReason(this.data.issueType, this.data.reason)
    if (composed === '') {
      this.setData({
        errorMessage: '请填写拒收/异常原因',
        fieldErrors: [{ field: 'reason', label: fieldLabel('reason'), reason: '原因不能为空' }],
      })
      return
    }
    if (this.data.reason.trim().length > 80) {
      this.setData({
        errorMessage: '补充说明不得超过 80 字',
        fieldErrors: [
          { field: 'reason', label: fieldLabel('reason'), reason: '补充说明不得超过 80 字' },
        ],
      })
      return
    }
    if (composed.length > 200) {
      this.setData({
        errorMessage: '原因不得超过 200 字',
        fieldErrors: [{ field: 'reason', label: fieldLabel('reason'), reason: '原因不得超过 200 字' }],
      })
      return
    }
    if (this.data.action === 'return') {
      wx.showModal({
        title: '确认退回仓库？',
        content: '整单拒收将作废配送任务并生成退货入库单，配送费为 0，仓库验收后关单。',
        confirmText: '确认退仓',
        cancelText: '再想想',
        success: (res) => {
          if (res.confirm) void this.submitReject(composed)
        },
      })
      return
    }
    await this.submitReject(composed)
  },

  async submitReject(reason: string) {
    if (this.data.loading || !this.data.detailLoaded) return
    if (this.data.submitting) return
    this.setData({ submitting: true, errorMessage: '', requestId: '', fieldErrors: [] })
    const action = this.data.action
    const key = this.data.rejectKey !== '' ? this.data.rejectKey : newIdempotencyKey('reject')
    this.setData({ rejectKey: key })
    try {
      const response = await rejectTask(this.data.taskNo, reason, action, key)
      this.setData({
        submitting: false,
        rejectKey: '',
        result: {
          title: action === 'return' ? '已登记整单拒收，退回仓库待验收' : '已登记异常，任务回到待配送',
          status_text: deliveryTaskStatusText(response.task.status),
          status_tone: deliveryTaskStatusTone(response.task.status),
          return_inbound_no:
            response.return_inbound_no === null ? '' : response.return_inbound_no,
        },
      })
      wx.showToast({ title: '登记成功', icon: 'success' })
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        const current = error.current_status === undefined ? '' : error.current_status
        const allowed = error.allowed_actions === undefined ? [] : error.allowed_actions
        const retryable = allowed.indexOf('reject') >= 0
        this.setData({
          submitting: false,
          rejectKey: '',
          taskStatusText: current === '' ? this.data.taskStatusText : deliveryTaskStatusText(current),
          taskStatusTone:
            current === '' ? this.data.taskStatusTone : deliveryTaskStatusTone(current),
        })
        wx.showToast({
          title: retryable
            ? '状态已刷新，请重试'
            : current === ''
              ? error.message
              : `任务状态已变为「${deliveryTaskStatusText(current)}」`,
          icon: 'none',
        })
        await this.syncStatus()
        return
      }
      if (isApiError(error) && error.status === 422) {
        const details = error.details === undefined ? [] : error.details
        const fieldErrors = details.map((item) => ({
          field: item.field,
          label: fieldLabel(item.field),
          reason: item.reason,
        }))
        this.setData({
          submitting: false,
          rejectKey: '',
          errorMessage: details.length > 0 ? details[0].reason : error.message,
          requestId: error.request_id,
          fieldErrors,
        })
        return
      }
      if (isSessionTerminated(error)) return
      // 网络/5xx：保留幂等键，重试复用同一把键。
      this.setData({ submitting: false })
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      if (isApiError(error) && error.status === 403) {
        // 业务 403 留在页面提示并刷新任务状态（不登出）。
        this.setData({ rejectKey: '' })
        await this.syncStatus()
      }
    }
  },

  goBack() {
    wx.navigateBack({
      fail: () => {
        wx.redirectTo({ url: '/packages/delivery/pages/tasks/index' })
      },
    })
  },

  /** 403/404 出口：直接回配送员工作台，避免停留在失效任务上重试。 */
  goWorkbench() {
    wx.reLaunch({ url: '/packages/delivery/pages/home/index' })
  },
})
