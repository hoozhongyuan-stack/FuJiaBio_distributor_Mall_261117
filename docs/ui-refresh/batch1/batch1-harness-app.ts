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
 * PC 后台第一批接线 · 新增页面证据 harness：
 * 真实 Vue 页面 + Element Plus + tokens.css / theme.css，仅用 mock fetch 提供接口数据。
 * ?page=visits|followups|stock & state=content|empty|loading|initial|cost-hidden
 */
const params = new URLSearchParams(location.search)
const page = params.get('page') ?? 'visits'
const state = params.get('state') ?? 'content'

localStorage.setItem('b2b_admin_token', 'harness-token')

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
    'sales.edit',
    'commission.settle',
    'purchase.view',
    'stock.operate',
    'cost.view',
    'print.execute',
    'delivery.manage',
    'delivery_fee.settle',
    'after_sale.view',
    'invoice.manage',
    'collection.confirm',
    'receipt.confirm',
    'finance.reconcile',
    'report.view',
    'report.manage',
    'export.execute',
    'marketing.decorate',
    'marketing.view',
    'notification.manage',
    'archive.manage',
    'archive.view',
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

function paged(items: unknown[], pageSize = 20) {
  return { items, page: { page: 1, page_size: pageSize, total: items.length } }
}

function jsonResponse(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'Content-Type': 'application/json', 'x-request-id': 'req-harness' },
  })
}

const visits = [
  {
    visit_id: 1001,
    customer_id: 11,
    salesperson_id: 7,
    latitude: 24.479834,
    longitude: 118.089425,
    address_text: '福建省厦门市思明区软件园二期',
    photo_file_id: 901,
    checked_in_at: '2026-12-23T09:15:00Z',
  },
  {
    visit_id: 1002,
    customer_id: 12,
    salesperson_id: 8,
    latitude: 24.512345,
    longitude: 118.123456,
    address_text: '福建省厦门市湖里区枋湖路',
    photo_file_id: 902,
    checked_in_at: '2026-12-23T07:40:00Z',
  },
  {
    visit_id: 1003,
    customer_id: 13,
    salesperson_id: 7,
    latitude: 24.501234,
    longitude: 118.101234,
    address_text: '福建省厦门市湖里区五缘湾',
    photo_file_id: 903,
    checked_in_at: '2026-12-22T08:05:00Z',
  },
]

const followUps = [
  {
    follow_up_id: 2001,
    customer_id: 11,
    salesperson_id: 7,
    content: '客户反馈需要追加冷柜陈列，本周五前确认排面位置。',
    created_at: '2026-12-23T08:30:00Z',
  },
  {
    follow_up_id: 2002,
    customer_id: 12,
    salesperson_id: 8,
    content: '约定周五下午回访，核对新到货规格与价格牌。',
    created_at: '2026-12-23T06:20:00Z',
  },
  {
    follow_up_id: 2003,
    customer_id: 13,
    salesperson_id: 7,
    content: '门店补充订货意向 20 箱，待客户线上提交。',
    created_at: '2026-12-22T07:10:00Z',
  },
]

function stockReport(costHidden = false, empty = false, mapping = false) {
  const cost1 = costHidden ? null : 3000
  const cost2 = costHidden ? null : 6000
  const knownMovements = [
    {
      movement_id: 501,
      warehouse_id: 1,
      kind: 'opening',
      qty_delta: 10,
      amount_cent: costHidden ? null : 3000,
      ref_type: null,
      ref_no: null,
    },
    {
      movement_id: 502,
      warehouse_id: 2,
      kind: 'outbound',
      qty_delta: -3,
      amount_cent: costHidden ? null : 900,
      ref_type: 'order',
      ref_no: 'XS202612210001',
    },
    {
      movement_id: 503,
      warehouse_id: 1,
      kind: 'transfer_in',
      qty_delta: 5,
      amount_cent: costHidden ? null : 1500,
      ref_type: 'transfer_item',
      ref_no: 'DB202612200001',
    },
  ]
  const unknownMovements = mapping
    ? [
        {
          movement_id: 504,
          warehouse_id: 1,
          kind: 'legacy_adjust',
          qty_delta: 2,
          amount_cent: costHidden ? null : 600,
          ref_type: 'legacy_doc',
          ref_no: 'OLD202612190001',
        },
        {
          movement_id: 505,
          warehouse_id: 2,
          kind: 'outbound',
          qty_delta: -1,
          amount_cent: costHidden ? null : 300,
          ref_type: 'manual_unknown',
          ref_no: 'MANUAL202612190002',
        },
      ]
    : []
  return {
    sku_code: 'SKU-001',
    on_hand_total: empty ? 0 : 30,
    cost_value_cent_total: empty ? 0 : costHidden ? null : 9000,
    sales_order_count: empty ? 0 : 2,
    sales_order_counts: empty
      ? []
      : [
          { warehouse_id: 1, count: 1 },
          { warehouse_id: 2, count: 1 },
        ],
    balances: empty
      ? []
      : [
      {
        warehouse_id: 1,
        warehouse_name: '总仓',
        on_hand: 10,
        reserved: 2,
        cost_value_cent: cost1,
      },
        {
          warehouse_id: 2,
          warehouse_name: '分仓',
          on_hand: 20,
          reserved: 5,
          cost_value_cent: cost2,
        },
      ],
    movements: empty ? [] : [...knownMovements, ...unknownMovements],
  }
}

