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

/** 分页响应（M3 后台列表统一用 `meta`）。 */
export interface MetaPaged<T> {
  items: T[]
  meta: PageMeta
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
  /** M3-13：待打印队列列。 */
  item_kind_count?: number
  total_qty?: number
  print_status?: PrintStatus | null
  note_no?: string | null
  version_no?: number | null
  print_count?: number
  last_printed_at?: string | null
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
  /** 已退数量（销售单位；订单详情返回，代客发起售后算可退量用）。 */
  returned_qty?: number
  /** 已退金额（分；订单详情返回，代客发起售后算可退净额用）。 */
  refunded_cent?: number
  /** 签收实收数量（销售单位）；未签收为 null。 */
  qty_received?: number | null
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
  /** M3-13：履约只读派生段（缺口 #15）。 */
  delivery?: OrderDelivery | null
  documents?: OrderDocuments
  after_sale_deadline_at?: string | null
  allowed_actions?: string[]
  version: number
}

/** 订单详情履约只读段。 */
export interface OrderDelivery {
  task_no: string
  task_status: string
  courier_name: string | null
  courier_phone: string | null
  signed_at: string | null
  /** 后端按 `pending_delivery && started_at IS NULL` 派生，前端不按状态推断。 */
  can_force_transfer: boolean
}

/** 订单详情三轴只读摘要。 */
export interface OrderDocuments {
  note_no: string | null
  version_no: number | null
  print_status: PrintStatus | null
  receipt_status: ReceiptStatus | null
  collection_status: CollectionStatus | null
}

export type PrintStatus = 'pending' | 'printed' | 'failed' | 'void'
export type ReceiptStatus = 'pending' | 'partial' | 'received' | 'missing'
export type CollectionStatus = 'pending' | 'partial' | 'cleared'
export type TaskStatus =
  | 'pending_assign'
  | 'pending_grab'
  | 'pending_delivery'
  | 'delivering'
  | 'completed'
  | 'cancelled'

/** 打印设置（`GET/PUT /admin/print-settings`）。 */
export interface PrintSettings {
  shop_name: string
  shop_phone: string
  lines_per_page: number
  margin_mm: number
  footer_note: string
  paper_size: 'A4'
}

/** 打印视图的一行。 */
export interface PrintViewLine {
  product_name: string
  spec_text: string
  packing_text: string
  unit_name: string
  qty: number
  unit_price_cent: number
  line_amount_cent: number
}

/** 三联打印视图（契约 `PrintView`）。 */
export interface PrintView {
  note_no: string
  order_no: string
  outbound_no: string | null
  version_no: number
  copies: { copy_kind: 'finance' | 'returned' | 'customer'; label: string }[]
  page_no: number
  page_total: number
  lines_per_page: number
  printed: boolean
  shop_name: string
  shop_phone: string
  warehouse_name: string
  customer_company: string
  receiver: string
  receiver_phone: string
  receiver_address: string
  printed_at: string
  lines: PrintViewLine[]
  goods_amount_cent?: number
  discount_cent?: number
  payable_cent?: number
  paid_cent?: number
  receivable_cent?: number
  payment_method: 'online' | 'cod'
  continuation_note: string | null
}

/** 打印任务（契约 `PrintJob`）。 */
export interface PrintJob {
  job_id: number
  note_no: string
  order_no: string
  note_version_id: number
  status: 'pending' | 'printed' | 'failed' | 'void'
  pages: number
  attempt_no: number
  is_reprint: boolean
  reprint_reason: string | null
  created_at: string
  printed_at: string | null
}

/** 批量打印逐单结果（契约 `PrintJobBatchResult`）。 */
export interface PrintJobBatchResult {
  results: {
    order_no: string
    note_no: string | null
    job_id: number | null
    skipped: boolean
    error: string | null
  }[]
}

