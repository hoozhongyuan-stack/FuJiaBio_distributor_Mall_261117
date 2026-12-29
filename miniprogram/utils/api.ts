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
import { del, downloadStoredFile, get, PageInfo, PageMeta, patch, post, put, upload } from './request'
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
  /** 默认可加购销售单位（首个上架规格的可售单位）；无可用单位时为 null。 */
  sku_unit_id?: number | null
  sku_id?: number | null
  unit_name?: string | null
  spec_text?: string | null
  min_order_qty?: number | null
  /** 是否至少有一个可加购单位（只表示可加入购物车，不校验库存）。 */
  can_add_to_cart?: boolean
  /** 未获准查看价格时后端不返回该字段。 */
  price_range_cent?: {
    min: number
    max: number
  }
}

export interface Category {
  id: number
  name: string
  parent_id: number | null
  icon_url: string | null
  sort_no: number
  product_count: number
}

export function fetchCategories(): Promise<Category[]> {
  return get<Category[]>('/categories')
}

export interface ProductUnit {
  sku_unit_id: number
  unit_name: string
  factor_to_base: number
  base_price_cent: number | null
  min_order_qty: number
  /** 未获准查看价格时为 null 且不返回 price_source。 */
  price_cent: number | null
  price_source?: string | null
  coupon_allowed: boolean
  /** 可用=实际−锁定；未获准查看价格时不返回。 */
  stock_available?: number | null
  can_add_to_cart: boolean
  estimated_weight_gram?: number | null
}

export interface ProductSku {
  sku_id: number
  code: string
  spec_text: string
  base_unit: string
  weight_kg: number | null
  units: ProductUnit[]
}

export interface ProductDetail {
  product_id: number
  name: string
  code: string
  category_id: number
  category_name: string
  status: string
  detail_html: string
  images: string[]
  skus: ProductSku[]
}

/** 商品详情（游客可访问，价格/库存按资格脱敏）。 */
export function fetchProductDetail(productId: number): Promise<ProductDetail> {
  return get<ProductDetail>(`/products/${productId}`)
}

export interface ProductListQuery {
  category_id?: number
  keyword?: string
  /**
   * V2-B-06：装修 `product_grid.ref_ids` 批量解析（逗号分隔正整数，去重后 1..100）。
   * 提供 `ids` 时忽略 `category_id`/`keyword`/`page`/`page_size`，后端按传入顺序仅回上架商品。
   */
  ids?: number[]
  page?: number
  page_size?: number
}

export function fetchProducts(query: ProductListQuery): Promise<PageMeta<ProductSummary>> {
  const data: Record<string, unknown> = {}
  if (query.ids !== undefined) {
    data.ids = query.ids.join(',')
  } else {
    if (query.category_id !== undefined) data.category_id = query.category_id
    if (query.keyword !== undefined && query.keyword !== '') data.keyword = query.keyword
    if (query.page !== undefined) data.page = query.page
    if (query.page_size !== undefined) data.page_size = query.page_size
  }
  return get<PageMeta<ProductSummary>>('/products', data)
}

// ---------- 购物车 ----------