const dashboardSummary = {
  as_of: '2026-12-21',
  scope: { warehouse_ids: null, owner_salesperson: null, months_limit: null },
  cost_visible: true,
  cards: [
    { key: 'pending_print', label: '待打印订单', count: 2 },
    { key: 'pending_outbound', label: '待出库订单', count: 1 },
    { key: 'pending_delivery', label: '待配送订单', count: 1 },
    { key: 'after_sale_pending_review', label: '待审核售后', count: 1 },
    { key: 'refund_pending', label: '待处理退款', count: 1 },
  ],
  metrics: {
    today_order_count: 3,
    today_net_received_cent: 68400,
    today_sale_cost: '312.00000000',
    today_gross_profit: '372.00000000',
  },
}

const latestOrders = [
  {
    order_no: 'XS202612210001',
    placed_at: '2026-12-21T02:15:00Z',
    company_name: '甲便利店',
    status: 'pending_outbound',
    cod_overdue: false,
    payable_cent: 68400,
  },
  {
    order_no: 'XS202612210002',
    placed_at: '2026-12-21T01:40:00Z',
    company_name: '乙便利店',
    status: 'pending_delivery',
    cod_overdue: false,
    payable_cent: 12600,
  },
  {
    order_no: 'XS202612200009',
    placed_at: '2026-12-20T09:05:00Z',
    company_name: '丙便利店',
    status: 'completed',
    cod_overdue: false,
    payable_cent: 32200,
  },
]

const customerLevels = [
  { level_id: 1, name: '金牌', discount_bps: 900, sort_no: 1, active: true },
  { level_id: 2, name: '银牌', discount_bps: 950, sort_no: 2, active: true },
]

const customerList = [
  {
    customer_id: 11,
    identity_code: 'KH00011',
    company_name: '甲便利店',
    store_short_name: '一号店',
    group_name: '甲组',
    contact_name: '张三',
    phone: '13700000001',
    status: 'approved',
    level_id: 1,
    level_name: '金牌',
    salesperson_id: 7,
    payment_methods: ['cod', 'online'],
    reject_reason: null,
    first_approved_at: '2026-12-20T02:00:00Z',
    reviewed_by: 1,
    reviewed_by_name: 'admin',
    reviewed_at: '2026-12-20T02:00:00Z',
    created_at: '2026-12-19T02:00:00Z',
  },
  {
    customer_id: 12,
    identity_code: 'KH00012',
    company_name: '乙便利店',
    store_short_name: '二号店',
    group_name: '乙组',
    contact_name: '李四',
    phone: '13700000002',
    status: 'approved',
    level_id: 2,
    level_name: '银牌',
    salesperson_id: 8,
    payment_methods: ['cod'],
    reject_reason: null,
    first_approved_at: '2026-12-20T03:00:00Z',
    reviewed_by: 1,
    reviewed_by_name: 'admin',
    reviewed_at: '2026-12-20T03:00:00Z',
    created_at: '2026-12-19T03:00:00Z',
  },
  {
    customer_id: 13,
    identity_code: 'KH00013',
    company_name: '丙便利店',
    store_short_name: '三号店',
    group_name: '丙组',
    contact_name: '王五',
    phone: '13700000003',
    status: 'disabled',
    level_id: 1,
    level_name: '金牌',
    salesperson_id: 7,
    payment_methods: ['online'],
    reject_reason: null,
    first_approved_at: '2026-12-18T03:00:00Z',
    reviewed_by: 1,
    reviewed_by_name: 'admin',
    reviewed_at: '2026-12-18T03:00:00Z',
    created_at: '2026-12-17T03:00:00Z',
  },
]

