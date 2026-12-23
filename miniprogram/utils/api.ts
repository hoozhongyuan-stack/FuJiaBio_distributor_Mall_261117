/**
 * 后端接口的类型与调用封装（字段以 `contracts/openapi.yaml` 为准）。
 *
 * 页面只调这里的函数，不自己拼路径、不自己拼幂等键以外的请求头；
 * 金额字段一律是整数分（`*_cent`），需要展示时走 `utils/money`。
 */

import {
  applyDevMockLogin,
  devMockLoginResult,
  devMockMeInfo,
  hasDevMockToken,
  isDevMockEnabled,
} from './devMock'
import { del, downloadStoredFile, get, PageMeta, patch, post, upload } from './request'
import { setIdentityKind } from './session'

// ---------- 会话 ----------

export interface LoginResult {
  token: string
  identity_id: number
  expires_in_seconds: number
  identity_kind: string
  group_name?: string
  permissions?: string[]
  data_scope?: DataScope
  can_view_cost?: boolean
}

export interface DataScope {
  warehouse_ids?: number[]
  all_warehouses?: boolean
  salesperson_scope?: string
  customer_scope?: string
  months_limit?: number | null
}

export interface MeInfo {
  user_id: number
  identity_id: number
  identity_code: string
  identity_kind: string
  group_name: string
  permissions: string[]
  data_scope?: DataScope
  can_view_cost?: boolean
}

/** 开发期手机号直登（生产环境后端会 403）；仅开发者工具 develop 环境走本地 Mock。 */
export async function miniLogin(phone: string): Promise<LoginResult> {
  if (isDevMockEnabled()) {
    applyDevMockLogin()
    const result = devMockLoginResult()
    setIdentityKind(result.identity_kind)
    return result
  }
  const result = await post<LoginResult>('/auth/mini/login', { phone })
  setIdentityKind(result.identity_kind)
  return result
}

export async function fetchMe(): Promise<MeInfo> {
  if (hasDevMockToken()) {
    const me = devMockMeInfo()
    setIdentityKind(me.identity_kind)
    return me
  }
  const me = await get<MeInfo>('/auth/me')
  setIdentityKind(me.identity_kind)
  return me
}

// ---------- 仓库 ----------

export interface Warehouse {
  warehouse_id: number
  code: string
  name: string
  is_default: boolean
}

export function fetchWarehouses(): Promise<Warehouse[]> {
  return get<Warehouse[]>('/warehouses')
}

// ---------- 商品目录（游客可访问，价格字段按资格脱敏） ----------

export interface ProductSummary {
  product_id: number
  name: string
  code: string
  cover_url: string | null
  status: string
  sku_count: number
  /** 未获准查看价格时后端不返回该字段。 */
  price_range_cent?: {
    min: number
    max: number
  }
}

export interface ProductListQuery {
  category_id?: number
  keyword?: string
  page?: number
  page_size?: number
}

export function fetchProducts(query: ProductListQuery): Promise<PageMeta<ProductSummary>> {
  const data: Record<string, unknown> = {}
  if (query.category_id !== undefined) data.category_id = query.category_id
  if (query.keyword !== undefined && query.keyword !== '') data.keyword = query.keyword
  if (query.page !== undefined) data.page = query.page
  if (query.page_size !== undefined) data.page_size = query.page_size
  return get<PageMeta<ProductSummary>>('/products', data)
}

// ---------- 购物车 ----------

export interface CartItem {
  item_id: number
  sku_unit_id: number
  product_name: string
  spec_text: string
  unit_name: string
  factor_to_base: number
  qty: number
  /** 价格不可见时为 null。 */
  unit_price_cent: number | null
  price_source: string | null
  line_amount_cent: number | null
  min_order_met: boolean
  invalid_reason: string | null
}

export interface Cart {
  cart_id: number
  acting_customer_id: number | null
  price_visible: boolean
  goods_amount_cent: number | null
  items: CartItem[]
}

