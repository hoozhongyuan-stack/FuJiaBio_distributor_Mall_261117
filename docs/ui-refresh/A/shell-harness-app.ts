import { createApp, nextTick } from 'vue'
import { createMemoryHistory } from 'vue-router'
import ElementPlus from 'element-plus'
import zhCn from 'element-plus/es/locale/lang/zh-cn'
import 'element-plus/dist/index.css'
import '@/styles/tokens.css'
import '@/styles/theme.css'
import { syncElementRgbTokens } from '@/styles/element-rgb'
import App from '@/App.vue'
import { createAdminRouter } from '@/router'
import { ADMIN_MODULES } from '@/layouts/adminNav'

const params = new URLSearchParams(location.search)
const page = params.get('page') ?? 'order-list'
const state = params.get('state') ?? 'content'

localStorage.setItem('b2b_admin_token', 'harness-token')

const me = {
  user_id: 1,
  identity_id: 1,
  identity_code: 'admin',
  identity_kind: 'staff',
  group_name: '超级管理员',
  permissions: [
    'order.view',
    'order.edit',
    'outbound.confirm',
    'refund.execute',
    'print.execute',
    'delivery.manage',
    'collection.confirm',
    'receipt.confirm',
    'after_sale.view',
    'after_sale.manage',
    'after_sale.receive',
    'invoice.manage',
    'purchase.view',
    'purchase.manage',
    'purchase.pay',
    'stock.operate',
    'commission.settle',
    'delivery_fee.settle',
    'finance.reconcile',
    'marketing.view',
    'marketing.edit',
    'marketing.decorate',
    'notification.manage',
    'report.view',
    'report.manage',
    'export.execute',
    'archive.manage',
    'archive.view',
    'cost.view',
    'catalog.edit',
  ],
  data_scope: {
    warehouse_ids: null,
    all_warehouses: true,
    salesperson_scope: 'all',
    customer_scope: 'all',
    months_limit: null,
  },
  can_view_cost: true,
}

const now = '2026-12-22T09:00:00Z'

const orderSummary = {
  order_no: 'XS202612210001',
  customer_status: 'pending_shipment',
  status: 'pending_outbound',
  channel: 'mini',
  company_name: '青屿测试客户',
  customer_id: 1,
  salesperson_id: 7,
  warehouse_id: 3,
  warehouse_name: '一号仓',
  payment_method: 'online',
  goods_amount_cent: 12000,
  discount_cent: 1000,
  payable_cent: 11000,
  paid_cent: 11000,
  cod_overdue: false,
  pay_deadline_at: null,
  placed_at: now,
  sort_no: 1,
  allowed_actions: ['outbound', 'cancel', 'confirm_print'],
  print_status: 'pending',
  item_kind_count: 2,
  total_qty: 5,
  version_no: 1,
  last_printed_at: null,
  print_count: 0,
}

const orderDetail = (
  paidCent: number,
  status = 'pending_outbound',
  customerStatus = 'pending_shipment',
) => ({
  order_no: 'XS202612210001',
  status,
  customer_status: customerStatus,
  channel: 'mini',
  payment_method: 'online',
  warehouse_id: 3,
  goods_amount_cent: 12000,
  discount_cent: 1000,
  payable_cent: 11000,
  paid_cent: paidCent,
  refunded_cent: 0,
  items: [
    {
      order_item_id: 1,
      product_name: '青屿酱油 500ml',
      spec_text: '500ml/瓶',
      unit_name: '瓶',
      factor_to_base: 1,
      qty: 3,
      unit_price_cent: 3000,
      price_source: 'customer',
      line_amount_cent: 9000,
      discount_share_cent: 500,
      net_amount_cent: 8500,
    },
    {
      order_item_id: 2,
      product_name: '青屿米醋 450ml',
      spec_text: '450ml/瓶',
      unit_name: '瓶',
      factor_to_base: 1,
      qty: 2,
      unit_price_cent: 1500,
      price_source: 'customer',
      line_amount_cent: 3000,
      discount_share_cent: 500,
      net_amount_cent: 2500,
    },
  ],
  coupons: [],
  receiver: {
    name: '张三',
    phone: '13800000000',
    address: '深圳市南山区测试路 1 号',
    delivery_area: '南山区',
  },
  expected_slot: 'am',
  pay_deadline_at: null,
  timeline: [
    { at: now, event: '订单已提交', operator: '系统', result: '成功' },
    { at: now, event: '订单已付款', operator: '系统', result: '成功' },
  ],
  delivery: {
    task_no: 'PT202612210001',
    task_status: 'pending_delivery',
    courier_name: '李四',
    courier_phone: '13800000001',
    signed_at: null,
    can_force_transfer: false,
  },
  documents: {
    note_no: 'SH202612210001',
    version_no: 1,
    print_status: 'pending',
    receipt_status: 'pending',
    collection_status: 'pending',
  },
  after_sale_deadline_at: null,
  allowed_actions: ['outbound', 'cancel', 'confirm_print', 'assign', 'publish'],
  version: 1,
})

const printJob = {
  job_id: 101,
  note_no: 'SH202612210001',
  order_no: 'XS202612210001',
  note_version_id: 1,
  status: 'pending',
  pages: 1,
  attempt_no: 1,
  is_reprint: false,
  reprint_reason: null,
  created_at: now,
  printed_at: null,
}

const printView = {
  note_no: 'SH202612210001',
  order_no: 'XS202612210001',
  outbound_no: 'CK202612210001',
  version_no: 1,
  copies: [
    { copy_kind: 'finance', label: '财务联' },
    { copy_kind: 'returned', label: '回单联' },
    { copy_kind: 'customer', label: '客户联' },
  ],
  page_no: 1,
  page_total: 1,
  lines_per_page: 12,
  printed: false,
  shop_name: '青屿商贸',
  shop_phone: '0755-88888888',
  warehouse_name: '一号仓',
  customer_company: '青屿测试客户',
  receiver: '张三',
  receiver_phone: '13800000000',
  receiver_address: '深圳市南山区测试路 1 号',
  printed_at: now,
  lines: [
    {
      product_name: '青屿酱油 500ml',
      spec_text: '500ml/瓶',
      packing_text: '箱',
      unit_name: '瓶',
      qty: 3,
      unit_price_cent: 3000,
      line_amount_cent: 9000,
    },
  ],
  goods_amount_cent: 12000,
  discount_cent: 1000,
  payable_cent: 11000,
  paid_cent: 11000,
  receivable_cent: 0,
  payment_method: 'online',
  continuation_note: null,
}