const commissionItems = [
  {
    order_no: 'XS202612210001',
    order_item_id: 11,
    salesperson_id: 7,
    commission_kind: 'rate',
    commission_cent: 12000,
    settled: false,
    signed_at: '2026-12-20T04:00:00Z',
  },
  {
    order_no: 'XS202612210002',
    order_item_id: 12,
    salesperson_id: 7,
    commission_kind: 'fixed',
    commission_cent: 8000,
    settled: true,
    signed_at: '2026-12-19T06:30:00Z',
  },
  {
    order_no: 'XS202612200009',
    order_item_id: 13,
    salesperson_id: 8,
    commission_kind: 'rate',
    commission_cent: 6000,
    settled: false,
    signed_at: '2026-12-18T08:10:00Z',
  },
]

const popupSlots = [
  {
    id: 5,
    title: '双旦满减活动',
    image_file_id: 77,
    link_type: 'page',
    link_ref: 'member-day',
    sort_no: 1,
    status: 'enabled',
    start_at: null,
    end_at: null,
    created_at: '2026-12-21T00:00:00Z',
    updated_at: '2026-12-21T00:00:00Z',
  },
  {
    id: 6,
    title: '新客首单立减',
    image_file_id: null,
    link_type: 'none',
    link_ref: '',
    sort_no: 2,
    status: 'disabled',
    start_at: null,
    end_at: null,
    created_at: '2026-12-21T00:00:00Z',
    updated_at: '2026-12-21T00:00:00Z',
  },
]

function pngResponse(): Response {
  const binary = atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Y9Z2S8AAAAASUVORK5CYII=')
  const bytes = new Uint8Array(binary.length)
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index)
  return new Response(bytes, {
    status: 200,
    headers: { 'Content-Type': 'image/png', 'x-request-id': 'req-harness' },
  })
}

window.fetch = (async (input: RequestInfo | URL) => {
  const url = new URL(String(input), location.origin)
  const apiPath = url.pathname.replace(/^\/api\/v1/, '')

  if (apiPath === '/auth/me') return jsonResponse(me)
  if (state === 'loading') return new Promise<Response>(() => {})

  if (apiPath === '/sales/visits') {
    return jsonResponse({ items: state === 'empty' ? [] : visits })
  }
  if (apiPath === '/sales/follow-ups') {
    return jsonResponse({ items: state === 'empty' ? [] : followUps })
  }
  if (apiPath === '/admin/inventory/stock') {
    return jsonResponse(
      stockReport(state === 'cost-hidden', state === 'empty', state === 'mapping'),
    )
  }
  if (apiPath === '/admin/dashboard') return jsonResponse(dashboardSummary)
  if (apiPath === '/admin/orders') {
    if (state === 'orders-loading') return new Promise<Response>(() => {})
    if (state === 'empty') {
      return jsonResponse({ items: [], page: { page: 1, page_size: 5, total: 0 } })
    }
    return jsonResponse({
      items: latestOrders,
      page: { page: 1, page_size: 5, total: latestOrders.length },
    })
  }
  if (apiPath === '/admin/reports/daily-orders') {
    return jsonResponse({ items: [], page: { page: 1, page_size: 200, total: 0 }, cost_visible: true })
  }
  if (apiPath === '/admin/customers') {
    return jsonResponse({
      items: customerList,
      page: { page: 1, page_size: 20, total: customerList.length },
    })
  }
  if (apiPath === '/admin/customer-levels') return jsonResponse({ items: customerLevels })
  if (apiPath === '/admin/commission/items') {
    const pageNo = Number(url.searchParams.get('page') ?? '1')
    const pageSize = Number(url.searchParams.get('page_size') ?? '20')
    const start = (pageNo - 1) * pageSize
    return jsonResponse({
      items: commissionItems.slice(start, start + pageSize),
      page: { page: pageNo, page_size: pageSize, total: commissionItems.length },
    })
  }
  if (apiPath === '/admin/popup-ads') {
    return jsonResponse({
      items: popupSlots,
      page: { page: 1, page_size: 50, total: popupSlots.length },
    })
  }
  if (apiPath === '/files/77') return pngResponse()
  if (apiPath.startsWith('/admin/')) return jsonResponse(paged([]))
  return jsonResponse({ code: 'NOT_FOUND', message: 'not found', request_id: 'req-harness' }, 404)
}) as typeof window.fetch