export function fetchCart(): Promise<Cart> {
  return get<Cart>('/cart')
}

export function addCartItem(skuUnitId: number, qty: number): Promise<Cart> {
  return post<Cart>('/cart/items', { sku_unit_id: skuUnitId, qty })
}

export function updateCartItem(itemId: number, qty: number): Promise<Cart> {
  return patch<Cart>(`/cart/items/${itemId}`, { qty })
}

export function removeCartItem(itemId: number): Promise<void> {
  return del<void>(`/cart/items/${itemId}`)
}

// ---------- 报价 ----------

export type ExpectedSlot = 'am' | 'pm'

export interface QuoteLineInput {
  sku_unit_id: number
  qty: number
}

export interface QuoteRequestInput {
  warehouse_id: number
  address_id?: number | null
  items: QuoteLineInput[]
  coupon_instance_ids?: number[]
  expected_slot?: ExpectedSlot | null
}

export interface QuoteItem {
  sku_unit_id: number
  qty: number
  base_qty: number
  unit_price_cent: number
  price_source: string
  coupon_allowed: boolean
  line_amount_cent: number
  discount_share_cent: number
}

export interface QuoteCoupon {
  coupon_instance_id: number
  coupon_id: number
  name: string
  face_cent: number
  threshold_cent: number
  discount_cent: number
  sort_no: number
  unavailable_reason: string | null
}

export interface Quote {
  quote_id: number
  quote_version: string
  warehouse_id: number
  items: QuoteItem[]
  goods_amount_cent: number
  discount_cent: number
  payable_cent: number
  coupons: QuoteCoupon[]
  payment_methods: string[]
  min_order_gap_cent: number
  expires_at: string
}

export function createQuote(body: QuoteRequestInput): Promise<Quote> {
  const payload: Record<string, unknown> = {
    warehouse_id: body.warehouse_id,
    items: body.items,
  }
  if (body.address_id !== undefined && body.address_id !== null) {
    payload.address_id = body.address_id
  }
  if (body.coupon_instance_ids !== undefined && body.coupon_instance_ids.length > 0) {
    payload.coupon_instance_ids = body.coupon_instance_ids
  }
  if (body.expected_slot !== undefined && body.expected_slot !== null) {
    payload.expected_slot = body.expected_slot
  }
  return post<Quote>('/quotes', payload)
}

// ---------- 订单 ----------

export type PaymentMethod = 'online' | 'cod'

export interface OrderSummary {
  order_no: string
  customer_status: string
  status: string
  channel: string
  company_name: string
  customer_id: number
  salesperson_id: number | null
  warehouse_id: number
  warehouse_name: string
  payment_method: string
  goods_amount_cent: number
  discount_cent: number
  payable_cent: number
  paid_cent: number
  cod_overdue: boolean
  pay_deadline_at: string | null
  placed_at: string
}

export interface OrderItem {
  order_item_id: number
  product_name: string
  spec_text: string
  unit_name: string
  factor_to_base: number
  qty: number
  unit_price_cent: number
  price_source: string
  line_amount_cent: number
  discount_share_cent: number
  net_amount_cent: number
  delivery_fee_cent: number
  returned_qty: number
  /** 该行已退金额（分）；可退额 = 净额 − 已退 − 处理中占用。 */
  refunded_cent: number
  /** 签收实收数量；未签收为 null（M3-14 客户侧差异标记）。 */
  qty_received: number | null
}

export interface OrderCouponItem {
  coupon_instance_id?: number
  coupon_id?: number
  name: string
  face_cent?: number
  discount_cent: number
  sort_no: number
}

export interface OrderReceiver {
  name: string
  phone: string
  address: string
  delivery_area?: string | null
}

export interface OrderTimelineEntry {
  at: string
  event: string
  operator: string | null
  result: string
}

export interface OrderDelivery {
  task_no: string
  task_status: string
  courier_name: string | null
  courier_phone: string | null
  signed_at: string | null
  can_force_transfer: boolean
}

