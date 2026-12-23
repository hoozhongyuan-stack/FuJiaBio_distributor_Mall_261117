/**
 * M4 逆向与账务接口（售后 / 退款 / 发票 / 采购 / 库存作业 / 结算对账）。
 *
 * 只做路径与参数拼装；业务判断留在页面与后端（AGENTS.md R12）。
 * 金额一律整数分（`*_cent`），展示统一走 `utils/money.ts`。
 *
 * 契约来源：`contracts/openapi.yaml` 与 `crates/app/src/router.rs`；写操作按契约带
 * `Idempotency-Key`（`request` 的 `idempotencyKey`）。
 */

import { request, requestDownload, requestRaw } from './http'
import type { DownloadedFile } from './http'
import type { Paged } from './types'

// ---------------------------------------------------------------- 售后 / 退款

export interface AfterSaleItem {
  order_item_id: number
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
  refund_cent: number
  received_qty: number
  restock_qty: number
  damage_qty: number
  commission_reversal_cent: number
  restock_unit_cost: string | null
  restock_value: string | null
  factor_to_base?: number
}

export interface AfterSale {
  after_sale_no: string
  order_no: string
  customer_id: number
  company_name: string | null
  kind: string
  status: string
  initiated_channel: string
  is_complaint: boolean
  description: string | null
  reason: string | null
  reject_reason: string | null
  reviewed_at: string | null
  received_mismatch: boolean
  invoice_check_required: boolean
  created_at: string
  items: AfterSaleItem[]
  initiated_by?: string
  initiator_id?: number | null
  reviewed_by?: number | null
  warehouse_id?: number | null
  received_by?: number | null
  received_at?: string | null
  received_remark?: string | null
  cancelled_at?: string | null
  closed_at?: string | null
  /**
   * 行内动作集（M4-10：售后响应已带 `allowed_actions`，与 409 顶层同源，前端据此驱动按钮；
   * 缺失时回退状态闭集规则，见 `afterSales.ts`）。
   */
  allowed_actions?: string[]
  /** 举证文件 id 列表（M4-10；下载走 `GET /files/{file_id}`，需售后权限 + 范围）。 */
  proof_file_ids?: number[]
}

export interface RefundNotification {
  notification_key: string
  refund_id: number | null
  out_refund_no: string
  verified: boolean
  result: string
  payload_sha256: string
}

export interface Refund {
  refund_no: string
  order_no: string
  amount_cent: number
  channel: string
  status: string
  out_refund_no: string
  refund_id: string | null
  fail_reason: string | null
  attempt_no: number
  refund_person: string | null
  payee: string | null
  voucher_file_id: number | null
  remark: string | null
  confirmed_at: string | null
  finished_at: string | null
  after_sale_id?: number | null
  previous_refund_id?: number | null
  offline_paid_date?: string | null
  confirmed_by?: number | null
  notifications?: RefundNotification[]
}

export interface AfterSaleListQuery {
  status?: string
  order_no?: string
  page?: number
  page_size?: number
}

export interface RefundListQuery {
  status?: string
  channel?: string
  order_no?: string
  after_sale_no?: string
  page?: number
  page_size?: number
}

/** `POST /after-sales/{no}/receive` 请求体（契约 required：warehouse_id + items）。 */
export interface ReceiveAfterSaleItem {
  order_item_id: number
  received_qty: number
  restock_qty: number
  damage_qty: number
}

export interface ReceiveAfterSaleBody {
  warehouse_id: number
  remark?: string
  items: ReceiveAfterSaleItem[]
}

export type RefundChannel = 'wechat' | 'offline'

/** `POST /after-sales/{no}/refund` 请求体；线下退款三要素由后端强制。 */
export interface InitiateRefundBody {
  channel?: RefundChannel
  amount_cent?: number
  refund_person?: string
  payee?: string
  voucher_file_id?: number
  offline_paid_date?: string
  remark?: string
}

/**
 * 订单维度动作闭集（409 顶层 `allowed_actions` 由后端给出，页面只渲染、不本地推断）。
 *
 * M4-09 复评 P1-1（动作闭环）：未出库订单发生任何退款后 `POST /orders/{order_no}/outbound`
 * 返回 409，顶层 `allowed_actions=['refund-and-close']`（不再是 `['cancel']`）；已收款订单调
 * `POST /orders/{order_no}/cancel` 同样返回 409 `CANCELLATION_NOT_ALLOWED` 且指向本动作。
 * 409 一律读 `http.ts` 的 `ApiError`（顶层 `current_status` / `allowed_actions`），不自己解响应体。
 */
export type OrderAllowedAction =
  | 'pay'
  | 'cancel'
  | 'confirm_print'
  | 'outbound'
  | 'create_cancellation'
  | 'refund-and-close'

/** 「退款并关单」动作名（订单 409 顶层 `allowed_actions` 的收口动作）。 */
export const REFUND_AND_CLOSE_ACTION: OrderAllowedAction = 'refund-and-close'

/** `POST /orders/{order_no}/refund-and-close` 请求体（三要素必填）。 */
export interface RefundAndCloseBody {
  refund_person: string
  payee: string
  voucher_file_id: number
  offline_paid_date?: string
  remark?: string
}

export interface RefundAndCloseResult {
  order_no: string
  status: string
  closed_reason: string | null
  refund_no: string | null
  refunded_cent: number
  order_refunded_cent: number
  order_paid_cent: number
}

export function fetchAdminAfterSales(query: AfterSaleListQuery): Promise<Paged<AfterSale>> {
  return request<Paged<AfterSale>>('GET', '/admin/after-sales', { query: { ...query } })
}

