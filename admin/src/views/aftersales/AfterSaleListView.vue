<script setup lang="ts">
/**
 * 售后与退款页：售后单（审核 / 登记实收 / 发起退款 / 退款并关单）与退款单（查单 / 线下确认 / 重试）。
 *
 * 动作按「授权项 + 状态动作闭集」双判定（见 `afterSales.ts`），后端仍是唯一判定：
 * 403 只提示无权限，409 读顶层 `current_status` / `allowed_actions` 后刷新。
 *
 * M4-09 复评 P1-1：上下文 `allowed_actions` 含 `refund-and-close` 时必须给「退款并关单」入口
 * （订单页跳转带入，或任一动作 409 顶层给出）；上下文显式不含该动作时不渲染。
 */
import { computed, inject, onMounted, reactive, ref } from 'vue'
import { routeLocationKey } from 'vue-router'
import { ElMessage } from 'element-plus'

import PageHeader from '@/components/layout/PageHeader.vue'
import AttachmentField from '@/components/m4/AttachmentField.vue'
import { useQueryTab } from '@/composables/useQueryTab'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { fetchAdminCustomers, fetchOrderDetail } from '@/api/endpoints'
import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  REFUND_AND_CLOSE_ACTION,
  confirmOfflineRefund,
  createAfterSale,
  downloadAttachment,
  fetchAdminAfterSales,
  fetchAdminRefunds,
  fetchAfterSaleDetail,
  fetchRefundDetail,
  initiateRefund,
  queryRefund,
  receiveAfterSale,
  refundAndCloseOrder,
  retryRefund,
  reviewAfterSale,
  uploadAttachment,
} from '@/api/m4'
import type {
  AfterSale,
  AfterSaleKind,
  InitiateRefundBody,
  ReceiveAfterSaleBody,
  Refund,
} from '@/api/m4'
import type { CustomerSummary, OrderDetail } from '@/api/types'
import { hasPermission, useSession } from '@/stores/session'
import { saveBlob } from '@/utils/download'
import { yuanToFen } from '@/utils/money'
import { describeActionError, money } from '@/views/m4/common'
import type { ActionFailure } from '@/views/m4/common'
import {
  afterSaleActionEnabled,
  afterSaleEmptyText,
  afterSaleKindLabel,
  afterSaleProofFileIds,
  afterSaleStatusLabel,
  afterSaleTotalRefundCent,
  buildProxyCreatePayload,
  canReviewAfterSale,
  describeAfterSaleError,
  describeProofDownloadError,
  describeProxyCreateError,
  describeRefundError,
  emptyProxyFieldErrors,
  proxyCustomerFallbackHint,
  proxyFieldErrorsFromDetails,
  proxyOrderLinesFromOrder,
  refundActionEnabled,
  refundAndCloseContext,
  refundAndCloseEntryEnabled,
  refundAndCloseHintText,
  refundChannelLabel,
  refundEmptyText,
  refundStatusLabel,
} from './afterSales'
import type { ProxyFieldErrorState, ProxyOrderLine } from './afterSales'

const PAGE_SIZE = 20

const skeletonColumns = [
  { span: 170, bar: 72 },
  { span: 170, bar: 70 },
  { span: 140, bar: 78 },
  { span: 100, bar: 52 },
  { span: 110, bar: 56 },
  { span: 110, bar: 54 },
  { span: 90, bar: 46 },
  { span: 170, bar: 68 },
  { span: 240, bar: 48 },
]

const refundSkeletonColumns = [
  { span: 170, bar: 72 },
  { span: 170, bar: 70 },
  { span: 110, bar: 54 },
  { span: 110, bar: 54 },
  { span: 120, bar: 56 },
  { span: 90, bar: 46 },
  { span: 140, bar: 68 },
  { span: 240, bar: 48 },
]

const detailSkeletonColumns = [
  { span: 200, bar: 72 },
  { span: 180, bar: 64 },
  { span: 160, bar: 58 },
]
const { state } = useSession()
/** 路由查询（订单页带 `action=refund-and-close` 跳入时用；无路由环境为 null）。 */
const route = inject(routeLocationKey, null)

const AFTERSALE_TAB_KEYS = ['after-sales', 'refunds'] as const
const activeTab = useQueryTab<'after-sales' | 'refunds'>(AFTERSALE_TAB_KEYS, 'after-sales')
const filters = reactive({ status: '', orderNo: '' })
const hasActiveFilters = computed(() => Boolean(filters.status || filters.orderNo.trim()))
const page = ref(1)
const total = ref(0)
const items = ref<AfterSale[]>([])
const loading = ref(false)
const forbiddenText = ref('')
const errorText = ref('')

const refunds = ref<Refund[]>([])
const refundPage = ref(1)
const refundTotal = ref(0)
const refundLoading = ref(false)
const refundForbidden = ref('')
const refundError = ref('')

const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<AfterSale | null>(null)
const reviewReason = ref('')

const refundDetailVisible = ref(false)
const refundDetailLoading = ref(false)
const refundDetail = ref<Refund | null>(null)

interface ReceiveLine {
  key: number
  orderItemId: number
  productName: string
  qty: number
  receivedQty: string
  restockQty: string
  damageQty: string
}

const receiveVisible = ref(false)
const receiveTarget = ref('')
const receiveForm = reactive({ warehouseId: '', remark: '' })
const receiveLines = ref<ReceiveLine[]>([])

const refundVisible = ref(false)
const refundTarget = ref('')
const refundForm = reactive({
  channel: 'offline',
  amountYuan: '',
  refundPerson: '',
  payee: '',
  voucherFileId: '',
  offlinePaidDate: '',
  remark: '',
})

const closeVisible = ref(false)
const closeForm = reactive({
  orderNo: '',
  refundPerson: '',
  payee: '',
  voucherFileId: '',
  offlinePaidDate: '',
  remark: '',
})

// 代客发起（U129）
const PROOF_MIMES = ['application/pdf', 'image/png', 'image/jpeg']
const PROOF_ACCEPT = PROOF_MIMES.join(',')
const proxyVisible = ref(false)
const proxySubmitting = ref(false)
const proxyProofUploading = ref(false)
const proxyOrderLoading = ref(false)
const proxyError = ref('')
const proxySubmitKey = ref('')
const proxyCustomers = ref<CustomerSummary[]>([])
const proxyCustomerHint = ref('')
const proxyOrder = ref<OrderDetail | null>(null)
const proxyLines = ref<ProxyOrderLine[]>([])
const proxyForm = reactive({
  actingCustomerId: '',
  orderNo: '',
  kind: 'refund_only' as AfterSaleKind,
  reason: '',
  description: '',
  // 后台代客发起缺省按「客诉代发起」落库（U129）；取消勾选时显式传 is_complaint=false。
  isComplaint: true,
  proofFileIds: [] as number[],
})
const proxyErrors = reactive<ProxyFieldErrorState>(emptyProxyFieldErrors())

