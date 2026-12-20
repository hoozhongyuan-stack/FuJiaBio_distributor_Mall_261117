/**
 * M4 逆向与账务接口（售后 / 退款 / 发票 / 采购 / 库存作业 / 结算对账）。
 *
 * 只做路径与参数拼装；业务判断留在页面与后端（AGENTS.md R12）。
 * 金额一律整数分（`*_cent`），展示统一走 `utils/money.ts`。
 */

import { request } from './http'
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

export function fetchAdminAfterSales(query: AfterSaleListQuery): Promise<Paged<AfterSale>> {
  return request<Paged<AfterSale>>('GET', '/admin/after-sales', { query: { ...query } })
}

export function fetchAfterSaleDetail(afterSaleNo: string): Promise<AfterSale> {
  return request<AfterSale>('GET', `/after-sales/${encodeURIComponent(afterSaleNo)}`)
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

export function fetchAdminRefunds(query: RefundListQuery): Promise<Paged<Refund>> {
  return request<Paged<Refund>>('GET', '/admin/refunds', { query: { ...query } })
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

// ---------------------------------------------------------------- 发票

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
}

export interface InvoiceListQuery {
  status?: string
  order_no?: string
  page?: number
  page_size?: number
}

export function fetchInvoiceApplications(
  query: InvoiceListQuery,
): Promise<Paged<InvoiceApplication>> {
  return request<Paged<InvoiceApplication>>('GET', '/admin/invoice-applications', {
    query: { ...query },
  })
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
  items: {
    id: number
    po_item_id: number
    sku_id: number
    qty_base: number
    unit_price_cent: number
    amount_cent: number
    returnable_base: number
  }[]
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
  date_from?: string
  date_to?: string
}

export function fetchSuppliers(
  query: PagedQuery & { status?: string; keyword?: string },
): Promise<Paged<Supplier>> {
  return request<Paged<Supplier>>('GET', '/admin/suppliers', { query: { ...query } })
}

export function fetchPurchaseOrders(query: PurchaseDocQuery): Promise<Paged<PurchaseOrder>> {
  return request<Paged<PurchaseOrder>>('GET', '/admin/purchase-orders', { query: { ...query } })
}

export function fetchPurchaseReceipts(query: PurchaseDocQuery): Promise<Paged<PurchaseReceipt>> {
  return request<Paged<PurchaseReceipt>>('GET', '/admin/purchase-receipts', { query: { ...query } })
}

export function fetchPurchaseReturns(query: PurchaseDocQuery): Promise<Paged<PurchaseReturn>> {
  return request<Paged<PurchaseReturn>>('GET', '/admin/purchase-returns', { query: { ...query } })
}

export function fetchSupplierPayments(
  query: PurchaseDocQuery & { kind?: string },
): Promise<Paged<SupplierPayment>> {
  return request<Paged<SupplierPayment>>('GET', '/admin/supplier-payments', { query: { ...query } })
}

export function fetchSupplierSettlements(
  query: PagedQuery & { supplier_id?: number; status?: string },
): Promise<Paged<SupplierSettlement>> {
  return request<Paged<SupplierSettlement>>('GET', '/admin/supplier-settlements', {
    query: { ...query },
  })
}

export function fetchSupplierReconciliation(
  query: PagedQuery & { supplier_id?: number },
): Promise<Paged<SupplierReconciliation>> {
  return request<Paged<SupplierReconciliation>>('GET', '/admin/reconciliations/suppliers', {
    query: { ...query },
  })
}

export function submitPurchaseOrder(poNo: string, idempotencyKey: string): Promise<PurchaseOrder> {
  return request<PurchaseOrder>(
    'POST',
    `/admin/purchase-orders/${encodeURIComponent(poNo)}/submit`,
    { body: {}, idempotencyKey },
  )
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
): Promise<Record<string, unknown>> {
  return request<Record<string, unknown>>(
    'POST',
    `/admin/supplier-settlements/${settlementId}/void`,
    { body: {}, idempotencyKey },
  )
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
}

export interface TransferItem {
  sku_id: number
  qty: number
  unit_cost: string | null
  amount: string | null
  qty_received: number
  qty_variance: number
  in_transit_base: number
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

export function fetchStockCounts(query: StockDocQuery): Promise<Paged<StockCount>> {
  return request<Paged<StockCount>>('GET', '/admin/stock-counts', { query: { ...query } })
}

export function fetchStockCountDetail(countNo: string): Promise<StockCount> {
  return request<StockCount>('GET', `/admin/stock-counts/${encodeURIComponent(countNo)}`)
}

export function startStockCount(countNo: string, idempotencyKey: string): Promise<StockCount> {
  return request<StockCount>('POST', `/admin/stock-counts/${encodeURIComponent(countNo)}/start`, {
    body: {},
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
  query: PagedQuery & { status?: string; warehouse_id?: number },
): Promise<Paged<ShortageTicket>> {
  return request<Paged<ShortageTicket>>('GET', '/admin/stock-shortage-tickets', {
    query: { ...query },
  })
}

export function fetchTransfers(
  query: StockDocQuery & { from_warehouse_id?: number; to_warehouse_id?: number },
): Promise<Paged<Transfer>> {
  return request<Paged<Transfer>>('GET', '/admin/transfers', { query: { ...query } })
}

export function fetchTransferDetail(transferNo: string): Promise<Transfer> {
  return request<Transfer>('GET', `/admin/transfers/${encodeURIComponent(transferNo)}`)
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

export function fetchStockOutbounds(
  query: StockDocQuery & { kind?: string },
): Promise<Paged<StockOutbound>> {
  return request<Paged<StockOutbound>>('GET', '/admin/stock-outbounds', { query: { ...query } })
}

export function fetchStockOutboundDetail(outboundNo: string): Promise<StockOutbound> {
  return request<StockOutbound>('GET', `/admin/stock-outbounds/${encodeURIComponent(outboundNo)}`)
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
}

export interface CommissionItem {
  order_item_id: number
  order_no: string
  salesperson_id: number
  commission_kind: string
  commission_cent: number
  settled: boolean
  signed_at: string | null
}

export interface DeliveryFeeItem {
  task_id: number
  task_no: string
  order_no: string
  courier_id: number
  delivery_fee_cent: number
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

function settlementAction(
  kind: 'commission' | 'delivery-fee',
  settlementNo: string,
  action: 'confirm' | 'pay' | 'void',
  body: Record<string, unknown>,
  idempotencyKey: string,
): Promise<Settlement | Record<string, unknown>> {
  return request<Settlement | Record<string, unknown>>(
    'POST',
    `/admin/${kind}/settlements/${encodeURIComponent(settlementNo)}/${action}`,
    { body, idempotencyKey },
  )
}

export function confirmSettlement(
  kind: 'commission' | 'delivery-fee',
  settlementNo: string,
  idempotencyKey: string,
): Promise<Settlement | Record<string, unknown>> {
  return settlementAction(kind, settlementNo, 'confirm', {}, idempotencyKey)
}

export function paySettlement(
  kind: 'commission' | 'delivery-fee',
  settlementNo: string,
  amountCent: number | null,
  idempotencyKey: string,
): Promise<Settlement | Record<string, unknown>> {
  return settlementAction(
    kind,
    settlementNo,
    'pay',
    { amount_cent: amountCent },
    idempotencyKey,
  )
}

export function voidSettlement(
  kind: 'commission' | 'delivery-fee',
  settlementNo: string,
  idempotencyKey: string,
): Promise<Settlement | Record<string, unknown>> {
  return settlementAction(kind, settlementNo, 'void', {}, idempotencyKey)
}

export function createSettlement(
  kind: 'commission' | 'delivery-fee',
  body: { subject_id: number; period_start: string; period_end: string },
  idempotencyKey: string,
): Promise<Settlement | Record<string, unknown>> {
  return request<Settlement | Record<string, unknown>>('POST', `/admin/${kind}/settlements`, {
    body,
    idempotencyKey,
  })
}

export function fetchCustomerReconciliation(
  query: PagedQuery & { period_start?: string; period_end?: string },
): Promise<Paged<CustomerReconciliation>> {
  return request<Paged<CustomerReconciliation>>('GET', '/admin/reconciliations/customers', {
    query: { ...query },
  })
}

export function fetchCourierReconciliation(
  query: PagedQuery & { period_start?: string; period_end?: string },
): Promise<Paged<CourierReconciliation>> {
  return request<Paged<CourierReconciliation>>('GET', '/admin/reconciliations/couriers', {
    query: { ...query },
  })
}