export function fetchAfterSaleDetail(afterSaleNo: string): Promise<AfterSale> {
  return request<AfterSale>('GET', `/after-sales/${encodeURIComponent(afterSaleNo)}`)
}

export type AfterSaleKind = 'refund_only' | 'return_refund'

/** `POST /orders/{order_no}/after-sales` 请求体中的一行明细。 */
export interface CreateAfterSaleItemBody {
  order_item_id: number
  qty: number
  refund_cent: number
}

/** `POST /orders/{order_no}/after-sales` 请求体（客户本人或后台代客发起共用）。 */
export interface CreateAfterSaleBody {
  kind: AfterSaleKind
  reason: string
  description?: string
  is_complaint?: boolean
  proof_file_ids?: number[]
  items: CreateAfterSaleItemBody[]
}

/** 代客发起时标识目标客户的请求头（服务端要求正整数客户 id）。 */
export const ACTING_CUSTOMER_HEADER = 'X-Acting-Customer-Id'

/**
 * 代客发起售后（U129 / C19）：`POST /orders/{order_no}/after-sales`。
 *
 * 后台员工需 `after_sale.manage`，通过 `X-Acting-Customer-Id` 指定客户（客户归属/仓库/时限
 * 范围由后端判定）；写操作必须带 `Idempotency-Key`，同一次提交的重试复用同一把键。
 */
export function createAfterSale(
  orderNo: string,
  body: CreateAfterSaleBody,
  actingCustomerId: number,
  idempotencyKey: string,
): Promise<AfterSale> {
  return request<AfterSale>('POST', `/orders/${encodeURIComponent(orderNo)}/after-sales`, {
    body,
    idempotencyKey,
    headers: { [ACTING_CUSTOMER_HEADER]: String(actingCustomerId) },
  })
}

export function reviewAfterSale(
  afterSaleNo: string,
  decision: 'approve' | 'reject',
  rejectReason: string | null,
  idempotencyKey: string,
): Promise<AfterSale> {
  return request<AfterSale>('POST', `/after-sales/${encodeURIComponent(afterSaleNo)}/review`, {
    body: { decision, reject_reason: rejectReason },
    idempotencyKey,
  })
}

/** 仓库登记实收 / 可回库 / 破损（`after_sale.receive` + 仓库范围）。 */
export function receiveAfterSale(
  afterSaleNo: string,
  body: ReceiveAfterSaleBody,
  idempotencyKey: string,
): Promise<AfterSale> {
  return request<AfterSale>('POST', `/after-sales/${encodeURIComponent(afterSaleNo)}/receive`, {
    body,
    idempotencyKey,
  })
}

/** 发起 / 登记退款（`refund.execute`；在线走渠道，线下三要素必填）。 */
export function initiateRefund(
  afterSaleNo: string,
  body: InitiateRefundBody,
  idempotencyKey: string,
): Promise<Refund> {
  return request<Refund>('POST', `/after-sales/${encodeURIComponent(afterSaleNo)}/refund`, {
    body,
    idempotencyKey,
  })
}

export function fetchAdminRefunds(query: RefundListQuery): Promise<Paged<Refund>> {
  return request<Paged<Refund>>('GET', '/admin/refunds', { query: { ...query } })
}

export function fetchRefundDetail(refundNo: string): Promise<Refund> {
  return request<Refund>('GET', `/refunds/${encodeURIComponent(refundNo)}`)
}

export function queryRefund(refundNo: string, idempotencyKey: string): Promise<Refund> {
  return request<Refund>('POST', `/refunds/${encodeURIComponent(refundNo)}/query`, {
    body: {},
    idempotencyKey,
  })
}

export function confirmOfflineRefund(refundNo: string, idempotencyKey: string): Promise<Refund> {
  return request<Refund>('POST', `/refunds/${encodeURIComponent(refundNo)}/confirm`, {
    body: {},
    idempotencyKey,
  })
}

/** 失败退款核实后重试（生成新单，旧单保留）。 */
export function retryRefund(refundNo: string, idempotencyKey: string): Promise<Refund> {
  return request<Refund>('POST', `/refunds/${encodeURIComponent(refundNo)}/retry`, {
    body: {},
    idempotencyKey,
  })
}

/**
 * 退款并关单（M4-09 R3）：未出库订单补退剩余金额并整单关闭。
 *
 * 出库 / 取消被拒（409）时顶层 `allowed_actions` 指向本动作，页面据此给入口。
 */
export function refundAndCloseOrder(
  orderNo: string,
  body: RefundAndCloseBody,
  idempotencyKey: string,
): Promise<RefundAndCloseResult> {
  return request<RefundAndCloseResult>(
    'POST',
    `/orders/${encodeURIComponent(orderNo)}/refund-and-close`,
    { body, idempotencyKey },
  )
}

// ---------------------------------------------------------------- 发票与附件

export interface InvoiceApplication {
  application_no: string
  order_no: string
  customer_id: number
  title_type: string
  title_name: string
  tax_no: string | null
  amount_requested_cent: number
  status: string
  reject_reason: string | null
  available_cent: number
  reviewed_at: string | null
  reviewed_by?: number | null
}

export interface InvoiceRedFlush {
  red_invoice_no: string
  amount_cent: number
  reason: string
  file_id: number | null
}

export interface Invoice {
  invoice_no: string
  application_no: string
  order_no: string
  invoice_type: string
  amount_cent: number
  red_flushed_cent: number
  status: string
  issued_date: string
  file_id: number | null
  red_flushes: InvoiceRedFlush[]
  file_version?: number
}

export interface InvoiceListQuery {
  status?: string
  order_no?: string
  page?: number
  page_size?: number
}