const stableStyle = document.createElement('style')
stableStyle.textContent = [
  '.el-icon.is-loading{animation:none!important}',
  '.el-overlay,.el-overlay-dialog,.el-dialog,.el-message-box{transition:none!important;animation:none!important}',
  '.dialog-fade-enter-active,.dialog-fade-leave-active{transition:none!important}',
  '.el-overlay-dialog .el-dialog{opacity:1!important;transform:none!important}',
].join('')
document.head.appendChild(stableStyle)

const pathMap: Record<string, { path: string; query?: Record<string, string> }> = {
  visits: { path: '/sales', query: { tab: 'visits' } },
  followups: { path: '/sales', query: { tab: 'follow-ups' } },
  stock: { path: '/inventory/stock' },
  dashboard: { path: '/dashboard' },
  customers: { path: '/customers', query: { tab: 'list' } },
  settlement: { path: '/settlement', query: { tab: 'commission-items' } },
  'popup-preview': { path: '/marketing/decoration', query: { tab: 'popup-ads' } },
}
const target = pathMap[page] ?? pathMap.visits!

function css(el: Element): CSSStyleDeclaration {
  return getComputedStyle(el)
}

function rect(el: Element): { width: number; height: number; left: number; right: number; top: number; bottom: number } {
  const r = el.getBoundingClientRect()
  const round = (value: number) => Math.round(value * 100) / 100
  return {
    width: round(r.width),
    height: round(r.height),
    left: round(r.left),
    right: round(r.right),
    top: round(r.top),
    bottom: round(r.bottom),
  }
}

function visible(el: Element): boolean {
  const r = el.getBoundingClientRect()
  return r.width > 0 && r.height > 0
}