export interface CartItem {
  item_id: number
  sku_unit_id: number
  product_name: string
  spec_text: string
  /** 商品封面公开 file_id 字符串（B-13）；无图为 null，不得裸绑到 <image>。 */
  cover_key: string | null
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

/** 改数量或换单位（契约 PATCH /cart/items/{item_id} 支持 `qty` 与 `sku_unit_id`）。 */
export function updateCartItem(itemId: number, qty: number, skuUnitId?: number): Promise<Cart> {
  const payload: Record<string, unknown> = { qty }
  if (skuUnitId !== undefined) payload.sku_unit_id = skuUnitId
  return patch<Cart>(`/cart/items/${itemId}`, payload)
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

export interface OrderSummaryItem {
  order_item_id: number
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
  unit_price_cent: number
  line_amount_cent: number
}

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
  /** 商品种数 / 总件数（后端既有字段；无商品行明细 B-04）。 */
  item_kind_count?: number
  total_qty?: number
  /** 商品明细行（B3/B-04 新增；旧后端可能不返回）。 */
  items?: OrderSummaryItem[]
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
  /** 下单留言（后端订单详情已返回；契约 Order 未列出，见 W-10）。 */
  remark?: string | null
  allowed_actions?: string[]
}

export interface OrderListQuery {
  /** 不传表示「全部」；其余为客户侧 5 态闭集。 */
  customer_status?: string
  /** 下单业务日起（含，YYYY-MM-DD，按店铺时区换算）。 */
  date_from?: string
  /** 下单业务日止（含，YYYY-MM-DD）。 */
  date_to?: string
  /** 模糊匹配订单号 / 收货人 / 收货手机号（≤50 字）。 */
  keyword?: string
  /** 按客户筛选（B3/B-15）：业务员/员工查询归属客户订单；客户身份仅可传本人。 */
  customer_id?: number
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
  if (query.customer_status !== undefined && query.customer_status !== '') {
    data.customer_status = query.customer_status
  }
  if (query.date_from !== undefined && query.date_from !== '') data.date_from = query.date_from
  if (query.date_to !== undefined && query.date_to !== '') data.date_to = query.date_to
  if (query.keyword !== undefined && query.keyword.trim() !== '') data.keyword = query.keyword.trim()
  if (query.customer_id !== undefined && query.customer_id > 0) data.customer_id = query.customer_id
  if (query.page !== undefined) data.page = query.page
  if (query.page_size !== undefined) data.page_size = query.page_size
  return get<PageMeta<OrderSummary>>('/orders', data)
}

export function fetchOrder(orderNo: string): Promise<Order> {
  return get<Order>(`/orders/${orderNo}`)
}

// ---------- 常购清单（V2-B-05，仅客户本人历史订单聚合） ----------

export interface FrequentProduct {
  product_id: number
  sku_id: number
  sku_unit_id: number
  name: string
  spec_text: string
  unit_name: string
  cover_key: string | null
  min_order_qty: number
  order_count: number
  total_qty: number
  /** 最近有效订单成交单价（分）；当前客户不具备看价资格时为 null。 */
  last_unit_price_cent: number | null
  last_ordered_at: string
}

export interface FrequentProductList {
  items: FrequentProduct[]
  page: PageInfo
  /** 聚合时间窗（天），当前固定 365。 */
  window_days: number
}

export interface FrequentProductQuery {
  page?: number
  page_size?: number
}

export function fetchFrequentProducts(query: FrequentProductQuery = {}): Promise<FrequentProductList> {
  const data: Record<string, unknown> = {}
  if (query.page !== undefined) data.page = query.page
  if (query.page_size !== undefined) data.page_size = query.page_size
  return get<FrequentProductList>('/customers/me/frequent-products', data)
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

/** 发起支付：`prepay` 为 null（含 `unknown` 在途支付单）时不拉收银台，改按支付单 GET/sync 查单收敛。 */
export function createPayment(orderNo: string, idempotencyKey: string): Promise<PaymentResult> {
  return post<PaymentResult>(`/orders/${encodeURIComponent(orderNo)}/payments`, undefined, { idempotencyKey })
}

/** 查询本地支付单（含 `unknown` 状态，仅客户本人）。 */
export function fetchPayment(paymentNo: string): Promise<PaymentInfo> {
  return get<PaymentInfo>(`/payments/${encodeURIComponent(paymentNo)}`)
}

/**
 * 主动查单并触发服务端入账/状态迁移（仅客户本人）。
 * 不新增 `Idempotency-Key` 契约参数；重复触发由后端按支付单状态与资金事务幂等收敛。
 */
export function syncPayment(paymentNo: string): Promise<PaymentInfo> {
  return post<PaymentInfo>(`/payments/${encodeURIComponent(paymentNo)}/sync`)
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

export interface AddressInput {
  receiver: string
  phone: string
  province: string
  city: string
  district: string
  detail: string
  area_id?: number | null
  is_default?: boolean
}

function addressPayload(input: AddressInput): Record<string, unknown> {
  const payload: Record<string, unknown> = {
    receiver: input.receiver,
    phone: input.phone,
    province: input.province,
    city: input.city,
    district: input.district,
    detail: input.detail,
    is_default: input.is_default === true,
  }
  if (input.area_id !== undefined && input.area_id !== null) payload.area_id = input.area_id
  return payload
}

export function createAddress(input: AddressInput): Promise<Address> {
  return post<Address>('/customers/me/addresses', addressPayload(input))
}

export function updateAddress(addressId: number, input: AddressInput): Promise<Address> {
  return put<Address>(`/customers/me/addresses/${addressId}`, addressPayload(input))
}

export function deleteAddress(addressId: number): Promise<void> {
  return del<void>(`/customers/me/addresses/${addressId}`)
}

export function setDefaultAddress(addressId: number): Promise<Address> {
  return post<Address>(`/customers/me/addresses/${addressId}/default`, {})
}

// ---------- 客户档案与采购资格申请（W-06 / W-07） ----------

export interface CustomerProfile {
  customer_id: number
  status: string
  company_name: string
  store_short_name: string
  group_name: string
  contact_name: string
  phone: string
  level_id: number | null
  level_name: string | null
  discount_bps: number | null
  payment_methods: string[]
  reject_reason: string | null
}

export interface CustomerApplicationInput {
  company_name: string
  store_short_name?: string
  group_name?: string
  contact_name: string
  phone: string
  /** 业务员邀请 token（分享路径带入）；有效时后端落邀请归因。 */
  invite_token?: string
}

/** 我的客户档案（未提交申请时后端返回 404）。 */
export function fetchCustomerProfile(): Promise<CustomerProfile> {
  return get<CustomerProfile>('/customers/me')
}

export interface InviteResolution {
  salesperson_id: number
  salesperson_name: string | null
  ownership_changed: boolean
  current_owner_id: number | null
  /** D10：邀请是否可归因到来源业务员（业务员存在且启用）；false 时附原因码。 */
  attributable: boolean
  /** D10：不可归因原因码（不含敏感信息）；可归因时为 null。当前枚举：inactive_salesperson。 */
  attribution_blocked_reason: string | null
}

/** 匿名解析邀请来源（只记录来源命中，不改归属）；邀请无效/过期/停用返回 404。 */
export function resolveInvite(token: string): Promise<InviteResolution> {
  return post<InviteResolution>(`/invites/${encodeURIComponent(token)}/resolve`)
}

/** 提交/重新提交注册资料（驳回后重提回到 pending，不新建档案）。 */
export function submitCustomerApplication(
  input: CustomerApplicationInput,
): Promise<{ customer_id: number; status: string; attribution_applied: boolean }> {
  const payload: Record<string, unknown> = {
    company_name: input.company_name,
    contact_name: input.contact_name,
    phone: input.phone,
  }
  if (input.store_short_name !== undefined && input.store_short_name !== '') {
    payload.store_short_name = input.store_short_name
  }
  if (input.group_name !== undefined && input.group_name !== '') {
    payload.group_name = input.group_name
  }
  const inviteToken = input.invite_token === undefined ? '' : input.invite_token.trim()
  if (inviteToken !== '') {
    payload.invite_token = inviteToken
  }
  return post<{ customer_id: number; status: string; attribution_applied: boolean }>(
    '/customers/applications',
    payload,
  )
}

// ---------- 协议（B3/S10，匿名可读） ----------

export interface PublicAgreement {
  code: string
  name: string
  version_no: number
  title: string
  content_html: string
  published_at: string
}

export type AgreementCode = 'register' | 'privacy'

/** 当前生效协议（仅 published 版本；无生效版本 404）。 */
export function fetchAgreement(code: AgreementCode): Promise<PublicAgreement> {
  return get<PublicAgreement>(`/agreements/${code}`)
}

// ---------- 公开店铺信息（B-12，匿名只读） ----------

/** 与契约 `PublicShopInfo` 精确一致的公开展示字段（不含敏感或内部配置）。 */
export interface ShopInfo {
  shop_name: string
  service_phone: string
  service_note: string
  logo_key: string
  address: string
  business_hours: string
  notice: string
  min_order_cent: number
  cod_enabled: boolean
  online_pay_enabled: boolean
}

/** 公开店铺信息与客服配置（匿名可读，无需登录令牌）。 */
export function fetchShopInfo(): Promise<ShopInfo> {
  return get<ShopInfo>('/shop-info')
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

/** 可领券（领券中心，B3/B-01）：仅返回进行中、未过期且已进入领取窗口的活动券。 */
export interface ClaimableCoupon {
  coupon_id: number
  name: string
  kind: string
  face_cent: number
  threshold_cent: number
  total_qty: number
  issued_qty: number
  remaining_qty: number
  per_user_limit: number
  claim_start_at: string | null
  claim_end_at: string | null
  valid_from: string
  valid_to: string
  claimed_count: number
  can_claim: boolean
  unavailable_reason: string | null
}

export function fetchClaimableCoupons(): Promise<{ items: ClaimableCoupon[] }> {
  return get<{ items: ClaimableCoupon[] }>('/coupons')
}

/** 领取优惠券：`Idempotency-Key` 必填，重复点击/网络重试复用同一把键。 */
export function claimCoupon(couponId: number, idempotencyKey: string): Promise<CouponInstanceItem> {
  return post<CouponInstanceItem>(
    `/coupons/${couponId}/claim`,
    undefined,
    { idempotencyKey },
  )
}

// ---------- 业务员代客：客户列表 ----------

export interface CustomerSummary {
  customer_id: number
  identity_code?: string
  company_name: string
  store_short_name: string
  group_name?: string
  contact_name: string
  phone: string
  status: string
  level_id?: number | null
  level_name: string | null
  salesperson_id: number | null
  payment_methods: string[]
  reject_reason?: string | null
  first_approved_at?: string | null
  reviewed_by?: number | null
  reviewed_by_name?: string | null
  reviewed_at?: string | null
  created_at?: string
}

export interface CustomerOwnershipChange {
  from_salesperson_id: number | null
  to_salesperson_id: number
  reason: string
  created_at: string
}

export interface CustomerDetail extends CustomerSummary {
  identity_code: string
  group_name: string
  reject_reason: string | null
  first_approved_at: string | null
  reviewed_by: number | null
  reviewed_by_name: string | null
  reviewed_at: string | null
  created_at: string
  addresses: Address[]
  ownership_changes: CustomerOwnershipChange[]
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

/** 客户详情（档案 + 地址 + 归属变更；需 `customer.view` 与本人范围）。 */
export function fetchCustomerDetail(customerId: number): Promise<CustomerDetail> {
  return get<CustomerDetail>(`/admin/customers/${customerId}`)
}

export interface CustomerProfileUpdateInput {
  company_name: string
  store_short_name?: string
  group_name?: string
  contact_name: string
  phone: string
}

/** 编辑客户基础资料（需 `customer.edit` 与本人范围；写审计）。 */
export function updateCustomerProfile(
  customerId: number,
  input: CustomerProfileUpdateInput,
): Promise<CustomerSummary> {
  const payload: Record<string, unknown> = {
    company_name: input.company_name,
    contact_name: input.contact_name,
    phone: input.phone,
  }
  if (input.store_short_name !== undefined) payload.store_short_name = input.store_short_name
  if (input.group_name !== undefined) payload.group_name = input.group_name
  return put<CustomerSummary>(`/admin/customers/${customerId}`, payload)
}

// ---------- 业务员：跟进记录 / 拜访打卡 / 邀请 ----------

export interface SalesFollowUpRecord {
  follow_up_id: number
  customer_id: number
  salesperson_id: number
  content: string
  created_at: string
}

export interface SalesVisitRecord {
  visit_id: number
  customer_id: number
  salesperson_id: number
  latitude: number
  longitude: number
  address_text: string
  photo_file_id: number
  checked_in_at: string
}

export interface SalesRecordQuery {
  customer_id?: number
  salesperson_id?: number
  limit?: number
}

function salesRecordParams(query: SalesRecordQuery): Record<string, unknown> {
  const data: Record<string, unknown> = {}
  if (query.customer_id !== undefined && query.customer_id > 0) data.customer_id = query.customer_id
  if (query.salesperson_id !== undefined && query.salesperson_id > 0) {
    data.salesperson_id = query.salesperson_id
  }
  if (query.limit !== undefined && query.limit > 0) data.limit = query.limit
  return data
}

export function fetchSalesFollowUps(
  query: SalesRecordQuery = {},
): Promise<{ items: SalesFollowUpRecord[] }> {
  return get<{ items: SalesFollowUpRecord[] }>('/sales/follow-ups', salesRecordParams(query))
}

export function createSalesFollowUp(
  customerId: number,
  content: string,
): Promise<{ follow_up_id: number; customer_id: number; content: string; created_at: string }> {
  return post<{ follow_up_id: number; customer_id: number; content: string; created_at: string }>(
    '/sales/follow-ups',
    { customer_id: customerId, content },
  )
}

export function fetchSalesVisits(
  query: SalesRecordQuery = {},
): Promise<{ items: SalesVisitRecord[] }> {
  return get<{ items: SalesVisitRecord[] }>('/sales/visits', salesRecordParams(query))
}

export interface SalesVisitInput {
  customer_id: number
  latitude: number
  longitude: number
  address_text: string
  photo_file_id: number
  source: 'camera'
}

/** 拜访打卡：只接受现场拍照（`source=camera`）且定位与私密照片缺一不可。 */
export function createSalesVisit(
  input: SalesVisitInput,
): Promise<{ visit_id: number; customer_id: number; checked_in_at: string; photo_file_id: number }> {
  return post<{ visit_id: number; customer_id: number; checked_in_at: string; photo_file_id: number }>(
    '/sales/visits',
    {
      customer_id: input.customer_id,
      latitude: input.latitude,
      longitude: input.longitude,
      address_text: input.address_text,
      photo_file_id: input.photo_file_id,
      source: input.source,
    },
  )
}

export interface SalesInvite {
  invite_id: number
  token: string
  sun_code_payload: string
  share_target: string
  share_ref: string | null
  expires_at: string | null
}

/** 生成业务员邀请（仅返回 token / sun_code_payload 文本；小程序码图片 B-11 未接入）。 */
export function createSalesInvite(input?: {
  share_target?: 'home' | 'product' | 'page'
  share_ref?: string
}): Promise<SalesInvite> {
  const payload: Record<string, unknown> = {
    share_target: input === undefined || input.share_target === undefined ? 'home' : input.share_target,
  }
  if (input !== undefined && input.share_ref !== undefined && input.share_ref !== '') {
    payload.share_ref = input.share_ref
  }
  return post<SalesInvite>('/sales/invites', payload)
}

export interface SalespersonPerformance {
  as_of: string
  month: string
  today_sales_cent: number
  today_order_count: number
  today_new_customer_count: number
  month_sales_cent: number
  month_order_count: number
  month_new_customer_count: number
}

/** 业务员本人业绩汇总（B3/B-02；仅业务员身份 + `sales.edit`）。 */
export function fetchSalesmanPerformance(): Promise<SalespersonPerformance> {
  return get<SalespersonPerformance>('/salesman/performance')
}

export interface CourierCashCollectionItem {
  task_no: string
  order_no: string
  signed_at: string | null
  receivable_cent: number
  confirmed_cent: number
  outstanding_cent: number
  status: 'pending' | 'partial' | 'cleared' | string
}

export interface CourierCashCollections {
  outstanding_cent: number
  items: CourierCashCollectionItem[]
}

/** 配送员代收货款待上交（B3/B-06；仅本人名下代收行）。 */
export function fetchCourierCashCollections(): Promise<CourierCashCollections> {
  return get<CourierCashCollections>('/couriers/me/cash-collections')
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
  /** 门店简称（未维护为空串，展示可回退公司名）。 */
  store_short_name?: string
  receiver: string
  /** 客户手机号；`scope=pool` 大厅列表领取前为 null，抢单后本人任务/详情可见。 */
  receiver_phone: string | null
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
  /** 商品封面键（B3/B-16；旧后端可能不返回）。 */
  image_key?: string | null
}

export interface CourierTaskHistoryEntry {
  at: string
  event: string
  result: string
  operator: string | null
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
  /** 订单备注（配送备注）；无备注为空串。 */
  remark: string
  allowed_actions: string[]
  items: CourierTaskItem[]
  /** 状态变更历史（B3/B-16；旧后端可能不返回）。 */
  history?: CourierTaskHistoryEntry[]
  transfers: TransferRecord[]
  sign: SignRecordSummary | null
  transfer_candidates: TransferCandidate[]
}

/** 抢单大厅池内只读详情（C17：复用任务详情展示字段，隐藏客户手机号）。 */
export interface PoolTaskDetail {
  task_no: string
  order_no: string
  status: 'pending_grab'
  warehouse_name: string
  customer_company: string
  store_short_name: string
  receiver: string
  /** 领取前脱敏固定为 null（不展示客户手机号）。 */
  receiver_phone: null
  receiver_address: string
  delivery_area: string | null
  expected_slot: ExpectedSlot | null
  box_count: number
  estimated_weight_kg: number | null
  receivable_cent: number
  courier_fee_cent: number | null
  remark: string
  allowed_actions: string[]
  items: CourierTaskItem[]
}

export interface IncomingTransferRequest {
  request_id: number
  task_no: string
  from_courier_id: number
  from_courier_name: string
  reason: string
  status: string
  created_at: string
  /** 客户公司名（盲接展示，隐藏电话）。 */
  customer_company: string
  /** 门店简称（未维护为空串，展示可回退公司名）。 */
  store_short_name: string
  receiver_address: string
  box_count: number
  receivable_cent: number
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
  /** 是否已进入已确认/已支付结算单（B3/B-08）。 */
  settled?: boolean
  /** 客户公司/门店名（B3/B-08）。 */
  customer_company?: string
  warehouse_name?: string
}

export interface PendingDeliveryFeeItem {
  task_no: string
  order_no: string
  status: string
  courier_fee_cent: number | null
  customer_company: string
  warehouse_name: string
}

export interface DeliveryFees {
  month: string
  total_cent: number
  settled_cent: number
  /** 待结算 = total_cent - settled_cent（B3/B-08）。 */
  pending_settle_cent?: number
  /** 待签收预估 = Σ 未签收任务收益（B3/B-08）。 */
  pending_sign_cent?: number
  pending_sign_count?: number
  items: DeliveryFeeItem[]
  pending_items?: PendingDeliveryFeeItem[]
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
  /** 仅拉异常单：后端按「abnormal_reason 非空且状态非 completed/cancelled」过滤（已签收/退仓历史单不混入）。 */
  abnormal_only?: boolean
  page?: number
  page_size?: number
}): Promise<DeliveryTaskPage> {
  const data: Record<string, unknown> = { scope: query.scope }
  if (query.status !== undefined) data.status = query.status
  if (query.abnormal_only !== undefined) data.abnormal_only = query.abnormal_only
  if (query.page !== undefined) data.page = query.page
  if (query.page_size !== undefined) data.page_size = query.page_size
  return get<DeliveryTaskPage>('/delivery-tasks', data)
}

export function fetchCourierTask(taskNo: string): Promise<CourierTaskDetail> {
  return get<CourierTaskDetail>(`/delivery-tasks/${encodeURIComponent(taskNo)}`)
}

/** 抢单大厅池内只读详情（仅 `pending_grab`；客户手机号由后端置 null）。 */
export function fetchPoolTaskDetail(taskNo: string): Promise<PoolTaskDetail> {
  return get<PoolTaskDetail>(`/delivery-tasks/${encodeURIComponent(taskNo)}/pool-detail`)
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
  /** 提成冲减额：客户侧列表/详情恒为 null（员工/后台才返回原值）。 */
  commission_reversal_cent: number | null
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
  notices?: MarketingSlot[]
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

// ---------- 发票抬头 / 开票申请（M4，订单详情入口 W-10；我的发票页 W-08 属 MP-B2） ----------

export interface InvoiceTitle {
  id: number
  customer_id: number
  title_type: string
  title_name: string
  tax_no: string | null
  contact_phone: string
}

export interface InvoiceTitleInput {
  title_type: 'personal' | 'company'
  title_name: string
  tax_no?: string | null
  contact_phone?: string
}

export type InvoiceStatus = 'issued' | 'partially_red_flushed' | 'fully_red_flushed'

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
  reviewed_by: number | null
  reviewed_at: string | null
  /** 已开发票号（未开票为 null，V2-B-08 必填字段）。 */
  invoice_no: string | null
  /** 已开发票状态（未开票为 null）。 */
  invoice_status: InvoiceStatus | null
  /** 发票开具日期 YYYY-MM-DD（未开票为 null）。 */
  issued_date: string | null
  /** 发票附件私有文件 id（未开票为 null；下载走 `GET /files/{file_id}`）。 */
  invoice_file_id: number | null
}

export interface InvoiceRedFlush {
  red_invoice_no: string
  amount_cent: number
  reason: string
  file_id: number
}

/** 已登记发票（契约 `Invoice`；文件仅暴露 `file_id`，不返回 `file_url`）。 */
export interface Invoice {
  invoice_no: string
  application_no?: string
  order_no?: string
  invoice_type: string
  amount_cent: number
  red_flushed_cent: number
  status: string
  issued_date?: string
  file_id: number
  file_version?: number
  red_flushes?: InvoiceRedFlush[]
}

export function fetchInvoiceTitles(): Promise<{ items: InvoiceTitle[]; page: PageInfo }> {
  return get<{ items: InvoiceTitle[]; page: PageInfo }>('/customers/me/invoice-titles')
}

function invoiceTitlePayload(input: InvoiceTitleInput): Record<string, unknown> {
  const payload: Record<string, unknown> = {
    title_type: input.title_type,
    title_name: input.title_name,
  }
  if (input.tax_no !== undefined && input.tax_no !== null && input.tax_no !== '') {
    payload.tax_no = input.tax_no
  }
  if (input.contact_phone !== undefined && input.contact_phone !== '') {
    payload.contact_phone = input.contact_phone
  }
  return payload
}

export function createInvoiceTitle(input: InvoiceTitleInput): Promise<InvoiceTitle> {
  return post<InvoiceTitle>('/customers/me/invoice-titles', invoiceTitlePayload(input))
}

export function updateInvoiceTitle(titleId: number, input: InvoiceTitleInput): Promise<InvoiceTitle> {
  return put<InvoiceTitle>(`/customers/me/invoice-titles/${titleId}`, invoiceTitlePayload(input))
}

export function deleteInvoiceTitle(titleId: number): Promise<{ deleted: boolean; id: number }> {
  return del<{ deleted: boolean; id: number }>(`/customers/me/invoice-titles/${titleId}`)
}

/** 申请开票：`Idempotency-Key` 必填，重复点击/重试复用同一把键。 */
export function applyInvoice(
  orderNo: string,
  titleId: number,
  amountCent: number,
  idempotencyKey: string,
): Promise<InvoiceApplication> {
  return post<InvoiceApplication>(
    `/orders/${encodeURIComponent(orderNo)}/invoice-applications`,
    { title_id: titleId, amount_cent: amountCent },
    { idempotencyKey },
  )
}

export interface InvoiceApplicationListQuery {
  /** 闭集 submitted / accepted / rejected / issued（B3/B-05）。 */
  status?: string
  /** 按订单号筛选（B3/B-05；最长 64 字符，空串忽略）。 */
  order_no?: string
  page?: number
  page_size?: number
}

/**
 * 我的发票申请列表（B3/B-05 支持 status 与 order_no 筛选）。
 * 兼容旧调用：传数字时按 `fetchMyInvoiceApplications(page, pageSize)` 处理。
 */
export function fetchMyInvoiceApplications(
  query: InvoiceApplicationListQuery | number = 1,
  pageSize = 50,
): Promise<{ items: InvoiceApplication[]; page: PageInfo }> {
  const data: Record<string, unknown> = {}
  if (typeof query === 'number') {
    data.page = query
    data.page_size = pageSize
  } else {
    if (query.status !== undefined && query.status !== '') data.status = query.status
    if (query.order_no !== undefined && query.order_no.trim() !== '') {
      data.order_no = query.order_no.trim()
    }
    data.page = query.page === undefined ? 1 : query.page
    data.page_size = query.page_size === undefined ? 50 : query.page_size
  }
  return get<{ items: InvoiceApplication[]; page: PageInfo }>('/customers/me/invoice-applications', data)
}

/** 发票申请详情（`GET /invoice-applications/{application_no}`，客户本人）。 */
export function fetchInvoiceApplication(applicationNo: string): Promise<InvoiceApplication> {
  return get<InvoiceApplication>(`/invoice-applications/${encodeURIComponent(applicationNo)}`)
}

/** 发票详情（`GET /invoices/{invoice_no}`，含 `file_id` 与红冲记录）。 */
export function fetchInvoice(invoiceNo: string): Promise<Invoice> {
  return get<Invoice>(`/invoices/${encodeURIComponent(invoiceNo)}`)
}

/** 发票附件经 `GET /files/{file_id}` 带会话鉴权下载到本地临时路径。 */
export function downloadInvoiceFile(fileId: number): Promise<string> {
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