export interface OrderDocuments {
  note_no: string | null
  version_no: number | null
  print_status: string | null
  receipt_status: string | null
  collection_status: string | null
}

export interface Order {
  order_no: string
  status: string
  customer_status: string
  channel: string
  payment_method: string
  warehouse_id: number
  goods_amount_cent: number
  discount_cent: number
  payable_cent: number
  paid_cent: number
  refunded_cent: number
  recovery_cent: number
  items: OrderItem[]
  coupons: OrderCouponItem[]
  receiver: OrderReceiver
  expected_slot: string | null
  pay_deadline_at: string | null
  timeline: OrderTimelineEntry[]
  delivery: OrderDelivery | null
  documents: OrderDocuments
  after_sale_deadline_at: string | null
  allowed_actions?: string[]
}

export interface OrderListQuery {
  customer_status?: string
  page?: number
  page_size?: number
}

export interface SubmitOrderInput {
  quote_id: number
  payment_method: PaymentMethod
  quote_version?: string
  remark?: string
  expected_slot?: ExpectedSlot | null
}

export function fetchOrders(query: OrderListQuery): Promise<PageMeta<OrderSummary>> {
  const data: Record<string, unknown> = {}
  if (query.customer_status !== undefined) data.customer_status = query.customer_status
  if (query.page !== undefined) data.page = query.page
  if (query.page_size !== undefined) data.page_size = query.page_size
  return get<PageMeta<OrderSummary>>('/orders', data)
}

export function fetchOrder(orderNo: string): Promise<Order> {
  return get<Order>(`/orders/${orderNo}`)
}

/** 提交订单：`Idempotency-Key` 必须由调用方复用（重复点击同一单）。 */
export function submitOrder(input: SubmitOrderInput, idempotencyKey: string): Promise<Order> {
  const payload: Record<string, unknown> = {
    quote_id: input.quote_id,
    payment_method: input.payment_method,
  }
  if (input.quote_version !== undefined) payload.quote_version = input.quote_version
  if (input.remark !== undefined && input.remark !== '') payload.remark = input.remark
  if (input.expected_slot !== undefined && input.expected_slot !== null) {
    payload.expected_slot = input.expected_slot
  }
  return post<Order>('/orders', payload, { idempotencyKey })
}

export function cancelOrder(orderNo: string, reason: string, idempotencyKey: string): Promise<Order> {
  return post<Order>(`/orders/${orderNo}/cancel`, { reason }, { idempotencyKey })
}

// ---------- 支付 ----------

export interface PaymentInfo {
  payment_no: string
  order_no: string
  channel: string
  amount_cent: number
  status: string
  paid_at: string | null
}

export interface PrepayInfo {
  timeStamp: string
  nonceStr: string
  package: string
  signType: string
  paySign: string
}

export interface PaymentResult {
  payment: PaymentInfo | null
  prepay: PrepayInfo | null
}

/** 发起支付：本地网关；`prepay` 为 null 时只能展示支付单状态。 */
export function createPayment(orderNo: string, idempotencyKey: string): Promise<PaymentResult> {
  return post<PaymentResult>(`/orders/${orderNo}/payments`, undefined, { idempotencyKey })
}

// ---------- 客户自助资料 ----------

export interface Address {
  address_id: number
  receiver: string
  phone: string
  province: string
  city: string
  district: string
  detail: string
  area_id: number | null
  is_default: boolean
}

/**
 * 我的地址：仅客户身份可用，代客身份按契约返回 403。
 * 因此这里跳过全局登出跳转，由页面按「由客户自填」降级。
 */
export function fetchAddresses(): Promise<Address[]> {
  return get<Address[]>('/customers/me/addresses', undefined, { skipAuthRedirect: true })
}

export interface CouponInstanceItem {
  coupon_instance_id: number
  coupon_id: number
  name: string
  kind: string
  face_cent: number
  threshold_cent: number
  status: string
  source: string
  claimed_at: string
  expires_at: string
  unavailable_reason: string | null
}