const task = {
  task_no: 'PT202612210001',
  order_no: 'XS202612210001',
  status: 'pending_delivery',
  warehouse_name: '一号仓',
  customer_company: '青屿测试客户',
  receiver: '张三',
  receiver_phone: '13800000000',
  receiver_address: '深圳市南山区测试路 1 号',
  delivery_area: '南山区',
  expected_slot: 'am',
  box_count: 2,
  estimated_weight_kg: 8.5,
  distance_km: 4.2,
  eta_minutes: 20,
  receivable_cent: 11000,
  estimated_delivery_fee_cent: 800,
  courier_id: 101,
  courier_name: '李四',
  courier_phone: '13800000001',
  abnormal_reason: null,
  version: 1,
  allowed_actions: ['publish', 'assign'],
  can_force_transfer: false,
  grab_published_at: now,
  started_at: null,
  signed_at: null,
  recovery_cent: 0,
  collected_cent: 0,
  delivery_fee_cent: 800,
  transfers: [],
  sign: null,
  documents: {
    note_no: 'SH202612210001',
    version_no: 1,
    print_status: 'pending',
    print_count: 0,
    reprint_count: 0,
    receipt_status: 'pending',
    receipt_expected_pages: 2,
    receipt_finance_received_pages: 1,
    receipt_returned_received_pages: 1,
    receipt_missing: null,
    collection_status: 'pending',
    collection_receivable_cent: 11000,
    collection_confirmed_cent: 0,
    collection_outstanding_cent: 11000,
  },
}

const cashCollection = {
  task_no: 'PT202612210001',
  order_no: 'XS202612210001',
  courier_name: '李四',
  signed_at: now,
  receivable_cent: 11000,
  confirmed_cent: 3000,
  outstanding_cent: 8000,
  status: 'partial',
}

const paperReceipt = {
  note_no: 'SH202612210001',
  order_no: 'XS202612210001',
  courier_name: '李四',
  signed_at: now,
  expected_pages: 2,
  finance_received_pages: 2,
  returned_received_pages: 1,
  missing: [{ copy_kind: 'returned', page_no: 2 }],
  receivable_cent: 11000,
  confirmed_cent: 3000,
  diff_cent: 8000,
  status: 'partial',
}

const afterSale = {
  after_sale_no: 'AS202612210001',
  order_no: 'XS202612210001',
  customer_id: 1,
  company_name: '青屿测试客户',
  kind: 'refund_only',
  status: 'pending_review',
  initiated_channel: 'mini',
  is_complaint: false,
  description: '少发一件',
  reason: '缺货',
  reject_reason: null,
  reviewed_at: null,
  received_mismatch: false,
  invoice_check_required: false,
  created_at: now,
  items: [
    {
      order_item_id: 1,
      product_name: '青屿酱油 500ml',
      spec_text: '500ml/瓶',
      unit_name: '瓶',
      qty: 1,
      refund_cent: 3000,
      received_qty: 0,
      restock_qty: 0,
      damage_qty: 0,
      commission_reversal_cent: 0,
      restock_unit_cost: null,
      restock_value: null,
    },
  ],
  allowed_actions: ['review_after_sale'],
  proof_file_ids: [],
}

const refund = {
  refund_no: 'TK202612210001',
  order_no: 'XS202612210001',
  amount_cent: 3000,
  channel: 'wechat',
  status: 'processing',
  out_refund_no: 'WX202612210001',
  refund_id: 'R001',
  fail_reason: null,
  attempt_no: 1,
  refund_person: null,
  payee: null,
  voucher_file_id: null,
  remark: null,
  confirmed_at: null,
  finished_at: null,
  allowed_actions: [],
}

const invoiceApplication = {
  application_no: 'KP202612210001',
  order_no: 'XS202612210001',
  customer_id: 1,
  title_type: 'company',
  title_name: '青屿测试客户有限公司',
  tax_no: '91440300TEST00001',
  amount_requested_cent: 11000,
  status: 'submitted',
  reject_reason: null,
  available_cent: 11000,
  reviewed_at: null,
}

const invoice = {
  invoice_no: 'FP202612210001',
  application_no: 'KP202612210001',
  order_no: 'XS202612210001',
  invoice_type: 'normal',
  amount_cent: 11000,
  red_flushed_cent: 0,
  status: 'issued',
  issued_date: '2026-12-21',
  file_id: 42,
  red_flushes: [],
}

const purchaseOrder = {
  po_no: 'CG202612210001',
  supplier_id: 7,
  warehouse_id: 3,
  business_date: '2026-12-20',
  total_amount_cent: 120000,
  received_base: 10,
  open_base: 20,
  status: 'submitted',
  close_reason: null,
  remark: null,
  allowed_actions: ['cancel', 'close'],
}

const stockCount = {
  count_no: 'PD202612210001',
  warehouse_id: 3,
  scope: 'all',
  status: 'draft',
  snapshot_at: now,
  remark: null,
  allowed_actions: ['start_count'],
}

const settlement = {
  settlement_no: 'JS202612210001',
  subject_id: 7,
  salesperson_id: 7,
  courier_id: 3,
  kind: 'commission',
  period_start: '2026-12-01',
  period_end: '2026-12-15',
  accrual_cent: 12000,
  reversal_cent: 0,
  adjustment_cent: 0,
  paid_cent: 0,
  outstanding_cent: 12000,
  status: 'draft',
  allowed_actions: [],
}

const coupon = {
  coupon_id: 1,
  name: '新客券',
  kind: 'threshold',
  face_cent: 1000,
  threshold_cent: 5000,
  total_qty: 100,
  issued_qty: 20,
  remaining_qty: 80,
  per_user_limit: 1,
  claim_start_at: null,
  claim_end_at: null,
  valid_from: '2026-12-01T00:00:00Z',
  valid_to: '2026-12-31T23:59:59Z',
  status: 'active',
  level_ids: [],
  category_ids: [],
  sku_ids: [],
}

const couponBatch = {
  batch_no: 'FF202612210001',
  coupon_id: 1,
  target_type: 'customers',
  target_ref: '1,2,3',
  target_count: 3,
  deducted_qty: 3,
  success_count: 1,
  fail_count: 2,
  restored_qty: 0,
  voided_instances: 0,
  occupied_skipped: 0,
  used_untouched: 0,
  status: 'issued',
  issued_by: 1,
  created_at: now,
  withdrawn_at: null,
}

