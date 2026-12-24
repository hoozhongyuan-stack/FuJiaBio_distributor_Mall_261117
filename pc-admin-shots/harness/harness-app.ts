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

/**
 * PC 后台基线截图 harness（main@bc379b2，客户模块已合入）：
 * 真实 App / Router / Element Plus + tokens.css / theme.css 渲染，仅用 mock fetch 提供接口数据（无后端）。
 * ?page=<场景>&dialog=<detail|review|create> 选择页面；量取结果写入 #harness-metrics。
 */
const params = new URLSearchParams(location.search)
const page = params.get('page') ?? 'customer-list'
const dialog = params.get('dialog') ?? ''

localStorage.setItem('b2b_admin_token', 'harness-token')

// 权限 mock 给全量模块：侧栏 14 段完整（含「客户」段），便于在真实外壳上下文出图。
const me = {
  user_id: 1,
  identity_id: 1,
  identity_code: 'STAFF-0007',
  identity_kind: 'staff',
  group_name: '超级管理员',
  permissions: [
    'customer.view',
    'customer.approve',
    'customer.edit',
    'price.view',
    'price.edit',
    'catalog.edit',
    'order.view',
    'order.edit',
    'outbound.confirm',
    'refund.execute',
    'print.execute',
    'delivery.manage',
    'delivery_fee.settle',
    'commission.settle',
    'collection.confirm',
    'receipt.confirm',
    'finance.reconcile',
    'after_sale.view',
    'after_sale.manage',
    'after_sale.receive',
    'invoice.manage',
    'purchase.view',
    'purchase.manage',
    'purchase.pay',
    'stock.operate',
    'report.view',
    'report.manage',
    'export.execute',
    'marketing.view',
    'marketing.edit',
    'marketing.decorate',
    'notification.manage',
    'archive.manage',
    'archive.view',
    'cost.view',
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

const now = '2026-12-24T09:30:00Z'

function paged(items: unknown[], pageSize = 20) {
  return { items, page: { page: 1, page_size: pageSize, total: items.length } }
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

// ---------------------------------------------------------------- 客户模块造数
const levels = [
  { level_id: 1, name: '金牌客户', discount_bps: 900, sort_no: 1, active: true, customer_count: 12, level_price_count: 8 },
  { level_id: 2, name: '银牌客户', discount_bps: 950, sort_no: 2, active: true, customer_count: 26, level_price_count: 4 },
  { level_id: 3, name: '普通客户', discount_bps: 1000, sort_no: 3, active: true, customer_count: 41, level_price_count: 0 },
  { level_id: 4, name: '停用测试等级', discount_bps: 980, sort_no: 9, active: false, customer_count: 0, level_price_count: 1 },
]

const customerBase = {
  store_short_name: '一号店',
  group_name: '甲集团',
  contact_name: '张三',
  phone: '13700000001',
  status: 'approved',
  level_id: 1,
  level_name: '金牌客户',
  salesperson_id: 7,
  payment_methods: ['cod', 'online'],
  reject_reason: null,
  first_approved_at: '2026-11-18T02:00:00Z',
  reviewed_by: 1,
  reviewed_by_name: 'm1_admin',
  reviewed_at: '2026-11-18T02:00:00Z',
  created_at: '2026-11-17T02:00:00Z',
}

const customers = [
  { ...customerBase, customer_id: 11, company_name: '甲便利店', identity_code: 'KH00011' },
  {
    ...customerBase,
    customer_id: 12,
    company_name: '山海商行',
    identity_code: 'KH00012',
    store_short_name: '思明店',
    group_name: '山海集团',
    contact_name: '李四',
    phone: '13700000002',
    level_id: 2,
    level_name: '银牌客户',
    salesperson_id: 8,
    payment_methods: ['cod'],
  },
  {
    ...customerBase,
    customer_id: 13,
    company_name: '青屿生鲜',
    identity_code: 'KH00013',
    store_short_name: '',
    group_name: '青屿组',
    contact_name: '王五',
    phone: '13700000003',
    status: 'disabled',
    level_id: 3,
    level_name: '普通客户',
    salesperson_id: null,
    payment_methods: ['online'],
  },
  {
    ...customerBase,
    customer_id: 14,
    company_name: '湖里粮油批发行',
    identity_code: 'KH00014',
    store_short_name: '湖里店',
    group_name: '湖里组',
    contact_name: '陈九',
    phone: '13700000004',
    level_id: 2,
    level_name: '银牌客户',
    salesperson_id: 8,
    payment_methods: ['cod', 'online'],
  },
  {
    ...customerBase,
    customer_id: 15,
    company_name: '思明e家生活超市',
    identity_code: 'KH00015',
    store_short_name: '思明二店',
    group_name: 'e家集团',
    contact_name: '周十',
    phone: '13700000005',
    level_id: 3,
    level_name: '普通客户',
    salesperson_id: 7,
    payment_methods: ['online'],
  },
]

const pendingReview = (id: number, name: string, contact: string, phone: string, created: string) => ({
  ...customerBase,
  customer_id: id,
  company_name: name,
  identity_code: `KH000${id}`,
  store_short_name: '',
  group_name: '新客组',
  contact_name: contact,
  phone,
  status: 'pending',
  level_id: null,
  level_name: null,
  salesperson_id: null,
  payment_methods: [],
  first_approved_at: null,
  reviewed_by: null,
  reviewed_by_name: null,
  reviewed_at: null,
  created_at: created,
})

const reviews = [
  pendingReview(21, '新注册便利店', '赵六', '13800000021', '2026-12-24T08:10:00Z'),
  pendingReview(22, '鹭岛食品商行', '孙七', '13800000022', '2026-12-24T07:40:00Z'),
  pendingReview(23, '环岛优品便利店', '吴八', '13800000023', '2026-12-23T16:20:00Z'),
  pendingReview(24, '同安粮油店', '郑九', '13800000024', '2026-12-23T14:05:00Z'),
  {
    ...customerBase,
    customer_id: 25,
    company_name: '驳回示例商行',
    identity_code: 'KH00025',
    store_short_name: '',
    group_name: '新客组',
    contact_name: '钱七',
    phone: '13800000025',
    status: 'rejected',
    level_id: null,
    level_name: null,
    salesperson_id: null,
    payment_methods: [],
    reject_reason: '营业执照缺失',
    first_approved_at: null,
    reviewed_by: 1,
    reviewed_by_name: 'm1_admin',
    reviewed_at: '2026-12-22T09:00:00Z',
    created_at: '2026-12-22T08:00:00Z',
  },
]

const detail = {
  ...customers[0],
  addresses: [
    {
      address_id: 1,
      receiver: '张三',
      phone: '13700000001',
      province: '福建省',
      city: '厦门市',
      district: '思明区',
      detail: '软件园二期 12 号 3 层',
      area_id: null,
      is_default: true,
    },
    {
      address_id: 2,
      receiver: '张三',
      phone: '13700000001',
      province: '福建省',
      city: '厦门市',
      district: '湖里区',
      detail: '枋湖客运中心旁 8 号仓',
      area_id: null,
      is_default: false,
    },
  ],
  ownership_changes: [
    {
      from_salesperson_id: null,
      to_salesperson_id: 7,
      reason: '审核通过时分配业务员',
      created_at: '2026-11-18T02:00:00Z',
    },
    {
      from_salesperson_id: 8,
      to_salesperson_id: 7,
      reason: '区域调整',
      created_at: '2026-12-01T03:00:00Z',
    },
  ],
}

// ---------------------------------------------------------------- 对照页造数
const orderSummary = {
  order_no: 'XS202612240001',
  customer_status: 'pending_shipment',
  status: 'pending_outbound',
  channel: 'mini',
  company_name: '甲便利店',
  customer_id: 11,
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

const orders = [
  orderSummary,
  {
    ...orderSummary,
    order_no: 'XS202612240002',
    company_name: '山海商行',
    customer_id: 12,
    status: 'completed',
    customer_status: 'completed',
    payment_method: 'cod',
    goods_amount_cent: 28600,
    discount_cent: 2600,
    payable_cent: 26000,
    paid_cent: 26000,
    print_status: 'printed',
    print_count: 1,
    placed_at: '2026-12-24T02:15:00Z',
  },
  {
    ...orderSummary,
    order_no: 'XS202612230008',
    company_name: '湖里粮油批发行',
    customer_id: 14,
    status: 'pending_payment',
    customer_status: 'pending_payment',
    payment_method: 'online',
    goods_amount_cent: 15800,
    discount_cent: 0,
    payable_cent: 15800,
    paid_cent: 0,
    print_status: 'pending',
    placed_at: '2026-12-23T23:40:00Z',
  },
]

const task = {
  task_no: 'PT202612240001',
  order_no: 'XS202612240001',
  status: 'pending_delivery',
  warehouse_name: '一号仓',
  customer_company: '甲便利店',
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
    note_no: 'SH202612240001',
    version_no: 1,
    print_status: 'printed',
    print_count: 1,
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

const tasks = [
  task,
  {
    ...task,
    task_no: 'PT202612240002',
    order_no: 'XS202612240002',
    status: 'signed',
    customer_company: '山海商行',
    receiver: '李四',
    receiver_address: '厦门市思明区软件园二期 12 号',
    delivery_area: '思明区',
    courier_name: '王五',
    courier_phone: '13800000002',
    signed_at: '2026-12-24T06:20:00Z',
    collected_cent: 26000,
  },
]

const stockCount = {
  count_no: 'PD202612240001',
  warehouse_id: 3,
  scope: 'all',
  status: 'draft',
  snapshot_at: now,
  remark: null,
  allowed_actions: ['start_count'],
}

const stockCounts = [
  stockCount,
  {
    ...stockCount,
    count_no: 'PD202612230004',
    status: 'counting',
    snapshot_at: '2026-12-23T02:00:00Z',
    allowed_actions: ['submit_count'],
  },
  {
    ...stockCount,
    count_no: 'PD202612200002',
    status: 'finished',
    snapshot_at: '2026-12-20T01:30:00Z',
    allowed_actions: ['view'],
  },
]

const settlement = {
  settlement_no: 'JS202612240001',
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

const commissions = [
  settlement,
  {
    ...settlement,
    settlement_no: 'JS202612240002',
    subject_id: 8,
    salesperson_id: 8,
    accrual_cent: 26800,
    paid_cent: 10000,
    outstanding_cent: 16800,
    status: 'confirmed',
  },
  {
    ...settlement,
    settlement_no: 'JS202612010001',
    period_start: '2026-11-16',
    period_end: '2026-11-30',
    accrual_cent: 32400,
    paid_cent: 32400,
    outstanding_cent: 0,
    status: 'paid',
  },
]

const deliveryFees = [
  {
    ...settlement,
    settlement_no: 'JS202612240101',
    kind: 'delivery_fee',
    subject_id: 3,
    salesperson_id: null,
    courier_id: 3,
    accrual_cent: 8600,
    outstanding_cent: 8600,
    status: 'draft',
  },
  {
    ...settlement,
    settlement_no: 'JS202612240102',
    kind: 'delivery_fee',
    subject_id: 5,
    salesperson_id: null,
    courier_id: 5,
    accrual_cent: 13200,
    paid_cent: 5200,
    outstanding_cent: 8000,
    status: 'confirmed',
  },
  {
    ...settlement,
    settlement_no: 'JS202612010102',
    kind: 'delivery_fee',
    subject_id: 5,
    salesperson_id: null,
    courier_id: 5,
    period_start: '2026-11-16',
    period_end: '2026-11-30',
    accrual_cent: 15600,
    paid_cent: 15600,
    outstanding_cent: 0,
    status: 'paid',
  },
]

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

const recovered = [
  { recovery_product_id: 1, name: '空玻璃瓶（酱油）', unit_name: '个', unit_price_cent: 50, status: 'on' },
  { recovery_product_id: 2, name: '塑料周转箱', unit_name: '个', unit_price_cent: 800, status: 'on' },
  { recovery_product_id: 3, name: '旧纸箱', unit_name: '公斤', unit_price_cent: 120, status: 'off' },
]

const notificationTemplates = [
  { node: 'order_submitted', title: '订单已提交', body_template: '订单 {{order_no}} 已提交，等待审核', updated_by: null, updated_at: null, custom: false },
  { node: 'order_paid', title: '订单已付款', body_template: '订单 {{order_no}} 已付款 {{amount}} 元', updated_by: null, updated_at: null, custom: false },
  { node: 'order_outbound', title: '订单已出库', body_template: '订单 {{order_no}} 已出库，等待配送', updated_by: null, updated_at: null, custom: false },
  { node: 'delivery_published', title: '配送任务已发布', body_template: '配送任务 {{task_no}} 已发布，请及时接单', updated_by: null, updated_at: null, custom: false },
  { node: 'delivery_signed', title: '订单已签收', body_template: '订单 {{order_no}} 已签收，感谢惠顾', updated_by: null, updated_at: null, custom: false },
  { node: 'after_sale_reviewed', title: '售后已审核', body_template: '售后单 {{after_sale_no}} 审核结果：{{result}}', updated_by: null, updated_at: null, custom: false },
  { node: 'refund_finished', title: '退款已到账', body_template: '退款单 {{refund_no}} 已到账 {{amount}} 元', updated_by: null, updated_at: null, custom: false },
  { node: 'invoice_issued', title: '发票已开具', body_template: '发票 {{invoice_no}} 已开具，可在订单详情下载', updated_by: null, updated_at: null, custom: false },
  { node: 'customer_approved', title: '注册已通过', body_template: '您的注册申请已通过审核，可查看采购价格', updated_by: null, updated_at: null, custom: false },
]

const dashboard = {
  as_of: '2026-12-24',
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
}

const dailyOrders = {
  items: [
    {
      business_date: '2026-12-23',
      warehouse_id: 2,
      warehouse_code: 'M5R4W001',
      warehouse_name: '0020仓,东区',
      order_count: 8,
      gross_amount_cent: 57600,
      discount_cent: 9600,
      net_received_cent: 38400,
      refund_cent: 9600,
      sale_cost: '312.00000000',
      gross_profit: '72.00000000',
      rebuilt_at: now,
    },
    {
      business_date: '2026-12-22',
      warehouse_id: 3,
      warehouse_code: 'M5R4W002',
      warehouse_name: '一号仓',
      order_count: 12,
      gross_amount_cent: 68400,
      discount_cent: 8400,
      net_received_cent: 60000,
      refund_cent: 0,
      sale_cost: '468.00000000',
      gross_profit: '132.00000000',
      rebuilt_at: now,
    },
  ],
  page: { page: 1, page_size: 20, total: 2 },
  cost_visible: true,
}

window.fetch = (async (input: RequestInfo | URL) => {
  const url = new URL(String(input), location.origin)
  const apiPath = url.pathname.replace(/^\/api\/v1/, '')

  if (apiPath === '/auth/me') return jsonResponse(me)

  // 客户模块
  if (apiPath === '/admin/customer-levels') return jsonResponse({ items: levels })
  if (apiPath === '/admin/customers') {
    const status = url.searchParams.get('status')
    const keyword = (url.searchParams.get('keyword') ?? '').trim()
    const pool = status === 'pending' || status === 'rejected' ? reviews : customers
    const rows = status ? pool.filter((row) => row.status === status) : [...customers, ...reviews]
    const finalRows = keyword
      ? rows.filter((row) => `${row.company_name}${row.contact_name}${row.phone}`.includes(keyword))
      : rows
    return jsonResponse(paged(finalRows))
  }
  if (apiPath === '/admin/customers/11') return jsonResponse(detail)
  if (apiPath.startsWith('/admin/customers/')) return jsonResponse(detail)

  // 对照页
  if (apiPath === '/admin/dashboard') return jsonResponse(dashboard)
  if (apiPath === '/admin/orders') return jsonResponse(paged(orders))
  if (apiPath === '/admin/delivery-tasks') return jsonResponse(metaPaged(tasks))
  if (apiPath === '/admin/stock-counts') return jsonResponse(paged(stockCounts))
  if (apiPath === '/admin/commission/settlements') return jsonResponse(paged(commissions))
  if (apiPath === '/admin/delivery-fee/settlements') return jsonResponse(paged(deliveryFees))
  if (apiPath === '/admin/pages') return jsonResponse(paged([pageItem]))
  if (apiPath === '/admin/recovery-products') {
    const status = url.searchParams.get('status')
    return jsonResponse(status ? recovered.filter((row) => row.status === status) : recovered)
  }
  if (apiPath === '/admin/notification-templates') return jsonResponse({ items: notificationTemplates })
  if (apiPath === '/admin/notification-settings') {
    return jsonResponse({
      inapp_enabled: true,
      subscribe_enabled: true,
      gateway_mode: 'success',
      updated_by: 1,
      updated_at: now,
    })
  }
  if (apiPath === '/admin/reports/daily-orders') return jsonResponse(dailyOrders)
  if (apiPath === '/admin/reports/daily-stock') {
    return jsonResponse({ items: [], page: { page: 1, page_size: 20, total: 0 }, cost_visible: true })
  }

  if (apiPath.startsWith('/admin/')) return jsonResponse(paged([]))
  return jsonResponse({ code: 'NOT_FOUND', message: 'not found', request_id: 'req-harness' }, 404)
}) as typeof window.fetch

const stableStyle = document.createElement('style')
stableStyle.textContent = [
  '.el-icon.is-loading{animation:none!important}',
  // 弹窗截图等过渡结束：直接禁用 fade/zoom 过渡并锁定不透明度，避免拍到半透明中间帧
  '.el-overlay,.el-overlay-dialog,.el-dialog,.el-message-box{transition:none!important;animation:none!important}',
  '.dialog-fade-enter-active,.dialog-fade-leave-active,.dialog-fade-enter-from,.dialog-fade-leave-to{transition:none!important;animation:none!important;opacity:1!important}',
  '.el-overlay-dialog .el-dialog{opacity:1!important;transform:none!important}',
].join('')
document.head.appendChild(stableStyle)

const pageMap: Record<string, { path: string; query?: Record<string, string>; ready: string }> = {
  'customer-list': { path: '/customers', query: { tab: 'list' }, ready: '.el-table tbody tr' },
  'customer-review': { path: '/customers', query: { tab: 'review' }, ready: '.el-table tbody tr' },
  'customer-levels': { path: '/customers', query: { tab: 'levels' }, ready: '.el-table tbody tr' },
  dashboard: { path: '/dashboard', ready: '.el-card .card-label, .metric-card' },
  orders: { path: '/orders', ready: '.el-table tbody tr' },
  products: { path: '/products/recovery', ready: '.el-table tbody tr' },
  'stock-ops': { path: '/stock-ops', query: { tab: 'counts' }, ready: '.el-table tbody tr' },
  'delivery-tasks': { path: '/delivery/tasks', ready: '.el-table tbody tr' },
  'settlement-commission': { path: '/settlement', query: { tab: 'commission' }, ready: '.el-table tbody tr' },
  'settlement-delivery-fee': { path: '/settlement', query: { tab: 'delivery-fee' }, ready: '.el-table tbody tr' },
  reports: { path: '/reports', query: { tab: 'reports' }, ready: '.el-table tbody tr' },
  decoration: { path: '/marketing/decoration', query: { tab: 'pages' }, ready: '.el-table tbody tr' },
  'notification-settings': { path: '/notifications/config', ready: '.el-table tbody tr' },
}

const target = pageMap[page] ?? pageMap['customer-list']!

function css(el: Element): CSSStyleDeclaration {
  return getComputedStyle(el)
}

function rect(el: Element): { width: number; height: number; top: number; bottom: number } {
  const r = el.getBoundingClientRect()
  const round = (value: number) => Math.round(value * 100) / 100
  return { width: round(r.width), height: round(r.height), top: round(r.top), bottom: round(r.bottom) }
}

function visible(el: Element): boolean {
  const r = el.getBoundingClientRect()
  return r.width > 0 && r.height > 0
}

function collect(): void {
  const out: Record<string, unknown> = {
    page,
    dialog: dialog || null,
    route: target.path + (target.query ? `?${new URLSearchParams(target.query).toString()}` : ''),
    viewport: { width: window.innerWidth, height: window.innerHeight },
    overflow: {
      docScrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
      horizontalOverflow: document.documentElement.scrollWidth > window.innerWidth + 1,
    },
    sidebar: Array.from(document.querySelectorAll('.nav-item .nav-label')).map((node) =>
      (node as HTMLElement).innerText.trim(),
    ),
    sidebarDisabled: Array.from(document.querySelectorAll('.nav-item.is-disabled .nav-label')).map(
      (node) => (node as HTMLElement).innerText.trim(),
    ),
    activeNav:
      (document.querySelector('.nav-item.is-active .nav-label') as HTMLElement | null)?.innerText.trim() ??
      null,
    moduleTabs: Array.from(document.querySelectorAll('.module-tabs .el-tabs__item')).map((item) =>
      (item as HTMLElement).innerText.trim(),
    ),
    activeModuleTab:
      (document.querySelector('.module-tabs .el-tabs__item.is-active') as HTMLElement | null)?.innerText.trim() ??
      null,
    breadcrumb: (document.querySelector('.breadcrumb') as HTMLElement | null)?.innerText
      .replace(/\s+/g, ' ')
      .trim(),
  }

  const head = document.querySelector('.page-head--light') as HTMLElement | null
  if (head) {
    const title = head.querySelector('.page-title') as HTMLElement | null
    const desc = head.querySelector('.page-desc') as HTMLElement | null
    out.pageHeader = {
      height: rect(head).height,
      title: title?.innerText.trim() ?? null,
      titleFontSize: title ? css(title).fontSize : null,
      titleLineHeight: title ? css(title).lineHeight : null,
      descFontSize: desc ? css(desc).fontSize : null,
      descLineHeight: desc ? css(desc).lineHeight : null,
      actionCount: head.querySelectorAll('.page-actions > *').length,
    }
  }

  const blockhead = document.querySelector('.blockhead') as HTMLElement | null
  if (blockhead) {
    out.blockhead = {
      height: rect(blockhead).height,
      paddingLeft: css(blockhead).paddingLeft,
      paddingRight: css(blockhead).paddingRight,
      title: (blockhead.querySelector('.blockhead__title') as HTMLElement | null)?.innerText.trim() ?? null,
      hint: (blockhead.querySelector('.blockhead__hint') as HTMLElement | null)?.innerText.trim() ?? null,
      borderBottomWidth: css(blockhead).borderBottomWidth,
    }
  }

  const tables = Array.from(document.querySelectorAll('.el-table')) as HTMLElement[]
  const businessTables = tables.filter(
    (item) => !item.classList.contains('preview-table') && !item.classList.contains('result-table'),
  )
  const table = businessTables.find(visible) ?? businessTables[0] ?? null
  if (table) {
    const th = table.querySelector('thead th.el-table__cell') as HTMLElement | null
    const tr = table.querySelector('tbody tr') as HTMLElement | null
    const card = table.closest('.el-card') as HTMLElement | null
    const body = card?.querySelector('.el-card__body') as HTMLElement | null
    const ths = Array.from(table.querySelectorAll('thead th.el-table__cell')) as HTMLElement[]
    const columnsTotal = Math.round(ths.reduce((sum, item) => sum + rect(item).width, 0) * 100) / 100
    out.table = {
      count: tables.length,
      columnCount: ths.length,
      thHeight: th ? rect(th).height : null,
      thBackground: th ? css(th).backgroundColor : null,
      thFontSize: th ? css(th).fontSize : null,
      rowHeight: tr ? rect(tr).height : null,
      rowCount: table.querySelectorAll('tbody tr').length,
      striped: table.classList.contains('el-table--striped'),
      bordered: table.classList.contains('el-table--border'),
      tableWidth: rect(table).width,
      cardBodyWidth: body ? rect(body).width : null,
      columnsTotal,
      columnDelta: body ? Math.round((columnsTotal - rect(body).width) * 100) / 100 : null,
    }
  }

  const pager = document.querySelector('.list-pager') as HTMLElement | null
  if (pager) {
    const pagination = pager.querySelector('.el-pagination') as HTMLElement | null
    out.pager = {
      present: true,
      height: rect(pager).height,
      padding: css(pager).padding,
      borderTopWidth: css(pager).borderTopWidth,
      paginationHeight: pagination ? rect(pagination).height : null,
      paginationFontSize: pagination ? css(pagination).fontSize : null,
      insideCard: Boolean(pager.closest('.el-card')),
    }
  } else {
    out.pager = { present: false }
  }

  const dialogs = (Array.from(document.querySelectorAll('.el-dialog')) as HTMLElement[]).filter(visible)
  if (dialogs.length > 0) {
    const dialogEl = dialogs[0]!
    const overlay = dialogEl.closest('.el-overlay') as HTMLElement | null
    out.dialogInfo = {
      title: (dialogEl.querySelector('.el-dialog__title') as HTMLElement | null)?.innerText.trim() ?? null,
      width: rect(dialogEl).width,
      height: rect(dialogEl).height,
      top: rect(dialogEl).top,
      opacity: css(dialogEl).opacity,
      overlayOpacity: overlay ? css(overlay).opacity : null,
      hasTable: Boolean(dialogEl.querySelector('.el-table')),
      tableRowCount: dialogEl.querySelectorAll('.el-table tbody tr').length,
      formItemCount: dialogEl.querySelectorAll('.el-form-item').length,
    }
  }

  const shellHeader = document.querySelector('.header') as HTMLElement | null
  const aside = document.querySelector('.aside') as HTMLElement | null
  const main = document.querySelector('.main') as HTMLElement | null
  out.shell = {
    topbarHeight: shellHeader ? rect(shellHeader).height : null,
    sidebarWidth: aside ? rect(aside).width : null,
    mainPadding: main ? css(main).padding : null,
  }

  const metrics = document.getElementById('harness-metrics')
  if (metrics) metrics.textContent = JSON.stringify(out, null, 2)
}

async function waitFor(check: () => boolean, timeoutMs = 15000): Promise<boolean> {
  const started = Date.now()
  while (!check()) {
    if (Date.now() - started > timeoutMs) return false
    await new Promise((resolve) => setTimeout(resolve, 40))
  }
  return true
}

function dialogSettled(): boolean {
  const dialog = (Array.from(document.querySelectorAll('.el-dialog')) as HTMLElement[]).find(visible)
  if (!dialog) return false
  const overlay = dialog.closest('.el-overlay') as HTMLElement | null
  return css(dialog).opacity === '1' && (!overlay || Number(css(overlay).opacity) >= 0.99)
}

function findRowButton(text: string): HTMLElement | undefined {
  return (Array.from(document.querySelectorAll('.el-table button')) as HTMLElement[]).find(
    (node) => node.innerText.trim() === text,
  )
}

function findTopButton(text: string): HTMLElement | undefined {
  return (Array.from(document.querySelectorAll('.page-actions button')) as HTMLElement[]).find(
    (node) => node.innerText.trim() === text,
  )
}

const DIALOG_TRIGGERS: Record<string, () => HTMLElement | undefined> = {
  detail: () => findRowButton('详情'),
  review: () => findRowButton('审核'),
  create: () => findTopButton('新增等级'),
}

async function runWhenReady(): Promise<void> {
  await nextTick()
  await waitFor(() => Boolean(document.querySelector('.page-title')))
  await waitFor(() => !document.querySelector('.table-skeleton'))
  await waitFor(() => Boolean(document.querySelector(target.ready)), 15000)

  if (dialog) {
    const trigger = DIALOG_TRIGGERS[dialog]?.()
    trigger?.click()
    await waitFor(dialogSettled, 8000)
    // 弹窗内异步数据（详情档案/等级列表）落定
    await waitFor(
      () => !(document.querySelector('.el-dialog .el-loading-mask') as HTMLElement | null)?.offsetParent,
      8000,
    )
  }

  await nextTick()
  await new Promise((resolve) => setTimeout(resolve, 180))
  collect()
  await nextTick()
  document.documentElement.dataset.harnessReady = '1'
}

syncElementRgbTokens()
const router = createAdminRouter(createMemoryHistory())
const app = createApp(App)
app.use(router)
app.use(ElementPlus, { locale: zhCn })

router.push({ path: target.path, query: target.query ?? {} }).then(() => {
  app.mount('#app')
  void runWhenReady()
})