/** `POST /files` 响应（契约 `FileUpload`）。 */
export interface FileUpload {
  id: number
  mime: string
  size_bytes: number
  sha256: string
  visibility: string
  created_by: number
}

export function fetchInvoiceApplications(
  query: InvoiceListQuery,
): Promise<Paged<InvoiceApplication>> {
  return request<Paged<InvoiceApplication>>('GET', '/admin/invoice-applications', {
    query: { ...query },
  })
}

export function fetchInvoiceApplicationDetail(
  applicationNo: string,
): Promise<InvoiceApplication> {
  return request<InvoiceApplication>(
    'GET',
    `/invoice-applications/${encodeURIComponent(applicationNo)}`,
  )
}

export function reviewInvoiceApplication(
  applicationNo: string,
  decision: 'accept' | 'reject',
  rejectReason: string | null,
  idempotencyKey: string,
): Promise<InvoiceApplication> {
  return request<InvoiceApplication>(
    'POST',
    `/admin/invoice-applications/${encodeURIComponent(applicationNo)}/review`,
    { body: { decision, reject_reason: rejectReason }, idempotencyKey },
  )
}

export function issueInvoice(
  applicationNo: string,
  body: {
    invoice_no: string
    invoice_type: string
    amount_cent: number
    issued_date: string
    file_id: number | null
  },
  idempotencyKey: string,
): Promise<Invoice> {
  return request<Invoice>(
    'POST',
    `/invoice-applications/${encodeURIComponent(applicationNo)}/issue`,
    { body, idempotencyKey },
  )
}

export function fetchAdminInvoices(query: InvoiceListQuery): Promise<Paged<Invoice>> {
  return request<Paged<Invoice>>('GET', '/admin/invoices', { query: { ...query } })
}

export function fetchInvoiceDetail(invoiceNo: string): Promise<Invoice> {
  return request<Invoice>('GET', `/invoices/${encodeURIComponent(invoiceNo)}`)
}

export function redFlushInvoice(
  invoiceNo: string,
  body: { red_invoice_no: string; amount_cent: number; reason: string; file_id: number | null },
  idempotencyKey: string,
): Promise<Invoice> {
  return request<Invoice>('POST', `/invoices/${encodeURIComponent(invoiceNo)}/red-flush`, {
    body,
    idempotencyKey,
  })
}

/** 附件上传（请求体即文件本身；`Idempotency-Key` 可选）。 */
export function uploadAttachment(
  file: Blob,
  mime: string,
  idempotencyKey?: string,
): Promise<FileUpload> {
  return requestRaw<FileUpload>('POST', '/files', {
    body: file,
    contentType: mime,
    idempotencyKey,
  })
}

/** 私有附件鉴权下载（按主体鉴权，public 附件同样不匿名放行）。 */
export function downloadAttachment(fileId: number): Promise<DownloadedFile> {
  return requestDownload(`/files/${fileId}`)
}

// ---------------------------------------------------------------- 采购与供应商

export interface Supplier {
  id: number
  code: string
  name: string
  contact_name: string | null
  phone: string | null
  address: string | null
  status: string
  note: string | null
}

export interface SupplierLedgerEntry {
  id: number
  entry_date: string
  kind: string
  amount_cent: number
  source_type: string
  source_id: number | null
  source_no: string | null
  note: string
}

export interface CreateSupplierBody {
  code: string
  name: string
  contact_name: string
  phone: string
  address: string
  note: string
}

export interface UpdateSupplierBody {
  name: string
  contact_name: string
  phone: string
  address: string
  note: string
}

export interface PurchaseOrderItem {
  id: number
  line_no: number
  sku_id: number
  qty_ordered: number
  qty_base_ordered: number
  unit_price_cent: number
  amount_cent: number
  qty_received_base: number
  open_base: number
  sku_unit_id?: number
  factor_snapshot?: number
  base_unit_price_cent?: number
  qty_closed_base?: number
}

export interface PurchaseOrderReceiptSummary {
  receipt_no: string
  status: string
  business_date: string
  total_qty_base: number
  total_amount_cent: number
}

export interface PurchaseOrder {
  po_no: string
  supplier_id: number
  warehouse_id: number
  business_date: string
  status: string
  total_amount_cent: number
  remark: string | null
  received_base: number
  open_base: number
  items: PurchaseOrderItem[]
  operator_id?: number | null
  close_reason?: string | null
  closed_base?: number
  receipts?: PurchaseOrderReceiptSummary[]
}

export interface PurchaseReceiptItem {
  id: number
  po_item_id: number
  sku_id: number
  qty_base: number
  unit_price_cent: number
  amount_cent: number
  returnable_base: number
  qty_returned_base?: number
}

export interface PurchaseReceipt {
  receipt_no: string
  po_no: string
  supplier_id: number
  warehouse_id: number
  business_date: string
  status: string
  total_qty_base: number
  total_amount_cent: number
  confirmed_at: string | null
  items: PurchaseReceiptItem[]
  confirmed_by?: number | null
  remark?: string | null
}

export interface PurchaseReturnItem {
  id: number
  receipt_item_id: number
  sku_id: number
  qty_base: number
  unit_price_cent: number
  amount_cent: number
  cost_value: string | null
}

export interface PurchaseReturn {
  return_no: string
  receipt_no: string
  supplier_id: number
  warehouse_id: number
  business_date: string
  status: string
  total_qty_base: number
  total_amount_cent: number
  total_cost_value: string | null
  price_diff_cent: number | null
  reason: string
  evidence_file_id: number | null
  confirmed_at: string | null
  items?: PurchaseReturnItem[]
  confirmed_by?: number | null
}