/** 配送任务（契约 `DeliveryTask`）。 */
export interface DeliveryTask {
  task_no: string
  order_no: string
  status: TaskStatus
  warehouse_name: string
  customer_company: string
  receiver: string
  receiver_phone: string
  receiver_address: string
  delivery_area: string | null
  expected_slot: string | null
  box_count: number
  estimated_weight_kg: number | null
  distance_km: number | null
  eta_minutes: number | null
  receivable_cent: number
  estimated_delivery_fee_cent?: number
  courier_id: number | null
  courier_name: string | null
  courier_phone: string | null
  abnormal_reason: string | null
  version: number
  /** M3-13：后台列表/详情返回的动作集（前端只渲染，不本地推断）。 */
  allowed_actions?: string[]
  /** 后台强制转单是否可用（仅待配送且未开始配送）。 */
  can_force_transfer?: boolean
}

/** 转单申请（契约 `TransferRequest` + 交接历史时间）。 */
export interface TransferRequest {
  request_id: number
  task_no: string
  from_courier_id: number
  to_courier_id: number
  initiated_by?: 'courier' | 'staff'
  status: 'pending' | 'accepted' | 'rejected' | 'withdrawn' | 'expired'
  reason: string
  created_at?: string
  decided_at?: string | null
}

/**
 * 批量动作逐条结果（契约 `POST /admin/delivery-tasks/batch-assign` /
 * `POST /paper-receipts/batch-confirm` 的 200 响应）。单条失败不整批回滚；
 * 命中 5xx/锁超时由 `request` 抛 ApiError（非本结构），前端按「整批中止」处理。
 *
 * `failed[]` 各条带各自的业务键（批量派单 `task_no`、批量核对 `receipt_id`），
 * 前端渲染时取 `task_no ?? receipt_id` 作为定位标识。
 */
export interface BatchActionResult {
  total: number
  succeeded: Array<Record<string, unknown>>
  failed: Array<{
    task_no?: string
    receipt_id?: number
    code: string
    reason: string
  }>
}