export type CouponListStatus = 'available' | 'used' | 'expired'

export function fetchCoupons(status: CouponListStatus): Promise<{ items: CouponInstanceItem[] }> {
  return get<{ items: CouponInstanceItem[] }>('/customers/me/coupons', { status })
}

// ---------- 业务员代客：客户列表 ----------

export interface CustomerSummary {
  customer_id: number
  company_name: string
  store_short_name: string
  contact_name: string
  phone: string
  status: string
  level_name: string | null
  salesperson_id: number | null
  payment_methods: string[]
}

export function fetchCustomers(query: {
  keyword?: string
  page?: number
  page_size?: number
}): Promise<PageMeta<CustomerSummary>> {
  const data: Record<string, unknown> = {}
  if (query.keyword !== undefined && query.keyword !== '') data.keyword = query.keyword
  if (query.page !== undefined) data.page = query.page
  if (query.page_size !== undefined) data.page_size = query.page_size
  return get<PageMeta<CustomerSummary>>('/admin/customers', data)
}

// ---------- 配送员端（M3-14） ----------

export type DeliveryTaskStatus =
  | 'pending_assign'
  | 'pending_grab'
  | 'pending_delivery'
  | 'delivering'
  | 'completed'
  | 'cancelled'

export interface DeliveryTask {
  task_no: string
  order_no: string
  status: DeliveryTaskStatus
  warehouse_name: string
  customer_company: string
  receiver: string
  receiver_phone: string
  receiver_address: string
  delivery_area: string | null
  expected_slot: ExpectedSlot | null
  box_count: number
  estimated_weight_kg: number | null
  distance_km: number | null
  eta_minutes: number | null
  receivable_cent: number
  /** 配送员单笔收益快照（未配置为 null，已取消为 0；与成本口径分离）。 */
  courier_fee_cent: number | null
  courier_id: number | null
  courier_name: string | null
  courier_phone: string | null
  abnormal_reason: string | null
  version: number
  allowed_actions?: string[]
}

export interface CourierTaskItem {
  order_item_id: number
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
}

export interface TransferRecord {
  request_id: number
  task_no: string
  from_courier_id: number
  to_courier_id: number
  initiated_by: string
  status: string
  reason: string
  created_at: string
  decided_at: string | null
}

export interface SignRecordSummary {
  signer_name: string
  courier_id: number
  pay_channel: string | null
  actual_collected_cent: number
  proof_file_id: number | null
  signed_at: string
  items: { order_item_id: number; qty_received: number }[]
  recovery_items: {
    recovery_product_id: number
    product_name: string
    unit_price_cent: number
    qty: number
    amount_cent: number
  }[]
}

export interface TransferCandidate {
  courier_id: number
  name: string
}

export interface CourierTaskDetail extends DeliveryTask {
  recovery_cent: number
  collected_cent: number
  grab_published_at: string | null
  started_at: string | null
  signed_at: string | null
  allowed_actions: string[]
  items: CourierTaskItem[]
  transfers: TransferRecord[]
  sign: SignRecordSummary | null
  transfer_candidates: TransferCandidate[]
}

export interface IncomingTransferRequest {
  request_id: number
  task_no: string
  from_courier_id: number
  from_courier_name: string
  reason: string
  status: string
  created_at: string
}

export interface RecoveryProduct {
  recovery_product_id: number
  name: string
  unit_name: string
  unit_price_cent: number
  status: string
}

export interface SignPreviewItem {
  order_item_id: number
  qty_received: number
}

export interface SignPreview {
  task_no: string
  order_no: string
  receivable_cent: number
  recovery_candidates: RecoveryProduct[]
  billable_qty: {
    order_item_id: number
    qty: number
  }[]
  /** 配送员单笔收益快照（未配置为 null，已取消为 0）。 */
  courier_fee_cent: number | null
}