const pageItem = {
  page_id: 1,
  slug: 'member-day',
  title: '会员日',
  status: 'published',
  latest_version_no: 1,
  published_version_id: 1,
  created_at: now,
  updated_at: now,
  versions: [],
}

const archiveBatch = {
  batch_no: 'AR202612210001',
  archive_type: 'orders',
  retention_months: 24,
  cutoff_at: '2024-12-21T00:00:00Z',
  status: 'completed',
  row_count: 2,
  amount_cent: 3000,
  qty_total: 0,
  cost_total: '0.00000000',
  cost_visible: true,
  error: null,
  created_by: 1,
  started_at: now,
  processing_at: null,
  finished_at: now,
  created_at: now,
  updated_at: now,
}

function paged(items: unknown[]) {
  return { items, page: { page: 1, page_size: 20, total: items.length } }
}

function metaPaged(items: unknown[], extra: Record<string, unknown> = {}) {
  return { items, meta: { page: 1, page_size: 20, total: items.length }, ...extra }
}

function jsonResponse(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'Content-Type': 'application/json', 'x-request-id': 'req-harness' },
  })
}

window.fetch = (async (input: RequestInfo | URL) => {
  const url = new URL(String(input), location.origin)
  const apiPath = url.pathname.replace(/^\/api\/v1/, '')
  if (apiPath === '/auth/me') return jsonResponse(me)
  if (state === 'loading') return new Promise<Response>(() => {})
  if (state === 'empty') {
    if (apiPath === '/admin/reports/daily-orders') {
      return jsonResponse({ items: [], page: { page: 1, page_size: 20, total: 0 }, cost_visible: true })
    }
    if (apiPath === '/admin/reports/daily-stock') {
      return jsonResponse({ items: [], page: { page: 1, page_size: 20, total: 0 }, cost_visible: true })
    }
    if (apiPath === '/admin/cash-collections') {
      return jsonResponse(metaPaged([], { outstanding_total_cent: 0 }))
    }
    if (
      apiPath.startsWith('/admin/paper-receipts') ||
      apiPath.startsWith('/admin/delivery-tasks') ||
      apiPath.startsWith('/admin/print-jobs')
    ) {
      return jsonResponse(metaPaged([]))
    }
    if (apiPath === '/admin/customer-levels') return jsonResponse({ items: [] })
    if (apiPath.startsWith('/admin/orders/') && apiPath.endsWith('/delivery-note')) return jsonResponse(printView)
    return jsonResponse(paged([]))
  }
  if (apiPath === '/admin/orders') {
    return jsonResponse(paged([orderSummary]))
  }
  if (apiPath === '/orders/XS202612210001') {
    if (state === 'cancelled') return jsonResponse(orderDetail(0, 'cancelled', 'cancelled'))
    if (state === 'pay-empty') return jsonResponse(orderDetail(0, 'pending_payment', 'pending_payment'))
    return jsonResponse(orderDetail(11000))
  }
  if (apiPath === '/admin/print-jobs') return jsonResponse(metaPaged([printJob]))
  if (apiPath === '/orders/XS202612210001/delivery-note') return jsonResponse(printView)
  if (apiPath === '/delivery-notes/SH202612210001/print-jobs') return jsonResponse(printJob)
  if (apiPath === '/admin/delivery-tasks') return jsonResponse(metaPaged([task]))
  if (apiPath === '/admin/delivery-tasks/PT202612210001') return jsonResponse(task)
  if (apiPath === '/admin/cash-collections') {
    return jsonResponse(metaPaged([cashCollection], { outstanding_total_cent: 8000 }))
  }
  if (apiPath === '/admin/paper-receipts') return jsonResponse(metaPaged([paperReceipt]))
  if (apiPath === '/admin/after-sales') return jsonResponse(paged([afterSale]))
  if (apiPath === '/admin/refunds') return jsonResponse(paged([refund]))
  if (apiPath === '/admin/invoice-applications') return jsonResponse(paged([invoiceApplication]))
  if (apiPath === '/admin/invoices') return jsonResponse(paged([invoice]))
  if (apiPath === '/admin/purchase-orders') return jsonResponse(paged([purchaseOrder]))
  if (apiPath === '/admin/stock-counts') return jsonResponse(paged([stockCount]))
  if (apiPath === '/admin/commission/settlements') return jsonResponse(paged([settlement]))
  if (apiPath === '/admin/coupons') return jsonResponse(paged([coupon]))
  if (apiPath === '/admin/coupon-batches') return jsonResponse(paged([couponBatch]))
  if (apiPath === '/admin/customer-levels') {
    return jsonResponse({ items: [{ level_id: 1, name: '金牌', discount_bps: 10000, sort_no: 1, active: true }] })
  }
  if (apiPath === '/admin/pages') return jsonResponse(paged([pageItem]))
  if (apiPath === '/admin/reports/daily-orders') {
    return jsonResponse({
      items: [
        {
          business_date: '2026-12-20',
          warehouse_id: 2,
          warehouse_code: 'M5R4W001',
          warehouse_name: '0020仓,东区',
          order_count: 1,
          gross_amount_cent: 57600,
          discount_cent: 9600,
          net_received_cent: 38400,
          refund_cent: 9600,
          sale_cost: '312.00000000',
          gross_profit: '72.00000000',
          rebuilt_at: now,
        },
      ],
      page: { page: 1, page_size: 20, total: 1 },
      cost_visible: true,
    })
  }
  if (apiPath === '/admin/reports/snapshots') {
    return jsonResponse({ items: [], page: { page: 1, page_size: 20, total: 0 } })
  }
  if (apiPath === '/admin/export-jobs') {
    return jsonResponse({ items: [], page: { page: 1, page_size: 20, total: 0 } })
  }
  if (apiPath === '/admin/archive-batches') return jsonResponse(paged([archiveBatch]))
  if (apiPath === '/admin/archive-orders') return jsonResponse(paged([]))
  if (apiPath === '/admin/archive-stock') return jsonResponse(paged([]))
  if (apiPath === '/admin/dashboard') {
    return jsonResponse({
      as_of: '2026-12-22',
      scope: { warehouse_ids: null, owner_salesperson: null, months_limit: null },
      cost_visible: true,
      cards: [
        { key: 'pending_print', label: '待打印订单', count: 2 },
        { key: 'pending_outbound', label: '待出库订单', count: 1 },
        { key: 'pending_delivery', label: '待配送订单', count: 1 },
        { key: 'after_sale_pending_review', label: '待审核售后', count: 1 },
      ],
      metrics: {
        today_order_count: 12,
        today_net_received_cent: 684000,
        today_sale_cost: '3120.00000000',
        today_gross_profit: '3720.00000000',
      },
    })
  }
  if (state === 'empty' && apiPath.endsWith('/XS202612210001')) {
    return jsonResponse({ code: 'NOT_FOUND', message: '订单不存在', request_id: 'req-harness' }, 404)
  }
  if (apiPath === '/admin/notification-settings') {
    return jsonResponse({ inapp_enabled: true, subscribe_enabled: true, gateway_mode: 'success', updated_by: 1, updated_at: now })
  }
  if (apiPath === '/admin/print-settings') {
    return jsonResponse({ shop_name: '青屿商贸', shop_phone: '0755-88888888', lines_per_page: 12, margin_mm: 12, footer_note: '感谢惠顾，请当面清点', paper_size: 'A4' })
  }
  if (apiPath.startsWith('/admin/')) {
    return jsonResponse(paged([]))
  }
  return jsonResponse({ code: 'NOT_FOUND', message: 'not found', request_id: 'req-harness' }, 404)
}) as typeof window.fetch

