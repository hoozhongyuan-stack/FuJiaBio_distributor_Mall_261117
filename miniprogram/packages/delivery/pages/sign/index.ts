/**
 * 签收页（`POST /delivery-tasks/{task_no}/sign-preview` + `POST .../sign`）。
 *
 * - 实收数量按行调整后实时试算，展示「本次计费数量 / 本次计费金额」（与正式签收同一算法）；
 * - 回收抵扣仅 COD 可用，合计不得超过原应收；实收 + 回收抵扣 = 原应收；
 * - 试算失败显示「试算失败，请稍后重试」；
 * - 签收凭证（选填）：选图 → 读字节 → 魔数识别 MIME → `POST /files` → 回填 `proof_file_id`；
 *   上传失败保留该图幂等键，重试复用同一把键；支持预览与移除；
 * - 提交按钮点击即禁用，幂等键在同一次重试中复用；409 读顶层刷新，422 按 `details[].field`
 *   定位到行（`items[i].qty_received` / `recovery_items[i].*`）。
 */

import {
  CourierTaskDetail,
  fetchCourierTask,
  fetchSignPreview,
  SignPreview,
  signTask,
  uploadProofFile,
} from '../../../../utils/api'
import { detectImageMime, isUploadSizeAllowed } from '../../../../utils/aftersale'
import { DatasetEvent, InputEvent } from '../../../../utils/events'
import { deliveryTaskStatusText } from '../../../../utils/format'
import { fenToYuan, yuanToFen } from '../../../../utils/money'
import {
  describeError,
  isApiError,
  isSessionTerminated,
  newIdempotencyKey,
} from '../../../../utils/request'

interface SignItemView {
  order_item_id: number
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
  qty_input: string
  qty_received: number
  error: string
}

interface RecoveryView {
  recovery_product_id: number
  name: string
  unit_text: string
  unit_price_cent: number
  qty_input: string
  qty: number
  error: string
}

interface SignResultView {
  order_no: string
  courier_fee_text: string
  recovery_text: string
  actual_text: string
  shortage_inbound_no: string
  billable_text: string
}

interface SignData {
  taskNo: string
  loading: boolean
  detailLoaded: boolean
  /** 详情请求代际：并发刷新时丢弃旧响应，避免覆盖新结果或重置已填表单。 */
  loadSeq: number
  loadError: string
  errorKind: string
  /** 403/404 独立态：'' | 'forbidden' | 'not_found' */
  noAccessKind: string
  canSign: boolean
  requestId: string
  signerName: string
  proofFileId: number | null
  proofPath: string
  proofKey: string
  proofError: string
  proofRequestId: string
  uploadingProof: boolean
  items: SignItemView[]
  recovery: RecoveryView[]
  isCod: boolean
  receivableCent: number
  receivableText: string
  recoveryTotalText: string
  actualCollectedInput: string
  payChannelIndex: number
  payChannelLabel: string
  payChannels: { value: string; label: string }[]
  billableQty: number
  courierFeeText: string
  courierFeeConfigured: boolean
  previewError: string
  previewSeq: number
  submitting: boolean
  signKey: string
  result: SignResultView | null
  errorMessage: string
  fieldErrors: { field: string; reason: string }[]
}

const PAY_CHANNELS: { value: string; label: string }[] = [
  { value: 'cash', label: '现金' },
  { value: 'wechat', label: '微信' },
  { value: 'bank', label: '银行转账' },
]

/** 整数分 → 输入框用的元字符串（不经过浮点）。 */
function fenInputText(cent: number): string {
  const safe = cent < 0 ? 0 : Math.trunc(cent)
  const yuan = Math.floor(safe / 100)
  const fen = safe % 100
  return `${yuan}.${fen.toString().padStart(2, '0')}`
}