export interface SupplierPayment {
  payment_no: string
  supplier_id: number
  kind: string
  amount_cent: number
  business_date: string
  method: string
  voucher_file_id: number | null
  status: string
  note: string
  current_balance_cent?: number
  balance_after_cent?: number | null
  overpaid?: boolean
  duplicate_suspect?: boolean
  confirmed_by?: number | null
  confirmed_at?: string | null
}

export interface SupplierSettlement {
  id: number
  supplier_id: number
  period_start: string
  period_end: string
  status: string
  opening_balance_cent: number
  receipt_cent: number
  return_cent: number
  payment_cent: number
  supplier_refund_cent: number
  adjustment_cent: number
  closing_balance_cent: number
  allowed_actions: string[]
  confirmed_by?: number | null
  confirmed_at?: string | null
}

export interface SupplierSettlementVoidResult {
  id: number
  supplier_id: number
  period_start: string
  period_end: string
  status: string
}

export interface SupplierReconciliation {
  supplier_id: number
  code: string
  name: string
  balance_cent: number
  receipt_cent: number
  return_cent: number
  payment_cent: number
  supplier_refund_cent: number
}

export interface PagedQuery {
  page?: number
  page_size?: number
}

export interface PurchaseDocQuery extends PagedQuery {
  supplier_id?: number
  warehouse_id?: number
  status?: string
  parent_id?: number
  date_from?: string
  date_to?: string
}

export interface PurchaseOrderItemInput {
  sku_code: string
  unit_name: string
  qty_ordered: number
  unit_price_cent: number
}

export interface CreatePurchaseOrderBody {
  supplier_id: number
  warehouse_id: number
  business_date?: string
  remark: string
  items: PurchaseOrderItemInput[]
}

export interface PurchaseReceiptItemInput {
  po_item_id: number
  qty_base: number
}

export interface CreatePurchaseReceiptBody {
  po_no: string
  business_date?: string
  remark: string
  items: PurchaseReceiptItemInput[]
}

export interface PurchaseReturnItemInput {
  receipt_item_id: number
  qty_base: number
}

export interface CreatePurchaseReturnBody {
  receipt_no: string
  business_date?: string
  reason: string
  evidence_file_id?: number | null
  items: PurchaseReturnItemInput[]
}

export type SupplierPaymentKind = 'payment' | 'supplier_refund'
export type SupplierPaymentMethod = 'bank' | 'cash' | 'offset'

export interface CreateSupplierPaymentBody {
  supplier_id: number
  kind: SupplierPaymentKind
  amount_cent: number
  business_date?: string
  method: SupplierPaymentMethod
  voucher_file_id?: number | null
  note: string
}

export interface CreateSupplierSettlementBody {
  supplier_id: number
  period_start: string
  period_end: string
  expected_closing_cent?: number | null
}

export function fetchSuppliers(
  query: PagedQuery & { status?: string; keyword?: string },
): Promise<Paged<Supplier>> {
  return request<Paged<Supplier>>('GET', '/admin/suppliers', { query: { ...query } })
}

export function createSupplier(body: CreateSupplierBody): Promise<Supplier> {
  return request<Supplier>('POST', '/admin/suppliers', { body })
}

export function updateSupplier(supplierId: number, body: UpdateSupplierBody): Promise<Supplier> {
  return request<Supplier>('PUT', `/admin/suppliers/${supplierId}`, { body })
}

export function setSupplierStatus(
  supplierId: number,
  status: 'active' | 'disabled',
): Promise<Supplier> {
  return request<Supplier>('PUT', `/admin/suppliers/${supplierId}/status`, { body: { status } })
}

export function fetchSupplierLedger(
  supplierId: number,
  query: PagedQuery & { date_from?: string; date_to?: string },
): Promise<Paged<SupplierLedgerEntry>> {
  return request<Paged<SupplierLedgerEntry>>('GET', `/admin/suppliers/${supplierId}/ledger`, {
    query: { ...query },
  })
}

export function fetchPurchaseOrders(query: PurchaseDocQuery): Promise<Paged<PurchaseOrder>> {
  return request<Paged<PurchaseOrder>>('GET', '/admin/purchase-orders', { query: { ...query } })
}

export function fetchPurchaseOrderDetail(poNo: string): Promise<PurchaseOrder> {
  return request<PurchaseOrder>('GET', `/admin/purchase-orders/${encodeURIComponent(poNo)}`)
}

export function createPurchaseOrder(
  body: CreatePurchaseOrderBody,
  idempotencyKey: string,
): Promise<PurchaseOrder> {
  return request<PurchaseOrder>('POST', '/admin/purchase-orders', { body, idempotencyKey })
}

export function submitPurchaseOrder(poNo: string, idempotencyKey: string): Promise<PurchaseOrder> {
  return request<PurchaseOrder>(
    'POST',
    `/admin/purchase-orders/${encodeURIComponent(poNo)}/submit`,
    { body: {}, idempotencyKey },
  )
}

export function closePurchaseOrder(
  poNo: string,
  reason: string,
  idempotencyKey: string,
): Promise<PurchaseOrder> {
  return request<PurchaseOrder>('POST', `/admin/purchase-orders/${encodeURIComponent(poNo)}/close`, {
    body: { reason },
    idempotencyKey,
  })
}

export function cancelPurchaseOrder(poNo: string, idempotencyKey: string): Promise<PurchaseOrder> {
  return request<PurchaseOrder>(
    'POST',
    `/admin/purchase-orders/${encodeURIComponent(poNo)}/cancel`,
    { body: {}, idempotencyKey },
  )
}

export function fetchPurchaseReceipts(query: PurchaseDocQuery): Promise<Paged<PurchaseReceipt>> {
  return request<Paged<PurchaseReceipt>>('GET', '/admin/purchase-receipts', { query: { ...query } })
}