const stableIcon = document.createElement('style')
stableIcon.textContent = '.el-icon.is-loading{animation:none!important}'
document.head.appendChild(stableIcon)

const pathMap: Record<string, { path: string; query?: Record<string, string> }> = {
  'order-list': { path: '/orders' },
  'order-list-filtered': { path: '/orders', query: { status: 'completed', company: '无结果' } },
  'print-queue': { path: '/orders', query: { tab: 'to_print' } },
  'print-queue-filtered': {
    path: '/orders',
    query: { tab: 'to_print', status: 'pending_print', print_status: 'failed', company: '无结果' },
  },
  'order-detail': { path: '/orders/XS202612210001' },
  'order-detail-payment-empty': { path: '/orders/XS202612210001' },
  'order-detail-cancelled': { path: '/orders/XS202612210001' },
  'print-workbench': { path: '/print/workbench', query: { job: '101' } },
  'delivery-task-list': { path: '/delivery/tasks' },
  'delivery-task-detail': { path: '/delivery/tasks/PT202612210001' },
  'cash-collections': { path: '/finance/cash-collections' },
  'paper-receipts': { path: '/finance/paper-receipts' },
  'after-sales': { path: '/aftersales' },
  invoices: { path: '/invoices' },
  purchase: { path: '/purchase' },
  'stock-ops': { path: '/stock-ops' },
  settlement: { path: '/settlement' },
  coupons: { path: '/coupons' },
  decoration: { path: '/marketing/decoration' },
  'decoration-materials': { path: '/marketing/decoration', query: { tab: 'materials' } },
  reports: { path: '/reports' },
  archive: { path: '/archive' },
  dashboard: { path: '/dashboard' },
}
const target = pathMap[page] ?? { path: '/orders' }

function css(el: Element): CSSStyleDeclaration {
  return getComputedStyle(el)
}
function rect(el: Element): { width: number; height: number } {
  const r = el.getBoundingClientRect()
  return { width: Math.round(r.width * 100) / 100, height: Math.round(r.height * 100) / 100 }
}
function decimals(value: string): number {
  return Number.parseFloat(value)
}