export interface SignRecoveryInput {
  recovery_product_id: number
  qty: number
}

export interface SignInput {
  signer_name: string
  items: SignPreviewItem[]
  recovery_items: SignRecoveryInput[]
  actual_collected_cent: number
  pay_channel: string | null
  /** 签收凭证文件 id（`POST /files` 上传后回填；上传不等于财务收到原件）。 */
  proof_file_id?: number | null
}

export interface SignResult {
  order_no: string
  order_status: string
  recovery_cent: number
  actual_collected_cent: number
  /** 配送员单笔收益快照（未配置为 null，已取消为 0）。 */
  courier_fee_cent: number | null
  billable_qty: { order_item_id: number; qty: number }[]
  shortage_inbound_no: string | null
}

export interface RejectResult {
  task: DeliveryTask
  return_inbound_no: string | null
}

export interface TransferRequest {
  request_id: number
  task_no: string
  from_courier_id: number
  to_courier_id: number
  status: string
  reason: string
}

export interface DeliveryFeeItem {
  task_no: string
  order_no: string
  signed_at: string | null
  /** 配送员收益快照（未配置为 null，不计入 total_cent）。 */
  courier_fee_cent: number | null
}

export interface DeliveryFees {
  month: string
  total_cent: number
  settled_cent: number
  items: DeliveryFeeItem[]
}

export interface DeliveryTaskPage {
  items: DeliveryTask[]
  meta: {
    page: number
    page_size: number
    total: number
  }
}

export function fetchDeliveryTasks(query: {
  scope: 'pool' | 'mine'
  status?: DeliveryTaskStatus
  page?: number
  page_size?: number
}): Promise<DeliveryTaskPage> {
  const data: Record<string, unknown> = { scope: query.scope }
  if (query.status !== undefined) data.status = query.status
  if (query.page !== undefined) data.page = query.page
  if (query.page_size !== undefined) data.page_size = query.page_size
  return get<DeliveryTaskPage>('/delivery-tasks', data)
}

export function fetchCourierTask(taskNo: string): Promise<CourierTaskDetail> {
  return get<CourierTaskDetail>(`/delivery-tasks/${encodeURIComponent(taskNo)}`)
}

export function grabTask(taskNo: string, idempotencyKey: string): Promise<DeliveryTask> {
  return post<DeliveryTask>(
    `/delivery-tasks/${encodeURIComponent(taskNo)}/grab`,
    undefined,
    { idempotencyKey },
  )
}

export function startTask(taskNo: string, idempotencyKey: string): Promise<DeliveryTask> {
  return post<DeliveryTask>(
    `/delivery-tasks/${encodeURIComponent(taskNo)}/start`,
    undefined,
    { idempotencyKey },
  )
}

export function fetchSignPreview(taskNo: string, items: SignPreviewItem[]): Promise<SignPreview> {
  return post<SignPreview>(`/delivery-tasks/${encodeURIComponent(taskNo)}/sign-preview`, { items })
}

export function signTask(
  taskNo: string,
  input: SignInput,
  idempotencyKey: string,
): Promise<SignResult> {
  const payload: Record<string, unknown> = {
    signer_name: input.signer_name,
    items: input.items,
    recovery_items: input.recovery_items,
    actual_collected_cent: input.actual_collected_cent,
    pay_channel: input.pay_channel,
  }
  if (input.proof_file_id !== undefined) {
    payload.proof_file_id = input.proof_file_id
  }
  return post<SignResult>(
    `/delivery-tasks/${encodeURIComponent(taskNo)}/sign`,
    payload,
    { idempotencyKey },
  )
}

export function rejectTask(
  taskNo: string,
  reason: string,
  action: 'retry' | 'return',
  idempotencyKey: string,
): Promise<RejectResult> {
  return post<RejectResult>(
    `/delivery-tasks/${encodeURIComponent(taskNo)}/reject`,
    { reason, action },
    { idempotencyKey },
  )
}