function parseNonNegativeInt(raw: string): number | null {
  if (!/^\d+$/.test(raw.trim())) return null
  const value = Number(raw.trim())
  return Number.isSafeInteger(value) ? value : null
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
    taskNo: '',
    loading: true,
    detailLoaded: false,
    loadSeq: 0,
    loadError: '',
    errorKind: '',
    noAccessKind: '',
    canSign: true,
    requestId: '',
    signerName: '',
    proofFileId: null,
    proofPath: '',
    proofKey: '',
    proofError: '',
    proofRequestId: '',
    uploadingProof: false,
    items: [],
    recovery: [],
    isCod: false,
    receivableCent: 0,
    receivableText: '¥0.00',
    recoveryTotalText: '¥0.00',
    actualCollectedInput: '0.00',
    payChannelIndex: 0,
    payChannelLabel: PAY_CHANNELS[0].label,
    payChannels: PAY_CHANNELS,
    billableQty: 0,
    courierFeeText: '—',
    courierFeeConfigured: true,
    previewError: '',
    previewSeq: 0,
    submitting: false,
    signKey: '',
    result: null,
    errorMessage: '',
    fieldErrors: [],
  } as SignData,

  onLoad(query: Record<string, string | undefined>) {
    const taskNo = query.task_no === undefined ? '' : decodeURIComponent(query.task_no)
    this.setData({ taskNo })
    if (taskNo === '') {
      this.setData({ loading: false, loadError: '缺少任务号' })
      return
    }
    void this.loadDetail()
  },

  onPullDownRefresh() {
    void this.loadDetail().then(() => wx.stopPullDownRefresh())
  },

  async loadDetail(keepError = false) {
    const seq = this.data.loadSeq + 1
    this.setData(
      keepError
        ? { loading: true, detailLoaded: false, loadSeq: seq, errorKind: '', noAccessKind: '' }
        : {
            loading: true,
            detailLoaded: false,
            loadSeq: seq,
            loadError: '',
            errorKind: '',
            noAccessKind: '',
            requestId: '',
            errorMessage: '',
            fieldErrors: [],
            proofFileId: null,
            proofPath: '',
            proofKey: '',
            proofError: '',
            proofRequestId: '',
            uploadingProof: false,
          },
    )
    try {
      const detail: CourierTaskDetail = await fetchCourierTask(this.data.taskNo)
      if (this.data.loadSeq !== seq) return
      const items: SignItemView[] = detail.items.map((item) => ({
        order_item_id: item.order_item_id,
        product_name: item.product_name,
        spec_text: item.spec_text,
        unit_name: item.unit_name,
        qty: item.qty,
        qty_input: String(item.qty),
        qty_received: item.qty,
        error: '',
      }))
      const isCod = detail.receivable_cent > 0
      // 是否可签收只认后端 `allowed_actions`（前端不按状态枚举推断）。
      const canSign = detail.allowed_actions.indexOf('sign') >= 0
      this.setData({
        loading: false,
        detailLoaded: true,
        noAccessKind: '',
        items,
        recovery: [],
        signerName: detail.receiver,
        isCod,
        receivableCent: detail.receivable_cent,
        receivableText: `¥${fenToYuan(detail.receivable_cent)}`,
        recoveryTotalText: '¥0.00',
        actualCollectedInput: isCod ? fenInputText(detail.receivable_cent) : '0.00',
        canSign,
        result: null,
        signKey: '',
        submitting: false,
      })
      if (canSign) {
        await this.preview()
      } else {
        this.setData({
          previewError: `任务状态为「${deliveryTaskStatusText(detail.status)}」，不能签收`,
        })
      }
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

  async preview() {
    if (this.data.taskNo === '' || this.data.items.length === 0) return
    const seq = this.data.previewSeq + 1
    this.setData({ previewSeq: seq, previewError: '' })
    const payload = this.data.items.map((item) => ({
      order_item_id: item.order_item_id,
      qty_received: item.qty_received,
    }))
    try {
      const preview: SignPreview = await fetchSignPreview(this.data.taskNo, payload)
      if (this.data.previewSeq !== seq) return
      const existing: Record<number, { qty_input: string; qty: number }> = {}
      this.data.recovery.forEach((item) => {
        existing[item.recovery_product_id] = { qty_input: item.qty_input, qty: item.qty }
      })
      const recovery: RecoveryView[] = preview.recovery_candidates.map((candidate) => {
        const previous = existing[candidate.recovery_product_id]
        return {
          recovery_product_id: candidate.recovery_product_id,
          name: candidate.name,
          unit_text: `${candidate.unit_name} · ¥${fenToYuan(candidate.unit_price_cent)}`,
          unit_price_cent: candidate.unit_price_cent,
          qty_input: previous === undefined ? '0' : previous.qty_input,
          qty: previous === undefined ? 0 : previous.qty,
          error: '',
        }
      })
      const billableQty = preview.billable_qty.reduce((sum, line) => sum + line.qty, 0)
      const courierFeeConfigured = preview.courier_fee_cent !== null
      this.setData({
        recovery,
        billableQty,
        courierFeeText:
          preview.courier_fee_cent === null ? '—' : `¥${fenToYuan(preview.courier_fee_cent)}`,
        courierFeeConfigured,
        receivableCent: preview.receivable_cent,
        receivableText: `¥${fenToYuan(preview.receivable_cent)}`,
      })
      this.recalcRecovery(preview.receivable_cent, recovery)
    } catch (error) {
      if (this.data.previewSeq !== seq) return
      if (isSessionTerminated(error)) return
      if (isApiError(error) && error.status === 403) {
        // 业务 403：留在页面提示并刷新任务数据（不登出）。
        this.setData({ errorMessage: error.message, requestId: error.request_id })
        void this.loadDetail(true)
        return
      }
      this.setData({ previewError: '试算失败，请稍后重试' })
    }
  },

  recalcRecovery(receivableCent: number, recovery: RecoveryView[]) {
    if (!this.data.isCod) {
      this.setData({ recoveryTotalText: '¥0.00', actualCollectedInput: '0.00' })
      return
    }
    const total = recovery.reduce((sum, item) => sum + item.unit_price_cent * item.qty, 0)
    const actual = Math.max(receivableCent - total, 0)
    this.setData({
      recoveryTotalText: `¥${fenToYuan(total)}`,
      actualCollectedInput: fenInputText(actual),
    })
  },

  onSignerInput(event: InputEvent) {
    this.setData({ signerName: event.detail.value })
  },

  onChooseProof() {
    if (this.data.uploadingProof) return
    wx.chooseImage({
      count: 1,
      sizeType: ['compressed'],
      sourceType: ['album', 'camera'],
      success: (res) => {
        const file = res.tempFiles[0]
        if (file === undefined) return
        this.setData({
          proofPath: file.path,
          proofFileId: null,
          proofKey: newIdempotencyKey('sign-proof'),
          proofError: '',
          proofRequestId: '',
        })
        void this.uploadProof(file.path)
      },
    })
  },

  async uploadProof(path: string) {
    if (path === '') return
    const key =
      this.data.proofKey !== '' && this.data.proofPath === path
        ? this.data.proofKey
        : newIdempotencyKey('sign-proof')
    let raw: string | ArrayBuffer
    try {
      raw = wx.getFileSystemManager().readFileSync(path)
    } catch {
      this.setData({ uploadingProof: false, proofError: '读取图片失败，请重试', proofKey: '' })
      return
    }
    if (typeof raw === 'string') {
      this.setData({ uploadingProof: false, proofError: '读取图片失败，请重试', proofKey: '' })
      return
    }
    const bytes = new Uint8Array(raw)
    const mime = detectImageMime(bytes)
    if (mime === null) {
      this.setData({ uploadingProof: false, proofError: '只支持 JPG / PNG 图片', proofKey: '' })
      return
    }
    if (!isUploadSizeAllowed(bytes.byteLength)) {
      this.setData({ uploadingProof: false, proofError: '图片大小不能超过 5MB', proofKey: '' })
      return
    }
    this.setData({ uploadingProof: true, proofError: '', proofRequestId: '', proofKey: key })
    try {
      const uploaded = await uploadProofFile(raw, mime, key)
      this.setData({
        uploadingProof: false,
        proofFileId: uploaded.id,
        proofPath: path,
        proofKey: '',
        proofError: '',
        proofRequestId: '',
      })
    } catch (error) {
      if (isSessionTerminated(error)) {
        this.setData({ uploadingProof: false })
        return
      }
      const view = describeError(error)
      // 网络/5xx 保留同一把幂等键，重试同一张图复用。
      this.setData({
        uploadingProof: false,
        proofPath: path,
        proofFileId: null,
        proofKey: key,
        proofError: view.message,
        proofRequestId: view.request_id,
      })
    }
  },

  onRetryProof() {
    if (this.data.uploadingProof || this.data.proofPath === '' || this.data.proofKey === '') return
    void this.uploadProof(this.data.proofPath)
  },

  onRemoveProof() {
    if (this.data.uploadingProof) return
    this.setData({
      proofFileId: null,
      proofPath: '',
      proofKey: '',
      proofError: '',
      proofRequestId: '',
    })
  },

  onPreviewProof() {
    if (this.data.proofPath === '') return
    wx.previewImage({ urls: [this.data.proofPath], current: this.data.proofPath })
  },

  copyProofRequestId() {
    if (this.data.proofRequestId === '') return
    wx.setClipboardData({ data: this.data.proofRequestId })
  },

  onQtyInput(event: DatasetEvent<{ index: number }>) {
    const index = event.currentTarget.dataset.index
    const raw = event.detail.value
    const items = this.data.items.slice()
    const current = items[index]
    if (current === undefined) return
    const parsed = parseNonNegativeInt(raw)
    if (parsed === null) {
      items[index] = { ...current, qty_input: raw, error: '请输入非负整数' }
      this.setData({ items })
      return
    }
    items[index] = { ...current, qty_input: raw, qty_received: parsed, error: '' }
    this.setData({ items })
    void this.preview()
  },

  onRecoveryInput(event: DatasetEvent<{ index: number }>) {
    if (!this.data.isCod) return
    const index = event.currentTarget.dataset.index
    const raw = event.detail.value
    const recovery = this.data.recovery.slice()
    const current = recovery[index]
    if (current === undefined) return
    const parsed = parseNonNegativeInt(raw)
    if (parsed === null) {
      recovery[index] = { ...current, qty_input: raw, error: '请输入非负整数' }
      this.setData({ recovery })
      return
    }
    recovery[index] = { ...current, qty_input: raw, qty: parsed, error: '' }
    this.setData({ recovery })
    this.recalcRecovery(this.data.receivableCent, recovery)
  },

  onActualInput(event: InputEvent) {
    this.setData({ actualCollectedInput: event.detail.value })
  },

  onPayChannelChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    const index = Number(event.detail.value)
    const channel = PAY_CHANNELS[index]
    if (channel === undefined) return
    this.setData({ payChannelIndex: index, payChannelLabel: channel.label })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.loadDetail()
  },

  async onSubmit() {
    if (this.data.loading || !this.data.detailLoaded) return
    if (this.data.submitting || !this.data.canSign || this.data.result !== null) return
    if (this.data.uploadingProof) {
      this.setData({ errorMessage: '签收凭证上传中，请稍候' })
      return
    }
    if (this.data.proofPath !== '' && this.data.proofFileId === null) {
      this.setData({ errorMessage: '签收凭证尚未上传成功，请重试上传或移除后再提交' })
      return
    }
    // 点击即禁用，避免重复提交。
    this.setData({ submitting: true, errorMessage: '', requestId: '', fieldErrors: [] })

    if (
      this.data.items.some((item) => item.error !== '') ||
      this.data.recovery.some((item) => item.error !== '')
    ) {
      this.setData({ submitting: false, errorMessage: '请先修正标红的数量' })
      return
    }
    const signerName = this.data.signerName.trim()
    if (signerName === '') {
      this.setData({
        submitting: false,
        errorMessage: '请填写签收人',
        fieldErrors: [{ field: 'signer_name', reason: '签收人不能为空' }],
      })
      return
    }
    let actualCent = 0
    if (this.data.isCod) {
      try {
        actualCent = yuanToFen(this.data.actualCollectedInput)
      } catch (error) {
        const reason = error instanceof Error ? error.message : String(error)
        this.setData({
          submitting: false,
          errorMessage: reason,
          fieldErrors: [{ field: 'actual_collected_cent', reason }],
        })
        return
      }
    }
    const recoveryItems = this.data.isCod
      ? this.data.recovery
          .filter((item) => item.qty > 0)
          .map((item) => ({ recovery_product_id: item.recovery_product_id, qty: item.qty }))
      : []
    const channel = PAY_CHANNELS[this.data.payChannelIndex]
    const payChannel = this.data.isCod && actualCent > 0 && channel !== undefined ? channel.value : null
    const key = this.data.signKey !== '' ? this.data.signKey : newIdempotencyKey('sign')
    this.setData({ signKey: key })

    try {
      const result = await signTask(
        this.data.taskNo,
        {
          signer_name: signerName,
          items: this.data.items.map((item) => ({
            order_item_id: item.order_item_id,
            qty_received: item.qty_received,
          })),
          recovery_items: recoveryItems,
          actual_collected_cent: actualCent,
          pay_channel: payChannel,
          proof_file_id: this.data.proofFileId,
        },
        key,
      )
      this.setData({
        submitting: false,
        signKey: '',
        result: {
          order_no: result.order_no,
          courier_fee_text:
            result.courier_fee_cent === null ? '—' : `¥${fenToYuan(result.courier_fee_cent)}`,
          recovery_text: `¥${fenToYuan(result.recovery_cent)}`,
          actual_text: `¥${fenToYuan(result.actual_collected_cent)}`,
          shortage_inbound_no:
            result.shortage_inbound_no === null ? '' : result.shortage_inbound_no,
          billable_text: result.billable_qty
            .map((line) => `#${line.order_item_id} × ${line.qty}`)
            .join('、'),
        },
      })
      wx.showToast({ title: '签收成功', icon: 'success' })
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (isApiError(error) && error.status === 409) {
        const current = error.current_status === undefined ? '' : error.current_status
        const allowed = error.allowed_actions === undefined ? [] : error.allowed_actions
        const retryable = allowed.indexOf('sign') >= 0
        this.setData({
          submitting: false,
          signKey: '',
          previewError: retryable
            ? '状态已刷新，请重新试算'
            : `任务状态已变为「${deliveryTaskStatusText(current)}」`,
        })
        wx.showToast({
          title: retryable ? '状态已刷新，请重试' : `任务状态已变为「${deliveryTaskStatusText(current)}」`,
          icon: 'none',
        })
        void this.loadDetail()
        return
      }
      if (isApiError(error) && error.status === 422) {
        const details = error.details === undefined ? [] : error.details
        const items = this.data.items.slice()
        const recovery = this.data.recovery.slice()
        details.forEach((detail) => {
          const itemMatch = /^items\[(\d+)\]\.qty_received$/.exec(detail.field)
          if (itemMatch !== null) {
            const index = Number(itemMatch[1])
            const target = items[index]
            if (target !== undefined) items[index] = { ...target, error: detail.reason }
            return
          }
          const recoveryMatch = /^recovery_items\[(\d+)\]/.exec(detail.field)
          if (recoveryMatch !== null) {
            const index = Number(recoveryMatch[1])
            const target = recovery[index]
            if (target !== undefined) recovery[index] = { ...target, error: detail.reason }
          }
        })
        const message = details.length > 0 ? details[0].reason : error.message
        this.setData({
          submitting: false,
          signKey: '',
          items,
          recovery,
          errorMessage: message,
          requestId: error.request_id,
          fieldErrors: details,
        })
        return
      }
      if (isApiError(error) && error.status === 403) {
        // 业务 403：留在页面提示并刷新任务数据（不登出）。
        this.setData({
          submitting: false,
          signKey: '',
          errorMessage: error.message,
          requestId: error.request_id,
        })
        void this.loadDetail(true)
        return
      }
      // 网络/5xx：保留幂等键，重试复用同一把键。
      this.setData({ submitting: false })
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
    }
  },

  goFees() {
    wx.redirectTo({ url: '/packages/delivery/pages/fees/index' })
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