function collect(): void {
  const out: Record<string, unknown> = {
    page,
    state,
    viewport: { width: window.innerWidth, height: window.innerHeight },
    overflow: {
      docScrollWidth: document.documentElement.scrollWidth,
      bodyScrollWidth: document.body.scrollWidth,
      horizontalOverflow: document.documentElement.scrollWidth > window.innerWidth,
    },
    dataTestCount: document.querySelectorAll('[data-test]').length,
  }

  const title = document.querySelector('.page-title')
  if (title) {
    out.pageTitle = {
      fontSize: css(title).fontSize,
      lineHeight: css(title).lineHeight,
      fontWeight: css(title).fontWeight,
      color: css(title).color,
      text: (title as HTMLElement).innerText.trim(),
    }
  }

  // 轻页头本体量取：P1-4 字号升到 20/28 后仍需 56 高、且不产生横向溢出
  const head = document.querySelector('.page-head--light') ?? document.querySelector('.page-head')
  if (head) {
    out.pageHead = {
      height: rect(head).height,
      minHeight: css(head).minHeight,
      descLine: css(head.querySelector('.page-desc') ?? head).lineHeight,
      descWhiteSpace: css(head.querySelector('.page-desc') ?? head).whiteSpace,
    }
  }

  const cards = Array.from(document.querySelectorAll('.el-card'))
  if (cards.length > 0) {
    const first = cards[0] as HTMLElement
    out.card = {
      count: cards.length,
      borderRadius: css(first).borderTopLeftRadius,
      borderColor: css(first).borderTopColor,
      boxShadow: css(first).boxShadow,
    }
  }

  const allTables = Array.from(document.querySelectorAll('.el-table'))
  const businessTables = allTables.filter(
    (item) => !item.classList.contains('preview-table') && !item.classList.contains('result-table'),
  )
  const visibleTable = businessTables.find((item) => rect(item).width > 0) ?? businessTables[0] ?? null
  const table = visibleTable as HTMLElement | null
  if (table) {
    const th = table.querySelector('th.el-table__cell')
    const td = table.querySelector('tbody td.el-table__cell')
    const tr = table.querySelector('tbody tr')
    const cell = td?.querySelector('.cell')
    const all = allTables
    out.table = {
      count: all.length,
      businessTableCount: businessTables.length,
      exceptionTableCount: all.length - businessTables.length,
      anyStripeClass: all.some((item) => item.classList.contains('el-table--striped')),
      anyBusinessBorderClass: businessTables.some((item) => item.classList.contains('el-table--border')),
      hasBorderClass: table.classList.contains('el-table--border'),
      hasStripeClass: table.classList.contains('el-table--striped'),
      thBg: th ? css(th).backgroundColor : null,
      thHeight: th ? rect(th).height : null,
      thFontSize: th ? css(th).fontSize : null,
      thFontWeight: th ? css(th).fontWeight : null,
      rowHeight: tr ? rect(tr).height : null,
      tdHeight: td ? rect(td).height : null,
      tdPaddingTop: td ? css(td).paddingTop : null,
      tdPaddingBottom: td ? css(td).paddingBottom : null,
      cellPaddingLeft: cell ? css(cell).paddingLeft : null,
      tdBorderRightWidth: td ? css(td).borderRightWidth : null,
      tdBoxShadow: td ? css(td).boxShadow : null,
      firstRowCellHeights: Array.from(table.querySelectorAll('tbody tr:first-child td')).map(
        (item) => rect(item).height,
      ),
      checkbox: (() => {
        const box = table.querySelector('.el-checkbox') as HTMLElement | null
        if (!box) return null
        const cellBox = box.closest('.cell')
        return {
          height: css(box).height,
          verticalAlign: css(box).verticalAlign,
          lineHeight: css(box).lineHeight,
          cellDivHeight: cellBox ? rect(cellBox).height : null,
        }
      })(),
    }
  }

  const dashboardCards = Array.from(document.querySelectorAll('.skeleton-metric')) as HTMLElement[]
  if (dashboardCards.length > 0) {
    const first = dashboardCards[0]
    const grid = document.querySelector('.cards')
    const scope = document.querySelector('.skeleton-scope')
    const label = first.querySelector('.skeleton-label')
    const count = first.querySelector('.skeleton-count')
    out.dashboardSkeleton = {
      count: dashboardCards.length,
      height: rect(first).height,
      width: rect(first).width,
      borderRadius: css(first).borderTopLeftRadius,
      borderColor: css(first).borderTopColor,
      background: css(first).backgroundColor,
      paddingTop: css(first).paddingTop,
      paddingBottom: css(first).paddingBottom,
      borderTopWidth: css(first).borderTopWidth,
      rowGap: css(first).rowGap,
      labelHeight: label ? rect(label).height : null,
      countHeight: count ? rect(count).height : null,
      gridGap: grid ? css(grid).rowGap : null,
      gridColumns: grid ? css(grid).gridTemplateColumns.split(' ').filter(Boolean).length : null,
      scopeInsideCard: scope ? Boolean(scope.closest('.el-card')) : null,
      cardsInsideCard: grid ? Boolean(grid.closest('.el-card')) : null,
    }
  }

  const dashboardContentCards = Array.from(
    document.querySelectorAll('.el-card.metric-card'),
  ) as HTMLElement[]
  if (dashboardContentCards.length > 0) {
    const first = dashboardContentCards[0]
    const label = first.querySelector('.card-label')
    const count = first.querySelector('.card-count')
    const body = first.querySelector('.el-card__body')
    out.dashboardContent = {
      count: dashboardContentCards.length,
      height: rect(first).height,
      width: rect(first).width,
      borderRadius: css(first).borderTopLeftRadius,
      borderColor: css(first).borderTopColor,
      background: css(first).backgroundColor,
      paddingTop: css(first).paddingTop,
      paddingBottom: css(first).paddingBottom,
      bodyPaddingTop: body ? css(body).paddingTop : null,
      bodyPaddingBottom: body ? css(body).paddingBottom : null,
      borderTopWidth: css(first).borderTopWidth,
      labelHeight: label ? rect(label).height : null,
      labelLineHeight: label ? css(label).lineHeight : null,
      countHeight: count ? rect(count).height : null,
      countLineHeight: count ? css(count).lineHeight : null,
      countMarginTop: count ? css(count).marginTop : null,
    }
  }

  const tableSkeletons = Array.from(document.querySelectorAll('.table-skeleton')) as HTMLElement[]
  if (tableSkeletons.length > 0) {
    const first = tableSkeletons[0]
    const head = first.querySelector('.table-skeleton__head')
    const rows = Array.from(first.querySelectorAll('.table-skeleton__row'))
    const firstBar = first.querySelector('.table-skeleton__bar') as HTMLElement | null
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    out.tableSkeleton = {
      count: tableSkeletons.length,
      rowsPerBlock: tableSkeletons.map((item) => item.querySelectorAll('.table-skeleton__row').length),
      height: rect(first).height,
      headerHeight: head ? rect(head).height : null,
      headerBg: head ? css(head).backgroundColor : null,
      rowCount: rows.length,
      rowHeight: rows[0] ? rect(rows[0]).height : null,
      columnCount: head ? head.children.length : null,
      barBackground: firstBar ? css(firstBar).backgroundColor : null,
      barAnimationName: firstBar ? css(firstBar).animationName : null,
      barAnimationDuration: firstBar ? css(firstBar).animationDuration : null,
      barAnimationTiming: firstBar ? css(firstBar).animationTimingFunction : null,
      ...(reduced && firstBar ? { barOpacity: css(firstBar).opacity } : {}),
    }
  }

  const empties = Array.from(document.querySelectorAll('.el-empty')).filter(
    (item) => !item.classList.contains('el-empty--inline') && rect(item).width > 0 && rect(item).height > 0,
  )
  if (empties.length > 0) {
    const empty = empties[0]
    const img = empty.querySelector('.el-empty__image')
    const primary = empty.querySelector('.el-empty__bottom .el-button--primary')
    const ps = empty.querySelectorAll('.el-empty__description p')
    const titleP = ps[0]
    const descP = ps[1]
    out.empty = {
      count: empties.length,
      minHeight: css(empty).minHeight,
      paddingTop: css(empty).paddingTop,
      paddingLeft: css(empty).paddingLeft,
      imageWidth: img ? rect(img).width : null,
      imageHeight: img ? rect(img).height : null,
      imageColor: img ? css(img).color : null,
      titleSize: titleP ? css(titleP).fontSize : null,
      titleLine: titleP ? css(titleP).lineHeight : null,
      titleWeight: titleP ? css(titleP).fontWeight : null,
      descSize: descP ? css(descP).fontSize : null,
      descLine: descP ? css(descP).lineHeight : null,
      descColor: descP ? css(descP).color : null,
      actionHeight: primary ? rect(primary).height : null,
      actionMinWidth: primary ? css(primary).minWidth : null,
      hasPrimaryAction: Boolean(primary),
      text: (empty as HTMLElement).innerText.replace(/\s+/g, ' ').trim(),
    }
  }

  out.visibleEmptyTexts = Array.from(document.querySelectorAll('.el-empty'))
    .filter((item) => rect(item).width > 0 && rect(item).height > 0)
    .map((item) => (item as HTMLElement).innerText.replace(/\s+/g, ' ').trim())
  out.visibleHints = Array.from(document.querySelectorAll('.hint'))
    .filter((item) => rect(item).width > 0 && rect(item).height > 0)
    .map((item) => (item as HTMLElement).innerText.replace(/\s+/g, ' ').trim())
    .slice(0, 30)

  const activeTab = document.querySelector('.el-tabs__item.is-active')
  if (activeTab) {
    const bar = document.querySelector('.el-tabs__active-bar')
    out.tabs = {
      activeText: (activeTab as HTMLElement).innerText.trim(),
      activeColor: css(activeTab).color,
      activeFontWeight: css(activeTab).fontWeight,
      barHeight: bar ? rect(bar).height : null,
      barBackground: bar ? css(bar).backgroundColor : null,
    }
  }

  const label = document.querySelector('.el-descriptions__label.is-bordered-label')
  if (label) {
    const content = document.querySelector('.el-descriptions__content.is-bordered-content')
    out.descriptions = {
      labelFontSize: css(label).fontSize,
      labelFontWeight: css(label).fontWeight,
      labelBg: css(label).backgroundColor,
      contentFontSize: content ? css(content).fontSize : null,
      contentFontWeight: content ? css(content).fontWeight : null,
    }
  }

  const layout = document.querySelector('.m4-page, .order-list, .order-detail, .print-queue, .print-workbench, .task-list, .task-detail, .cash-collections, .paper-receipts, .coupon-page, .decoration-view, .reports-view, .archive-view, .dashboard-view')
  if (layout) {
    const gap = decimals(css(layout).rowGap || '0')
    out.sectionGap = gap
  }

  const q = (sel: string) => document.querySelector(sel) as HTMLElement | null
  const qa = (sel: string) => Array.from(document.querySelectorAll(sel)) as HTMLElement[]
  const aside = q('.aside')
  const brand = q('.brand')
  const nav = q('.nav')
  const navItems = qa('.nav-item')
  const activeItem = q('.nav-item.is-active')
  const header = q('.header')
  const main = q('.main')
  const breadcrumb = q('.breadcrumb')
  const moduleTabItems = qa('.module-tabs .el-tabs__item')
  const activeModuleTab = q('.module-tabs .el-tabs__item.is-active')
  const moduleBar = q('.module-tabs .el-tabs__active-bar')
  const moduleHeader = q('.module-tabs .el-tabs__header')
  const lightHead = q('.page-head--light')
  const lightTitle = q('.page-head--light .page-title')
  const lightDesc = q('.page-head--light .page-desc')
  const lastNav = navItems[navItems.length - 1]
  const lastRect = lastNav?.getBoundingClientRect()
  out.shell = {
    sidebar: aside ? {
      width: rect(aside).width,
      background: css(aside).backgroundColor,
      borderRightWidth: css(aside).borderRightWidth,
      borderRightColor: css(aside).borderRightColor,
    } : null,
    brand: brand ? {
      height: rect(brand).height,
      paddingLeft: css(brand).paddingLeft,
      paddingRight: css(brand).paddingRight,
      fontSize: css(brand).fontSize,
      fontWeight: css(brand).fontWeight,
      letterSpacing: css(brand).letterSpacing,
      borderBottomWidth: css(brand).borderBottomWidth,
      text: brand.innerText.trim(),
      markWidth: q('.brand-mark') ? rect(q('.brand-mark')!).width : null,
      markHeight: q('.brand-mark') ? rect(q('.brand-mark')!).height : null,
    } : null,
    nav: {
      moduleCount: navItems.length,
      labels: navItems.map((item) => item.querySelector('.nav-label')?.textContent?.trim() ?? item.innerText.trim()),
      activeLabel: activeItem?.querySelector('.nav-label')?.textContent?.trim() ?? null,
      activeBackground: activeItem ? css(activeItem).backgroundColor : null,
      activeColor: activeItem ? css(activeItem).color : null,
      activeFontWeight: activeItem ? css(activeItem).fontWeight : null,
      itemHeight: navItems[0] ? rect(navItems[0]).height : null,
      itemMarginBottom: navItems[0] ? css(navItems[0]).marginBottom : null,
      itemPaddingLeft: navItems[0] ? css(navItems[0]).paddingLeft : null,
      itemGap: navItems[0] ? css(navItems[0]).columnGap : null,
      itemRadius: navItems[0] ? css(navItems[0]).borderTopLeftRadius : null,
      itemFontSize: navItems[0] ? css(navItems[0]).fontSize : null,
      itemColor: navItems[0] ? css(navItems[0]).color : null,
      iconCount: qa('.nav-icon').length,
      chevronCount: qa('.nav-chevron').length,
      disabledLabels: navItems.filter((item) => item.classList.contains('is-disabled')).map((item) => item.querySelector('.nav-label')?.textContent?.trim()),
      separatorCount: qa('.nav-sep').length,
      separators: qa('.nav-sep').map((sep) => ({
        marginTop: css(sep).marginTop,
        marginBottom: css(sep).marginBottom,
        borderTopWidth: css(sep).borderTopWidth,
        borderTopColor: css(sep).borderTopColor,
        height: rect(sep).height,
      })),
      scrollHeight: nav?.scrollHeight ?? null,
      clientHeight: nav?.clientHeight ?? null,
      hasScroll: nav ? nav.scrollHeight > nav.clientHeight : null,
      lastItemBottom: lastRect ? Math.round(lastRect.bottom * 100) / 100 : null,
      viewportHeight: window.innerHeight,
      lastItemVisibleInViewport: lastRect ? lastRect.bottom <= window.innerHeight : null,
    },
    header: header ? {
      height: rect(header).height,
      paddingLeft: css(header).paddingLeft,
      paddingRight: css(header).paddingRight,
      background: css(header).backgroundColor,
      borderBottomWidth: css(header).borderBottomWidth,
      borderBottomColor: css(header).borderBottomColor,
    } : null,
    breadcrumb: breadcrumb ? {
      text: breadcrumb.innerText.replace(/\s+/g, ' ').trim(),
      root: q('.crumb-root')?.innerText.trim() ?? null,
      module: q('.crumb-module')?.innerText.trim() ?? null,
      current: q('.crumb-current')?.innerText.trim() ?? null,
      separatorCount: qa('.breadcrumb .crumb-sep').length,
      separatorColor: q('.crumb-sep') ? css(q('.crumb-sep')!).color : null,
      rootFontWeight: q('.crumb-root') ? css(q('.crumb-root')!).fontWeight : null,
    } : null,
    avatar: q('.avatar') ? {
      width: rect(q('.avatar')!).width,
      height: rect(q('.avatar')!).height,
      background: css(q('.avatar')!).backgroundColor,
      color: css(q('.avatar')!).color,
      borderRadius: css(q('.avatar')!).borderTopLeftRadius,
      text: q('.avatar')!.innerText.trim(),
    } : null,
    main: main ? {
      paddingTop: css(main).paddingTop,
      paddingRight: css(main).paddingRight,
      paddingBottom: css(main).paddingBottom,
      paddingLeft: css(main).paddingLeft,
      maxWidth: css(main).maxWidth,
      marginLeft: css(main).marginLeft,
      marginRight: css(main).marginRight,
    } : null,
    moduleTabs: moduleTabItems.length ? {
      count: moduleTabItems.length,
      labels: moduleTabItems.map((item) => item.innerText.trim()),
      activeLabel: activeModuleTab?.innerText.trim() ?? null,
      activeColor: activeModuleTab ? css(activeModuleTab).color : null,
      activeFontWeight: activeModuleTab ? css(activeModuleTab).fontWeight : null,
      barHeight: moduleBar ? rect(moduleBar).height : null,
      barBackground: moduleBar ? css(moduleBar).backgroundColor : null,
      headerMarginBottom: moduleHeader ? css(moduleHeader).marginBottom : null,
      itemHeight: rect(moduleTabItems[0]).height,
      itemPaddingBottom: css(moduleTabItems[0]).paddingBottom,
      itemMarginRight: css(moduleTabItems[0]).marginRight,
      itemFontSize: css(moduleTabItems[0]).fontSize,
      itemColor: css(moduleTabItems[0]).color,
    } : null,
    lightHeader: lightHead ? {
      height: rect(lightHead).height,
      minHeight: css(lightHead).minHeight,
      titleText: lightTitle?.innerText.trim() ?? null,
      titleFontSize: lightTitle ? css(lightTitle).fontSize : null,
      titleLineHeight: lightTitle ? css(lightTitle).lineHeight : null,
      titleFontWeight: lightTitle ? css(lightTitle).fontWeight : null,
      descText: lightDesc?.innerText.trim() ?? null,
      descFontSize: lightDesc ? css(lightDesc).fontSize : null,
      descLineHeight: lightDesc ? css(lightDesc).lineHeight : null,
      descWhiteSpace: lightDesc ? css(lightDesc).whiteSpace : null,
      descOverflow: lightDesc ? css(lightDesc).textOverflow : null,
      actionCount: qa('.page-head--light .page-actions > *').length,
    } : null,
  }

  const metrics = document.getElementById('harness-metrics')
  if (metrics) metrics.textContent = JSON.stringify(out, null, 2)
}