export function createTransfer(
  taskNo: string,
  toCourierId: number,
  reason: string,
  idempotencyKey: string,
): Promise<TransferRequest> {
  return post<TransferRequest>(
    `/delivery-tasks/${encodeURIComponent(taskNo)}/transfer-requests`,
    { to_courier_id: toCourierId, reason, force: false },
    { idempotencyKey },
  )
}

export function fetchIncomingTransfers(): Promise<IncomingTransferRequest[]> {
  return get<IncomingTransferRequest[]>('/couriers/me/transfer-requests')
}

export function acceptTransfer(requestId: number, idempotencyKey: string): Promise<DeliveryTask> {
  return post<DeliveryTask>(`/transfer-requests/${requestId}/accept`, undefined, { idempotencyKey })
}

export function rejectTransfer(requestId: number, idempotencyKey: string): Promise<TransferRequest> {
  return post<TransferRequest>(`/transfer-requests/${requestId}/reject`, undefined, {
    idempotencyKey,
  })
}

export function fetchDeliveryFees(month: string): Promise<DeliveryFees> {
  return get<DeliveryFees>('/couriers/me/delivery-fees', { month })
}

// ---------- 业务员端：我的提成 ----------

export interface SalesmanCommissionItem {
  order_item_id: number
  order_no: string
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
  commission_kind: string
  signed_at: string
  commission_cent: number
  settled: boolean
}

export interface SalesmanCommissionReversal {
  after_sale_item_id: number
  after_sale_no: string
  order_item_id: number
  order_no: string
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
  reversal_at: string
  reversal_cent: number
  accrual_settled: boolean
}

export interface SalesmanCommission {
  month: string
  total_cent: number
  accrual_cent: number
  reversal_cent: number
  items: SalesmanCommissionItem[]
  reversals: SalesmanCommissionReversal[]
}

/** 我的提成（仅业务员本人；月份按店铺时区自然月）。 */
export function fetchSalesmanCommission(month: string): Promise<SalesmanCommission> {
  return get<SalesmanCommission>('/salesman/commission', { month })
}

// ---------- 售后（M4-10） ----------

export type AfterSaleKind = 'refund_only' | 'return_refund'

export type AfterSaleStatus =
  | 'pending_review'
  | 'approved'
  | 'rejected'
  | 'awaiting_goods'
  | 'refund_pending'
  | 'refunding'
  | 'refunded'
  | 'cancelled'
  | 'closed'

export interface AfterSaleItem {
  order_item_id: number
  product_name: string
  spec_text: string
  unit_name: string
  factor_to_base: number
  qty: number
  refund_cent: number
  received_qty: number
  restock_qty: number
  damage_qty: number
  commission_reversal_cent: number
  /** 成本快照：客户身份恒为 null（R12/U186）。 */
  restock_unit_cost: string | null
  restock_value: string | null
}

/** 售后详情附带的最近一笔退款摘要（后端 M4-10 新增；无退款单时为 null）。 */
export interface AfterSaleRefund {
  refund_no: string
  status: string
  amount_cent: number
  channel: string
  attempt_no: number
  finished_at: string | null
  fail_reason: string | null
}

export interface AfterSale {
  after_sale_no: string
  order_no: string
  customer_id: number
  company_name: string
  kind: AfterSaleKind
  status: AfterSaleStatus
  initiated_by: string
  initiator_id: number | null
  initiated_channel: string
  is_complaint: boolean
  description: string
  reason: string
  reject_reason: string | null
  reviewed_by: number | null
  reviewed_at: string | null
  warehouse_id: number | null
  received_by: number | null
  received_at: string | null
  received_mismatch: boolean
  received_remark: string
  invoice_check_required: boolean
  refund: AfterSaleRefund | null
  /** 后端按当前状态给出的可执行动作（如 `withdraw_after_sale` / `initiate_refund`）。 */
  allowed_actions?: string[]
  /** 已上传的举证文件 id；无举证时为空数组。 */
  proof_file_ids: number[]
  items: AfterSaleItem[]
  created_at: string
  cancelled_at: string | null
  closed_at: string | null
}

