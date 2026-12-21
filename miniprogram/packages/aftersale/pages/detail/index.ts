/**
 * 售后详情与进度（`GET /after-sales/{after_sale_no}`）。
 *
 * 展示状态时间线、审核结论、实收与回库、退款进度；是否可撤回由响应顶层 `allowed_actions` 驱动
 * （缺失时才回退到 `pending_review` 状态门禁）。
 * 撤回带幂等键（同一次重试复用）；409 读顶层 `current_status` / `allowed_actions` 提示后刷新；
 * 403 业务拒绝只在页面内提示（不登出）。
 *
 * 退款进度优先用响应自带的 `refund` 摘要；仅在摘要缺失且带了可选 `refund_no` 参数时回查
 * `GET /refunds/{refund_no}`（客户本人可查本人订单的退款），都没有则只按售后状态展示退款环节。
 */

import {
  AfterSale,
  AfterSaleRefund,
  fetchAfterSale,
  fetchRefund,
  Refund,
  withdrawAfterSale,
} from '../../../../utils/api'
import {
  afterSaleActionsHint,
  afterSaleInitiatorText,
  afterSaleKindText,
  afterSaleProgress,
  afterSaleRefundTotalCent,
  afterSaleStatusText,
  AfterSaleStep,
  canPerformAfterSaleAction,
  idempotencyKeyAfterFailure,
  nextSubmitKey,
  refundStatusText,
} from '../../../../utils/aftersale'
import { formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import {
  describeError,
  isApiError,
  isSessionTerminated,
  newIdempotencyKey,
} from '../../../../utils/request'

interface StepView {
  key: string
  label: string
  state: string
  at_text: string
}

interface ItemView {
  order_item_id: number
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
  refund_text: string
  received_qty: number
  restock_qty: number
  damage_qty: number
  received_visible: boolean
}

interface RefundView {
  refund_no: string
  status_text: string
  amount_text: string
  attempt_no: number
  fail_reason: string
  finished_text: string
}

interface DetailView {
  after_sale_no: string
  order_no: string
  kind_text: string
  status_text: string
  initiator_text: string
  reason: string
  description: string
  created_text: string
  reviewed_text: string
  reject_reason: string
  received_text: string
  received_mismatch: boolean
  received_remark: string
  cancelled_text: string
  closed_text: string
  refund_total_text: string
  invoice_check_required: boolean
}

type DetailData = {
  afterSaleNo: string
  refundNo: string
  loading: boolean
  loadError: string
  requestId: string
  errorMessage: string
  detail: DetailView | null
  steps: StepView[]
  items: ItemView[]
  refund: RefundView | null
  canWithdraw: boolean
  withdrawing: boolean
  withdrawKey: string
}

function toItemViews(afterSale: AfterSale): ItemView[] {
  return afterSale.items.map((item) => ({
    order_item_id: item.order_item_id,
    product_name: item.product_name,
    spec_text: item.spec_text,
    unit_name: item.unit_name,
    qty: item.qty,
    refund_text: fenToYuan(item.refund_cent),
    received_qty: item.received_qty,
    restock_qty: item.restock_qty,
    damage_qty: item.damage_qty,
    received_visible: afterSale.received_at !== null,
  }))
}

function toStepViews(steps: AfterSaleStep[]): StepView[] {
  return steps.map((step) => ({
    key: step.key,
    label: step.label,
    state: step.state,
    at_text: formatDateTime(step.at),
  }))
}

function toDetailView(afterSale: AfterSale): DetailView {
  return {
    after_sale_no: afterSale.after_sale_no,
    order_no: afterSale.order_no,
    kind_text: afterSaleKindText(afterSale.kind),
    status_text: afterSaleStatusText(afterSale.status),
    initiator_text: afterSaleInitiatorText(afterSale.initiated_by, afterSale.is_complaint),
    reason: afterSale.reason,
    description: afterSale.description,
    created_text: formatDateTime(afterSale.created_at),
    reviewed_text: formatDateTime(afterSale.reviewed_at),
    reject_reason: afterSale.reject_reason === null ? '' : afterSale.reject_reason,
    received_text: formatDateTime(afterSale.received_at),
    received_mismatch: afterSale.received_mismatch,
    received_remark: afterSale.received_remark,
    cancelled_text: formatDateTime(afterSale.cancelled_at),
    closed_text: formatDateTime(afterSale.closed_at),
    refund_total_text: fenToYuan(afterSaleRefundTotalCent(afterSale)),
    invoice_check_required: afterSale.invoice_check_required,
  }
}

function toRefundView(refund: Refund): RefundView {
  return {
    refund_no: refund.refund_no,
    status_text: refundStatusText(refund.status),
    amount_text: fenToYuan(refund.amount_cent),
    attempt_no: refund.attempt_no,
    fail_reason: refund.fail_reason === null ? '' : refund.fail_reason,
    finished_text: formatDateTime(refund.finished_at),
  }
}

/** 售后详情响应自带的退款摘要（后端 M4-10），无需再查退款单。 */
function toRefundViewFromSummary(summary: AfterSaleRefund): RefundView {
  return {
    refund_no: summary.refund_no,
    status_text: refundStatusText(summary.status),
    amount_text: fenToYuan(summary.amount_cent),
    attempt_no: summary.attempt_no,
    fail_reason: summary.fail_reason === null ? '' : summary.fail_reason,
    finished_text: formatDateTime(summary.finished_at),
  }
}

Page({
  data: {
    afterSaleNo: '',
    refundNo: '',
    loading: true,
    loadError: '',
    requestId: '',
    errorMessage: '',
    detail: null,
    steps: [],
    items: [],
    refund: null,
    canWithdraw: false,
    withdrawing: false,
    withdrawKey: '',
  } as DetailData,

  onLoad(query: Record<string, string | undefined>) {
    const afterSaleNo = query.after_sale_no === undefined ? '' : decodeURIComponent(query.after_sale_no)
    const refundNo = query.refund_no === undefined ? '' : decodeURIComponent(query.refund_no)
    this.setData({ afterSaleNo, refundNo })
    if (afterSaleNo === '') {
      this.setData({ loading: false, loadError: '缺少售后单号' })
      return
    }
    void this.load()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load(keepError = false) {
    this.setData(
      keepError
        ? { loading: true }
        : { loading: true, loadError: '', errorMessage: '', requestId: '' },
    )
    try {
      const afterSale = await fetchAfterSale(this.data.afterSaleNo)
      // 进度优先用响应自带的退款摘要；仅在摘要缺失且带了 refund_no 参数时回查退款单。
      let refund: RefundView | null =
        afterSale.refund === null || afterSale.refund === undefined
          ? null
          : toRefundViewFromSummary(afterSale.refund)
      if (refund === null && this.data.refundNo !== '') {
        try {
          refund = toRefundView(await fetchRefund(this.data.refundNo))
        } catch {
          // 退款单查不到（无权/已变更）不影响售后详情主流程。
          refund = null
        }
      }
      this.applyAfterSale(afterSale, refund)
      this.setData({ loading: false })
    } catch (error) {
      if (isSessionTerminated(error)) return
      const view = describeError(error)
      this.setData({ loading: false, loadError: view.message, requestId: view.request_id })
    }
  },

  applyAfterSale(afterSale: AfterSale, refund: RefundView | null) {
    this.setData({
      detail: toDetailView(afterSale),
      steps: toStepViews(afterSaleProgress(afterSale)),
      items: toItemViews(afterSale),
      refund,
      canWithdraw: canPerformAfterSaleAction(afterSale, 'withdraw_after_sale'),
    })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  goOrder() {
    if (this.data.detail === null) return
    wx.navigateTo({
      url: `/pages/order/detail/index?orderNo=${encodeURIComponent(this.data.detail.order_no)}`,
    })
  },

  onWithdraw() {
    if (!this.data.canWithdraw || this.data.withdrawing) return
    wx.showModal({
      title: '撤回售后',
      content: '撤回后本次售后申请将作废，需要重新提交。',
      confirmText: '撤回',
      success: (res) => {
        if (!res.confirm) return
        void this.withdraw()
      },
    })
  },

  async withdraw() {
    // 重复点击只发一次请求。
    if (this.data.withdrawing) return
    const key = nextSubmitKey(this.data.withdrawKey, () => newIdempotencyKey('aswithdraw'))
    this.setData({ withdrawing: true, withdrawKey: key, errorMessage: '', requestId: '' })
    try {
      const updated = await withdrawAfterSale(this.data.afterSaleNo, key)
      this.applyAfterSale(updated, this.data.refund)
      this.setData({ withdrawing: false, withdrawKey: '' })
      wx.showToast({ title: '已撤回', icon: 'success' })
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (isApiError(error) && error.status === 409) {
        // 读顶层 `current_status` / `allowed_actions`：状态已变，提示后回查详情。
        const current = error.current_status === undefined ? '' : error.current_status
        const actionsHint = afterSaleActionsHint(error.allowed_actions)
        const baseHint =
          current === '' ? error.message : `售后状态已变为「${afterSaleStatusText(current)}」`
        const message = actionsHint === '' ? baseHint : `${baseHint}，可执行：${actionsHint}`
        this.setData({
          withdrawing: false,
          withdrawKey: idempotencyKeyAfterFailure(key, 409),
          errorMessage: message,
          requestId: error.request_id,
        })
        wx.showToast({ title: message, icon: 'none' })
        await this.load(true)
        return
      }
      if (isApiError(error) && error.status === 403) {
        // 业务 403：页面内提示并刷新，不登出。
        this.setData({
          withdrawing: false,
          withdrawKey: idempotencyKeyAfterFailure(key, 403),
          errorMessage: error.message,
          requestId: error.request_id,
        })
        void this.load(true)
        return
      }
      const status = isApiError(error) ? error.status : 0
      const view = describeError(error)
      this.setData({
        withdrawing: false,
        // 网络/限频/5xx 保留幂等键，重试复用同一把键。
        withdrawKey: idempotencyKeyAfterFailure(key, status),
        errorMessage: view.message,
        requestId: view.request_id,
      })
    }
  },
})