function collect(): void {
  const out: Record<string, unknown> = {
    page,
    state,
    tab: target.query?.tab ?? null,
    viewport: { width: window.innerWidth, height: window.innerHeight },
    dataTestCount: document.querySelectorAll('[data-test]').length,
    overflow: {
      docScrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
      horizontalOverflow: document.documentElement.scrollWidth > window.innerWidth + 1,
    },
  }

  const lightHead = document.querySelector('.page-head--light') as HTMLElement | null
  out.pageHeader = lightHead
    ? {
        height: rect(lightHead).height,
        title: (lightHead.querySelector('.page-title') as HTMLElement | null)?.innerText.trim(),
        titleSize: css(lightHead.querySelector('.page-title')!).fontSize,
        titleWeight: css(lightHead.querySelector('.page-title')!).fontWeight,
        descSize: css(lightHead.querySelector('.page-desc')!).fontSize,
      }
    : null

  const card = document.querySelector('.el-card.list-card') as HTMLElement | null
  const cardBody = card?.querySelector('.el-card__body') as HTMLElement | null
  out.card = card
    ? {
        count: document.querySelectorAll('.el-card.list-card').length,
        borderRadius: css(card).borderTopLeftRadius,
        boxShadow: css(card).boxShadow,
        bodyPadding: css(card.querySelector('.el-card__body')!).padding,
        cardWidth: rect(card).width,
        bodyWidth: cardBody ? rect(cardBody).width : null,
      }
    : null

  const blockhead = document.querySelector('.blockhead') as HTMLElement | null
  out.blockhead = blockhead
    ? {
        height: rect(blockhead).height,
        paddingLeft: css(blockhead).paddingLeft,
        paddingRight: css(blockhead).paddingRight,
        title: (blockhead.querySelector('.blockhead__title') as HTMLElement | null)?.innerText.trim(),
        hint: (blockhead.querySelector('.blockhead__hint') as HTMLElement | null)?.innerText.trim(),
        borderBottomWidth: css(blockhead).borderBottomWidth,
      }
    : null

  const toolbar = document.querySelector('.card-toolbar') as HTMLElement | null
  out.toolbar = toolbar
    ? {
        padding: css(toolbar).padding,
        gap: css(toolbar).gap,
        insideCard: Boolean(toolbar.closest('.el-card.list-card')),
        itemCount: toolbar.querySelectorAll('.el-form-item').length,
      }
    : null

  const pagers = Array.from(document.querySelectorAll('.list-pager')) as HTMLElement[]
  out.pagers = pagers.map((pager) => ({
    height: rect(pager).height,
    padding: css(pager).padding,
    borderTopWidth: css(pager).borderTopWidth,
    insideCard: Boolean(pager.closest('.el-card.list-card')),
    text: pager.innerText.trim(),
    noteFontSize: (pager.querySelector('.pager-note') as HTMLElement | null)
      ? css(pager.querySelector('.pager-note')!).fontSize
      : null,
  }))
  out.pager = pagers[0]
    ? { present: true, ...out.pagers[0] }
    : { present: false }

  const tables = Array.from(document.querySelectorAll('.el-table')) as HTMLElement[]
  const businessTables = tables.filter(
    (item) => !item.classList.contains('preview-table') && !item.classList.contains('result-table'),
  )
  out.tables = businessTables.map((table) => {
    const th = table.querySelector('thead th.el-table__cell') as HTMLElement | null
    const tr = table.querySelector('tbody tr') as HTMLElement | null
    const ths = Array.from(table.querySelectorAll('thead th.el-table__cell')) as HTMLElement[]
    const thRects = ths.map((item) => rect(item))
    const columnsTotal = Math.round(thRects.reduce((sum, item) => sum + item.width, 0) * 100) / 100
    const inner = table.querySelector('.el-table__body') as HTMLElement | null
    const scrollHost =
      (table.querySelector('.el-scrollbar__wrap') as HTMLElement | null) ??
      (table.querySelector('.el-table__body-wrapper') as HTMLElement | null)
    const scrollable =
      inner && scrollHost ? inner.scrollWidth > scrollHost.clientWidth + 1 : null
    return {
      columnCount: ths.length,
      thHeight: th ? rect(th).height : null,
      rowHeight: tr ? rect(tr).height : null,
      rowCount: table.querySelectorAll('tbody tr').length,
      stripedClass: table.classList.contains('el-table--striped'),
      borderClass: table.classList.contains('el-table--border'),
      tableWidth: rect(table).width,
      columnsTotal,
      bodyWidth: cardBody ? rect(cardBody).width : null,
      horizontalScroll: scrollable,
    }
  })
  out.table = out.tables[0] ?? null

  const skeleton = document.querySelector('.table-skeleton') as HTMLElement | null
  if (skeleton) {
    out.skeleton = {
      rows: skeleton.querySelectorAll('.table-skeleton__row').length,
      headCellCount: skeleton.querySelectorAll('.table-skeleton__head .table-skeleton__cell').length,
      width: rect(skeleton).width,
      height: rect(skeleton).height,
      insideCard: Boolean(skeleton.closest('.el-card.list-card')),
    }
  }

  const empties = (Array.from(document.querySelectorAll('.el-empty')) as HTMLElement[]).filter(visible)
  const emptyInfo = empties.map((emptyEl) => {
    const paragraphs = emptyEl.querySelectorAll('.el-empty__description p')
    return {
      minHeight: css(emptyEl).minHeight,
      height: rect(emptyEl).height,
      title: paragraphs[0]?.innerText.trim() ?? null,
      desc: paragraphs[1]?.innerText.trim() ?? null,
      primaryAction:
        (emptyEl.querySelector('button') as HTMLElement | null)?.innerText.trim() ?? null,
      insideCard: Boolean(emptyEl.closest('.el-card.list-card')),
    }
  })
  const emptyEl = empties[0]
  if (emptyEl) out.empty = emptyInfo[0]
  if (emptyInfo.length > 0) out.empties = emptyInfo

  const itemsSummaryEl = document.querySelector('[data-test="items-summary"]') as HTMLElement | null
  if (itemsSummaryEl) {
    out.itemsSummary = {
      text: itemsSummaryEl.innerText.replace(/\s+/g, ' ').trim(),
      truncated: Boolean(itemsSummaryEl.querySelector('[data-test="items-summary-truncated"]')),
    }
  }

  const dialogEl = (Array.from(document.querySelectorAll('.el-dialog')) as HTMLElement[]).find(visible)
  if (dialogEl) {
    const img = dialogEl.querySelector('img') as HTMLImageElement | null
    out.dialog = {
      title: (dialogEl.querySelector('.el-dialog__title') as HTMLElement | null)?.innerText.trim() ?? null,
      width: rect(dialogEl).width,
      imageSrcPrefix: img?.getAttribute('src')?.slice(0, 16) ?? null,
      text: dialogEl.innerText.replace(/\s+/g, ' ').trim().slice(0, 120),
    }
  }

  const summaryEl = document.querySelector('[data-test="stock-summary"]') as HTMLElement | null
  if (summaryEl) {
    out.stockSummary = {
      text: summaryEl.innerText.replace(/\s+/g, ' ').trim(),
      height: rect(summaryEl).height,
      cellCount: summaryEl.querySelectorAll('.summary-item').length,
    }
  }

  const movementTable = document.querySelector('[data-test="stock-movements-table"]') as HTMLElement | null
  if (movementTable) {
    out.stockMovements = Array.from(movementTable.querySelectorAll('tbody tr')).map((row) =>
      (row as HTMLElement).innerText.replace(/\s+/g, ' ').trim(),
    )
  }

  out.moduleTabs = Array.from(document.querySelectorAll('.module-tabs .el-tabs__item')).map((item) =>
    (item as HTMLElement).innerText.trim(),
  )
  out.activeModuleTab =
    (document.querySelector('.module-tabs .el-tabs__item.is-active') as HTMLElement | null)?.innerText.trim() ??
    null
  out.sidebarModules = Array.from(document.querySelectorAll('.nav-item .nav-label')).map((node) =>
    (node as HTMLElement).innerText.trim(),
  )

  const metrics = document.getElementById('harness-metrics')
  if (metrics) metrics.textContent = JSON.stringify(out, null, 2)
}