export interface AfterSaleLineInput {
  order_item_id: number
  qty: number
  refund_cent: number
}

export interface CreateAfterSaleInput {
  kind: AfterSaleKind
  reason: string
  description?: string
  proof_file_ids?: number[]
  items: AfterSaleLineInput[]
}

export interface AfterSaleListQuery {
  status?: string
  /** 按订单号过滤（后端支持；售后列表未传时返回本人全部售后）。 */
  order_no?: string
  page?: number
  page_size?: number
}

export interface FileUpload {
  id: number
  mime: string
  size_bytes: number
  sha256: string
  visibility: string
  created_by: number
}

export type RefundStatus = 'pending' | 'processing' | 'succeeded' | 'failed' | 'unknown'

export interface Refund {
  refund_no: string
  order_no: string
  after_sale_id: number | null
  amount_cent: number
  channel: string
  status: RefundStatus
  out_refund_no: string
  refund_id: string | null
  fail_reason: string | null
  attempt_no: number
  previous_refund_id: number | null
  refund_person: string | null
  payee: string | null
  voucher_file_id: number | null
  offline_paid_date: string | null
  remark: string
  confirmed_by: number | null
  confirmed_at: string | null
  finished_at: string | null
}

/**
 * 提交售后：`Idempotency-Key` 必填，重复点击与网络重试必须复用同一把键
 * （后端按 `(scope,key,actor)` 隔离，同键同参重放首次结果）。
 */
export function createAfterSale(
  orderNo: string,
  input: CreateAfterSaleInput,
  idempotencyKey: string,
): Promise<AfterSale> {
  const payload: Record<string, unknown> = {
    kind: input.kind,
    reason: input.reason,
    items: input.items,
  }
  if (input.description !== undefined && input.description !== '') {
    payload.description = input.description
  }
  if (input.proof_file_ids !== undefined && input.proof_file_ids.length > 0) {
    payload.proof_file_ids = input.proof_file_ids
  }
  return post<AfterSale>(`/orders/${encodeURIComponent(orderNo)}/after-sales`, payload, {
    idempotencyKey,
  })
}

/** 我的售后列表（仅客户本人；`status` 必须是后端闭集里的值）。 */
export function fetchMyAfterSales(query: AfterSaleListQuery): Promise<PageMeta<AfterSale>> {
  const data: Record<string, unknown> = {}
  if (query.status !== undefined && query.status !== '') data.status = query.status
  if (query.order_no !== undefined && query.order_no !== '') data.order_no = query.order_no
  if (query.page !== undefined) data.page = query.page
  if (query.page_size !== undefined) data.page_size = query.page_size
  return get<PageMeta<AfterSale>>('/customers/me/after-sales', data)
}

export function fetchAfterSale(afterSaleNo: string): Promise<AfterSale> {
  return get<AfterSale>(`/after-sales/${encodeURIComponent(afterSaleNo)}`)
}

/** 撤回售后（仅 `pending_review`）；`Idempotency-Key` 必填。 */
export function withdrawAfterSale(afterSaleNo: string, idempotencyKey: string): Promise<AfterSale> {
  return post<AfterSale>(
    `/after-sales/${encodeURIComponent(afterSaleNo)}/withdraw`,
    undefined,
    { idempotencyKey },
  )
}

/**
 * 上传举证文件（`POST /files`，原始字节 + 声明 MIME）。
 * 客户自助上传不受 `file.upload` 授权限制；限频 60s 10 次（429）、24h 配额 200 个（422）。
 * 可选 `Idempotency-Key`：同一张图失败重试必须复用同一把键（同键同参重放首次结果，同键异参 409）。
 */