export function fetchPurchaseReceiptDetail(receiptNo: string): Promise<PurchaseReceipt> {
  return request<PurchaseReceipt>(
    'GET',
    `/admin/purchase-receipts/${encodeURIComponent(receiptNo)}`,
  )
}

export function createPurchaseReceipt(
  body: CreatePurchaseReceiptBody,
  idempotencyKey: string,
): Promise<PurchaseReceipt> {
  return request<PurchaseReceipt>('POST', '/admin/purchase-receipts', { body, idempotencyKey })
}

export function confirmPurchaseReceipt(
  receiptNo: string,
  idempotencyKey: string,
): Promise<PurchaseReceipt> {
  return request<PurchaseReceipt>(
    'POST',
    `/admin/purchase-receipts/${encodeURIComponent(receiptNo)}/confirm`,
    { body: {}, idempotencyKey },
  )
}

export function fetchPurchaseReturns(query: PurchaseDocQuery): Promise<Paged<PurchaseReturn>> {
  return request<Paged<PurchaseReturn>>('GET', '/admin/purchase-returns', { query: { ...query } })
}

export function fetchPurchaseReturnDetail(returnNo: string): Promise<PurchaseReturn> {
  return request<PurchaseReturn>('GET', `/admin/purchase-returns/${encodeURIComponent(returnNo)}`)
}

export function createPurchaseReturn(
  body: CreatePurchaseReturnBody,
  idempotencyKey: string,
): Promise<PurchaseReturn> {
  return request<PurchaseReturn>('POST', '/admin/purchase-returns', { body, idempotencyKey })
}

export function confirmPurchaseReturn(
  returnNo: string,
  idempotencyKey: string,
): Promise<PurchaseReturn> {
  return request<PurchaseReturn>(
    'POST',
    `/admin/purchase-returns/${encodeURIComponent(returnNo)}/confirm`,
    { body: {}, idempotencyKey },
  )
}

export function fetchSupplierPayments(
  query: PurchaseDocQuery & { kind?: string },
): Promise<Paged<SupplierPayment>> {
  return request<Paged<SupplierPayment>>('GET', '/admin/supplier-payments', { query: { ...query } })
}

export function createSupplierPayment(
  body: CreateSupplierPaymentBody,
  idempotencyKey: string,
): Promise<SupplierPayment> {
  return request<SupplierPayment>('POST', '/admin/supplier-payments', { body, idempotencyKey })
}

export function confirmSupplierPayment(
  paymentNo: string,
  idempotencyKey: string,
): Promise<SupplierPayment> {
  return request<SupplierPayment>(
    'POST',
    `/admin/supplier-payments/${encodeURIComponent(paymentNo)}/confirm`,
    { body: {}, idempotencyKey },
  )
}

export function fetchSupplierSettlements(
  query: PagedQuery & { supplier_id?: number; status?: string },
): Promise<Paged<SupplierSettlement>> {
  return request<Paged<SupplierSettlement>>('GET', '/admin/supplier-settlements', {
    query: { ...query },
  })
}

export function createSupplierSettlement(
  body: CreateSupplierSettlementBody,
  idempotencyKey: string,
): Promise<SupplierSettlement> {
  return request<SupplierSettlement>('POST', '/admin/supplier-settlements', {
    body,
    idempotencyKey,
  })
}

export function confirmSupplierSettlement(
  settlementId: number,
  idempotencyKey: string,
): Promise<SupplierSettlement> {
  return request<SupplierSettlement>(
    'POST',
    `/admin/supplier-settlements/${settlementId}/confirm`,
    { body: {}, idempotencyKey },
  )
}

export function voidSupplierSettlement(
  settlementId: number,
  idempotencyKey: string,
): Promise<SupplierSettlementVoidResult> {
  return request<SupplierSettlementVoidResult>(
    'POST',
    `/admin/supplier-settlements/${settlementId}/void`,
    { body: {}, idempotencyKey },
  )
}

export function fetchSupplierReconciliation(
  query: PagedQuery & { supplier_id?: number },
): Promise<Paged<SupplierReconciliation>> {
  return request<Paged<SupplierReconciliation>>('GET', '/admin/reconciliations/suppliers', {
    query: { ...query },
  })
}

/** 供应商往来对账导出（`export.execute` + `finance.reconcile`，CSV）。 */
export function exportSupplierReconciliation(
  query: PagedQuery & { supplier_id?: number },
): Promise<DownloadedFile> {
  return requestDownload('/admin/reconciliations/suppliers/export', { query: { ...query } })
}

// ---------------------------------------------------------------- 库存作业

export interface StockCountItem {
  sku_id: number
  book_qty: number
  reserved_qty_snapshot: number
  counted_qty: number | null
  diff_qty: number
  unit_cost: string | null
  reason: string | null
  disposition: string | null
  disposition_warehouse_id: number | null
  needs_disposition: boolean
  disposition_ref?: string | null
}

export interface StockCount {
  count_no: string
  warehouse_id: number
  scope: string
  status: string
  snapshot_at: string | null
  started_at: string | null
  confirmed_at: string | null
  remark: string | null
  allowed_actions: string[]
  items: StockCountItem[]
  operator_id?: number | null
}

export interface ShortageTicket {
  id: number
  count_id: number
  order_id: number | null
  warehouse_id: number
  sku_id: number
  shortage_qty: number
  status: string
  result: string | null
  created_at: string
  allowed_actions: string[]
  count_item_id?: number | null
  order_item_id?: number | null
  handler_id?: number | null
  resolved_at?: string | null
}