const detailProofIds = computed<number[]>(() => afterSaleProofFileIds(detail.value))

const canManage = () => hasPermission('after_sale.manage')
const canReceive = () => hasPermission('after_sale.receive')
const canExecuteRefund = () => hasPermission('refund.execute')
const costVisible = () => state.me?.can_view_cost === true && hasPermission('cost.view')

/**
 * 订单维度动作上下文：`null` = 尚无上下文（按授权项给入口），数组 = 以后端顶层动作为准。
 */
const orderActions = ref<string[] | null>(null)
const refundAndCloseHint = ref('')

function noteFailure(failure: ActionFailure, orderDimension = false): void {
  if (failure.kind !== 'conflict') return
  const context = refundAndCloseContext(failure.allowedActions, orderDimension)
  if (!context) return
  orderActions.value = context
  refundAndCloseHint.value = context.includes(REFUND_AND_CLOSE_ACTION)
    ? refundAndCloseHintText()
    : ''
}

/** 列表里有行的 `allowed_actions` 含 `refund-and-close` 时，页面级入口同样必须给出。 */
const rowActionsHit = computed<string[] | undefined>(() =>
  items.value.some((row) => (row.allowed_actions ?? []).includes(REFUND_AND_CLOSE_ACTION))
    ? [REFUND_AND_CLOSE_ACTION]
    : undefined,
)

/**
 * 「退款并关单」入口是否渲染：授权项 + 上下文。
 *
 * 行 / 详情动作集含该动作时必须给入口；订单维度上下文（409 顶层 / 跳转带入）显式不含时不渲染。
 */
function refundAndCloseVisible(rowActions?: string[]): boolean {
  if (!canExecuteRefund()) return false
  if ((rowActions ?? []).includes(REFUND_AND_CLOSE_ACTION)) return true
  return refundAndCloseEntryEnabled(orderActions.value, true)
}

let lineKey = 0

function formatTime(value: string | null): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