export function uploadProofFile(
  body: ArrayBuffer,
  mime: string,
  idempotencyKey?: string,
): Promise<FileUpload> {
  return upload<FileUpload>('/files', body, mime, { idempotencyKey })
}

/**
 * 下载售后举证附件（`GET /files/{file_id}`）到本地临时路径。
 * 鉴权在服务端按售后主体判定：本人客户可下；他人/无权限 403（页面内提示，不登出）。
 */
export function downloadProofFile(fileId: number): Promise<string> {
  return downloadStoredFile(`/files/${fileId}`)
}

/** 退款详情：客户本人可查本人订单的退款（后端按 `customer_id` 判定），后台需 `refund.execute`。 */
export function fetchRefund(refundNo: string): Promise<Refund> {
  return get<Refund>(`/refunds/${encodeURIComponent(refundNo)}`)
}

// ---------- 营销展示（M5-02） ----------

export interface MarketingSlot {
  id: number
  title: string
  image_file_id: number | null
  link_type: string
  link_ref: string
  sort_no: number
  status: string
}

export interface HomeLayout {
  banners: MarketingSlot[]
  nav_items: MarketingSlot[]
  popup_ads: MarketingSlot[]
  pages: Array<{ slug: string; title: string }>
}

export interface PublishedComponent {
  component_type: string
  sort_no: number
  title: string
  config: Record<string, unknown>
  ref_ids: number[]
}

export interface PublishedPage {
  page_id: number
  slug: string
  title: string
  version_id: number
  version_no: number
  published_at: string | null
  components: PublishedComponent[]
}

/** 小程序首页已发布配置（停用/未生效/草稿由服务端过滤）。 */
export function fetchHomeLayout(): Promise<HomeLayout> {
  return get<HomeLayout>('/home-layout')
}

/** 已发布微页面（仅 published 版本；下线/草稿 404 → 页面降级默认页）。 */
export function fetchPublishedPage(slug: string): Promise<PublishedPage> {
  return get<PublishedPage>(`/pages/${encodeURIComponent(slug)}`)
}

/** 公开营销素材（visibility=public）按已认证会话下载为本地临时路径。 */
export function downloadPublicImage(fileId: number): Promise<string> {
  return downloadStoredFile(`/files/${fileId}`)
}

// ---------- 通知中心与订阅（M5-03） ----------

export interface NotificationCenterItem {
  notification_id: number
  node: string
  title: string
  body: string
  status: string
  order_id: number | null
  is_read: boolean
  read_at: string | null
  created_at: string
}

export interface NotificationCenterPage {
  items: NotificationCenterItem[]
  page: { page: number; page_size: number; total: number; unread: number }
}

export interface NotificationPreference {
  node: string
  subscribed: boolean
  authorized_at: string | null
  updated_at: string | null
}

/** 客户通知中心（仅本人站内通知，分页）。 */
export function fetchNotifications(page = 1, pageSize = 20): Promise<NotificationCenterPage> {
  return get<NotificationCenterPage>('/customers/me/notifications', {
    page,
    page_size: pageSize,
  })
}

/** 标记通知已读（幂等键必填）。 */
export function markNotificationRead(
  notificationId: number,
  idempotencyKey: string,
): Promise<NotificationCenterItem> {
  return post<NotificationCenterItem>(
    `/customers/me/notifications/${notificationId}/read`,
    {},
    { idempotencyKey },
  )
}

/** 9 节点订阅意向列表。 */
export function fetchSubscriptionPreferences(): Promise<{ items: NotificationPreference[] }> {
  return get<{ items: NotificationPreference[] }>('/customers/me/subscription-preferences')
}

/** 更新订阅意向（幂等键必填；订阅即授权留痕）。 */
export function updateSubscriptionPreference(
  node: string,
  subscribed: boolean,
  idempotencyKey: string,
): Promise<NotificationPreference> {
  return post<NotificationPreference>(
    '/customers/me/subscription-preferences',
    { node, subscribed },
    { idempotencyKey },
  )
}
