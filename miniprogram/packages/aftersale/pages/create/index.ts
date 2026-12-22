/**
 * 提交售后（`POST /orders/{order_no}/after-sales`）。
 *
 * - 类型：仅退款 / 退货退款；按订单行填数量与退款金额（整数分，输入按元解析）；
 * - 可退量/可退额 = 订单行 − 已退 − 处理中占用（占用取自「我的售后」，`pending_review` 不占量）；
 * - 举证图片：选图 → 读字节 → 按魔数识别 MIME → `POST /files` → 回填 `proof_file_ids`；
 *   每张图生成一把 `Idempotency-Key`，同一张图失败重试复用同一把键（同键同参重放首次结果）；
 * - 提交带 `Idempotency-Key`，重复点击与网络/5xx 重试复用同一把键；
 * - 403 业务码（如 `AFTER_SALE_WINDOW_EXPIRED`）只在页面内提示，不登出；
 *   409 读顶层 `current_status` / `allowed_actions` 提示后刷新；422 按 `details[].field` 定位到控件。
 */

import {
  AfterSale,
  AfterSaleKind,
  createAfterSale,
  fetchMyAfterSales,
  fetchOrder,
  OrderItem,
  uploadProofFile,
} from '../../../../utils/api'
import {
  AfterSaleDraft,
  AfterSaleDraftItem,
  availableAmountCent,
  availableQty,
  canApplyAfterSale,
  detailItemIndex,
  FieldIssue,
  detectImageMime,
  afterSaleActionsHint,
  afterSaleEntryHint,
  idempotencyKeyAfterFailure,
  isUploadSizeAllowed,
  nextSubmitKey,
  occupiedByOrderItem,
  OccupiedAmount,
  validateAfterSaleDraft,
} from '../../../../utils/aftersale'
import { DatasetEvent, InputEvent } from '../../../../utils/events'
import { formatDateTime, statusText } from '../../../../utils/format'
import { fenToYuan, yuanToFen } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import {
  describeError,
  isApiError,
  isSessionTerminated,
  newIdempotencyKey,
} from '../../../../utils/request'

/** 举证图片张数上限（本地交互限制，后端只按限频/配额拦）。 */
const MAX_PROOF_COUNT = 3
const OCCUPANCY_PAGE_SIZE = 100

interface LineView {
  order_item_id: number
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
  returned_qty: number
  net_text: string
  available_qty: number
  available_amount_text: string
  qty_input: string
  refund_input: string
  row_error: string
  qty_error: string
  refund_error: string
}

interface ProofView {
  file_id: number
  path: string
  mime: string
}

/** 上传失败待重试的图片：保留该图专属的幂等键，重试时必须复用。 */
interface PendingProofView {
  path: string
  mime: string
  key: string
  error: string
}

interface UploadFailure {
  message: string
  requestId: string
  /** 预检失败（读文件/类型/大小）没有发起上传，无需重试键；上传失败才带。 */
  pending?: PendingProofView
  sessionTerminated?: boolean
}

type UploadOutcome = { ok: true; proof: ProofView } | { ok: false; failure: UploadFailure }

interface KindOption {
  value: AfterSaleKind
  label: string
}

type CreateData = {
  orderNo: string
  loading: boolean
  loadError: string
  requestId: string
  errorMessage: string
  fieldErrors: FieldIssue[]
  canApply: boolean
  entryHint: string
  orderStatusText: string
  deadlineText: string
  lines: OrderItem[]
  occupied: Record<number, OccupiedAmount>
  rows: LineView[]
  kinds: KindOption[]
  kind: AfterSaleKind
  reason: string
  reasonError: string
  description: string
  descriptionError: string
  itemsError: string
  proofError: string
  proofs: ProofView[]
  pendingProofs: PendingProofView[]
  maxProofs: number
  uploading: boolean
  submitting: boolean
  submitKey: string
  refundTotalText: string
  reduceMotion: boolean
}

const KINDS: KindOption[] = [
  { value: 'refund_only', label: '仅退款' },
  { value: 'return_refund', label: '退货退款' },
]