/** 签收明细（任务详情）。 */
export interface TaskSignDetail {
  signer_name: string
  courier_id: number
  pay_channel: 'cash' | 'wechat' | 'bank' | null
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

/** 任务详情三轴只读角标。 */
export interface TaskDocuments {
  note_no: string | null
  version_no: number | null
  print_status: PrintStatus | null
  print_count: number
  reprint_count: number
  receipt_status: ReceiptStatus | null
  receipt_expected_pages: number | null
  receipt_finance_received_pages: number | null
  receipt_returned_received_pages: number | null
  receipt_missing: { copy_kind: 'finance' | 'returned' | 'customer'; page_no: number }[] | null
  collection_status: CollectionStatus | null
  collection_receivable_cent: number | null
  collection_confirmed_cent: number | null
  collection_outstanding_cent: number | null
}

/** 后台任务详情（契约 `DeliveryTaskDetail`）。 */
export interface DeliveryTaskDetail extends DeliveryTask {
  grab_published_at?: string | null
  started_at?: string | null
  signed_at?: string | null
  recovery_cent?: number
  collected_cent?: number
  delivery_fee_cent?: number
  allowed_actions: string[]
  transfers: TransferRequest[]
  sign: TaskSignDetail | null
  documents: TaskDocuments
}

/** 配送员档案（契约 `Courier`）。 */
export interface Courier {
  courier_id: number
  name: string
  phone: string
  identity_id: number | null
  status: 'active' | 'disabled'
  identity_status: 'active' | 'disabled'
  active_task_count: number
}

/** 回收商品（契约 `RecoveryProduct`）。 */
export interface RecoveryProduct {
  recovery_product_id: number
  name: string
  unit_name: string
  unit_price_cent: number
  status: 'on' | 'off'
}

/** 代收交款行（契约 `CashCollectionSummary`）。 */
export interface CashCollectionSummary {
  task_no: string
  order_no: string
  courier_name: string | null
  signed_at: string | null
  receivable_cent: number
  confirmed_cent: number
  outstanding_cent: number
  status: CollectionStatus
}

/** 代收交款列表响应。 */
export interface CashCollectionListResponse extends MetaPaged<CashCollectionSummary> {
  outstanding_total_cent: number
}

/** 纸质回单聚合行（契约 `PaperReceiptSummary`）。 */
export interface PaperReceiptSummary {
  note_no: string
  order_no: string
  courier_name: string | null
  signed_at: string | null
  expected_pages: number
  finance_received_pages: number
  returned_received_pages: number
  missing: { copy_kind: 'finance' | 'returned' | 'customer'; page_no: number }[]
  receivable_cent: number
  confirmed_cent: number
  diff_cent: number
  status: ReceiptStatus
  /**
   * 该送货单当前 active 版本里待核对（pending）的回单行 id 列表（P1-1）。
   * 已交回/缺联行不重复计入；前端列表勾选后把各行 receipt_ids 展平去重传给批量核对。
   */
  receipt_ids: number[]
}

/** 回单逐页行（契约 `PaperReceiptPage`）。 */
export interface PaperReceiptPage {
  receipt_id: number
  note_version_id: number | null
  copy_kind: 'finance' | 'returned' | 'customer'
  page_no: number
  status: 'pending' | 'received' | 'missing'
  received_at: string | null
  archived_location: string | null
  remark: string | null
}

/** 回单明细响应。 */
export interface PaperReceiptDetail {
  summary: PaperReceiptSummary
  pages: PaperReceiptPage[]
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

/** 定向发放批次台账（`CouponBatch`，M5-00）。 */
export interface CouponBatch {
  batch_no: string
  coupon_id: number
  target_type: 'customers' | 'level' | 'group'
  target_ref: string
  target_count: number
  deducted_qty: number
  success_count: number
  fail_count: number
  restored_qty: number
  voided_instances: number
  occupied_skipped: number
  used_untouched: number
  status: 'issued' | 'withdrawn'
  issued_by: number
  created_at: string
  withdrawn_at: string | null
}

/** 定向发放只读预览（`CouponBatchPreview`，M5-00b / U211）。 */
export interface CouponBatchPreview {
  coupon_id: number
  target_type: 'customers' | 'level' | 'group'
  target_count: number
  expected_issue_count: number
  skip_status_count: number
  skip_level_count: number
  skip_limit_count: number
  skip_total_count: number
  remaining_qty: number
  required_qty: number
  sufficient: boolean
  shortage_qty: number
}

/** `GET /admin/customer-levels` 响应项。 */
export interface CustomerLevel {
  level_id: number
  name: string
  discount_bps: number
  sort_no: number
  active: boolean
  /** 归属该等级的已通过客户数。 */
  customer_count: number
  /** 引用该等级的商品等级价条数（sku_level_prices）。 */
  level_price_count: number
}

/** 客户档案状态。 */
export type AdminCustomerStatus = 'pending' | 'approved' | 'rejected' | 'disabled'

/** `GET /admin/customers` 响应项（契约 `CustomerSummary`）。 */
export interface CustomerSummary {
  customer_id: number
  identity_code?: string
  company_name: string
  store_short_name: string
  group_name: string
  contact_name: string
  phone: string
  status: AdminCustomerStatus
  level_id: number | null
  level_name: string | null
  salesperson_id: number | null
  payment_methods: string[]
  reject_reason: string | null
  first_approved_at?: string | null
  reviewed_by?: number | null
  reviewed_by_name?: string | null
  reviewed_at?: string | null
  created_at?: string
}

/** 客户地址（`CustomerAddress`）。 */
export interface CustomerAddress {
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

/** 客户归属变更记录（只追加）。 */
export interface CustomerOwnershipChange {
  from_salesperson_id: number | null
  to_salesperson_id: number
  reason: string
  created_at: string
}

/** 客户详情（`CustomerDetail`）。 */
export interface CustomerDetail extends CustomerSummary {
  addresses: CustomerAddress[]
  ownership_changes: CustomerOwnershipChange[]
}

/** 客户生效价格来源（契约 `EffectivePrice.price_source`）。 */
export type CustomerPriceSource = 'customer' | 'level_fixed' | 'level_discount' | 'base'

/** 客户当前生效价格（`GET /admin/customers/{id}/prices` 的 `items[]`）。 */
export interface CustomerEffectivePrice {
  sku_unit_id: number
  sku_code: string
  unit_name: string
  amount_cent: number
  price_source: CustomerPriceSource
  coupon_allowed: boolean
  has_customer_price: boolean
}

/** 客户专属价行（`GET /admin/customers/{id}/prices` 的 `customer_prices[]`）。 */
export interface CustomerPriceRow {
  sku_unit_id: number
  amount_cent: number
  coupon_allowed: boolean
}

/** 一客一价总览。 */
export interface CustomerPriceOverview {
  items: CustomerEffectivePrice[]
  customer_prices: CustomerPriceRow[]
}

/** 批量改价方式（契约 `BulkPriceRequest.mode`）。 */
export type BulkPriceMode = 'discount' | 'decrease' | 'fixed'

/** 批量改价请求（`bulk-preview` / `bulk-apply`）。 */
export interface BulkPriceRequest {
  mode: BulkPriceMode
  /** discount 为折数 bps（900 = 9 折）；decrease/fixed 为分。 */
  value: number
  include_existing?: boolean
}

/** 批量改价预览行。 */
export interface BulkPricePreviewRow {
  sku_unit_id: number
  sku_code: string
  unit_name: string
  original_amount_cent: number
  original_source: CustomerPriceSource
  new_amount_cent: number | null
  new_source: CustomerPriceSource | null
  has_customer_price: boolean
  skipped: boolean
  skip_reason: string | null
}

/** 批量改价预览结果。 */
export interface BulkPricePreview {
  customer_id: number
  mode: string
  include_existing: boolean
  changed_count: number
  skipped_count: number
  rows: BulkPricePreviewRow[]
}

/** 批量改价应用结果（预览 + 实际写入行数）。 */
export interface BulkPriceApplyResult extends BulkPricePreview {
  written_count: number
}

/** 设置单条专属价响应。 */
export interface CustomerPriceSetResult {
  customer_id: number
  sku_unit_id: number
  amount_cent: number
  price_source: 'customer'
}

/** 后台客户列表筛选（`GET /admin/customers`）。 */
export interface AdminCustomerQuery {
  status?: string
  level_id?: number
  salesperson_id?: number
  unassigned?: boolean
  keyword?: string
  page?: number
  page_size?: number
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
  /** M3-13：打印轴筛选（pending/printed/failed/reprint/void）。 */
  print_status?: string
  cod_overdue?: boolean
  page?: number
  page_size?: number
}

/** 后台任务列表查询（`GET /admin/delivery-tasks`）。 */
export interface AdminTaskQuery {
  status?: string
  courier_id?: number
  warehouse_id?: number
  delivery_area_id?: number
  cod_only?: boolean
  abnormal_only?: boolean
  page?: number
  page_size?: number
}

/** 后台打印任务查询（`GET /admin/print-jobs`）。 */
export interface AdminPrintJobQuery {
  status?: string
  warehouse_id?: number
  is_reprint?: boolean
  page?: number
  page_size?: number
}

/** 代收交款查询（`GET /admin/cash-collections`）。 */
export interface CashCollectionQuery {
  courier_id?: number
  status?: string
  from?: string
  to?: string
  page?: number
  page_size?: number
}

/** 回单聚合查询（`GET /admin/paper-receipts`）。 */
export interface PaperReceiptQuery {
  status?: string
  courier_id?: number
  note_no?: string
  page?: number
  page_size?: number
}

/** 微页面组件（`PageComponent`，M5-01）。 */
export interface PageComponent {
  component_id: number
  component_type: 'banner' | 'notice' | 'product_grid' | 'category_grid' | 'coupon_grid' | 'rich_text' | 'image'
  sort_no: number
  title: string
  config: Record<string, unknown>
  ref_ids: number[]
}

/** 微页面组件入参（`PageComponentInput`）。 */
export interface PageComponentInput {
  component_type: string
  sort_no: number
  title?: string
  config?: Record<string, unknown>
  ref_ids?: number[]
}

/** 微页面版本（`PageVersion`）。 */
export interface PageVersion {
  version_id: number
  page_id: number
  version_no: number
  status: 'draft' | 'published' | 'archived' | 'offline'
  title: string
  remark: string
  published_at: string | null
  created_at: string
  components: PageComponent[]
}

/** 微页面（`Page`，含版本与组件）。 */
export interface PageItem {
  page_id: number
  slug: string
  title: string
  status: 'draft' | 'published' | 'offline'
  latest_version_no: number
  published_version_id: number | null
  created_at: string
  updated_at: string
  versions: PageVersion[]
}

/** 首页运营位（`DecorationSlot`：Banner / 导航 / 弹窗）。 */
export interface DecorationSlot {
  id: number
  title: string
  image_file_id: number | null
  link_type: 'none' | 'page' | 'product' | 'category' | 'coupon' | 'url'
  link_ref: string
  sort_no: number
  status: 'enabled' | 'disabled'
  start_at: string | null
  end_at: string | null
  created_at: string
  updated_at: string
}

/** 公开营销素材（`Material`，M5-02/S9）。 */
export interface Material {
  material_id: number
  file_id: number
  name: string
  /** B5（S9/0027）：`video` 已并入 kind 闭集（image/video/file）。 */
  kind: 'image' | 'video' | 'file'
  /** 所属素材分组 id；null 表示未分组（S9/0027）。 */
  group_id: number | null
  /** 所属素材分组名称；未分组为 null。 */
  group_name?: string | null
  visibility: 'public'
  mime:
    | 'image/png'
    | 'image/jpeg'
    | 'application/pdf'
    | 'video/mp4'
    | 'video/webm'
    | 'video/quicktime'
    | 'video/ogg'
    | 'video/x-msvideo'
    | 'video/mpeg'
    | 'video/x-matroska'
    | 'video/3gpp'
  size_bytes: number
  sha256: string
  created_by: number | null
  created_at: string
}

/** 素材分组（S9/0027；删除分组仅解绑素材，不删素材）。 */
export interface MaterialGroup {
  group_id: number
  /** 与 group_id 相同的别名（契约双字段下发）。 */
  id: number
  name: string
  sort_no: number
  material_count: number
  created_by: number | null
  created_at: string
}

/** 销售收款流水行（S12；金额为台账原生带符号分）。 */
export interface SalesReceiptRow {
  entry_id: number
  kind: 'payment' | 'remitted' | 'refund_offset'
  method: 'online' | 'cod' | 'refund'
  direction: 'in' | 'out'
  amount_cent: number
  occurred_at: string
  order_id: number | null
  order_no: string | null
  customer_id: number | null
  customer_name: string | null
  task_no: string | null
  source_type: string
  source_no: string | null
  note: string
}

/** 回收记录行（S12；单价为签收时快照）。 */
export interface RecoveryRecordRow {
  recovery_item_id: number
  sign_id: number
  order_id: number
  order_no: string
  order_status: string
  task_no: string | null
  customer_id: number
  customer_name: string
  recovery_product_id: number
  product_name: string
  unit_name: string
  unit_price_cent: number
  qty: number
  amount_cent: number
  signed_at: string | null
  warehouse_id: number
}

/** 差异核对登记行（S11；amount 为成本金额字符串，成本双条件不满足时为 null）。 */
export interface VarianceRegisterRow {
  variance_id: number
  transfer_id: number
  transfer_no: string
  transfer_item_id: number
  kind: 'loss' | 'return'
  qty: number
  amount: string | null
  reason: string
  reverse_transfer_id: number | null
  reverse_transfer_no: string | null
  outbound_id: number | null
  outbound_no: string | null
  from_warehouse_id: number
  to_warehouse_id: number
  sku_id: number
  sku_code: string
  product_name: string
  created_by: number | null
  created_at: string
}

/** 手工入库单行（S13/0028；成本字段双条件缺一为 null）。 */
export interface ManualStockInItem {
  id: number
  sku_unit_id: number
  sku_id: number
  sku_code: string
  unit_name: string
  qty_base: number
  /** 成本单价（分/基础单位）；cost.view + can_view_cost 缺一为 null。 */
  unit_cost_cent: number | null
  /** 行成本金额（分）= qty_base × unit_cost_cent；双条件缺一为 null。 */
  amount_cent: number | null
}

/** 手工入库单（S13/0028；单号前缀 SG）。 */
export interface ManualStockIn {
  id: number
  doc_no: string
  warehouse_id: number
  business_date: string | null
  status: 'draft' | 'confirmed'
  total_qty_base: number
  /** 成本合计（分）；双条件缺一为 null。 */
  total_cost_cent: number | null
  remark: string
  operator_id: number | null
  confirmed_by: number | null
  confirmed_at: string | null
  created_at: string
  updated_at: string
  version: number
  items: ManualStockInItem[]
}

/** 手工入库建单请求（unit_cost_cent 必填且 > 0；幂等键由 http 层携带）。 */
export interface ManualStockInCreateBody {
  warehouse_id: number
  business_date?: string | null
  remark?: string
  items: Array<{ sku_unit_id: number; qty_base: number; unit_cost_cent: number }>
}

/** 操作日志行（S18；列表默认省略 before_data/after_data，仅详情返回）。 */
export interface AuditLog {
  id: number
  actor_user_id: number | null
  actor_identity: string | null
  action: string
  object_type: string
  object_id: number | null
  /** 仅详情返回；列表为 null/缺省。 */
  before_data?: unknown
  after_data?: unknown
  result: 'ok' | 'failed'
  request_id: string | null
  created_at: string
}

/** 回滚结果（`PageRollbackResult` = Page + 被归档草稿版本 id 列表）。 */
export interface PageRollbackResult extends PageItem {
  superseded_draft_version_ids: number[]
}

/** 通知模板（M5-03）。 */
export interface NotificationTemplate {
  node: string
  title: string
  body_template: string
  updated_by: number | null
  updated_at: string | null
  custom: boolean
}

/** 通知开关与本地订阅网关模式（M5-03）。 */
export interface NotificationSettings {
  inapp_enabled: boolean
  subscribe_enabled: boolean
  gateway_mode: 'success' | 'failure' | 'disabled'
  updated_by: number | null
  updated_at: string
}

/** 人工重发结果（M5-03）。 */
export interface NotificationResendResult {
  notification_id: number
  status: 'sent' | 'failed' | 'untouched'
  reason: string
  attempt_id: number
}

/** 报表/导出分页元信息（M5-04）。 */
export interface ReportPageMeta {
  page: number
  page_size: number
  total: number
}

/** 日订单经营报表行（M5-04；成本/毛利为 numeric(28,8) 字符串，缺条件为 null）。 */
export interface DailyOrderReportRow {
  business_date: string
  warehouse_id: number
  warehouse_code: string
  warehouse_name: string
  order_count: number
  gross_amount_cent: number
  discount_cent: number
  net_received_cent: number
  refund_cent: number
  sale_cost: string | null
  gross_profit: string | null
  rebuilt_at: string
}

/** 日库存经营报表行（M5-04；期末成本为 numeric(28,8) 字符串，缺条件为 null）。 */
export interface DailyStockReportRow {
  business_date: string
  warehouse_id: number
  warehouse_code: string
  warehouse_name: string
  in_qty: number
  out_qty: number
  net_qty: number
  closing_qty: number
  closing_cost_value: string | null
  rebuilt_at: string
}

/** 日订单报表分页（M5-04）。 */
export interface DailyOrderReportList {
  items: DailyOrderReportRow[]
  page: ReportPageMeta
  cost_visible: boolean
}

/** 日库存报表分页（M5-04）。 */
export interface DailyStockReportList {
  items: DailyStockReportRow[]
  page: ReportPageMeta
  cost_visible: boolean
}

/** 报表重建结果（M5-04）。 */
export interface ReportRebuildResult {
  report_type: 'daily_orders' | 'daily_stock'
  date_from: string
  date_to: string
  row_count: number
  rebuilt_at: string
}

/** 报表快照（M5-04；只追加，已确认期间不可变）。 */
export interface ReportSnapshot {
  snapshot_id: number
  report_type: 'daily_orders' | 'daily_stock'
  period_start: string
  period_end: string
  warehouse_id: number | null
  row_count: number
  total_net_received_cent: number
  total_sale_cost: string | null
  total_gross_profit: string | null
  payload: Record<string, unknown>[]
  confirmed_by: number | null
  created_at: string
}

/** 报表快照分页（M5-04）。 */
export interface ReportSnapshotList {
  items: ReportSnapshot[]
  page: ReportPageMeta
}

/** 导出类型闭集（S17/0029；9 类）。 */
export type ExportJobType =
  | 'daily_orders'
  | 'daily_stock'
  | 'order'
  | 'order_selected'
  | 'reconciliation_customers'
  | 'reconciliation_suppliers'
  | 'variance_register'
  | 'sales_receipts'
  | 'recovery_records'

/**
 * 导出筛选（按 `export_type` 取对应来源端点查询参数原样映射，见 openapi `ExportJobFilters`）。
 * 全部字段可选；`ids` 仅 `order_selected` 必填（1..200，订单 id 或订单号）。
 */
export interface ExportJobFilters {
  /** daily_orders/daily_stock 必填闭区间（YYYY-MM-DD）。 */
  date_from?: string
  date_to?: string
  warehouse_id?: number | null
  /** order / order_selected：订单列表筛选原样映射。 */
  order_no?: string
  placed_from?: string
  placed_to?: string
  company?: string
  phone?: string
  salesperson_id?: number
  payment_method?: 'online' | 'cod'
  status?: string
  print_status?: 'pending' | 'printed' | 'failed' | 'reprint' | 'void'
  cod_overdue?: boolean
  /** order_selected 必填（订单 id 或订单号，1..200 条）。 */
  ids?: Array<number | string>
  /** reconciliation_customers：客户对账期间。 */
  subject_id?: number
  period_start?: string
  period_end?: string
  /** reconciliation_suppliers：供应商对账。 */
  supplier_id?: number
  /** variance_register / sales_receipts / recovery_records：来源端点日期筛选（YYYY-MM-DD）。 */
  from?: string
  to?: string
  /** variance_register。 */
  kind?: 'loss' | 'return'
  transfer_no?: string
  /** sales_receipts。 */
  customer_id?: number
  settlement_id?: number
  order_id?: number
  method?: 'online' | 'cod' | 'refund'
  /** recovery_records。 */
  recovery_product_id?: number
}

/** 异步导出任务（M5-04/0029；产物为私有文件，仅创建人 + export.execute 可下载）。 */
export interface ExportJob {
  job_no: string
  export_type: ExportJobType
  filters: ExportJobFilters
  status: 'pending' | 'running' | 'succeeded' | 'failed'
  file_id: number | null
  row_count: number
  error: string | null
  attempts: number
  created_at: string
  started_at: string | null
  finished_at: string | null
  updated_at: string
}

/** 导出任务分页（M5-04）。 */
export interface ExportJobList {
  items: ExportJob[]
  page: ReportPageMeta
}

/** 归档批次（M5-05；pending → running → completed | failed）。 */
export interface ArchiveBatch {
  batch_no: string
  archive_type: 'orders' | 'stock'
  retention_months: number
  cutoff_at: string
  status: 'pending' | 'running' | 'completed' | 'failed'
  row_count: number
  amount_cent: number
  qty_total: number
  /** 成本双条件（cost.view + can_view_cost）不满足时为 null（B1）。 */
  cost_total: string | null
  cost_visible: boolean
  error: string | null
  created_by: number | null
  started_at: string | null
  processing_at: string | null
  finished_at: string | null
  created_at: string
  updated_at: string
}

/** 归档批次分页（M5-05）。 */
export interface ArchiveBatchList {
  items: ArchiveBatch[]
  page: ReportPageMeta
}

/** 订单冷表行（M5-05）。 */
export interface ArchivedOrderRow {
  order_id: number
  order_no: string
  customer_id: number
  customer_name: string
  salesperson_id: number | null
  warehouse_id: number
  warehouse_code: string
  warehouse_name: string
  status: string
  payment_method: string
  goods_amount_cent: number
  discount_cent: number
  payable_cent: number
  paid_cent: number
  collected_cent: number
  refunded_cent: number
  placed_at: string
  closed_reason: string | null
  batch_id: number
  archived_at: string
}

/** 订单冷表分页（M5-05）。 */
export interface ArchivedOrderList {
  items: ArchivedOrderRow[]
  page: ReportPageMeta
}

/** 库存流水冷表行（M5-05；成本字段按双条件，缺一为 null）。 */
export interface ArchivedStockRow {
  movement_id: number
  warehouse_id: number
  warehouse_code: string
  warehouse_name: string
  sku_id: number
  sku_code: string
  product_name: string
  kind: string
  qty_delta: number
  reserved_delta: number
  unit_cost: string | null
  amount_delta: string | null
  ref_type: string | null
  ref_id: number | null
  ref_no: string | null
  reason: string | null
  created_at: string
  batch_id: number
  archived_at: string
}

/** 库存流水冷表分页（M5-05）。 */
export interface ArchivedStockList {
  items: ArchivedStockRow[]
  page: ReportPageMeta
  cost_visible: boolean
}

/** 工作台待办卡片（M5-05；count 为同范围去重订单数）。 */
export interface DashboardCard {
  key: 'pending_print' | 'pending_outbound' | 'pending_delivery' | 'after_sale_pending_review' | 'refund_pending'
  label: string
  count: number
}

/** 工作台会话数据范围（M5-05）。 */
export interface DashboardScope {
  warehouse_ids: number[] | null
  owner_salesperson: number | null
  months_limit: number | null
}

/** 工作台今日经营指标（M5-05）。 */
export interface DashboardMetrics {
  today_order_count: number
  today_net_received_cent: number
  today_sale_cost: string | null
  today_gross_profit: string | null
}

/** 工作台摘要（M5-05；无 order.view 时 metrics=null）。 */
export interface DashboardSummary {
  as_of: string
  scope: DashboardScope
  cost_visible: boolean
  cards: DashboardCard[]
  metrics: DashboardMetrics | null
}

/** 拜访打卡记录（`GET /sales/visits`）。 */
export interface SalesVisit {
  visit_id: number
  customer_id: number
  salesperson_id: number
  latitude: number
  longitude: number
  address_text: string
  photo_file_id: number
  checked_in_at: string
}

/** 跟进记录（`GET /sales/follow-ups`）。 */
export interface SalesFollowUp {
  follow_up_id: number
  customer_id: number
  salesperson_id: number
  content: string
  created_at: string
}

/** 拜访 / 跟进查询参数（`GET /sales/visits|follow-ups`）。 */
export interface SalesRecordQuery {
  customer_id?: number
  salesperson_id?: number
  limit?: number
}

/** 库存核对余额行（`GET /admin/inventory/stock`）。 */
export interface InventoryStockBalance {
  warehouse_id: number
  warehouse_name: string
  on_hand: number
  reserved: number
  /** 成本字段按双条件返回；缺一为 null。 */
  cost_value_cent: number | null
}

/** 库存核对流水行（`GET /admin/inventory/stock`，最近 50 条）。 */
export interface InventoryStockMovement {
  movement_id: number
  warehouse_id?: number
  kind: string
  qty_delta: number
  amount_cent: number | null
  ref_type: string | null
  ref_no: string | null
}

/** 库存核对响应（`GET /admin/inventory/stock?sku_code=`）。 */
export interface InventoryStockReport {
  sku_code: string
  on_hand_total: number
  cost_value_cent_total: number | null
  sales_order_count: number
  /** 历史销售订单数按仓库分组（按数据范围仓库过滤）。 */
  sales_order_counts?: Array<{ warehouse_id: number; count: number }>
  balances: InventoryStockBalance[]
  movements: InventoryStockMovement[]
}

/** 客户交接响应（`POST /admin/customers/{id}/transfer`）。 */
export interface CustomerTransferResult {
  customer_id: number
  salesperson_id: number | null
}

/** 批量替换客户支付方式响应（`PUT /admin/customers/payment-methods`）。 */
export interface CustomerPaymentMethodsResult {
  affected: number
  payment_methods: string[]
}
