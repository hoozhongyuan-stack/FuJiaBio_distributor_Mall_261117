/**
 * 接口封装：只做路径与参数拼装，不在这里做业务判断。
 */

import { request } from './http'
import type {
  AdminCustomerQuery,
  AdminOrderQuery,
  CouponBatch,
  CouponBatchPreview,
  CouponConfig,
  CustomerLevel,
  CustomerSummary,
  MeResponse,
  OrderDetail,
  OrderSummary,
  Paged,
  StaffLoginResponse,
} from './types'

/** 后台登录（不透明令牌只返回这一次）。 */
export function loginStaff(loginName: string, password: string): Promise<StaffLoginResponse> {
  return request<StaffLoginResponse>('POST', '/auth/staff/login', {
    body: { login_name: loginName, password },
  })
}

/** 退出登录（幂等，重复调用也是 204）。 */
export function logoutStaff(): Promise<void> {
  return request<void>('DELETE', '/auth/session')
}

/** 当前账号与权限快照。 */
export function fetchMe(): Promise<MeResponse> {
  return request<MeResponse>('GET', '/auth/me')
}

/** 后台订单列表（数据范围由后端注入）。 */
export function fetchAdminOrders(query: AdminOrderQuery): Promise<Paged<OrderSummary>> {
  return request<Paged<OrderSummary>>('GET', '/admin/orders', { query: { ...query } })
}

/** 订单详情（越权返回 403 且不返回摘要）。 */
export function fetchOrderDetail(orderNo: string): Promise<OrderDetail> {
  return request<OrderDetail>('GET', `/orders/${encodeURIComponent(orderNo)}`)
}

/** 未支付取消（必须带幂等键）。 */
export function cancelOrder(
  orderNo: string,
  reason: string,
  idempotencyKey: string,
): Promise<OrderDetail> {
  return request<OrderDetail>('POST', `/orders/${encodeURIComponent(orderNo)}/cancel`, {
    body: { reason },
    idempotencyKey,
  })
}

/** 确认出库（必须带幂等键；成本字段按双条件返回）。 */
export function confirmOutbound(orderNo: string, idempotencyKey: string): Promise<Record<string, unknown>> {
  return request<Record<string, unknown>>('POST', `/orders/${encodeURIComponent(orderNo)}/outbound`, {
    idempotencyKey,
  })
}

/** 出库后取消（生成取消单与退货入库单；必须整单，不改订单主状态）。 */
export function createCancellation(
  orderNo: string,
  body: {
    reason: string
    items: { order_item_id: number; qty: number }[]
    collected_handling?: 'none' | 'refund_to_customer' | 'keep' | null
  },
  idempotencyKey: string,
): Promise<Record<string, unknown>> {
  return request<Record<string, unknown>>(
    'POST',
    `/orders/${encodeURIComponent(orderNo)}/cancellations`,
    { body, idempotencyKey },
  )
}

/** 查询取消单（含退货入库单进度）。 */
export function fetchCancellation(cancelNo: string): Promise<Record<string, unknown>> {
  return request<Record<string, unknown>>('GET', `/cancellations/${encodeURIComponent(cancelNo)}`)
}

/** 撤销取消（取消单与退货入库单均作废，订单/库存不变）。 */
export function withdrawCancellation(
  cancelNo: string,
  idempotencyKey: string,
): Promise<Record<string, unknown>> {
  return request<Record<string, unknown>>(
    'POST',
    `/cancellations/${encodeURIComponent(cancelNo)}/withdraw`,
    { idempotencyKey },
  )
}

/** 查询退货入库单。 */
export function fetchReturnInbound(inboundNo: string): Promise<Record<string, unknown>> {
  return request<Record<string, unknown>>(
    'GET',
    `/return-inbounds/${encodeURIComponent(inboundNo)}`,
  )
}

/** 仓库验收退货入库单（唯一回补点）。 */
export function acceptReturnInbound(
  inboundNo: string,
  body: {
    items: { order_item_id: number; qty_received: number; qty_restock: number; qty_damaged: number }[]
    remark?: string | null
  },
  idempotencyKey: string,
): Promise<Record<string, unknown>> {
  return request<Record<string, unknown>>(
    'POST',
    `/return-inbounds/${encodeURIComponent(inboundNo)}/accept`,
    { body, idempotencyKey },
  )
}

/** 券配置列表。 */
export function fetchCoupons(status?: string, page = 1, pageSize = 20): Promise<Paged<CouponConfig>> {
  return request<Paged<CouponConfig>>('GET', '/admin/coupons', {
    query: { status, page, page_size: pageSize },
  })
}

/** 新建券配置（落 draft）。 */
export function createCoupon(body: Record<string, unknown>): Promise<CouponConfig> {
  return request<CouponConfig>('POST', '/admin/coupons', { body })
}

/** 改券配置状态（非法迁移 409，带顶层 `allowed_actions`）。 */
export function changeCouponStatus(couponId: number, status: string): Promise<CouponConfig> {
  return request<CouponConfig>('PUT', `/admin/coupons/${couponId}/status`, { body: { status } })
}

/** 定向发放批次列表（`marketing.view`）。 */
export function fetchCouponBatches(query: {
  coupon_id?: number
  status?: string
  page?: number
  page_size?: number
}): Promise<Paged<CouponBatch>> {
  return request<Paged<CouponBatch>>('GET', '/admin/coupon-batches', { query })
}

/** 只读预览定向发放命中/跳过/预计发券量与余量是否足够（`marketing.edit`，不占名额）。 */
export function previewCouponBatch(
  body: Record<string, unknown>,
): Promise<CouponBatchPreview> {
  return request<CouponBatchPreview>('POST', '/admin/coupon-batches/preview', { body })
}

/** 创建定向发放批次并立即发放（`marketing.edit`，必须带幂等键）。 */
export function createCouponBatch(
  body: Record<string, unknown>,
  idempotencyKey: string,
): Promise<CouponBatch> {
  return request<CouponBatch>('POST', '/admin/coupon-batches', { body, idempotencyKey })
}

/** 定向发放批次详情（`marketing.view`）。 */
export function fetchCouponBatch(batchNo: string): Promise<CouponBatch> {
  return request<CouponBatch>('GET', `/admin/coupon-batches/${encodeURIComponent(batchNo)}`)
}

/** 撤回定向发放批次（`marketing.edit`，必须带幂等键）。 */
export function withdrawCouponBatch(
  batchNo: string,
  reason: string,
  idempotencyKey: string,
): Promise<CouponBatch> {
  return request<CouponBatch>('POST', `/coupon-batches/${encodeURIComponent(batchNo)}/withdraw`, {
    body: { reason },
    idempotencyKey,
  })
}

/** 客户等级（券配置表单的适用等级）。 */
export function fetchLevels(): Promise<{ items: CustomerLevel[] }> {
  return request<{ items: CustomerLevel[] }>('GET', '/admin/customer-levels', {
    query: { active_only: true },
  })
}

/** 后台客户列表（`customer.view`；按本人客户范围自动收窄）。 */
export function fetchAdminCustomers(query: AdminCustomerQuery): Promise<Paged<CustomerSummary>> {
  return request<Paged<CustomerSummary>>('GET', '/admin/customers', { query: { ...query } })
}