syncElementRgbTokens()
const router = createAdminRouter(createMemoryHistory())
const app = createApp(App)
app.use(router)
app.use(ElementPlus, { locale: zhCn })
const CONTENT_READY_SELECTORS: Record<string, string> = {
  'order-list': '.el-table tbody tr',
  'order-list-filtered': '.el-table tbody tr',
  'print-queue': '.el-table tbody tr',
  'print-queue-filtered': '.el-table tbody tr',
  'order-detail': '.order-detail .el-card .card-header',
  'order-detail-payment-empty': '.order-detail .el-card .card-header',
  'order-detail-cancelled': '.order-detail .el-card .card-header',
  'print-workbench': '.print-workbench .preview .preview-table tbody tr',
  'delivery-task-list': '.el-table tbody tr',
  'delivery-task-detail': '.task-detail .el-card .card-header',
  'cash-collections': '.el-table tbody tr',
  'paper-receipts': '.el-table tbody tr',
  'after-sales': '.el-table tbody tr',
  invoices: '.el-table tbody tr',
  purchase: '.el-table tbody tr',
  'stock-ops': '.el-table tbody tr',
  settlement: '.el-table tbody tr',
  coupons: '.el-table tbody tr',
  decoration: '.el-table tbody tr',
  reports: '.el-table tbody tr',
  archive: '.el-table tbody tr',
  dashboard: '.metric-card .card-label',
}

