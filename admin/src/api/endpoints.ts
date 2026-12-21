/**
 * 接口封装：只做路径与参数拼装，不在这里做业务判断。
 */

import { request, requestDownload, requestRaw } from './http'
import type {
  AdminCustomerQuery,
  AdminOrderQuery,
  CouponBatch,
  CouponBatchPreview,
  CouponConfig,
  CustomerLevel,
  CustomerSummary,
  DecorationSlot,
  Material,
  MeResponse,
  NotificationResendResult,
  NotificationSettings,
  NotificationTemplate,
  OrderDetail,
  OrderSummary,
  PageComponentInput,
  PageItem,
  PageRollbackResult,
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

/** 微页面列表（`marketing.decorate`）。 */
export function fetchPages(page = 1, pageSize = 20): Promise<Paged<PageItem>> {
  return request<Paged<PageItem>>('GET', '/admin/pages', {
    query: { page, page_size: pageSize },
  })
}

/** 新建微页面（草稿 v1）。 */
export function createPage(body: {
  slug: string
  title: string
  remark?: string
  components: PageComponentInput[]
}): Promise<PageItem> {
  return request<PageItem>('POST', '/admin/pages', { body })
}

/** 微页面详情（含版本与组件）。 */
export function fetchPage(pageId: number): Promise<PageItem> {
  return request<PageItem>('GET', `/admin/pages/${pageId}`)
}

/** 保存微页面草稿。 */
export function savePageDraft(
  pageId: number,
  body: { title: string; remark?: string; components: PageComponentInput[] },
): Promise<PageItem> {
  return request<PageItem>('PUT', `/admin/pages/${pageId}`, { body })
}

/** 发布当前草稿（必须带幂等键）。 */
export function publishPage(pageId: number, idempotencyKey: string): Promise<PageItem> {
  return request<PageItem>('POST', `/admin/pages/${pageId}/publish`, { idempotencyKey })
}

/** 回滚到历史版本（必须带幂等键）。 */
export function rollbackPage(
  pageId: number,
  versionId: number,
  idempotencyKey: string,
): Promise<PageRollbackResult> {
  return request<PageRollbackResult>('POST', `/admin/pages/${pageId}/rollback`, {
    body: { version_id: versionId },
    idempotencyKey,
  })
}

/** 下线微页面。 */
export function offlinePage(pageId: number): Promise<PageItem> {
  return request<PageItem>('POST', `/admin/pages/${pageId}/offline`)
}

export type SlotResource = 'banners' | 'nav-items' | 'popup-ads'

export interface SlotPayload {
  title: string
  image_file_id?: number | null
  link_type: string
  link_ref?: string
  sort_no: number
  status: string
  start_at?: string | null
  end_at?: string | null
}

/** Banner / 导航 / 弹窗列表。 */
export function fetchSlots(
  resource: SlotResource,
  query: { status?: string; page?: number; page_size?: number } = {},
): Promise<Paged<DecorationSlot>> {
  return request<Paged<DecorationSlot>>('GET', `/admin/${resource}`, { query: { ...query } })
}

/** 新建 Banner / 导航 / 弹窗。 */
export function createSlot(resource: SlotResource, body: SlotPayload): Promise<DecorationSlot> {
  return request<DecorationSlot>('POST', `/admin/${resource}`, { body })
}

/** 编辑 Banner / 导航 / 弹窗内容（不改状态）。 */
export function updateSlot(
  resource: SlotResource,
  slotId: number,
  body: SlotPayload,
): Promise<DecorationSlot> {
  return request<DecorationSlot>('PUT', `/admin/${resource}/${slotId}`, { body })
}

/** Banner / 导航 / 弹窗上下线。 */
export function changeSlotStatus(
  resource: SlotResource,
  slotId: number,
  status: string,
): Promise<DecorationSlot> {
  return request<DecorationSlot>('POST', `/admin/${resource}/${slotId}/status`, {
    body: { status },
  })
}


/** 素材列表（`marketing.decorate`，R12 全店）。 */
export function fetchMaterials(
  query: { kind?: string; page?: number; page_size?: number } = {},
): Promise<Paged<Material>> {
  return request<Paged<Material>>('GET', '/admin/materials', { query: { ...query } })
}

/** 上传公开素材（原始字节 + Content-Type；首次 201 / 同键重放 200）。 */
export function uploadMaterial(
  file: Blob,
  name: string,
  kind: 'image' | 'file',
  idempotencyKey: string,
): Promise<Material> {
  return requestRaw<Material>('POST', '/admin/materials', {
    query: { name, kind },
    body: file,
    contentType: file.type || 'application/octet-stream',
    idempotencyKey,
  })
}

/** 素材详情。 */
export function fetchMaterial(materialId: number): Promise<Material> {
  return request<Material>('GET', `/admin/materials/${materialId}`)
}

/** 更新素材名称/类型。 */
export function updateMaterial(
  materialId: number,
  body: { name: string; kind: 'image' | 'file' },
): Promise<Material> {
  return request<Material>('PUT', `/admin/materials/${materialId}`, { body })
}

/** 删除素材（被引用时 422）。 */
export function deleteMaterial(materialId: number): Promise<void> {
  return request<void>('DELETE', `/admin/materials/${materialId}`)
}


/** 公开素材缩略预览（走带会话头的二进制下载，转对象 URL）。 */
export async function fetchMaterialPreview(fileId: number): Promise<string> {
  const downloaded = await requestDownload(`/files/${fileId}`)
  if (typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function') {
    return URL.createObjectURL(downloaded.blob)
  }
  return ''
}

/** 通知模板列表（9 节点；notification.manage）。 */
export function fetchNotificationTemplates(): Promise<{ items: NotificationTemplate[] }> {
  return request<{ items: NotificationTemplate[] }>('GET', '/admin/notification-templates')
}

/** 按节点更新通知模板（幂等键必填）。 */
export function updateNotificationTemplate(
  node: string,
  body: { title: string; body_template: string },
  idempotencyKey: string,
): Promise<NotificationTemplate> {
  return request<NotificationTemplate>('PUT', `/admin/notification-templates/${node}`, {
    body,
    idempotencyKey,
  })
}

/** 通知开关与本地订阅网关模式。 */
export function fetchNotificationSettings(): Promise<NotificationSettings> {
  return request<NotificationSettings>('GET', '/admin/notification-settings')
}

/** 更新通知开关/本地网关模式（幂等键必填）。 */
export function updateNotificationSettings(
  body: { inapp_enabled: boolean; subscribe_enabled: boolean; gateway_mode: string },
  idempotencyKey: string,
): Promise<NotificationSettings> {
  return request<NotificationSettings>('PUT', '/admin/notification-settings', {
    body,
    idempotencyKey,
  })
}

/** 人工重发通知（幂等键必填）。 */
export function resendNotification(
  notificationId: number,
  idempotencyKey: string,
): Promise<NotificationResendResult> {
  return request<NotificationResendResult>(
    'POST',
    `/admin/notifications/${notificationId}/resend`,
    { idempotencyKey },
  )
}
