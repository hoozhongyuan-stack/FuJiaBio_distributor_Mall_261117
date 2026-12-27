/**
 * 转单页：
 * - 申请转单：从任务详情带入 `task_no`，可选对象来自任务详情 `transfer_candidates`
 *   （无可选配送员提示「没有可转单的配送员」），提交 `POST /delivery-tasks/{task_no}/transfer-requests`；
 * - 待我确认：`GET /couriers/me/transfer-requests`，接受/拒绝走
 *   `POST /transfer-requests/{id}/accept|reject`。
 * 幂等键在同一次重试中复用；409 读顶层 `current_status` / `allowed_actions` 后刷新。
 */

import {
  acceptTransfer,
  createTransfer,
  fetchCourierTask,
  fetchIncomingTransfers,
  rejectTransfer,
} from '../../../../utils/api'
import { DatasetEvent, InputEvent } from '../../../../utils/events'
import { deliveryTaskActionText, deliveryTaskStatusText, formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import {
  describeError,
  isApiError,
  isSessionTerminated,
  newIdempotencyKey,
} from '../../../../utils/request'

interface CandidateView {
  courier_id: number
  name: string
}

interface IncomingView {
  request_id: number
  task_no: string
  from_courier_name: string
  customer_name: string
  address: string
  summary_text: string
  reason: string
  time_text: string
}

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

interface TransferData {
  taskNo: string
  loading: boolean
  detailLoaded: boolean
  loadError: string
  errorKind: string
  requestId: string
  candidates: CandidateView[]
  candidateIndex: number
  candidateLabel: string
  reason: string
  submitting: boolean
  transferKey: string
  incoming: IncomingView[]
  incomingLoading: boolean
  incomingLoaded: boolean
  decidingRequestId: number
  decisionKey: string
  decisionKeyRequestId: number
  errorMessage: string
  /** 是否允许转单（can_transfer 门控）；false 时不展示申请表单入口，改为明确原因。 */
  canTransfer: boolean
  /** 不可转单原因（canTransfer=false 时展示）。 */
  transferBlockedReason: string
  /** 门控阻塞类型：'pending'=已有待确认申请 / 'collected'=已代收金额 / 'stale'=历史遗留 / ''=可转单 */
  blockType: string
  /** 出口类型：'withdraw'=去撤回 / 'back'=返回任务详情 */
  exitKind: string
  /** 提交成功后的中性结果态（不复用阻断警告）。 */
  submitSuccess: boolean
  /** 403/404 无权限态（E3）。 */
  noPermission: boolean
}

Page({
  data: {
    taskNo: '',
    loading: false,
    detailLoaded: false,
    loadError: '',
    errorKind: '',
    requestId: '',
    candidates: [],
    candidateIndex: 0,
    candidateLabel: '',
    reason: '',
    submitting: false,
    transferKey: '',
    incoming: [],
    incomingLoading: false,
    incomingLoaded: false,
    decidingRequestId: 0,
    decisionKey: '',
    decisionKeyRequestId: 0,
    errorMessage: '',
    canTransfer: true,
    transferBlockedReason: '',
    blockType: '',
    exitKind: 'withdraw',
    submitSuccess: false,
    noPermission: false,
  } as TransferData,

  onLoad(query: Record<string, string | undefined>) {
    const taskNo = query.task_no === undefined ? '' : decodeURIComponent(query.task_no)
    this.setData({ taskNo })
    void this.load()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load(keepError = false) {
    this.setData(
      keepError
        ? { loadError: '', errorKind: '', loading: this.data.taskNo !== '' }
        : {
            loadError: '',
            errorKind: '',
            errorMessage: '',
            requestId: '',
            loading: this.data.taskNo !== '',
          },
    )
    if (this.data.taskNo !== '') {
      try {
        const detail = await fetchCourierTask(this.data.taskNo)
        const candidates: CandidateView[] = detail.transfer_candidates.map((item) => ({
          courier_id: item.courier_id,
          name: item.name,
        }))
        const first = candidates[0]
        // 门控：按 allowed_actions 含 transfer + 任意 pending（含他人 pending，对应后端 find_pending_transfer 的 409）
        // + 代收金额 > 0 + stale pending（任务已终态或 courier_id 已变更时才成立）
        const actions = detail.allowed_actions === undefined ? [] : detail.allowed_actions
        const myCourierId = detail.courier_id ?? 0
        const allPending = detail.transfers.filter((item) => item.status === 'pending')
        const hasAnyPending = allPending.length > 0
        const hasMyPending = allPending.some(
          (item) => item.from_courier_id === myCourierId,
        )
        const hasCollected = (detail.collected_cent ?? 0) > 0
        // stale pending：本人在 pending_delivery/delivering 上的 pending 属正常，
        // stale 只在任务已终态（completed/cancelled）或 courier_id 已变更（pending 发起者已不再是当前配送员）时成立。
        // 后端允许「带 pending 时签收」，所以该路径可达，不能只按状态过滤。
        // courierChanged：逐行判断 pending 的 from_courier_id 是否仍是当前配送员（detail.courier_id），
        // 而非与 myCourierId 互斥比较——当 pending 不是本人发起时 can_withdraw 为 false，
        // 出口换成「返回任务详情」而非「去撤回」。
        const terminalStatuses = ['completed', 'cancelled']
        const isTerminal = terminalStatuses.indexOf(detail.status) >= 0
        const courierChanged = allPending.some(
          (item) => item.from_courier_id !== detail.courier_id,
        )
        const isStalePending = hasMyPending && (isTerminal || courierChanged)
        const transferAllowed = actions.indexOf('transfer') >= 0
        const canTransfer = transferAllowed && !hasAnyPending && !hasCollected
        let blockType = ''
        let transferBlockedReason = ''
        // 出口类型：stale 且 pending 非本人发起时，can_withdraw=false，用「返回任务详情」出口。
        let exitKind = 'withdraw'
        if (!canTransfer) {
          if (hasCollected) {
            blockType = 'collected'
            transferBlockedReason = '此单已代收货款（¥' + fenToYuan(detail.collected_cent ?? 0) + '），请先完成签收或退款后再转单'
            exitKind = 'back'
          } else if (isStalePending) {
            blockType = 'stale'
            transferBlockedReason = '此单已有历史待确认转单申请且任务状态已变更，请先撤回旧申请'
            exitKind = 'back'
          } else if (hasAnyPending) {
            blockType = 'pending'
            // 他人 pending（from_courier_id ≠ 当前配送员）：can_withdraw=false，提示等待对方处理或联系调度。
            exitKind = hasMyPending ? 'withdraw' : 'back'
            transferBlockedReason = hasMyPending
              ? '此单已有待确认的转单申请，请先撤回或等待对方处理后再发起新申请'
              : '此单已有他人发起的待确认转单申请，请等待对方处理或联系调度'
          } else {
            blockType = 'state'
            transferBlockedReason = `当前任务状态「${deliveryTaskStatusText(detail.status)}」不允许转单（可执行：${
              actions.length > 0 ? actions.map(deliveryTaskActionText).join('、') : '无'
            }）`
            exitKind = 'back'
          }
        }
        this.setData({
          loading: false,
          detailLoaded: true,
          candidates,
          candidateIndex: 0,
          candidateLabel: first === undefined ? '' : first.name,
          canTransfer,
          transferBlockedReason,
          blockType,
          exitKind,
          noPermission: false,
        })
      } catch (error) {
        if (isSessionTerminated(error)) return
        // E3：403/404 无权限态
        if (isApiError(error) && (error.status === 403 || error.status === 404)) {
          this.setData({
            loading: false,
            detailLoaded: false,
            noPermission: true,
            errorKind: 'noPermission',
            loadError: '',
          })
          return
        }
        const view = describeError(error)
        this.setData({
          loading: false,
          detailLoaded: false,
          errorKind: isOfflineError(error) ? 'offline' : 'failed',
          loadError: view.message,
          requestId: view.request_id,
        })
        return
      }
    }
    await this.loadIncoming()
  },

  async loadIncoming() {
    this.setData({ incomingLoading: true })
    try {
      const rows = await fetchIncomingTransfers()
      this.setData({
        incomingLoading: false,
        incomingLoaded: true,
        errorKind: '',
        incoming: rows.map((item) => {
          const shortName =
            typeof item.store_short_name === 'string' ? item.store_short_name.trim() : ''
          const company =
            typeof item.customer_company === 'string' ? item.customer_company.trim() : ''
          const customerName = shortName !== '' ? shortName : company
          const address = typeof item.receiver_address === 'string' ? item.receiver_address : ''
          const hasSummary =
            typeof item.box_count === 'number' && typeof item.receivable_cent === 'number'
          const amountText =
            hasSummary && item.receivable_cent > 0
              ? `¥${fenToYuan(item.receivable_cent)}`
              : '在线已付'
          const summaryText = hasSummary ? `件数 ${item.box_count} 件 · 金额 ${amountText}` : ''
          return {
            request_id: item.request_id,
            task_no: item.task_no,
            from_courier_name: item.from_courier_name,
            customer_name: customerName,
            address,
            summary_text: summaryText,
            reason: item.reason,
            time_text: formatDateTime(item.created_at),
          }
        }),
      })
    } catch (error) {
      if (isSessionTerminated(error)) return
      const view = describeError(error)
      // 待确认列表失败只做内联错误框，不整页遮住申请转单表单。
      this.setData({
        incomingLoading: false,
        incomingLoaded: false,
        errorKind: isOfflineError(error) ? 'offline' : 'failed',
        errorMessage: view.message,
        requestId: view.request_id,
      })
    }
  },

  onCandidateChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    const index = Number(event.detail.value)
    const candidate = this.data.candidates[index]
    if (candidate === undefined) return
    this.setData({ candidateIndex: index, candidateLabel: candidate.name })
  },

  onReasonInput(event: InputEvent) {
    this.setData({ reason: event.detail.value })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  async onSubmitApply() {
    if (this.data.submitting) return
    if (!this.data.canTransfer) {
      // 门控兜底——表单已按 can_transfer 隐藏，理论上不会走到这里。
      wx.showToast({ title: this.data.transferBlockedReason || '当前任务不允许转单', icon: 'none' })
      return
    }
    if (this.data.taskNo === '') {
      wx.showToast({ title: '请从任务详情发起转单', icon: 'none' })
      return
    }
    const candidate = this.data.candidates[this.data.candidateIndex]
    if (candidate === undefined) {
      wx.showToast({ title: '没有可转单的配送员', icon: 'none' })
      return
    }
    const reason = this.data.reason.trim()
    if (reason === '') {
      this.setData({ errorMessage: '请填写转单原因' })
      return
    }
    if (reason.length > 200) {
      this.setData({ errorMessage: '转单原因不得超过 200 字' })
      return
    }
    const key = this.data.transferKey !== '' ? this.data.transferKey : newIdempotencyKey('transfer')
    this.setData({ submitting: true, transferKey: key, errorMessage: '', requestId: '', submitSuccess: false })
    try {
      await createTransfer(this.data.taskNo, candidate.courier_id, reason, key)
      this.setData({ submitting: false, transferKey: '', reason: '', submitSuccess: true })
      await this.load()
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        const current = error.current_status === undefined ? '' : error.current_status
        const allowed = error.allowed_actions === undefined ? [] : error.allowed_actions
        const retryable = allowed.indexOf('transfer') >= 0
        const title = retryable
          ? '状态已刷新，请重试'
          : current === ''
            ? '任务状态已变更，请刷新后重试'
            : `任务状态已变为「${deliveryTaskStatusText(current)}」`
        this.setData({ submitting: false, transferKey: '' })
        wx.showToast({ title, icon: 'none' })
        await this.load()
        return
      }
      if (isSessionTerminated(error)) return
      // E3：提交时 403/404 无权限态
      if (isApiError(error) && (error.status === 403 || error.status === 404)) {
        this.setData({ submitting: false, transferKey: '', noPermission: true, errorKind: 'noPermission' })
        return
      }
      if (isApiError(error) && error.status === 422) {
        this.setData({ submitting: false, transferKey: '' })
      } else {
        this.setData({ submitting: false })
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
    }
  },

  /** 「去撤回」出口：跳回任务详情页（任务详情页有撤回转单入口）；navigateBack 失败兜底 reLaunch。 */
  goWithdraw() {
    wx.navigateBack({
      delta: 1,
      fail: () => {
        wx.reLaunch({ url: '/packages/delivery/pages/home/index' })
      },
    })
  },

  /** 门控出口分发：按 exitKind 选择 goWithdraw（本人 pending 可撤回）或 backToTaskDetail（他人 pending 无撤回按钮）。 */
  onBlockedExit() {
    if (this.data.exitKind === 'back') {
      this.backToTaskDetail()
    } else {
      this.goWithdraw()
    }
  },

  /** E3 无权限态主 CTA：真正离页到任务列表/工作台，不绑 retry。 */
  exitToTasks() {
    wx.reLaunch({ url: '/packages/delivery/pages/home/index' })
  },

  /** 提交成功中性结果态——返回任务详情查看进度或撤回。 */
  backToTaskDetail() {
    wx.navigateBack({
      delta: 1,
      fail: () => {
        wx.reLaunch({ url: '/packages/delivery/pages/home/index' })
      },
    })
  },

  onAccept(event: DatasetEvent<{ requestId: number }>) {
    void this.decide(event.currentTarget.dataset.requestId, true)
  },

  onReject(event: DatasetEvent<{ requestId: number }>) {
    void this.decide(event.currentTarget.dataset.requestId, false)
  },

  async decide(requestId: number, accept: boolean) {
    if (this.data.decidingRequestId !== 0) return
    const key =
      this.data.decisionKey !== '' && this.data.decisionKeyRequestId === requestId
        ? this.data.decisionKey
        : newIdempotencyKey(accept ? 'transfer-accept' : 'transfer-reject')
    this.setData({
      decidingRequestId: requestId,
      decisionKey: key,
      decisionKeyRequestId: requestId,
      errorMessage: '',
      requestId: '',
    })
    try {
      if (accept) {
        await acceptTransfer(requestId, key)
      } else {
        await rejectTransfer(requestId, key)
      }
      this.setData({ decidingRequestId: 0, decisionKey: '', decisionKeyRequestId: 0 })
      wx.showToast({ title: accept ? '已接受转单' : '已拒绝转单', icon: 'success' })
      await this.load()
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        const current = error.current_status === undefined ? '' : error.current_status
        const allowed = error.allowed_actions === undefined ? [] : error.allowed_actions
        const statusText = current === '' ? '已变更' : deliveryTaskStatusText(current)
        const actionText = allowed.length > 0 ? allowed.map(deliveryTaskActionText).join('/') : '无'
        this.setData({ decidingRequestId: 0, decisionKey: '', decisionKeyRequestId: 0 })
        wx.showToast({ title: '转单状态已变更，请刷新', icon: 'none' })
        this.setData({
          errorMessage: `当前状态「${statusText}」，可执行：${actionText}`,
        })
        await this.load(true)
        return
      }
      if (isSessionTerminated(error)) return
      if (isApiError(error) && error.status === 422) {
        this.setData({ decidingRequestId: 0, decisionKey: '', decisionKeyRequestId: 0 })
      } else {
        this.setData({ decidingRequestId: 0 })
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      if (isApiError(error) && error.status === 403) {
        this.setData({ decisionKey: '', decisionKeyRequestId: 0 })
        void this.load(true)
      }
    }
  },
})