function isVisible(el: Element): boolean {
  const r = el.getBoundingClientRect()
  return r.width > 0 && r.height > 0
}

function hasVisibleEmpty(): boolean {
  return Array.from(document.querySelectorAll('.el-empty')).some(isVisible)
}

async function waitFor(check: () => boolean, timeoutMs = 10000): Promise<void> {
  const started = Date.now()
  while (!check()) {
    if (Date.now() - started > timeoutMs) {
      console.warn(`s6-harness: ready condition timeout (page=${page}, state=${state})`)
      return
    }
    await new Promise((resolve) => setTimeout(resolve, 30))
  }
}

async function runWhenReady(): Promise<void> {
  await nextTick()
  if (state === 'loading') {
    await waitFor(() =>
      Boolean(document.querySelector('.table-skeleton, .skeleton-metric, .skeleton')),
    )
  } else if (state === 'empty') {
    await waitFor(hasVisibleEmpty)
  } else {
    const selector = CONTENT_READY_SELECTORS[page] ?? '.page-title'
    await waitFor(() => Boolean(document.querySelector(selector)))
  }
  await nextTick()
  await new Promise((resolve) => setTimeout(resolve, 50))
  collect()
  document.documentElement.dataset.harnessReady = '1'
}

function findNavButton(label: string): HTMLElement | undefined {
  return Array.from(document.querySelectorAll('.nav-item')).find(
    (item) => (item.querySelector('.nav-label')?.textContent ?? '').trim() === label,
  ) as HTMLElement | undefined
}

function findModuleTab(label: string): HTMLElement | undefined {
  return Array.from(document.querySelectorAll('.module-tabs .el-tabs__item')).find(
    (item) => (item as HTMLElement).innerText.trim() === label,
  ) as HTMLElement | undefined
}

function routeMatches(path: string, query?: Record<string, string>): boolean {
  const current = router.currentRoute.value
  if (current.path !== path) return false
  if (!query) return current.query.tab === undefined
  return Object.entries(query).every(([key, value]) => current.query[key] === value)
}