async function waitFor(check: () => boolean, timeoutMs = 12000): Promise<void> {
  const started = Date.now()
  while (!check()) {
    if (Date.now() - started > timeoutMs) return
    await new Promise((resolve) => setTimeout(resolve, 40))
  }
}

async function triggerStockSearch(): Promise<void> {
  const host = document.querySelector('[data-test="stock-sku-code"]') as HTMLElement | null
  const input = (host?.tagName === 'INPUT' ? host : host?.querySelector('input')) as HTMLInputElement | null
  if (input) {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set
    setter?.call(input, 'SKU-001')
    input.dispatchEvent(new Event('input', { bubbles: true }))
  }
  await nextTick()
  const search = document.querySelector('[data-test="stock-search"]') as HTMLElement | null
  search?.click()
}

async function runWhenReady(): Promise<void> {
  await nextTick()
  if (page === 'stock') {
    if (state === 'initial') {
      await waitFor(() => Boolean(document.querySelector('[data-test="stock-initial"]')))
    } else {
      await triggerStockSearch()
      if (state === 'loading') {
        await waitFor(() => Boolean(document.querySelector('.table-skeleton')))
      } else if (state === 'empty') {
        await waitFor(
          () =>
            Boolean(document.querySelector('[data-test="stock-balances-empty"]')) &&
            Boolean(document.querySelector('[data-test="stock-movements-empty"]')),
        )
      } else {
        await waitFor(() => Boolean(document.querySelector('[data-test="stock-summary"]')))
        await waitFor(() => Boolean(document.querySelector('[data-test="stock-balances-table"] tbody tr')))
      }
    }
  } else if (page === 'dashboard') {
    await waitFor(() => Boolean(document.querySelector('[data-test="dashboard-summary"]')))
    if (state === 'empty') {
      await waitFor(() => Boolean(document.querySelector('[data-test="dashboard-orders-empty"]')))
    } else if (state === 'orders-loading') {
      await waitFor(() =>
        Boolean(document.querySelector('[data-test="dashboard-latest-orders"] .table-skeleton')),
      )
    } else {
      await waitFor(() => Boolean(document.querySelector('[data-test="dashboard-orders-table"] tbody tr')))
    }
  } else if (page === 'customers') {
    await waitFor(() => Boolean(document.querySelector('[data-test="customers-table"] tbody tr')))
  } else if (page === 'settlement') {
    await waitFor(() => Boolean(document.querySelector('[data-test="items-summary"]')))
    await waitFor(() => Boolean(document.querySelector('[data-test="commission-items-table"] tbody tr')))
  } else if (page === 'popup-preview') {
    await waitFor(() => Boolean(document.querySelector('[data-test="popup-ad-preview"]')))
    ;(document.querySelector('[data-test="popup-ad-preview"]') as HTMLElement | null)?.click()
    await waitFor(() => Boolean(document.querySelector('[data-test="popup-preview-dialog"] img')))
  } else if (state === 'loading') {
    await waitFor(() => Boolean(document.querySelector('.table-skeleton')))
  } else if (state === 'empty') {
    await waitFor(() => Array.from(document.querySelectorAll('.el-empty')).some(visible))
  } else {
    await waitFor(() => Boolean(document.querySelector('.el-table tbody tr')))
  }

  await nextTick()
  await new Promise((resolve) => setTimeout(resolve, 200))
  collect()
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
