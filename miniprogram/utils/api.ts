/**
 * 后端接口的类型与调用封装（字段以 `contracts/openapi.yaml` 为准）。
 *
 * 页面只调这里的函数，不自己拼路径、不自己拼幂等键以外的请求头；
 * 金额字段一律是整数分（`*_cent`），需要展示时走 `utils/money`。
 */

import { del, get, PageMeta, patch, post } from './request'

// ---------- 会话 ----------

export interface LoginResult {
  token: string
  identity_id: number
  expires_in_seconds: number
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

/** 开发期手机号直登（生产环境后端会 403）。 */
export function miniLogin(phone: string): Promise<LoginResult> {
  return post<LoginResult>('/auth/mini/login', { phone })
}

export function fetchMe(): Promise<MeInfo> {
  return get<MeInfo>('/auth/me')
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
  items: OrderItem[]
  coupons: OrderCouponItem[]
  receiver: OrderReceiver
  expected_slot: string | null
  pay_deadline_at: string | null
  timeline: OrderTimelineEntry[]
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