async function clickAndWait(el: HTMLElement | undefined, check: () => boolean): Promise<boolean> {
  if (!el) return false
  el.click()
  const started = Date.now()
  while (!check()) {
    if (Date.now() - started > 8000) return false
    await new Promise((resolve) => setTimeout(resolve, 20))
  }
  await nextTick()
  await new Promise((resolve) => setTimeout(resolve, 40))
  return true
}

const TAB_CONTENT_PROBES: Record<string, string> = {
  dashboard: '今日订单数：12',
  'products-recovery': '回收商品维护',
  'settlement-commission': 'JS202612210001',
  'settlement-commission-items': '暂无提成明细',
  'purchase-orders': 'CG202612210001',
  'purchase-receipts': '暂无入库单',
  'purchase-returns': '暂无退货单',
  'purchase-payments': '暂无付款/收回退款单',
  'purchase-settlements': '暂无供应商对账单',
  'purchase-suppliers': '新建供应商',
  'purchase-reconciliation': '暂无供应商往来数据',
  'stock-ops-counts': 'PD202612210001',
  'stock-ops-tickets': '暂无缺货工单',
  'stock-ops-transfers': '暂无调拨单',
  'stock-ops-outbounds': '暂无报损/其他出库单',
  'stock-ops-in-transit': '暂无在途',
  'stock-ops-loss': '暂无损耗指标',
  'orders-list': '订单列表',
  'orders-print-queue': '待打印订单',
  'print-workbench': '返回待打印队列',
  'delivery-tasks': '配送任务列表',
  aftersales: 'AS202612210001',
  'aftersales-refunds': 'TK202612210001',
  invoices: 'KP202612210001',
  'invoices-list': 'FP202612210001',
  'delivery-couriers': '新建配送员',
  'settlement-delivery-fee': '暂无配送费结算单',
  'settlement-delivery-fee-items': '暂无配送费明细',
  'cash-collections': '待上交合计',
  'paper-receipts': '纸质回单核对',
  'settlement-customers': '暂无客户对账数据',
  'settlement-couriers': '暂无配送员对账数据',
  reports: '重算报表',
  'reports-snapshots': '还没有报表快照',
  'reports-exports': '还没有导出任务',
  'decoration-pages': '微页面（共 1 个）',
  'decoration-banners': 'Banner（共 0 项）',
  'decoration-nav-items': '导航（共 0 项）',
  'decoration-popup-ads': '弹窗广告（共 0 项）',
  coupons: '新客券',
  'decoration-materials': '素材库（共 0 个',
  'print-settings': '抬头名称',
  'notification-settings': '站内通知',
  archive: 'AR202612210001',
  'archive-orders': '订单冷表查询（archived_orders',
  'archive-stock': '库存流水冷表查询（archived_stock_movements',
}

async function runAutotest(): Promise<void> {
  const modules: unknown[] = []
  for (const module of ADMIN_MODULES) {
    const navBtn = findNavButton(module.key)
    if (module.tabs.length === 0) {
      modules.push({
        module: module.key,
        tabCount: 0,
        disabled: navBtn?.disabled === true,
        ok: navBtn?.disabled === true,
      })
      continue
    }
    const first = module.tabs[0]!
    const navOk = await clickAndWait(navBtn, () => routeMatches(first.path, first.query))
    const tabLabels = Array.from(document.querySelectorAll('.module-tabs .el-tabs__item')).map((item) =>
      (item as HTMLElement).innerText.trim(),
    )
    const expected = module.tabs.map((tab) => tab.label)
    const tabsOk = JSON.stringify(tabLabels) === JSON.stringify(expected)
    const tabs: unknown[] = []
    for (const tab of module.tabs) {
      const tabEl = findModuleTab(tab.label)
      const clicked = await clickAndWait(tabEl, () => routeMatches(tab.path, tab.query))
      const activeTab =
        (document.querySelector('.module-tabs .el-tabs__item.is-active') as HTMLElement | null)?.innerText.trim() ?? null
      const activeNav =
        (document.querySelector('.nav-item.is-active .nav-label') as HTMLElement | null)?.textContent?.trim() ?? null
      const crumbRoot = document.querySelector('.crumb-root')?.textContent?.trim() ?? null
      const crumbModule = document.querySelector('.crumb-module')?.textContent?.trim() ?? null
      const crumbCurrent = document.querySelector('.crumb-current')?.textContent?.trim() ?? null
      const expectedCrumb = tab.pageTitle ?? tab.label
      const mainText = ((document.querySelector('.main') as HTMLElement | null)?.innerText ?? '')
        .replace(/\s+/g, ' ')
        .trim()
      const contentProbe = TAB_CONTENT_PROBES[tab.key] ?? ''
      const contentOk = Boolean(contentProbe) && mainText.includes(contentProbe)
      tabs.push({
        tab: tab.label,
        key: tab.key,
        path: tab.path,
        query: tab.query ?? null,
        clicked,
        route: router.currentRoute.value.fullPath,
        activeTab,
        activeNav,
        breadcrumb: { root: crumbRoot, module: crumbModule, current: crumbCurrent },
        contentProbe,
        contentOk,
        mainText: mainText.slice(0, 300),
        ok:
          clicked &&
          activeTab === tab.label &&
          activeNav === module.key &&
          crumbRoot === '青屿订货' &&
          crumbModule === module.key &&
          crumbCurrent === expectedCrumb &&
          contentOk,
      })
    }
    modules.push({
      module: module.key,
      navOk,
      tabsOk,
      tabLabels,
      expected,
      tabs,
      ok: navOk && tabsOk && tabs.every((item) => (item as { ok: boolean }).ok),
    })
  }
  const out = {
    autotest: true,
    viewport: { width: window.innerWidth, height: window.innerHeight },
    moduleCount: modules.length,
    tabCount: modules.reduce((sum, item) => sum + ((item as { tabs?: unknown[] }).tabs?.length ?? 0), 0),
    allOk: modules.every((item) => (item as { ok: boolean }).ok),
    modules,
  }
  const metrics = document.getElementById('harness-metrics')
  if (metrics) metrics.textContent = JSON.stringify(out, null, 2)
  document.documentElement.dataset.harnessReady = '1'
}

if (params.get('autotest') === '1') {
  router.push({ path: '/dashboard' }).then(() => {
    app.mount('#app')
    void runAutotest()
  })
} else {
  router.push({ path: target.path, query: target.query ?? {} }).then(() => {
    app.mount('#app')
    void runWhenReady()
  })
}
