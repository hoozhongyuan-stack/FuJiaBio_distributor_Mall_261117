/**
 * 接口封装：只做路径与参数拼装，不在这里做业务判断。
 */

import { request } from './http'
import type {
  AdminOrderQuery,
  CouponConfig,
  CustomerLevel,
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

/** 客户等级（券配置表单的适用等级）。 */
export function fetchLevels(): Promise<{ items: CustomerLevel[] }> {
  return request<{ items: CustomerLevel[] }>('GET', '/admin/customer-levels', {
    query: { active_only: true },
  })
}