export interface TransferItem {
  sku_id: number
  qty: number
  unit_cost: string | null
  amount: string | null
  qty_received: number
  qty_variance: number
  in_transit_base: number
  received_amount?: string | null
}

export interface TransferVariance {
  id: number
  kind: string
  sku_id: number
  qty: number
  amount: string | null
  reason: string
  outbound_no: string | null
  reverse_transfer_no: string | null
  created_at: string
}

export interface Transfer {
  transfer_no: string
  from_warehouse_id: number
  to_warehouse_id: number
  business_date: string
  status: string
  remark: string | null
  in_transit_base: number
  allowed_actions: string[]
  items: TransferItem[]
  operator_id?: number | null
  source_transfer_no?: string | null
  out_confirmed_at?: string | null
  received_at?: string | null
  variance_closed_at?: string | null
  variances?: TransferVariance[]
}

export interface StockOutbound {
  outbound_no: string
  warehouse_id: number
  kind: string
  status: string
  total_cost: string | null
  confirmed_at: string | null
  reason: string | null
  allowed_actions: string[]
  items: { sku_id: number; qty: number; unit_cost: string | null; amount: string | null }[]
  confirmed_by?: number | null
  source_type?: string | null
  source_id?: number | null
}

export interface InTransitRow {
  transfer_no: string
  from_warehouse_id: number
  to_warehouse_id: number
  sku_id: number
  in_transit_base: number
  days_in_transit: number
  overdue: boolean
}

export interface LossSummaryRow {
  warehouse_id: number
  month: string
  doc_count: number
  loss_qty_base: number
  loss_value: string
}

export interface StockDocQuery extends PagedQuery {
  warehouse_id?: number
  status?: string
  date_from?: string
  date_to?: string
}

export type StockCountScope = 'all' | 'category' | 'sku'
export type CountDisposition = 'none' | 'transfer' | 'shortage_ticket'
export type ShortageTicketAction = 'contact' | 'resolve' | 'close'
export type ShortageResolution = 'reduce' | 'cancel' | 'transfer'
export type VarianceKind = 'loss' | 'return'
export type StockOutboundKind = 'loss' | 'other'

export interface CreateStockCountBody {
  warehouse_id: number
  scope: StockCountScope
  category_id?: number | null
  sku_ids: number[]
  remark: string
}

export interface RecordCountItemInput {
  sku_id: number
  counted_qty: number
  reason: string
  unit_cost?: string | null
  disposition?: CountDisposition | null
  disposition_warehouse_id?: number | null
}

export interface ShortageTicketActionBody {
  action: ShortageTicketAction
  resolution?: ShortageResolution | null
  to_warehouse_id?: number | null
  result: string
}

export interface TransferLineInput {
  sku_id: number
  qty: number
}

export interface CreateTransferBody {
  from_warehouse_id: number
  to_warehouse_id: number
  business_date?: string
  remark: string
  items: TransferLineInput[]
}

export interface CloseVarianceBody {
  kind: VarianceKind
  reason: string
  items: TransferLineInput[]
}

export interface CreateStockOutboundBody {
  warehouse_id: number
  kind: StockOutboundKind
  reason: string
  items: TransferLineInput[]
}

export function fetchStockCounts(query: StockDocQuery): Promise<Paged<StockCount>> {
  return request<Paged<StockCount>>('GET', '/admin/stock-counts', { query: { ...query } })
}

export function fetchStockCountDetail(countNo: string): Promise<StockCount> {
  return request<StockCount>('GET', `/admin/stock-counts/${encodeURIComponent(countNo)}`)
}

export function createStockCount(
  body: CreateStockCountBody,
  idempotencyKey: string,
): Promise<StockCount> {
  return request<StockCount>('POST', '/admin/stock-counts', { body, idempotencyKey })
}

export function startStockCount(countNo: string, idempotencyKey: string): Promise<StockCount> {
  return request<StockCount>('POST', `/admin/stock-counts/${encodeURIComponent(countNo)}/start`, {
    body: {},
    idempotencyKey,
  })
}

/** 录入实盘（`counting` / `pending_disposition`）。 */
export function recordStockCount(
  countNo: string,
  items: RecordCountItemInput[],
  idempotencyKey: string,
): Promise<StockCount> {
  return request<StockCount>('POST', `/admin/stock-counts/${encodeURIComponent(countNo)}/count`, {
    body: { items },
    idempotencyKey,
  })
}

export function confirmStockCount(countNo: string, idempotencyKey: string): Promise<StockCount> {
  return request<StockCount>('POST', `/admin/stock-counts/${encodeURIComponent(countNo)}/confirm`, {
    body: {},
    idempotencyKey,
  })
}

export function fetchShortageTickets(
  query: PagedQuery & { status?: string; warehouse_id?: number; order_id?: number },
): Promise<Paged<ShortageTicket>> {
  return request<Paged<ShortageTicket>>('GET', '/admin/stock-shortage-tickets', {
    query: { ...query },
  })
}

export function actionShortageTicket(
  ticketId: number,
  body: ShortageTicketActionBody,
  idempotencyKey: string,
): Promise<ShortageTicket> {
  return request<ShortageTicket>(
    'POST',
    `/admin/stock-shortage-tickets/${ticketId}/action`,
    { body, idempotencyKey },
  )
}

export function fetchTransfers(
  query: StockDocQuery & { from_warehouse_id?: number; to_warehouse_id?: number },
): Promise<Paged<Transfer>> {
  return request<Paged<Transfer>>('GET', '/admin/transfers', { query: { ...query } })
}

export function fetchTransferDetail(transferNo: string): Promise<Transfer> {
  return request<Transfer>('GET', `/admin/transfers/${encodeURIComponent(transferNo)}`)
}