function parseQty(raw: string): number | null {
  const text = raw.trim()
  if (!/^\d+$/.test(text)) return null
  const value = Number(text)
  return Number.isSafeInteger(value) ? value : null
}

function parseRefund(raw: string): number | null {
  try {
    return yuanToFen(raw)
  } catch {
    return null
  }
}

function sumRefundCent(rows: LineView[]): number {
  return rows.reduce((sum, row) => {
    if (row.refund_input.trim() === '') return sum
    const value = parseRefund(row.refund_input)
    return value === null || value < 0 ? sum : sum + value
  }, 0)
}

Page({
  data: {
    orderNo: '',
    loading: true,
    loadError: '',
    requestId: '',
    errorMessage: '',
    fieldErrors: [],
    canApply: false,
    entryHint: '',
    orderStatusText: '',
    deadlineText: '—',
    lines: [],
    occupied: {},
    rows: [],
    kinds: KINDS,
    kind: 'refund_only',
    reason: '',
    reasonError: '',
    description: '',
    descriptionError: '',
    itemsError: '',
    proofError: '',
    proofs: [],
    pendingProofs: [],
    maxProofs: MAX_PROOF_COUNT,
    uploading: false,
    submitting: false,
    submitKey: '',
    refundTotalText: '0.00',
    reduceMotion: false,
  } as CreateData,

  onLoad(query: Record<string, string | undefined>) {
    const orderNo = query.order_no === undefined ? '' : decodeURIComponent(query.order_no)
    this.setData({ orderNo })
    if (orderNo === '') {
      this.setData({ loading: false, loadError: '缺少订单号' })
      return
    }
    void this.load()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load() {
    this.setData({ loading: true, loadError: '', requestId: '' })
    try {
      const order = await fetchOrder(this.data.orderNo)
      // 处理中占用：按 order_no 过滤拉取该订单的全部售后（未取完 total 继续翻页），
      // 取不到就按 0 占用；后端审核通过时还会在订单锁内复核一次。
      let occupied: Record<number, OccupiedAmount> = {}
      try {
        const all: AfterSale[] = []
        let page = 1
        for (;;) {
          const mine = await fetchMyAfterSales({
            order_no: this.data.orderNo,
            page,
            page_size: OCCUPANCY_PAGE_SIZE,
          })
          all.push(...mine.items)
          if (mine.items.length === 0 || all.length >= mine.page.total) break
          page += 1
        }
        occupied = occupiedByOrderItem(all, this.data.orderNo)
      } catch {
        occupied = {}
      }
      const now = new Date()
      const rows: LineView[] = order.items.map((item) => {
        const line = occupied[item.order_item_id]
        return {
          order_item_id: item.order_item_id,
          product_name: item.product_name,
          spec_text: item.spec_text,
          unit_name: item.unit_name,
          qty: item.qty,
          returned_qty: item.returned_qty,
          net_text: fenToYuan(item.net_amount_cent),
          available_qty: availableQty(item, line),
          available_amount_text: fenToYuan(availableAmountCent(item, line)),
          qty_input: '',
          refund_input: '',
          row_error: '',
          qty_error: '',
          refund_error: '',
        }
      })
      this.setData({
        loading: false,
        lines: order.items,
        occupied,
        rows,
        canApply: canApplyAfterSale(order, now),
        entryHint: afterSaleEntryHint(order, now),
        orderStatusText: statusText(order.status),
        deadlineText: formatDateTime(order.after_sale_deadline_at),
        refundTotalText: fenToYuan(sumRefundCent(rows)),
      })
    } catch (error) {
      if (isSessionTerminated(error)) return
      const view = describeError(error)
      this.setData({ loading: false, loadError: view.message, requestId: view.request_id })
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  onKindTap(event: DatasetEvent<{ kind: AfterSaleKind }>) {
    const kind = event.currentTarget.dataset.kind
    if (kind === undefined) return
    this.setData({ kind })
  },

  onReasonInput(event: InputEvent) {
    this.setData({ reason: event.detail.value, reasonError: '' })
  },

  onDescriptionInput(event: InputEvent) {
    this.setData({ description: event.detail.value, descriptionError: '' })
  },

  onQtyInput(event: DatasetEvent<{ index: number }>) {
    const index = event.currentTarget.dataset.index
    const rows = this.data.rows.slice()
    const current = rows[index]
    if (current === undefined) return
    rows[index] = { ...current, qty_input: event.detail.value, qty_error: '', row_error: '' }
    this.setData({ rows, itemsError: '', refundTotalText: fenToYuan(sumRefundCent(rows)) })
  },

  onRefundInput(event: DatasetEvent<{ index: number }>) {
    const index = event.currentTarget.dataset.index
    const rows = this.data.rows.slice()
    const current = rows[index]
    if (current === undefined) return
    rows[index] = { ...current, refund_input: event.detail.value, refund_error: '', row_error: '' }
    this.setData({ rows, itemsError: '', refundTotalText: fenToYuan(sumRefundCent(rows)) })
  },

  onChooseProof() {
    if (this.data.uploading) return
    const remain = MAX_PROOF_COUNT - this.data.proofs.length - this.data.pendingProofs.length
    if (remain <= 0) {
      wx.showToast({ title: `最多上传 ${MAX_PROOF_COUNT} 张`, icon: 'none' })
      return
    }
    wx.chooseImage({
      count: remain,
      sizeType: ['compressed'],
      sourceType: ['album', 'camera'],
      success: (res) => {
        void this.uploadFiles(res.tempFiles)
      },
    })
  },

  /** 校验并上传单张图片；`key` 为该图专属幂等键，重试时必须复用。 */
  async uploadOne(path: string, key: string): Promise<UploadOutcome> {
    let raw: string | ArrayBuffer
    try {
      raw = wx.getFileSystemManager().readFileSync(path)
    } catch {
      return { ok: false, failure: { message: '读取图片失败，请重试', requestId: '' } }
    }
    if (typeof raw === 'string') {
      return { ok: false, failure: { message: '读取图片失败，请重试', requestId: '' } }
    }
    const bytes = new Uint8Array(raw)
    const mime = detectImageMime(bytes)
    if (mime === null) {
      return { ok: false, failure: { message: '只支持 JPG / PNG 图片', requestId: '' } }
    }
    if (!isUploadSizeAllowed(bytes.byteLength)) {
      return { ok: false, failure: { message: '图片大小不能超过 5MB', requestId: '' } }
    }
    try {
      const uploaded = await uploadProofFile(raw, mime, key)
      return { ok: true, proof: { file_id: uploaded.id, path, mime } }
    } catch (error) {
      if (isSessionTerminated(error)) {
        return {
          ok: false,
          failure: { message: describeError(error).message, requestId: '', sessionTerminated: true },
        }
      }
      const view = describeError(error)
      // 同一张图重试必须复用同一把键（同键同参重放首次结果），不换键。
      return {
        ok: false,
        failure: {
          message: view.message,
          requestId: view.request_id,
          pending: { path, mime, key, error: view.message },
        },
      }
    }
  },

  async uploadFiles(files: WechatMiniprogram.ImageFile[]) {
    if (files.length === 0) return
    this.setData({ uploading: true, proofError: '', errorMessage: '', requestId: '' })
    const proofs = this.data.proofs.slice()
    const pendingProofs = this.data.pendingProofs.slice()
    let lastError = ''
    let lastRequestId = ''
    for (const file of files) {
      // 每张图生成一把幂等键：失败重试同一张图时复用，成功即落地并清除。
      const key = newIdempotencyKey('proof')
      const outcome = await this.uploadOne(file.path, key)
      if (outcome.ok) {
        proofs.push(outcome.proof)
        continue
      }
      lastError = outcome.failure.message
      lastRequestId = outcome.failure.requestId
      if (outcome.failure.pending !== undefined) pendingProofs.push(outcome.failure.pending)
      if (outcome.failure.sessionTerminated === true) break
    }
    this.setData({
      uploading: false,
      proofs,
      pendingProofs,
      proofError: lastError,
      requestId: lastRequestId,
    })
  },

  /** 重试失败图片：复用该图原幂等键（不得换键重试）。 */
  async onRetryProof(event: DatasetEvent<{ index: number }>) {
    if (this.data.uploading) return
    const index = event.currentTarget.dataset.index
    const pending = this.data.pendingProofs[index]
    if (pending === undefined) return
    this.setData({ uploading: true, proofError: '', errorMessage: '', requestId: '' })
    const outcome = await this.uploadOne(pending.path, pending.key)
    const proofs = this.data.proofs.slice()
    const pendingProofs = this.data.pendingProofs.slice()
    if (outcome.ok) {
      pendingProofs.splice(index, 1)
      proofs.push(outcome.proof)
      this.setData({ uploading: false, proofs, pendingProofs })
      return
    }
    if (outcome.failure.pending !== undefined && pendingProofs[index] !== undefined) {
      pendingProofs[index] = outcome.failure.pending
    }
    this.setData({
      uploading: false,
      pendingProofs,
      proofError: outcome.failure.message,
      requestId: outcome.failure.requestId,
    })
  },

  onRemoveProof(event: DatasetEvent<{ index: number }>) {
    const index = event.currentTarget.dataset.index
    const proofs = this.data.proofs.slice()
    if (proofs[index] === undefined) return
    proofs.splice(index, 1)
    this.setData({ proofs, proofError: '' })
  },

  /** 组装提交体：填了数量或金额的行才上报；解析失败按字段记问题。 */
  buildDraft(): { draft: AfterSaleDraft; rowIndexes: number[]; issues: FieldIssue[] } {
    const items: AfterSaleDraftItem[] = []
    const rowIndexes: number[] = []
    const issues: FieldIssue[] = []
    this.data.rows.forEach((row, rowIndex) => {
      const qtyRaw = row.qty_input.trim()
      const refundRaw = row.refund_input.trim()
      if (qtyRaw === '' && refundRaw === '') return
      const draftIndex = items.length
      const qty = qtyRaw === '' ? 0 : parseQty(qtyRaw)
      const refund = refundRaw === '' ? 0 : parseRefund(refundRaw)
      if (qtyRaw !== '' && qty === null) {
        issues.push({ field: `items[${draftIndex}].qty`, reason: '申请数量请输入正整数' })
      }
      if (refundRaw !== '' && refund === null) {
        issues.push({
          field: `items[${draftIndex}].refund_cent`,
          reason: '退款金额格式不正确（最多两位小数）',
        })
      }
      items.push({
        order_item_id: row.order_item_id,
        qty: qty === null ? 0 : qty,
        refund_cent: refund === null ? 0 : refund,
      })
      rowIndexes.push(rowIndex)
    })
    return {
      draft: {
        kind: this.data.kind,
        reason: this.data.reason,
        description: this.data.description,
        proof_file_ids: this.data.proofs.map((proof) => proof.file_id),
        items,
      },
      rowIndexes,
      issues,
    }
  },

  /** 把字段级问题落到控件上；`rowIndexes` 把上报下标映射回表格行。 */
  applyIssues(issues: FieldIssue[], rowIndexes: number[]) {
    const rows = this.data.rows.map((row) => ({
      ...row,
      row_error: '',
      qty_error: '',
      refund_error: '',
    }))
    let reasonError = ''
    let descriptionError = ''
    let itemsError = ''
    let proofError = ''
    issues.forEach((issue) => {
      const draftIndex = detailItemIndex(issue.field)
      if (draftIndex !== null) {
        const rowIndex = rowIndexes[draftIndex]
        const row = rowIndex === undefined ? undefined : rows[rowIndex]
        if (row === undefined) return
        if (issue.field.endsWith('.refund_cent')) {
          rows[rowIndex] = { ...row, refund_error: row.refund_error === '' ? issue.reason : row.refund_error }
        } else if (issue.field.endsWith('.qty')) {
          rows[rowIndex] = { ...row, qty_error: row.qty_error === '' ? issue.reason : row.qty_error }
        } else {
          rows[rowIndex] = { ...row, row_error: row.row_error === '' ? issue.reason : row.row_error }
        }
        return
      }
      if (issue.field === 'reason' && reasonError === '') reasonError = issue.reason
      if (issue.field === 'description' && descriptionError === '') descriptionError = issue.reason
      if (issue.field === 'items' && itemsError === '') itemsError = issue.reason
      if (issue.field === 'proof_file_ids' && proofError === '') proofError = issue.reason
    })
    this.setData({ rows, reasonError, descriptionError, itemsError, proofError })
  },

  async onSubmit() {
    if (this.data.submitting || this.data.uploading) return
    if (!this.data.canApply) {
      this.setData({ errorMessage: this.data.entryHint === '' ? '当前订单不能申请售后' : this.data.entryHint })
      return
    }
    const built = this.buildDraft()
    const issues = built.issues.concat(
      validateAfterSaleDraft(built.draft, this.data.lines, this.data.occupied),
    )
    this.applyIssues(issues, built.rowIndexes)
    if (issues.length > 0) {
      this.setData({
        errorMessage: issues[0].reason,
        fieldErrors: issues,
        requestId: '',
      })
      return
    }

    const key = nextSubmitKey(this.data.submitKey, () => newIdempotencyKey('aftersale'))
    this.setData({ submitting: true, submitKey: key, errorMessage: '', requestId: '', fieldErrors: [] })
    try {
      const created = await createAfterSale(
        this.data.orderNo,
        {
          kind: built.draft.kind,
          reason: built.draft.reason.trim(),
          description: built.draft.description.trim(),
          proof_file_ids: built.draft.proof_file_ids,
          items: built.draft.items,
        },
        key,
      )
      this.setData({ submitting: false, submitKey: '' })
      wx.showToast({ title: '售后已提交', icon: 'success' })
      wx.redirectTo({
        url: `/packages/aftersale/pages/detail/index?after_sale_no=${encodeURIComponent(created.after_sale_no)}`,
      })
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (isApiError(error) && error.status === 403) {
        // 业务 403（如 AFTER_SALE_WINDOW_EXPIRED）：页面内提示，不登出、不跳登录页。
        this.setData({
          submitting: false,
          submitKey: idempotencyKeyAfterFailure(key, 403),
          errorMessage: error.message,
          requestId: error.request_id,
        })
        return
      }
      if (isApiError(error) && error.status === 409) {
        // 409 的 `current_status` / `allowed_actions` 在响应体顶层，不在 details。
        const current = error.current_status === undefined ? '' : error.current_status
        const actionsHint = afterSaleActionsHint(error.allowed_actions)
        const baseHint = current === '' ? error.message : `订单状态已变为「${statusText(current)}」`
        const message = actionsHint === '' ? baseHint : `${baseHint}，可执行：${actionsHint}`
        this.setData({
          submitting: false,
          submitKey: idempotencyKeyAfterFailure(key, 409),
          errorMessage: message,
          requestId: error.request_id,
        })
        wx.showToast({ title: message, icon: 'none' })
        // 状态已变：回查订单与占用，表单按新口径重置。
        void this.load()
        return
      }
      if (isApiError(error) && error.status === 422) {
        const details = error.details === undefined ? [] : error.details
        this.applyIssues(details, built.rowIndexes)
        this.setData({
          submitting: false,
          submitKey: idempotencyKeyAfterFailure(key, 422),
          errorMessage: details.length > 0 ? details[0].reason : error.message,
          requestId: error.request_id,
          fieldErrors: details,
        })
        return
      }
      const status = isApiError(error) ? error.status : 0
      const view = describeError(error)
      this.setData({
        submitting: false,
        // 网络/限频/5xx 保留幂等键，重试复用同一把键。
        submitKey: idempotencyKeyAfterFailure(key, status),
        errorMessage: view.message,
        requestId: view.request_id,
      })
    }
  },

  goOrder() {
    wx.redirectTo({ url: `/pages/order/detail/index?orderNo=${encodeURIComponent(this.data.orderNo)}` })
  },
})
