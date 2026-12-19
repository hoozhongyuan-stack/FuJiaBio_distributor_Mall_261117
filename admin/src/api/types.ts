/**
 * 后台接口类型（来源：`contracts/openapi.yaml`）。
 *
 * 金额字段一律整数分（`*_cent`），模板展示统一走 `utils/money.ts`；
 * 这里不把分转成元，避免同一字段两处口径。
 */

/** 分页元信息。 */
export interface PageMeta {
  page: number
  page_size: number
  total: number
}

/** 分页响应。 */
export interface Paged<T> {
  items: T[]
  page: PageMeta
}

/** `GET /auth/staff/login` 响应。 */
export interface StaffLoginResponse {
  token: string
  expires_at: string
  user_id: number
  identity_id: number
  identity_code: string
}

/** `GET /auth/me` 响应。 */
export interface MeResponse {
  user_id: number
  identity_id: number
  identity_code: string
  identity_kind: 'customer' | 'salesperson' | 'courier' | 'staff'
  group_name: string
  permissions: string[]
  data_scope: {
    warehouse_ids: number[]
    all_warehouses: boolean
    salesperson_scope: string
    customer_scope: string
    months_limit: number | null
  }
  can_view_cost: boolean
}

/** 客户侧 5 态。 */
export type CustomerStatus =
  | 'pending_payment'
  | 'pending_shipment'
  | 'shipping'
  | 'completed'
  | 'cancelled'

/** 订单列表行（`OrderSummary`）。 */
export interface OrderSummary {
  order_no: string
  customer_status: CustomerStatus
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
  allowed_actions?: string[]
}

/** 订单明细行。 */
export interface OrderItem {
  order_item_id?: number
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

/** 订单券明细（`order_coupons`）。 */
export interface OrderCoupon {
  coupon_instance_id: number
  coupon_id: number
  name: string
  face_cent: number
  discount_cent: number
  sort_no: number
}

/** 订单时间线。 */
export interface OrderTimelineEntry {
  at: string
  event: string
  operator: string | null
  result: string
}

/** 订单详情（`Order`）。 */
export interface OrderDetail {
  order_no: string
  status: string
  customer_status: CustomerStatus
  channel: string
  payment_method: string
  warehouse_id: number
  goods_amount_cent: number
  discount_cent: number
  payable_cent: number
  paid_cent: number
  refunded_cent: number
  items: OrderItem[]
  coupons: OrderCoupon[]
  receiver: {
    name: string
    phone: string
    address: string
    delivery_area: string | null
  }
  expected_slot: string | null
  pay_deadline_at: string | null
  timeline: OrderTimelineEntry[]
  allowed_actions?: string[]
  version: number
}

/** 券配置（后台营销）。 */
export interface CouponConfig {
  coupon_id: number
  name: string
  kind: 'threshold' | 'no_threshold'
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
  status: 'draft' | 'active' | 'paused' | 'ended'
  level_ids: number[]
  category_ids: number[]
  sku_ids: number[]
}

/** `GET /admin/customer-levels` 响应项。 */
export interface CustomerLevel {
  level_id: number
  name: string
  discount_bps: number
  sort_no: number
  active: boolean
}

/** 后台订单列表筛选（`GET /admin/orders`）。 */
export interface AdminOrderQuery {
  order_no?: string
  placed_from?: string
  placed_to?: string
  company?: string
  phone?: string
  salesperson_id?: number
  warehouse_id?: number
  payment_method?: string
  status?: string
  cod_overdue?: boolean
  page?: number
  page_size?: number
}