function positiveInt(raw: string): number | undefined {
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

function requireInt(raw: string, label: string): number {
  const value = positiveInt(raw.trim())
  if (value === undefined) throw new Error(`${label}必须为正整数`)
  return value
}

function requireCount(raw: string, label: string): number {
  const value = Number(raw.trim())
  if (!Number.isInteger(value) || value < 0) throw new Error(`${label}必须为非负整数`)
  return value
}

function requireText(raw: string, label: string): string {
  const value = raw.trim()
  if (!value) throw new Error(`${label}必填`)
  return value
}

function optionalYuan(raw: string, label: string): number | undefined {
  if (raw.trim() === '') return undefined
  try {
    return yuanToFen(raw)
  } catch {
    throw new Error(`${label}格式须为 元.角分（最多两位小数）`)
  }
}

function errorOf(caught: unknown): string {
  return caught instanceof Error ? caught.message : '表单填写有误'
}

// ---------------------------------------------------------------- 举证附件 / 代客发起

async function downloadProof(fileId: number): Promise<void> {
  try {
    const file = await downloadAttachment(fileId)
    saveBlob(file.blob, file.fileName)
    ElMessage.success(`附件 #${fileId} 下载已开始`)
  } catch (caught) {
    ElMessage.warning(describeProofDownloadError(caught).message)
  }
}

async function loadProxyCustomers(): Promise<void> {
  try {
    const data = await fetchAdminCustomers({ status: 'approved', page: 1, page_size: 100 })
    proxyCustomers.value = data.items
    proxyCustomerHint.value = data.items.length === 0 ? proxyCustomerFallbackHint() : ''
  } catch {
    proxyCustomers.value = []
    proxyCustomerHint.value = proxyCustomerFallbackHint()
  }
}

function openProxyCreate(): void {
  proxyForm.actingCustomerId = ''
  proxyForm.orderNo = ''
  proxyForm.kind = 'refund_only'
  proxyForm.reason = ''
  proxyForm.description = ''
  proxyForm.isComplaint = true
  proxyForm.proofFileIds = []
  proxyOrder.value = null
  proxyLines.value = []
  proxyError.value = ''
  proxySubmitKey.value = ''
  proxyCustomerHint.value = ''
  proxyCustomers.value = []
  Object.assign(proxyErrors, emptyProxyFieldErrors())
  proxyVisible.value = true
  void loadProxyCustomers()
}

function resetProxyOrder(value: unknown): void {
  const text = typeof value === 'string' ? value.trim() : ''
  if (proxyOrder.value && proxyOrder.value.order_no !== text) {
    proxyOrder.value = null
    proxyLines.value = []
  }
}

async function loadProxyOrder(): Promise<void> {
  const orderNo = proxyForm.orderNo.trim()
  if (!orderNo) {
    ElMessage.warning('请先输入订单号')
    return
  }
  proxyOrderLoading.value = true
  proxyError.value = ''
  proxyErrors.orderNo = ''
  try {
    const order = await fetchOrderDetail(orderNo)
    proxyOrder.value = order
    proxyLines.value = proxyOrderLinesFromOrder(order)
    proxySubmitKey.value = ''
  } catch (caught) {
    const failure = describeProxyCreateError(caught)
    proxyOrder.value = null
    proxyLines.value = []
    ElMessage.warning(failure.message)
  } finally {
    proxyOrderLoading.value = false
  }
}

async function onProxyProofPick(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement
  const files = Array.from(input.files ?? [])
  if (files.length === 0) return
  proxyProofUploading.value = true
  proxyErrors.proof = ''
  try {
    for (const file of files) {
      if (!PROOF_MIMES.includes(file.type)) {
        proxyErrors.proof = '附件只支持 PDF / PNG / JPEG'
        continue
      }
      const created = await uploadAttachment(file, file.type, newIdempotencyKey('file-upload'))
      proxyForm.proofFileIds.push(created.id)
    }
  } catch (caught) {
    proxyErrors.proof = describeActionError(caught, '无附件上传权限').message
    ElMessage.warning(proxyErrors.proof)
  } finally {
    proxyProofUploading.value = false
    input.value = ''
  }
}

function removeProxyProof(index: number): void {
  proxyForm.proofFileIds.splice(index, 1)
}

async function submitProxyCreate(): Promise<void> {
  if (proxySubmitting.value) return
  const orderNo = proxyForm.orderNo.trim()
  if (!orderNo) {
    proxyError.value = '请先输入订单号'
    ElMessage.warning(proxyError.value)
    return
  }
  if (!proxyOrder.value || proxyOrder.value.order_no !== orderNo) {
    proxyError.value = '请先点击「加载订单」核对订单行后再提交'
    ElMessage.warning(proxyError.value)
    return
  }
  const built = buildProxyCreatePayload({
    actingCustomerId: proxyForm.actingCustomerId,
    orderNo,
    kind: proxyForm.kind,
    reason: proxyForm.reason,
    description: proxyForm.description,
    isComplaint: proxyForm.isComplaint,
    proofFileIds: [...proxyForm.proofFileIds],
    lines: proxyLines.value,
  })
  Object.assign(proxyErrors, proxyFieldErrorsFromDetails(built.issues, built.lineIndexes))
  if (built.issues.length > 0 || built.body === null || built.actingCustomerId === null) {
    proxyError.value = built.issues.length > 0 ? built.issues[0].reason : '表单填写有误'
    ElMessage.warning(proxyError.value)
    return
  }
  proxyError.value = ''
  const key = proxySubmitKey.value || newIdempotencyKey('after-sale-create')
  proxySubmitKey.value = key
  proxySubmitting.value = true
  try {
    const created = await createAfterSale(
      proxyOrder.value.order_no,
      built.body,
      built.actingCustomerId,
      key,
    )
    ElMessage.success('售后已提交')
    proxySubmitKey.value = ''
    proxyVisible.value = false
    await load()
    await openDetail(created)
  } catch (caught) {
    const failure = describeProxyCreateError(caught)
    noteFailure(failure)
    ElMessage.warning(failure.message)
    if (caught instanceof ApiError && caught.status === 422) {
      Object.assign(proxyErrors, proxyFieldErrorsFromDetails(caught.details, built.lineIndexes))
      proxyError.value = failure.message
      return
    }
    if (caught instanceof ApiError && caught.status === 403) {
      proxyError.value = failure.message
      return
    }
    if (failure.refresh) {
      proxyVisible.value = false
      await load()
      return
    }
    proxyError.value = failure.message
  } finally {
    proxySubmitting.value = false
  }
}

// ---------------------------------------------------------------- 列表

async function load(): Promise<void> {
  loading.value = true
  forbiddenText.value = ''
  errorText.value = ''
  try {
    const data = await fetchAdminAfterSales({
      status: filters.status || undefined,
      order_no: filters.orderNo.trim() || undefined,
      page: page.value,
      page_size: PAGE_SIZE,
    })
    items.value = data.items
    total.value = data.page.total
  } catch (caught) {
    const failure = describeAfterSaleError(caught)
    noteFailure(failure)
    items.value = []
    total.value = 0
    if (failure.kind === 'forbidden') {
      forbiddenText.value = failure.message
    } else if (caught instanceof ApiError) {
      errorText.value = `${failure.message}（request_id：${caught.requestId}）`
    } else {
      errorText.value = failure.message
    }
  } finally {
    loading.value = false
  }
}

async function loadRefunds(): Promise<void> {
  refundLoading.value = true
  refundForbidden.value = ''
  refundError.value = ''
  try {
    const data = await fetchAdminRefunds({
      status: filters.status || undefined,
      order_no: filters.orderNo.trim() || undefined,
      page: refundPage.value,
      page_size: PAGE_SIZE,
    })
    refunds.value = data.items
    refundTotal.value = data.page.total
  } catch (caught) {
    const failure = describeRefundError(caught)
    noteFailure(failure)
    refunds.value = []
    refundTotal.value = 0
    if (failure.kind === 'forbidden') {
      refundForbidden.value = failure.message
    } else if (caught instanceof ApiError) {
      refundError.value = `${failure.message}（request_id：${caught.requestId}）`
    } else {
      refundError.value = failure.message
    }
  } finally {
    refundLoading.value = false
  }
}

async function search(): Promise<void> {
  page.value = 1
  refundPage.value = 1
  await Promise.all([load(), loadRefunds()])
}

async function resetFilters(): Promise<void> {
  filters.status = ''
  filters.orderNo = ''
  await search()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

async function changeRefundPage(next: number): Promise<void> {
  refundPage.value = next
  await loadRefunds()
}

// ---------------------------------------------------------------- 售后单

async function openDetail(row: AfterSale): Promise<void> {
  detailVisible.value = true
  detailLoading.value = true
  detail.value = null
  try {
    detail.value = await fetchAfterSaleDetail(row.after_sale_no)
  } catch (caught) {
    const failure = describeAfterSaleError(caught)
    noteFailure(failure)
    ElMessage.warning(failure.message)
    detailVisible.value = false
  } finally {
    detailLoading.value = false
  }
}

async function review(row: AfterSale, decision: 'approve' | 'reject'): Promise<void> {
  if (decision === 'reject' && !reviewReason.value.trim()) {
    ElMessage.warning('驳回必须填写理由')
    return
  }
  try {
    await reviewAfterSale(
      row.after_sale_no,
      decision,
      decision === 'reject' ? reviewReason.value.trim() : null,
      newIdempotencyKey('as-review'),
    )
    ElMessage.success(decision === 'approve' ? '已审核通过' : '已驳回')
    reviewReason.value = ''
    detailVisible.value = false
    await load()
  } catch (caught) {
    const failure = describeAfterSaleError(caught)
    noteFailure(failure)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      await load()
      detailVisible.value = false
    }
  }
}

async function openReceive(row: AfterSale): Promise<void> {
  receiveTarget.value = row.after_sale_no
  receiveForm.warehouseId = ''
  receiveForm.remark = ''
  receiveLines.value = []
  receiveVisible.value = true
  try {
    const record = await fetchAfterSaleDetail(row.after_sale_no)
    lineKey = 0
    receiveLines.value = record.items.map((item) => {
      lineKey += 1
      return {
        key: lineKey,
        orderItemId: item.order_item_id,
        productName: item.product_name,
        qty: item.qty,
        receivedQty: String(item.received_qty > 0 ? item.received_qty : item.qty),
        restockQty: String(item.restock_qty > 0 ? item.restock_qty : item.qty),
        damageQty: String(item.damage_qty),
      }
    })
  } catch (caught) {
    const failure = describeAfterSaleError(caught)
    noteFailure(failure)
    ElMessage.warning(failure.message)
    receiveVisible.value = false
  }
}

async function submitReceive(): Promise<void> {
  let body: ReceiveAfterSaleBody
  try {
    if (receiveLines.value.length === 0) throw new Error('至少需要一行实收登记')
    body = {
      warehouse_id: requireInt(receiveForm.warehouseId, '仓库 id'),
      remark: receiveForm.remark,
      items: receiveLines.value.map((line) => ({
        order_item_id: line.orderItemId,
        received_qty: requireCount(line.receivedQty, '实收数量'),
        restock_qty: requireCount(line.restockQty, '可回库数量'),
        damage_qty: requireCount(line.damageQty, '破损数量'),
      })),
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  const afterSaleNo = receiveTarget.value
  try {
    await receiveAfterSale(afterSaleNo, body, newIdempotencyKey('as-receive'))
    ElMessage.success('实收已登记')
    receiveVisible.value = false
    await load()
  } catch (caught) {
    const failure = describeAfterSaleError(caught)
    noteFailure(failure)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      receiveVisible.value = false
      await load()
    }
  }
}

function openRefund(row: AfterSale): void {
  refundTarget.value = row.after_sale_no
  refundForm.channel = 'offline'
  refundForm.amountYuan = ''
  refundForm.refundPerson = ''
  refundForm.payee = ''
  refundForm.voucherFileId = ''
  refundForm.offlinePaidDate = ''
  refundForm.remark = ''
  refundVisible.value = true
}

async function submitRefund(): Promise<void> {
  let body: InitiateRefundBody
  try {
    const voucher = refundForm.voucherFileId.trim()
    body = {
      channel: refundForm.channel === 'wechat' ? 'wechat' : 'offline',
      amount_cent: optionalYuan(refundForm.amountYuan, '退款金额'),
      remark: refundForm.remark,
    }
    if (refundForm.channel === 'offline') {
      body.refund_person = requireText(refundForm.refundPerson, '退款人')
      body.payee = requireText(refundForm.payee, '收款方')
      body.voucher_file_id = requireInt(voucher, '退款凭证附件 id')
      const paidDate = refundForm.offlinePaidDate.trim()
      if (paidDate) body.offline_paid_date = paidDate
    } else if (voucher) {
      body.voucher_file_id = requireInt(voucher, '退款凭证附件 id')
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  const afterSaleNo = refundTarget.value
  try {
    await initiateRefund(afterSaleNo, body, newIdempotencyKey('refund-create'))
    ElMessage.success('退款已发起')
    refundVisible.value = false
    await Promise.all([load(), loadRefunds()])
  } catch (caught) {
    const failure = describeRefundError(caught)
    noteFailure(failure)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      refundVisible.value = false
      await Promise.all([load(), loadRefunds()])
    }
  }
}

function openRefundAndClose(orderNo = ''): void {
  closeForm.orderNo = orderNo
  closeForm.refundPerson = ''
  closeForm.payee = ''
  closeForm.voucherFileId = ''
  closeForm.offlinePaidDate = ''
  closeForm.remark = ''
  closeVisible.value = true
}

async function submitRefundAndClose(): Promise<void> {
  let orderNo: string
  let body: {
    refund_person: string
    payee: string
    voucher_file_id: number
    offline_paid_date?: string
    remark?: string
  }
  try {
    orderNo = requireText(closeForm.orderNo, '订单号')
    const paidDate = closeForm.offlinePaidDate.trim()
    body = {
      refund_person: requireText(closeForm.refundPerson, '退款人'),
      payee: requireText(closeForm.payee, '收款方'),
      voucher_file_id: requireInt(closeForm.voucherFileId, '退款凭证附件 id'),
      remark: closeForm.remark,
    }
    if (paidDate) body.offline_paid_date = paidDate
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  try {
    const result = await refundAndCloseOrder(orderNo, body, newIdempotencyKey('refund-close'))
    ElMessage.success(`订单已关闭（退款 ${money(result.refunded_cent)}）`)
    closeVisible.value = false
    // 订单已整单关闭：上下文不再含本动作，入口随之隐藏。
    orderActions.value = []
    refundAndCloseHint.value = ''
    await Promise.all([load(), loadRefunds()])
  } catch (caught) {
    const failure = describeRefundError(caught)
    noteFailure(failure, true)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      closeVisible.value = false
      await Promise.all([load(), loadRefunds()])
    }
  }
}

// ---------------------------------------------------------------- 退款单

async function runRefundAction(
  row: Refund,
  action: 'query_refund' | 'confirm_refund' | 'retry_refund',
): Promise<void> {
  try {
    if (action === 'query_refund') {
      await queryRefund(row.refund_no, newIdempotencyKey('refund-query'))
      ElMessage.success('查单已收敛')
    } else if (action === 'confirm_refund') {
      await confirmOfflineRefund(row.refund_no, newIdempotencyKey('refund-confirm'))
      ElMessage.success('线下退款已确认')
    } else {
      await retryRefund(row.refund_no, newIdempotencyKey('refund-retry'))
      ElMessage.success('已生成重试退款单')
    }
    await loadRefunds()
  } catch (caught) {
    const failure = describeRefundError(caught)
    noteFailure(failure)
    ElMessage.warning(failure.message)
    if (failure.refresh) await loadRefunds()
  }
}

async function openRefundDetail(row: Refund): Promise<void> {
  refundDetailVisible.value = true
  refundDetailLoading.value = true
  refundDetail.value = null
  try {
    refundDetail.value = await fetchRefundDetail(row.refund_no)
  } catch (caught) {
    const failure = describeRefundError(caught)
    noteFailure(failure)
    ElMessage.warning(failure.message)
    refundDetailVisible.value = false
  } finally {
    refundDetailLoading.value = false
  }
}

onMounted(async () => {
  // 订单页带 `action=refund-and-close` 跳入：上下文已含该动作，直接给入口并预填订单号。
  const query = route?.query ?? {}
  const orderNo = typeof query.order_no === 'string' ? query.order_no : ''
  const action = typeof query.action === 'string' ? query.action : ''
  if (orderNo && action === REFUND_AND_CLOSE_ACTION) {
    orderActions.value = [REFUND_AND_CLOSE_ACTION]
    refundAndCloseHint.value = refundAndCloseHintText()
    openRefundAndClose(orderNo)
  }
  await search()
})
</script>

<template>
  <div class="m4-page">
    <PageHeader
      title="售后与退款"
      description="售后单审核、登记实收、发起退款与退款单查询；动作由授权项与后端动作集双判定"
    />

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
        <el-form :model="filters" inline>
          <el-form-item label="订单号">
            <el-input v-model="filters.orderNo" clearable placeholder="订单号" style="width: 180px" />
          </el-form-item>
          <el-form-item label="状态">
            <el-input v-model="filters.status" clearable placeholder="如 pending_review" style="width: 170px" />
          </el-form-item>
          <el-form-item>
            <el-button type="primary" :loading="loading" @click="search">查询</el-button>
            <el-button @click="resetFilters">清空筛选</el-button>
            <el-button
              v-if="canManage()"
              type="success"
              data-test="open-proxy-create"
              @click="openProxyCreate"
            >
              代客发起
            </el-button>
            <el-button
              v-if="refundAndCloseVisible(rowActionsHit)"
              type="warning"
              data-test="open-refund-and-close"
              @click="openRefundAndClose()"
            >
              退款并关单
            </el-button>
          </el-form-item>
        </el-form>
      </div>

      <div class="blockhead">
        <span class="blockhead__title">{{ activeTab === 'after-sales' ? '售后单' : '退款单' }}</span>
        <span class="blockhead__hint">
          {{ activeTab === 'after-sales' ? '通过 / 驳回 / 登记实收 / 发起退款' : '查单收敛 / 线下确认 / 重试' }}
        </span>
      </div>

      <el-alert
        v-if="refundAndCloseHint"
        type="warning"
        :closable="false"
        show-icon
        :title="refundAndCloseHint"
        data-test="refund-and-close-hint"
      />

      <template v-if="activeTab === 'after-sales'">
          <TableSkeleton v-if="loading && items.length === 0" :rows="8" :columns="skeletonColumns" />
          <el-alert v-else-if="forbiddenText" type="error" :closable="false" show-icon :title="forbiddenText" />
          <el-alert v-else-if="errorText" type="error" :closable="false" show-icon :title="errorText" />
          <el-empty v-else-if="items.length === 0">
            <template #description>
              <p>{{ hasActiveFilters ? afterSaleEmptyText() : '还没有售后单' }}</p>
              <p class="el-empty__desc">
                {{
                  hasActiveFilters
                    ? '试试调整售后状态或订单号后再查询'
                    : '客户提交售后申请后会显示在这里'
                }}
              </p>
            </template>
            <el-button v-if="hasActiveFilters" type="primary" @click="resetFilters">清空筛选</el-button>
            <el-button v-else type="primary" :loading="loading" @click="load">刷新</el-button>
          </el-empty>
          <template v-else>
            <el-table :data="items" v-loading="loading" row-key="after_sale_no" data-test="after-sales-table">
              <el-table-column prop="after_sale_no" label="售后单号" width="170" />
              <el-table-column prop="order_no" label="订单号" width="170" />
              <el-table-column label="客户" min-width="140" show-overflow-tooltip>
                <template #default="{ row }">{{ row.company_name ?? '—' }}</template>
              </el-table-column>
              <el-table-column label="类型" width="100">
                <template #default="{ row }">{{ afterSaleKindLabel(row.kind) }}</template>
              </el-table-column>
              <el-table-column label="状态" width="110">
                <template #default="{ row }">
                  <el-tag size="small" disable-transitions>{{ afterSaleStatusLabel(row.status) }}</el-tag>
                </template>
              </el-table-column>
              <el-table-column label="退款额" width="110" align="right">
                <template #default="{ row }">{{ money(afterSaleTotalRefundCent(row)) }}</template>
              </el-table-column>
              <el-table-column label="实收不符" width="90">
                <template #default="{ row }">{{ row.received_mismatch ? '是' : '否' }}</template>
              </el-table-column>
              <el-table-column label="创建时间" width="170">
                <template #default="{ row }">{{ formatTime(row.created_at) }}</template>
              </el-table-column>
              <el-table-column label="操作" width="280" fixed="right">
                <template #default="{ row }">
                  <el-button link type="primary" size="small" data-test="open-detail" @click="openDetail(row)">
                    详情
                  </el-button>
                  <el-button
                    v-if="canReviewAfterSale(row, canManage())"
                    link
                    type="success"
                    size="small"
                    data-test="approve-after-sale"
                    @click="review(row, 'approve')"
                  >
                    通过
                  </el-button>
                  <el-button
                    v-if="canReviewAfterSale(row, canManage())"
                    link
                    type="danger"
                    size="small"
                    data-test="reject-after-sale"
                    @click="review(row, 'reject')"
                  >
                    驳回
                  </el-button>
                  <el-button
                    v-if="afterSaleActionEnabled(row, 'receive_goods', canReceive())"
                    link
                    type="primary"
                    size="small"
                    data-test="receive-after-sale"
                    @click="openReceive(row)"
                  >
                    登记实收
                  </el-button>
                  <el-button
                    v-if="afterSaleActionEnabled(row, 'initiate_refund', canExecuteRefund())"
                    link
                    type="warning"
                    size="small"
                    data-test="refund-after-sale"
                    @click="openRefund(row)"
                  >
                    发起退款
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
            <div class="list-pager">
              <el-pagination
                :current-page="page"
                :page-size="PAGE_SIZE"
                :total="total"
                layout="total, prev, pager, next"
                @current-change="changePage"
              />
            </div>
          </template>
      </template>

      <template v-else>
          <TableSkeleton v-if="refundLoading && refunds.length === 0" :rows="8" :columns="refundSkeletonColumns" />
          <el-alert v-else-if="refundForbidden" type="error" :closable="false" show-icon :title="refundForbidden" />
          <el-alert v-else-if="refundError" type="error" :closable="false" show-icon :title="refundError" />
          <el-empty v-else-if="refunds.length === 0">
            <template #description>
              <p>{{ hasActiveFilters ? refundEmptyText() : '还没有退款单' }}</p>
              <p class="el-empty__desc">
                {{
                  hasActiveFilters
                    ? '试试调整退款状态或订单号后再查询'
                    : '售后审核通过并发起退款后会显示在这里'
                }}
              </p>
            </template>
            <el-button v-if="hasActiveFilters" type="primary" @click="resetFilters">清空筛选</el-button>
            <el-button v-else type="primary" :loading="refundLoading" @click="loadRefunds">刷新</el-button>
          </el-empty>
          <template v-else>
            <el-table :data="refunds" v-loading="refundLoading" row-key="refund_no" data-test="refunds-table">
              <el-table-column prop="refund_no" label="退款单号" width="170" />
              <el-table-column prop="order_no" label="订单号" width="170" />
              <el-table-column label="渠道" width="110">
                <template #default="{ row }">{{ refundChannelLabel(row.channel) }}</template>
              </el-table-column>
              <el-table-column label="金额" width="110" align="right">
                <template #default="{ row }">{{ money(row.amount_cent) }}</template>
              </el-table-column>
              <el-table-column label="状态" width="120">
                <template #default="{ row }">
                  <el-tag size="small" disable-transitions>{{ refundStatusLabel(row.status) }}</el-tag>
                </template>
              </el-table-column>
              <el-table-column label="尝试次数" width="90" align="right">
                <template #default="{ row }">{{ row.attempt_no }}</template>
              </el-table-column>
              <el-table-column label="失败原因" min-width="140" show-overflow-tooltip>
                <template #default="{ row }">{{ row.fail_reason ?? '—' }}</template>
              </el-table-column>
              <el-table-column label="操作" width="280" fixed="right">
                <template #default="{ row }">
                  <el-button link type="primary" size="small" data-test="open-refund-detail" @click="openRefundDetail(row)">
                    详情
                  </el-button>
                  <el-button
                    v-if="refundActionEnabled(row, 'query_refund', canExecuteRefund())"
                    link
                    type="primary"
                    size="small"
                    data-test="query-refund"
                    @click="runRefundAction(row, 'query_refund')"
                  >
                    查单收敛
                  </el-button>
                  <el-button
                    v-if="refundActionEnabled(row, 'confirm_refund', canExecuteRefund())"
                    link
                    type="success"
                    size="small"
                    data-test="confirm-refund"
                    @click="runRefundAction(row, 'confirm_refund')"
                  >
                    线下确认
                  </el-button>
                  <el-button
                    v-if="refundActionEnabled(row, 'retry_refund', canExecuteRefund())"
                    link
                    type="warning"
                    size="small"
                    data-test="retry-refund"
                    @click="runRefundAction(row, 'retry_refund')"
                  >
                    重试
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
            <div class="list-pager">
              <el-pagination
                :current-page="refundPage"
                :page-size="PAGE_SIZE"
                :total="refundTotal"
                layout="total, prev, pager, next"
                @current-change="changeRefundPage"
              />
            </div>
          </template>
      </template>
    </el-card>

    <!-- 售后单详情 -->
    <el-drawer v-model="detailVisible" title="售后单详情" size="820px">
      <TableSkeleton v-if="detailLoading" :rows="12" :columns="detailSkeletonColumns" />
      <template v-else-if="detail">
        <el-descriptions :column="2" border size="small">
          <el-descriptions-item label="售后单号">{{ detail.after_sale_no }}</el-descriptions-item>
          <el-descriptions-item label="订单号">{{ detail.order_no }}</el-descriptions-item>
          <el-descriptions-item label="类型">{{ afterSaleKindLabel(detail.kind) }}</el-descriptions-item>
          <el-descriptions-item label="状态">{{ afterSaleStatusLabel(detail.status) }}</el-descriptions-item>
          <el-descriptions-item label="发起渠道">{{ detail.initiated_channel }}</el-descriptions-item>
          <el-descriptions-item label="客诉代发起">{{ detail.is_complaint ? '是' : '否' }}</el-descriptions-item>
          <el-descriptions-item label="实收不符">{{ detail.received_mismatch ? '是' : '否' }}</el-descriptions-item>
          <el-descriptions-item label="需核对发票">{{ detail.invoice_check_required ? '是' : '否' }}</el-descriptions-item>
          <el-descriptions-item label="原因" :span="2">{{ detail.reason ?? '—' }}</el-descriptions-item>
          <el-descriptions-item v-if="detail.reject_reason" label="驳回理由" :span="2">
            {{ detail.reject_reason }}
          </el-descriptions-item>
        </el-descriptions>

        <el-table :data="detail.items" size="small" class="detail-items" data-test="detail-items">
          <el-table-column prop="product_name" label="商品" min-width="140" show-overflow-tooltip />
          <el-table-column prop="spec_text" label="规格" width="120" />
          <el-table-column label="申请数量" width="90" align="right">
            <template #default="{ row }">{{ row.qty }} {{ row.unit_name }}</template>
          </el-table-column>
          <el-table-column label="退款额" width="100" align="right">
            <template #default="{ row }">{{ money(row.refund_cent) }}</template>
          </el-table-column>
          <el-table-column label="实收 / 回库 / 破损" width="150" align="right">
            <template #default="{ row }">
              {{ row.received_qty }} / {{ row.restock_qty }} / {{ row.damage_qty }}
            </template>
          </el-table-column>
          <el-table-column v-if="costVisible()" label="回库成本" width="120" align="right">
            <template #default="{ row }">{{ row.restock_unit_cost ?? '—' }}</template>
          </el-table-column>
          <el-table-column v-if="costVisible()" label="回库货值" width="120" align="right">
            <template #default="{ row }">{{ row.restock_value ?? '—' }}</template>
          </el-table-column>
        </el-table>

        <div class="proof-box" data-test="detail-proofs">
          <span class="proof-label">举证附件：</span>
          <template v-if="detailProofIds.length > 0">
            <el-button
              v-for="fileId in detailProofIds"
              :key="fileId"
              link
              type="primary"
              size="small"
              :data-test="`detail-proof-download-${fileId}`"
              @click="downloadProof(fileId)"
            >
              附件 #{{ fileId }} 下载
            </el-button>
          </template>
          <span v-else data-test="detail-proof-empty">无</span>
        </div>

        <div v-if="canReviewAfterSale(detail, canManage())" class="review-box">
          <el-input
            v-model="reviewReason"
            placeholder="驳回理由（驳回必填）"
            clearable
            style="width: 320px"
            data-test="review-reason"
          />
          <el-button type="success" data-test="drawer-approve" @click="review(detail, 'approve')">审核通过</el-button>
          <el-button type="danger" data-test="drawer-reject" @click="review(detail, 'reject')">驳回</el-button>
        </div>

        <div class="review-box">
          <el-button
            v-if="afterSaleActionEnabled(detail, 'receive_goods', canReceive())"
            type="primary"
            data-test="drawer-receive"
            @click="openReceive(detail)"
          >
            登记实收
          </el-button>
          <el-button
            v-if="afterSaleActionEnabled(detail, 'initiate_refund', canExecuteRefund())"
            type="warning"
            data-test="drawer-refund"
            @click="openRefund(detail)"
          >
            发起退款
          </el-button>
          <el-button
            v-if="refundAndCloseVisible(detail.allowed_actions)"
            type="danger"
            data-test="drawer-refund-and-close"
            @click="openRefundAndClose(detail.order_no)"
          >
            退款并关单
          </el-button>
        </div>
      </template>
    </el-drawer>

    <!-- 退款单详情 -->
    <el-drawer v-model="refundDetailVisible" title="退款单详情" size="640px">
      <TableSkeleton v-if="refundDetailLoading" :rows="12" :columns="detailSkeletonColumns" />
      <el-descriptions v-else-if="refundDetail" :column="2" border size="small" data-test="refund-detail">
        <el-descriptions-item label="退款单号">{{ refundDetail.refund_no }}</el-descriptions-item>
        <el-descriptions-item label="订单号">{{ refundDetail.order_no }}</el-descriptions-item>
        <el-descriptions-item label="渠道">{{ refundChannelLabel(refundDetail.channel) }}</el-descriptions-item>
        <el-descriptions-item label="状态">{{ refundStatusLabel(refundDetail.status) }}</el-descriptions-item>
        <el-descriptions-item label="金额">{{ money(refundDetail.amount_cent) }}</el-descriptions-item>
        <el-descriptions-item label="尝试次数">{{ refundDetail.attempt_no }}</el-descriptions-item>
        <el-descriptions-item label="渠道退款单号">{{ refundDetail.out_refund_no }}</el-descriptions-item>
        <el-descriptions-item label="失败原因">{{ refundDetail.fail_reason ?? '—' }}</el-descriptions-item>
        <el-descriptions-item label="退款人">{{ refundDetail.refund_person ?? '—' }}</el-descriptions-item>
        <el-descriptions-item label="收款方">{{ refundDetail.payee ?? '—' }}</el-descriptions-item>
        <el-descriptions-item label="凭证附件 id">{{ refundDetail.voucher_file_id ?? '—' }}</el-descriptions-item>
        <el-descriptions-item label="线下付款日">{{ refundDetail.offline_paid_date ?? '—' }}</el-descriptions-item>
        <el-descriptions-item label="备注" :span="2">{{ refundDetail.remark ?? '—' }}</el-descriptions-item>
      </el-descriptions>
    </el-drawer>

    <!-- 登记实收 -->
    <el-dialog v-model="receiveVisible" title="登记售后实收" width="760px">
      <el-form :model="receiveForm" label-width="110px">
        <el-form-item label="仓库 id">
          <el-input v-model="receiveForm.warehouseId" data-test="receive-warehouse" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="receiveForm.remark" />
        </el-form-item>
      </el-form>
      <el-table :data="receiveLines" size="small" data-test="receive-lines">
        <el-table-column prop="productName" label="商品" min-width="140" show-overflow-tooltip />
        <el-table-column label="申请数量" width="90" align="right">
          <template #default="{ row }">{{ row.qty }}</template>
        </el-table-column>
        <el-table-column label="实收" width="110">
          <template #default="{ row }">
            <el-input v-model="row.receivedQty" data-test="receive-line-received" />
          </template>
        </el-table-column>
        <el-table-column label="可回库" width="110">
          <template #default="{ row }">
            <el-input v-model="row.restockQty" data-test="receive-line-restock" />
          </template>
        </el-table-column>
        <el-table-column label="破损" width="110">
          <template #default="{ row }">
            <el-input v-model="row.damageQty" data-test="receive-line-damage" />
          </template>
        </el-table-column>
      </el-table>
      <template #footer>
        <el-button @click="receiveVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-receive" @click="submitReceive">提交实收</el-button>
      </template>
    </el-dialog>

    <!-- 发起 / 登记退款 -->
    <el-dialog v-model="refundVisible" title="发起 / 登记退款" width="520px">
      <el-form :model="refundForm" label-width="120px">
        <el-form-item label="渠道">
          <el-radio-group v-model="refundForm.channel">
            <el-radio-button value="offline">线下</el-radio-button>
            <el-radio-button value="wechat">在线（微信）</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <el-form-item label="退款金额（元，≥0.01）">
          <el-input v-model="refundForm.amountYuan" placeholder="留空按售后单合计" data-test="refund-amount" />
        </el-form-item>
        <template v-if="refundForm.channel === 'offline'">
          <el-form-item label="退款人">
            <el-input v-model="refundForm.refundPerson" data-test="refund-person" />
          </el-form-item>
          <el-form-item label="收款方">
            <el-input v-model="refundForm.payee" data-test="refund-payee" />
          </el-form-item>
          <el-form-item label="凭证附件">
            <AttachmentField v-model="refundForm.voucherFileId" />
          </el-form-item>
          <el-form-item label="线下付款日">
            <el-input v-model="refundForm.offlinePaidDate" placeholder="YYYY-MM-DD（可空）" />
          </el-form-item>
        </template>
        <el-form-item label="备注">
          <el-input v-model="refundForm.remark" type="textarea" :rows="2" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="refundVisible = false">取消</el-button>
        <el-button type="warning" data-test="submit-refund" @click="submitRefund">提交退款</el-button>
      </template>
    </el-dialog>

    <!-- 退款并关单 -->
    <el-dialog v-model="closeVisible" title="退款并关单" width="520px">
      <el-alert
        type="warning"
        :closable="false"
        show-icon
        title="未出库订单发生任何退款后不得出库：本动作线下补退剩余可退金额并整单关闭，不拆单。"
      />
      <el-form :model="closeForm" label-width="120px">
        <el-form-item label="订单号">
          <el-input v-model="closeForm.orderNo" data-test="close-order-no" />
        </el-form-item>
        <el-form-item label="退款人">
          <el-input v-model="closeForm.refundPerson" data-test="close-refund-person" />
        </el-form-item>
        <el-form-item label="收款方">
          <el-input v-model="closeForm.payee" data-test="close-payee" />
        </el-form-item>
        <el-form-item label="凭证附件">
          <AttachmentField v-model="closeForm.voucherFileId" />
        </el-form-item>
        <el-form-item label="线下付款日">
          <el-input v-model="closeForm.offlinePaidDate" placeholder="YYYY-MM-DD（可空）" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="closeForm.remark" type="textarea" :rows="2" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="closeVisible = false">取消</el-button>
        <el-button type="danger" data-test="submit-refund-and-close" @click="submitRefundAndClose">
          退款并关单
        </el-button>
      </template>
    </el-dialog>

    <!-- 代客发起售后（U129） -->
    <el-dialog v-model="proxyVisible" title="代客发起售后" width="900px">
      <el-alert
        v-if="proxyError"
        type="error"
        :closable="false"
        show-icon
        :title="proxyError"
        data-test="proxy-error"
      />
      <el-form :model="proxyForm" label-width="110px">
        <el-form-item label="客户">
          <div class="proxy-row">
            <select
              v-if="proxyCustomers.length > 0"
              v-model="proxyForm.actingCustomerId"
              class="native-select"
              data-test="proxy-customer-select"
            >
              <option value="">选择已审核客户</option>
              <option
                v-for="customer in proxyCustomers"
                :key="customer.customer_id"
                :value="String(customer.customer_id)"
              >
                {{ customer.company_name }}（ID {{ customer.customer_id }}）
              </option>
            </select>
            <el-input
              v-model="proxyForm.actingCustomerId"
              placeholder="客户 ID（正整数；也可从上方选择）"
              data-test="proxy-customer-id"
            />
          </div>
          <div v-if="proxyCustomerHint" class="field-hint" data-test="proxy-customer-hint">
            {{ proxyCustomerHint }}
          </div>
          <div v-if="proxyErrors.customer" class="field-error" data-test="proxy-customer-error">
            {{ proxyErrors.customer }}
          </div>
        </el-form-item>

        <el-form-item label="订单号">
          <div class="proxy-row">
            <el-input
              v-model="proxyForm.orderNo"
              placeholder="订单号"
              data-test="proxy-order-no"
              @update:model-value="resetProxyOrder"
            />
            <el-button
              type="primary"
              :loading="proxyOrderLoading"
              data-test="proxy-load-order"
              @click="loadProxyOrder"
            >
              加载订单
            </el-button>
          </div>
          <div v-if="proxyErrors.orderNo" class="field-error" data-test="proxy-order-error">
            {{ proxyErrors.orderNo }}
          </div>
        </el-form-item>

        <template v-if="proxyOrder">
          <el-alert
            type="info"
            :closable="false"
            show-icon
            :title="`订单 ${proxyOrder.order_no}（${afterSaleStatusLabel(proxyOrder.status)}）`"
            data-test="proxy-order-info"
          />
          <el-table
 :data="proxyLines"

 size="small"
 class="detail-items"
 data-test="proxy-order-lines">
            <el-table-column prop="productName" label="商品" min-width="120" show-overflow-tooltip />
            <el-table-column prop="specText" label="规格" width="100" />
            <el-table-column label="原购" width="76" align="right">
              <template #default="{ row }">{{ row.qty }} {{ row.unitName }}</template>
            </el-table-column>
            <el-table-column label="已退数量" width="78" align="right">
              <template #default="{ row }">{{ row.returnedQty }}</template>
            </el-table-column>
            <el-table-column label="行净额" width="96" align="right">
              <template #default="{ row }">{{ money(row.netAmountCent) }}</template>
            </el-table-column>
            <el-table-column label="已退金额" width="96" align="right">
              <template #default="{ row }">{{ money(row.refundedCent) }}</template>
            </el-table-column>
            <el-table-column label="可退数量" width="78" align="right">
              <template #default="{ row }">{{ row.availableQty }}</template>
            </el-table-column>
            <el-table-column label="可退净额" width="96" align="right">
              <template #default="{ row }">{{ money(row.availableAmountCent) }}</template>
            </el-table-column>
            <el-table-column label="申请数量" width="130">
              <template #default="{ row, $index }">
                <el-input v-model="row.qtyInput" data-test="proxy-line-qty" />
                <div
                  v-if="proxyErrors.lines[$index]?.qty"
                  class="field-error"
                  data-test="proxy-line-qty-error"
                >
                  {{ proxyErrors.lines[$index].qty }}
                </div>
                <div
                  v-if="proxyErrors.lines[$index]?.row"
                  class="field-error"
                  data-test="proxy-line-row-error"
                >
                  {{ proxyErrors.lines[$index].row }}
                </div>
              </template>
            </el-table-column>
            <el-table-column label="退款金额（元，≥0.01）" width="140">
              <template #default="{ row, $index }">
                <el-input
                  v-model="row.refundYuanInput"
                  placeholder="如 96.00"
                  data-test="proxy-line-refund"
                />
                <div
                  v-if="proxyErrors.lines[$index]?.refund"
                  class="field-error"
                  data-test="proxy-line-refund-error"
                >
                  {{ proxyErrors.lines[$index].refund }}
                </div>
              </template>
            </el-table-column>
          </el-table>
          <div v-if="proxyErrors.items" class="field-error" data-test="proxy-items-error">
            {{ proxyErrors.items }}
          </div>
        </template>

        <el-form-item label="类型">
          <el-radio-group v-model="proxyForm.kind" data-test="proxy-kind">
            <el-radio-button value="refund_only">仅退款</el-radio-button>
            <el-radio-button value="return_refund">退货退款</el-radio-button>
          </el-radio-group>
          <div v-if="proxyErrors.kind" class="field-error" data-test="proxy-kind-error">
            {{ proxyErrors.kind }}
          </div>
        </el-form-item>

        <el-form-item label="原因">
          <el-input v-model="proxyForm.reason" placeholder="必填" data-test="proxy-reason" />
          <div v-if="proxyErrors.reason" class="field-error" data-test="proxy-reason-error">
            {{ proxyErrors.reason }}
          </div>
        </el-form-item>

        <el-form-item label="说明">
          <el-input
            v-model="proxyForm.description"
            type="textarea"
            :rows="2"
            data-test="proxy-description"
          />
          <div
            v-if="proxyErrors.description"
            class="field-error"
            data-test="proxy-description-error"
          >
            {{ proxyErrors.description }}
          </div>
        </el-form-item>

        <el-form-item label="客诉代发起">
          <el-checkbox v-model="proxyForm.isComplaint" data-test="proxy-is-complaint">
            标记为客诉代发起（缺省开启；取消勾选则按普通代客发起落库 `is_complaint=false`）
          </el-checkbox>
        </el-form-item>

        <el-form-item label="举证附件">
          <div class="proxy-proof">
            <input
              class="picker"
              type="file"
              multiple
              :accept="PROOF_ACCEPT"
              :disabled="proxyProofUploading"
              data-test="proxy-proof-file"
              @change="onProxyProofPick"
            />
            <div v-if="proxyForm.proofFileIds.length > 0" data-test="proxy-proof-list">
              <el-tag
                v-for="(fileId, index) in proxyForm.proofFileIds"
                :key="fileId"
                closable
                size="small"
                data-test="proxy-proof-item"
                @close="removeProxyProof(index)"
              >
                #{{ fileId }}
              </el-tag>
            </div>
          </div>
          <div v-if="proxyErrors.proof" class="field-error" data-test="proxy-proof-error">
            {{ proxyErrors.proof }}
          </div>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="proxyVisible = false">取消</el-button>
        <el-button
          type="primary"
          :loading="proxySubmitting"
          data-test="proxy-submit"
          @click="submitProxyCreate"
        >
          提交售后
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.m4-page {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.detail-items {
  margin-top: 12px;
}

.review-box {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 12px;
}

.proof-box {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 12px;
  font-size: 13px;
}

.proof-label {
  color: var(--el-text-color-secondary);
}

.proxy-row {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
}

.native-select {
  min-width: 220px;
  height: 32px;
  padding: 0 8px;
  border: 1px solid var(--color-border-strong);
  border-radius: var(--radius-input);
  background: var(--color-bg-container);
  color: var(--color-text-primary);
}

.proxy-proof {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  width: 100%;
}

.picker {
  max-width: 220px;
  font-size: 12px;
}

.field-hint {
  width: 100%;
  color: var(--el-text-color-secondary);
  font-size: 12px;
  line-height: 1.6;
}

.field-error {
  width: 100%;
  color: var(--el-color-danger);
  font-size: 12px;
  line-height: 1.6;
}
</style>
