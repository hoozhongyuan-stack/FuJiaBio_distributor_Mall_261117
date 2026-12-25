/**
 * 接口封装：只做路径与参数拼装，不在这里做业务判断。
 */

import { request, requestDownload, requestRaw } from './http'
import type { DownloadedFile } from './http'
import type {
  AdminCustomerQuery,
  AdminOrderQuery,
  ArchiveBatch,
  ArchiveBatchList,
  ArchivedOrderList,
  ArchivedStockList,
  AuditLog,
  BulkPriceApplyResult,
  BulkPricePreview,
  BulkPriceRequest,
  CouponBatch,
  CouponBatchPreview,
  CouponConfig,
  CustomerDetail,
  CustomerLevel,
  CustomerPriceOverview,
  CustomerPriceSetResult,
  CustomerSummary,
  DailyOrderReportList,
  DailyStockReportList,
  DashboardSummary,
  DecorationSlot,
  ExportJob,
  ExportJobFilters,
  ExportJobList,
  CustomerPaymentMethodsResult,
  CustomerTransferResult,
  InventoryStockReport,
  Material,
  MaterialGroup,
  MeResponse,
  MetaPaged,
  NotificationResendResult,
  NotificationSettings,
  NotificationTemplate,
  OrderDetail,
  OrderSummary,
  PageComponentInput,
  PageItem,
  PageRollbackResult,
  Paged,
  RecoveryRecordRow,
  ReportRebuildResult,
  ReportSnapshot,
  ReportSnapshotList,
  ManualStockIn,
  ManualStockInCreateBody,
  SalesFollowUp,
  SalesReceiptRow,
  SalesRecordQuery,
  SalesVisit,
  StaffLoginResponse,
  VarianceRegisterRow,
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

/** 客户等级（券配置表单默认取适用等级；客户等级页传 activeOnly=false 取全部）。 */
export function fetchLevels(activeOnly = true): Promise<{ items: CustomerLevel[] }> {
  return request<{ items: CustomerLevel[] }>('GET', '/admin/customer-levels', {
    query: { active_only: activeOnly },
  })
}

/** 新建/编辑客户等级（`customer.edit`；level_id 为空即新建）。 */
export function upsertCustomerLevel(body: {
  level_id?: number
  name: string
  discount_bps: number
  sort_no: number
  active: boolean
}): Promise<CustomerLevel> {
  return request<CustomerLevel>('POST', '/admin/customer-levels', { body })
}

/** 后台客户列表（`customer.view`；按本人客户范围自动收窄）。 */
export function fetchAdminCustomers(query: AdminCustomerQuery): Promise<Paged<CustomerSummary>> {
  return request<Paged<CustomerSummary>>('GET', '/admin/customers', { query: { ...query } })
}

/** 客户详情（档案 + 地址 + 归属变更记录）。 */
export function fetchAdminCustomerDetail(customerId: number): Promise<CustomerDetail> {
  return request<CustomerDetail>('GET', `/admin/customers/${customerId}`)
}

/** 编辑客户基础资料（`customer.edit`）。 */
export function updateAdminCustomer(
  customerId: number,
  body: {
    company_name: string
    store_short_name: string
    group_name: string
    contact_name: string
    phone: string
  },
): Promise<CustomerSummary> {
  return request<CustomerSummary>('PUT', `/admin/customers/${customerId}`, { body })
}

/** 启用/停用客户（`customer.edit`；approved ↔ disabled，冲突 409 平铺）。 */
export function setAdminCustomerStatus(
  customerId: number,
  status: 'approved' | 'disabled',
): Promise<CustomerSummary> {
  return request<CustomerSummary>('POST', `/admin/customers/${customerId}/status`, {
    body: { status },
  })
}

/** 调整客户等级（`customer.edit`；仅启用等级可分配）。 */
export function setAdminCustomerLevel(
  customerId: number,
  levelId: number,
): Promise<CustomerSummary> {
  return request<CustomerSummary>('PUT', `/admin/customers/${customerId}/level`, {
    body: { level_id: levelId },
  })
}

/** 注册审核（`customer.approve`；通过需等级与支付方式，驳回需原因）。 */
export function reviewAdminCustomer(
  customerId: number,
  body: {
    decision: 'approve' | 'reject'
    level_id?: number
    payment_methods?: string[]
    salesperson_id?: number
    reject_reason?: string
  },
): Promise<{
  customer_id: number
  status: string
  ownership_changed: boolean
  before_status: string
  reviewed_by: number | null
  reviewed_by_name: string | null
  reviewed_at: string | null
}> {
  return request('POST', `/admin/customers/${customerId}/review`, { body })
}

/** 客户当前生效价与专属价（`price.view`；客户不存在或不在范围 404）。 */
export function fetchCustomerPrices(customerId: number): Promise<CustomerPriceOverview> {
  return request<CustomerPriceOverview>('GET', `/admin/customers/${customerId}/prices`)
}

/** 设置单条客户专属价（`price.edit`；清空用 DELETE）。 */
export function setCustomerPrice(
  customerId: number,
  body: { sku_unit_id: number; amount_cent: number; coupon_allowed?: boolean },
): Promise<CustomerPriceSetResult> {
  return request<CustomerPriceSetResult>('PUT', `/admin/customers/${customerId}/prices`, { body })
}

/** 清空单条客户专属价（`price.edit`；回落到等级价/基础价）。 */
export function clearCustomerPrice(
  customerId: number,
  skuUnitId: number,
): Promise<{ removed: boolean }> {
  return request<{ removed: boolean }>(
    'DELETE',
    `/admin/customers/${customerId}/prices/${skuUnitId}`,
  )
}

/** 批量改价预览（`price.view`；不写库）。 */
export function previewCustomerBulkPrices(
  customerId: number,
  body: BulkPriceRequest,
): Promise<BulkPricePreview> {
  return request<BulkPricePreview>(
    'POST',
    `/admin/customers/${customerId}/prices/bulk-preview`,
    { body },
  )
}

/** 批量改价应用（`price.edit`；覆盖式，逐条留审计）。 */
export function applyCustomerBulkPrices(
  customerId: number,
  body: BulkPriceRequest,
): Promise<BulkPriceApplyResult> {
  return request<BulkPriceApplyResult>(
    'POST',
    `/admin/customers/${customerId}/prices/bulk-apply`,
    { body },
  )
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


/** 素材列表（`marketing.decorate`，R12 全店）；未分组筛选用 `ungrouped=true`（后端不接受 group_id=none）。 */
export function fetchMaterials(
  query: { kind?: string; group_id?: number; ungrouped?: boolean; page?: number; page_size?: number } = {},
): Promise<Paged<Material>> {
  return request<Paged<Material>>('GET', '/admin/materials', { query: { ...query } })
}

/** 上传公开素材（原始字节 + Content-Type；首次 201 / 同键重放 200）。B5：kind 联合扩 `video`（0027）。 */
export function uploadMaterial(
  file: Blob,
  name: string,
  kind: 'image' | 'video' | 'file',
  idempotencyKey: string,
  groupId?: number,
): Promise<Material> {
  return requestRaw<Material>('POST', '/admin/materials', {
    query: groupId ? { name, kind, group_id: groupId } : { name, kind },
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
  body: { name: string; kind: 'image' | 'video' | 'file'; group_id?: number | null },
): Promise<Material> {
  return request<Material>('PUT', `/admin/materials/${materialId}`, { body })
}

/** 素材分组列表（S9/0027；按 sort_no 升序；分页，>20 组需翻页）。 */
export function fetchMaterialGroups(query: { page?: number; page_size?: number } = {}): Promise<MetaPaged<MaterialGroup>> {
  return request<MetaPaged<MaterialGroup>>('GET', '/admin/material-groups', { query: { ...query } })
}

/** 创建素材分组（name 不重复）。 */
export function createMaterialGroup(body: { name: string; sort_no?: number }): Promise<MaterialGroup> {
  return request<MaterialGroup>('POST', '/admin/material-groups', { body })
}

/** 重命名/排序素材分组。 */
export function updateMaterialGroup(
  groupId: number,
  body: { name?: string; sort_no?: number },
): Promise<MaterialGroup> {
  return request<MaterialGroup>('PUT', `/admin/material-groups/${groupId}`, { body })
}

/** 删除素材分组（仅解绑素材，不删素材；分组被引用或有素材时 422）。 */
export function deleteMaterialGroup(groupId: number): Promise<void> {
  return request<void>('DELETE', `/admin/material-groups/${groupId}`)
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

/** 报表查询公共筛选（M5-04）。 */
export interface ReportQuery {
  date_from?: string
  date_to?: string
  warehouse_id?: number
  page?: number
  page_size?: number
}

/** 日订单经营报表（report.view；成本字段按双条件返回）。 */
export function fetchDailyOrders(query: ReportQuery = {}): Promise<DailyOrderReportList> {
  return request<DailyOrderReportList>('GET', '/admin/reports/daily-orders', {
    query: { ...query },
  })
}

/** 日库存经营报表（report.view；成本字段按双条件返回）。 */
export function fetchDailyStock(query: ReportQuery = {}): Promise<DailyStockReportList> {
  return request<DailyStockReportList>('GET', '/admin/reports/daily-stock', {
    query: { ...query },
  })
}

/** 重算报表（report.manage；幂等键必填）。 */
export function rebuildReport(
  body: { report_type: 'daily_orders' | 'daily_stock'; date_from: string; date_to: string },
  idempotencyKey: string,
): Promise<ReportRebuildResult> {
  return request<ReportRebuildResult>('POST', '/admin/reports/rebuild', {
    body,
    idempotencyKey,
  })
}

/** 报表快照列表（report.view）。 */
export function fetchReportSnapshots(
  query: {
    report_type?: 'daily_orders' | 'daily_stock'
    date_from?: string
    date_to?: string
    page?: number
    page_size?: number
  } = {},
): Promise<ReportSnapshotList> {
  return request<ReportSnapshotList>('GET', '/admin/reports/snapshots', {
    query: { ...query },
  })
}

/** 确认报表快照（report.manage；幂等键必填；已确认期间不可变）。 */
export function confirmReportSnapshot(
  body: {
    report_type: 'daily_orders' | 'daily_stock'
    period_start: string
    period_end: string
    warehouse_id?: number | null
  },
  idempotencyKey: string,
): Promise<ReportSnapshot> {
  return request<ReportSnapshot>('POST', '/admin/reports/snapshots', {
    body,
    idempotencyKey,
  })
}

/** 导出任务列表（export.execute；仅本人创建）。 */
export function fetchExportJobs(
  query: {
    export_type?: 'daily_orders' | 'daily_stock'
    status?: 'pending' | 'running' | 'succeeded' | 'failed'
    page?: number
    page_size?: number
  } = {},
): Promise<ExportJobList> {
  return request<ExportJobList>('GET', '/admin/export-jobs', { query: { ...query } })
}

/** 创建异步导出任务（export.execute；幂等键必填；首次 201 / 重放 200）。 */
export function createExportJob(
  body: { export_type: 'daily_orders' | 'daily_stock'; filters: ExportJobFilters },
  idempotencyKey: string,
): Promise<ExportJob> {
  return request<ExportJob>('POST', '/admin/export-jobs', {
    body,
    idempotencyKey,
  })
}

/** 导出任务详情（export.execute；仅创建人）。 */
export function fetchExportJob(jobNo: string): Promise<ExportJob> {
  return request<ExportJob>('GET', `/admin/export-jobs/${encodeURIComponent(jobNo)}`)
}

/** 重试失败导出任务（export.execute；仅创建人，仅 failed 可重试）。 */
export function retryExportJob(jobNo: string, idempotencyKey: string): Promise<ExportJob> {
  return request<ExportJob>('POST', `/admin/export-jobs/${encodeURIComponent(jobNo)}/retry`, {
    idempotencyKey,
  })
}

/** 下载导出产物（私有文件，仅创建人 + export.execute；带会话头取回 Blob）。 */
export function downloadExportFile(fileId: number): Promise<DownloadedFile> {
  return requestDownload(`/files/${fileId}`)
}

/** 归档批次列表（archive.manage）。 */
export function fetchArchiveBatches(
  query: {
    archive_type?: 'orders' | 'stock'
    status?: 'pending' | 'running' | 'completed' | 'failed'
    page?: number
    page_size?: number
  } = {},
): Promise<ArchiveBatchList> {
  return request<ArchiveBatchList>('GET', '/admin/archive-batches', { query: { ...query } })
}

/** 创建归档批次（archive.manage；幂等键必填，首次 201 / 重放 200）。 */
export function createArchiveBatch(
  body: { archive_type: 'orders' | 'stock' },
  idempotencyKey: string,
): Promise<ArchiveBatch> {
  return request<ArchiveBatch>('POST', '/admin/archive-batches', {
    body,
    idempotencyKey,
  })
}

/** 归档批次详情（archive.manage）。 */
export function fetchArchiveBatch(batchNo: string): Promise<ArchiveBatch> {
  return request<ArchiveBatch>('GET', `/admin/archive-batches/${encodeURIComponent(batchNo)}`)
}

/** 手工取消/置失败归档批次（archive.manage；幂等键必填）。 */
export function cancelArchiveBatch(
  batchNo: string,
  idempotencyKey: string,
): Promise<ArchiveBatch> {
  return request<ArchiveBatch>(
    'POST',
    `/admin/archive-batches/${encodeURIComponent(batchNo)}/cancel`,
    { idempotencyKey },
  )
}

/** 订单冷表查询（archive.view；from/to 必填）。 */
export function fetchArchivedOrders(query: {
  from: string
  to: string
  warehouse_id?: number
  page?: number
  page_size?: number
}): Promise<ArchivedOrderList> {
  return request<ArchivedOrderList>('GET', '/admin/archive-orders', { query: { ...query } })
}

/** 库存流水冷表查询（archive.view；from/to 必填；成本字段按双条件）。 */
export function fetchArchivedStock(query: {
  from: string
  to: string
  warehouse_id?: number
  sku_id?: number
  page?: number
  page_size?: number
}): Promise<ArchivedStockList> {
  return request<ArchivedStockList>('GET', '/admin/archive-stock', { query: { ...query } })
}

/** 工作台摘要（登录员工；按模块权限与四维范围裁剪）。 */
export function fetchDashboard(): Promise<DashboardSummary> {
  return request<DashboardSummary>('GET', '/admin/dashboard')
}

/** 客户交接（`customer.edit`；目标业务员必须在本人范围内，单客调用可循环批量）。 */
export function transferAdminCustomer(
  customerId: number,
  body: { to_salesperson_id: number; reason?: string },
): Promise<CustomerTransferResult> {
  return request<CustomerTransferResult>(
    'POST',
    `/admin/customers/${customerId}/transfer`,
    { body },
  )
}

/** 批量替换客户可用支付方式（`customer.edit`；覆盖式）。 */
export function replaceCustomerPaymentMethods(body: {
  customer_ids: number[]
  payment_methods: string[]
}): Promise<CustomerPaymentMethodsResult> {
  return request<CustomerPaymentMethodsResult>('PUT', '/admin/customers/payment-methods', {
    body,
  })
}

/** 拜访打卡列表（`GET /sales/visits`；需要 sales.edit，按客户/业务员范围由后端收窄）。 */
export function fetchSalesVisits(
  query: SalesRecordQuery = {},
): Promise<{ items: SalesVisit[] }> {
  return request<{ items: SalesVisit[] }>('GET', '/sales/visits', { query: { ...query } })
}

/** 跟进记录列表（`GET /sales/follow-ups`；需要 sales.edit）。 */
export function fetchSalesFollowUps(
  query: SalesRecordQuery = {},
): Promise<{ items: SalesFollowUp[] }> {
  return request<{ items: SalesFollowUp[] }>('GET', '/sales/follow-ups', {
    query: { ...query },
  })
}

/** 按规格编码核对库存与流水（`GET /admin/inventory/stock`；成本双条件与仓库范围由后端判定）。 */
export function fetchInventoryStock(skuCode: string): Promise<InventoryStockReport> {
  return request<InventoryStockReport>('GET', '/admin/inventory/stock', {
    query: { sku_code: skuCode },
  })
}

// ---------------------------------------------------------------------------
// B5：财务只读（S11/S12）与操作日志（S18）封装
// ---------------------------------------------------------------------------

/** 销售收款流水列表（`finance.reconcile`；分页，列表无写操作；按 order_id/customer_id 筛选）。 */
export function fetchSalesReceipts(
  query: {
    page?: number
    page_size?: number
    order_id?: number
    customer_id?: number
    method?: 'online' | 'cod' | 'refund'
    from?: string
    to?: string
  } = {},
): Promise<MetaPaged<SalesReceiptRow> & { summary?: { net_total_cent: number; receipt_total_cent: number; refund_total_cent: number } }> {
  return request<MetaPaged<SalesReceiptRow> & { summary?: { net_total_cent: number; receipt_total_cent: number; refund_total_cent: number } }>('GET', '/admin/finance/sales-receipts', {
    query: { ...query },
  })
}

/** 销售收款流水详情。 */
export function fetchSalesReceipt(entryId: number): Promise<SalesReceiptRow> {
  return request<SalesReceiptRow>('GET', `/admin/finance/sales-receipts/${entryId}`)
}

/** 回收记录列表（`finance.reconcile`；分页）。 */
export function fetchRecoveryRecords(
  query: { page?: number; page_size?: number; customer_id?: number } = {},
): Promise<MetaPaged<RecoveryRecordRow>> {
  return request<MetaPaged<RecoveryRecordRow>>('GET', '/admin/finance/recovery-records', {
    query: { ...query },
  })
}

/** 回收记录详情。 */
export function fetchRecoveryRecord(recoveryItemId: number): Promise<RecoveryRecordRow> {
  return request<RecoveryRecordRow>(
    'GET',
    `/admin/finance/recovery-records/${recoveryItemId}`,
  )
}

/** 差异核对登记列表（`finance.reconcile`；分页，只读）。 */
export function fetchVarianceRegister(
  query: { page?: number; page_size?: number } = {},
): Promise<MetaPaged<VarianceRegisterRow>> {
  return request<MetaPaged<VarianceRegisterRow>>('GET', '/admin/finance/variance-register', {
    query: { ...query },
  })
}

/** 差异核对登记详情。 */
export function fetchVarianceRegisterRow(varianceId: number): Promise<VarianceRegisterRow> {
  return request<VarianceRegisterRow>(
    'GET',
    `/admin/finance/variance-register/${varianceId}`,
  )
}

/** 操作日志分页列表（`audit.view`；列表省略 before/after 载荷）。 */
export function fetchAuditLogs(
  query: {
    page?: number
    page_size?: number
    action?: string
    object_type?: string
    result?: 'ok' | 'failed'
    from?: string
    to?: string
  } = {},
): Promise<MetaPaged<AuditLog>> {
  return request<MetaPaged<AuditLog>>('GET', '/admin/audit-logs', {
    query: { ...query },
  })
}

/** 操作日志详情（仅此处返回 before_data/after_data）。 */
export function fetchAuditLog(logId: number): Promise<AuditLog> {
  return request<AuditLog>('GET', `/admin/audit-logs/${logId}`)
}

// ---------------------------------------------------------------------------
// B5：手工入库（S13/0028；列表 purchase.view，建单/确认 stock.operate）
// ---------------------------------------------------------------------------

/** 手工入库单列表（分页 + 状态/仓库/日期筛选；成本字段双条件缺一为 null）。 */
export function fetchManualStockIns(
  query: {
    page?: number
    page_size?: number
    warehouse_id?: number
    status?: 'draft' | 'confirmed'
    date_from?: string
    date_to?: string
  } = {},
): Promise<Paged<ManualStockIn>> {
  return request<Paged<ManualStockIn>>('GET', '/admin/manual-stock-ins', {
    query: { ...query },
  })
}

/** 手工入库单详情（按单号 SG…）。 */
export function fetchManualStockIn(docNo: string): Promise<ManualStockIn> {
  return request<ManualStockIn>('GET', `/admin/manual-stock-ins/${docNo}`)
}

/** 新建手工入库单（Idempotency-Key 必填；同键同体重放 200 返回首次结果）。 */
export function createManualStockIn(
  body: ManualStockInCreateBody,
  idempotencyKey: string,
): Promise<ManualStockIn> {
  return request<ManualStockIn>('POST', '/admin/manual-stock-ins', {
    body,
    idempotencyKey,
  })
}

/** 确认手工入库（Idempotency-Key 必填；draft → confirmed，重复确认 409）。 */
export function confirmManualStockIn(
  docNo: string,
  idempotencyKey: string,
): Promise<ManualStockIn> {
  return request<ManualStockIn>('POST', `/admin/manual-stock-ins/${docNo}/confirm`, {
    idempotencyKey,
  })
}