export function createTransfer(
  body: CreateTransferBody,
  idempotencyKey: string,
): Promise<Transfer> {
  return request<Transfer>('POST', '/admin/transfers', { body, idempotencyKey })
}

export function confirmTransferOut(
  transferNo: string,
  idempotencyKey: string,
): Promise<Transfer> {
  return request<Transfer>('POST', `/admin/transfers/${encodeURIComponent(transferNo)}/confirm-out`, {
    body: {},
    idempotencyKey,
  })
}

/** 接收调拨；`items` 为空表示一次接收全部未接收明细。 */
export function receiveTransfer(
  transferNo: string,
  items: TransferLineInput[],
  idempotencyKey: string,
): Promise<Transfer> {
  return request<Transfer>('POST', `/admin/transfers/${encodeURIComponent(transferNo)}/receive`, {
    body: { items },
    idempotencyKey,
  })
}

export function closeTransferVariance(
  transferNo: string,
  body: CloseVarianceBody,
  idempotencyKey: string,
): Promise<Transfer> {
  return request<Transfer>('POST', `/admin/transfers/${encodeURIComponent(transferNo)}/variances`, {
    body,
    idempotencyKey,
  })
}

export function fetchStockOutbounds(
  query: StockDocQuery & { kind?: string },
): Promise<Paged<StockOutbound>> {
  return request<Paged<StockOutbound>>('GET', '/admin/stock-outbounds', { query: { ...query } })
}

export function fetchStockOutboundDetail(outboundNo: string): Promise<StockOutbound> {
  return request<StockOutbound>('GET', `/admin/stock-outbounds/${encodeURIComponent(outboundNo)}`)
}

export function createStockOutbound(
  body: CreateStockOutboundBody,
  idempotencyKey: string,
): Promise<StockOutbound> {
  return request<StockOutbound>('POST', '/admin/stock-outbounds', { body, idempotencyKey })
}

export function confirmStockOutbound(
  outboundNo: string,
  idempotencyKey: string,
): Promise<StockOutbound> {
  return request<StockOutbound>(
    'POST',
    `/admin/stock-outbounds/${encodeURIComponent(outboundNo)}/confirm`,
    { body: {}, idempotencyKey },
  )
}

export function fetchInTransit(
  query: PagedQuery & { warehouse_id?: number; overdue_only?: boolean },
): Promise<Paged<InTransitRow>> {
  return request<Paged<InTransitRow>>('GET', '/admin/transfers/in-transit', { query: { ...query } })
}

export function fetchLossSummary(
  query: PagedQuery & { warehouse_id?: number; month?: string },
): Promise<Paged<LossSummaryRow>> {
  return request<Paged<LossSummaryRow>>('GET', '/admin/loss-summary', { query: { ...query } })
}

// ---------------------------------------------------------------- 结算与对账

export interface SettlementItem {
  kind: string
  amount_cent: number
  source_type: string
  source_id: number | null
  note: string
  order_item_id: number | null
  task_id: number | null
  qty_received_base: number | null
}

/** 结算付款记录（只追加；`method=legacy` 为 0017 回填行）。 */
export interface SettlementPayment {
  payment_no: string
  amount_cent: number
  method: string
  account: string
  voucher_file_id: number | null
  paid_at: string
  paid_by: number | null
  note: string
}

export interface Settlement {
  settlement_no: string
  /** 提成结算单带 `salesperson_id`，配送费结算单带 `courier_id`。 */
  salesperson_id?: number
  courier_id?: number
  period_start: string
  period_end: string
  status: string
  accrual_cent: number
  reversal_cent: number
  adjustment_cent: number
  paid_cent: number
  closing_unpaid_cent: number
  items: SettlementItem[]
  payments?: SettlementPayment[]
}

export type SettlementKind = 'commission' | 'delivery-fee'
export type SettlementPayMethod = 'bank' | 'cash' | 'wechat' | 'alipay' | 'other'

export interface PaySettlementBody {
  /**
   * 付款金额（整数分）。缺省按待付全额结清；传值必须 ≥ 1（后端 422 + 库层 CHECK `amount_cent > 0`），
   * 待付 ≤ 0 时不支持付款结清（后端 422：待付 ≤ 0 不支持付款结清，请人工结转）。
   */
  amount_cent: number | null
  method: SettlementPayMethod
  account: string
  voucher_file_id: number | null
  note: string
}

/** 登记付款响应：结算单 + 本次付款记录（含 `duplicate_suspect` 提示）。 */
export interface SettlementPaymentResult {
  payment_no: string
  amount_cent: number
  method: string
  account: string
  voucher_file_id: number | null
  paid_at: string
  duplicate_suspect: boolean
}

export type SettlementPayResult = Settlement & { payment: SettlementPaymentResult }

export interface SettlementVoidResult {
  settlement_no: string
  status: string
}

export interface CommissionItem {
  order_item_id: number
  order_no: string
  salesperson_id: number
  commission_kind: string
  commission_cent: number
  settled: boolean
  signed_at: string | null
  order_id?: number
}

export interface DeliveryFeeItem {
  task_id: number
  task_no: string
  order_no: string
  courier_id: number
  /** 配送员收益快照（未配置规则为 null，不参与结算计提）。 */
  courier_fee_cent: number | null
  qty_received_base: number
  settled: boolean
  signed_at: string | null
}

export interface CustomerReconciliation {
  order_id: number
  order_no: string
  customer_id: number
  paid_cent: number
  refunded_cent: number
  net_paid_cent: number
}

export interface CourierReconciliation {
  courier_id: number
  name: string
  collected_cent: number
  remitted_cent: number
  refund_offset_cent: number
  outstanding_cent: number
  /** 结算付款（平台付给配送员；方向与代收相反，不抵减待上交）。 */
  settlement_paid_cent?: number
}

/** 对账响应的台账口径说明（0017 回填起点；不假装全历史逐事件可复现）。 */
export interface LedgerCoverage {
  covered_from: string | null
  backfilled_at: string | null
  backfilled: boolean
  /** 请求期间起点是否落在 `covered_from` 之后（true = 逐事件可复现；false = 含回填行或未指定期间）。 */
  period_covered: boolean
  note: string
}

export interface SettlementListQuery extends PagedQuery {
  subject_id?: number
  status?: string
}

export interface SettlementItemsQuery extends PagedQuery {
  subject_id?: number
  period_start?: string
  period_end?: string
  only_unsettled?: boolean
}

export interface ReconciliationQuery extends PagedQuery {
  subject_id?: number
  period_start?: string
  period_end?: string
}

export function fetchCommissionItems(query: SettlementItemsQuery): Promise<Paged<CommissionItem>> {
  return request<Paged<CommissionItem>>('GET', '/admin/commission/items', { query: { ...query } })
}

export function fetchDeliveryFeeItems(
  query: SettlementItemsQuery,
): Promise<Paged<DeliveryFeeItem>> {
  return request<Paged<DeliveryFeeItem>>('GET', '/admin/delivery-fee/items', { query: { ...query } })
}

export function fetchCommissionSettlements(query: SettlementListQuery): Promise<Paged<Settlement>> {
  return request<Paged<Settlement>>('GET', '/admin/commission/settlements', { query: { ...query } })
}

export function fetchDeliveryFeeSettlements(
  query: SettlementListQuery,
): Promise<Paged<Settlement>> {
  return request<Paged<Settlement>>('GET', '/admin/delivery-fee/settlements', {
    query: { ...query },
  })
}

export function fetchCommissionSettlementDetail(settlementNo: string): Promise<Settlement> {
  return request<Settlement>(
    'GET',
    `/admin/commission/settlements/${encodeURIComponent(settlementNo)}`,
  )
}

export function fetchDeliveryFeeSettlementDetail(settlementNo: string): Promise<Settlement> {
  return request<Settlement>(
    'GET',
    `/admin/delivery-fee/settlements/${encodeURIComponent(settlementNo)}`,
  )
}

export function confirmSettlement(
  kind: SettlementKind,
  settlementNo: string,
  idempotencyKey: string,
): Promise<Settlement> {
  return request<Settlement>(
    'POST',
    `/admin/${kind}/settlements/${encodeURIComponent(settlementNo)}/confirm`,
    { body: {}, idempotencyKey },
  )
}

/**
 * 登记结算付款（部分付款可传 `amount_cent`，缺省按待付全额结清）。
 *
 * 契约要求 `method` 必填（闭集 bank/cash/wechat/alipay/other），因此请求体整体传入；
 * `amount_cent` 传值必须 ≥ 1（≤ 0 或超过待付返回 422），待付 ≤ 0 不支持付款结清。
 */
export function paySettlement(
  kind: SettlementKind,
  settlementNo: string,
  body: PaySettlementBody,
  idempotencyKey: string,
): Promise<SettlementPayResult> {
  return request<SettlementPayResult>(
    'POST',
    `/admin/${kind}/settlements/${encodeURIComponent(settlementNo)}/pay`,
    { body, idempotencyKey },
  )
}

export function voidSettlement(
  kind: SettlementKind,
  settlementNo: string,
  idempotencyKey: string,
): Promise<SettlementVoidResult> {
  return request<SettlementVoidResult>(
    'POST',
    `/admin/${kind}/settlements/${encodeURIComponent(settlementNo)}/void`,
    { body: {}, idempotencyKey },
  )
}

export function createSettlement(
  kind: SettlementKind,
  body: { subject_id: number; period_start: string; period_end: string },
  idempotencyKey: string,
): Promise<Settlement> {
  return request<Settlement>('POST', `/admin/${kind}/settlements`, {
    body,
    idempotencyKey,
  })
}

export function fetchCustomerReconciliation(
  query: ReconciliationQuery,
): Promise<Paged<CustomerReconciliation> & { ledger?: LedgerCoverage }> {
  return request<Paged<CustomerReconciliation> & { ledger?: LedgerCoverage }>(
    'GET',
    '/admin/reconciliations/customers',
    { query: { ...query } },
  )
}

export function fetchCourierReconciliation(
  query: ReconciliationQuery,
): Promise<Paged<CourierReconciliation> & { ledger?: LedgerCoverage }> {
  return request<Paged<CourierReconciliation> & { ledger?: LedgerCoverage }>(
    'GET',
    '/admin/reconciliations/couriers',
    { query: { ...query } },
  )
}

/** 提成结算导出（`export.execute` + `commission.settle`，CSV）。 */
export function exportCommissionSettlements(
  query: SettlementListQuery,
): Promise<DownloadedFile> {
  return requestDownload('/admin/commission/settlements/export', { query: { ...query } })
}

/** 配送费结算导出（`export.execute` + `delivery_fee.settle`，CSV）。 */
export function exportDeliveryFeeSettlements(
  query: SettlementListQuery,
): Promise<DownloadedFile> {
  return requestDownload('/admin/delivery-fee/settlements/export', { query: { ...query } })
}

/** 客户对账导出（`export.execute` + `finance.reconcile`，CSV）。 */
export function exportCustomerReconciliation(
  query: ReconciliationQuery,
): Promise<DownloadedFile> {
  return requestDownload('/admin/reconciliations/customers/export', { query: { ...query } })
}
