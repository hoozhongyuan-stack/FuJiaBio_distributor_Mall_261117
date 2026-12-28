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
 * B 片（PC 后台轻列表页批）证据 harness：
 * 真实 Vue 视图 + Element Plus + tokens.css/theme.css，接口全部走本地 mock fetch（无后端）。
 * 由 capture-light-lists-harness.mjs 注入到 admin/src 临时入口，量取 computedStyle 后截图。
 * 页面状态：content（有数据）/ empty（空态）/ loading（首屏骨架）/ refresh（翻页中，不得整表闪骨架）。
 */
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

const courier = {
  courier_id: 101,
  name: '李四',
  phone: '13800000001',
  identity_id: 12,
  status: 'active',
  identity_status: 'active',
  active_task_count: 3,
}

const recoveryProduct = {
  recovery_product_id: 1,
  name: '青屿玻璃瓶',
  unit_name: '个',
  unit_price_cent: 150,
  status: 'on',
}

const notificationTemplate = {
  node: 'order_completed',
  title: '订单已完成',
  body_template: '您的订单 {{order_no}} 已签收',
  custom: false,
}

// 工作台（P1-3 补 1920 截图用）：只读聚合摘要，字段按 DashboardSummary
const dashboardSummary = {
  as_of: '2026-12-22',
  scope: { warehouse_ids: null, owner_salesperson: null, months_limit: null },
  cost_visible: true,
  cards: [
    { key: 'pending_print', label: '待打印', count: 3 },
    { key: 'pending_outbound', label: '待出库', count: 2 },
    { key: 'pending_delivery', label: '待配送', count: 5 },
    { key: 'after_sale_pending_review', label: '待审售后', count: 1 },
    { key: 'refund_pending', label: '待退款', count: 1 },
  ],
  metrics: {
    today_order_count: 12,
    today_net_received_cent: 456000,
    today_sale_cost: '1280.50',
    today_gross_profit: '328.40',
  },
}

// 明细骨架（P2）：这三条路径在 state=detail 时挂起，用于截 12 行 TableSkeleton
// 注意：详情接口不带 /admin 前缀（列表接口带），见 api/finance.ts、api/m4.ts
const DETAIL_PATHS = [
  /^\/paper-receipts\/[^/]+$/,
  /^\/after-sales\/[^/]+$/,
  /^\/invoice-applications\/[^/]+$/,
]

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

const LIST_PATHS = [
  '/admin/orders',
  '/admin/delivery-tasks',
  '/admin/cash-collections',
  '/admin/paper-receipts',
  '/admin/after-sales',
  '/admin/refunds',
  '/admin/invoice-applications',
  '/admin/invoices',
  '/admin/couriers',
  '/admin/recovery-products',
  '/admin/notification-templates',
]

// refresh 状态：首屏请求正常返回，之后的请求延迟 1200ms，用于验证「翻页不闪骨架」
let listCalls = 0
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))

function listPayload(apiPath: string): unknown {
  const empty = state === 'empty'
  if (apiPath === '/admin/orders') return paged(empty ? [] : [orderSummary])
  if (apiPath === '/admin/delivery-tasks') return metaPaged(empty ? [] : [task])
  if (apiPath === '/admin/cash-collections') {
    return metaPaged(empty ? [] : [cashCollection], { outstanding_total_cent: empty ? 0 : 8000 })
  }
  if (apiPath === '/admin/paper-receipts') return metaPaged(empty ? [] : [paperReceipt])
  if (apiPath === '/admin/after-sales') return paged(empty ? [] : [afterSale])
  if (apiPath === '/admin/refunds') return paged(empty ? [] : [refund])
  if (apiPath === '/admin/invoice-applications') return paged(empty ? [] : [invoiceApplication])
  if (apiPath === '/admin/invoices') return paged(empty ? [] : [invoice])
  if (apiPath === '/admin/couriers') return empty ? [] : [courier]
  if (apiPath === '/admin/recovery-products') return empty ? [] : [recoveryProduct]
  if (apiPath === '/admin/notification-templates') {
    return { items: empty ? [] : [notificationTemplate] }
  }
  return paged([])
}

// refresh 状态：把总数改为 40，让「下一页」可点，用于验证翻页只出 v-loading、不闪骨架
function withRefreshTotal(payload: unknown): unknown {
  if (state !== 'refresh' || typeof payload !== 'object' || payload === null) return payload
  const data = payload as { page?: { total?: number }; meta?: { total?: number } }
  if (data.page) data.page.total = 40
  if (data.meta) data.meta.total = 40
  return data
}

window.fetch = (async (input: RequestInfo | URL) => {
  const url = new URL(String(input), location.origin)
  const apiPath = url.pathname.replace(/^\/api\/v1/, '')
  if (apiPath === '/auth/me') return jsonResponse(me)
  if (apiPath === '/admin/dashboard') return jsonResponse(dashboardSummary)
  if (state === 'detail' && DETAIL_PATHS.some((pattern) => pattern.test(apiPath))) {
    return new Promise<Response>(() => {})
  }
  if (state === 'loading' && LIST_PATHS.includes(apiPath)) {
    return new Promise<Response>(() => {})
  }
  if (LIST_PATHS.includes(apiPath)) {
    listCalls += 1
    if (state === 'refresh' && listCalls > 1) await sleep(1200)
    return jsonResponse(withRefreshTotal(listPayload(apiPath)))
  }
  if (apiPath === '/admin/notification-settings') {
    return jsonResponse({
      inapp_enabled: true,
      subscribe_enabled: true,
      gateway_mode: 'success',
      updated_by: 1,
      updated_at: now,
    })
  }
  if (apiPath.startsWith('/admin/')) return jsonResponse(paged([]))
  return jsonResponse({ code: 'NOT_FOUND', message: 'not found', request_id: 'req-harness' }, 404)
}) as typeof window.fetch

const stableIcon = document.createElement('style')
stableIcon.textContent = '.el-icon.is-loading{animation:none!important}'
document.head.appendChild(stableIcon)

const pathMap: Record<string, { path: string; query?: Record<string, string> }> = {
  dashboard: { path: '/dashboard' },
  'order-list': { path: '/orders' },
  'print-queue': { path: '/orders', query: { tab: 'to_print' } },
  'delivery-tasks': { path: '/delivery/tasks' },
  'cash-collections': { path: '/finance/cash-collections' },
  'paper-receipts': { path: '/finance/paper-receipts' },
  'after-sales': { path: '/aftersales' },
  'after-sales-refunds': { path: '/aftersales', query: { tab: 'refunds' } },
  invoices: { path: '/invoices' },
  'invoices-issued': { path: '/invoices', query: { tab: 'invoices' } },
  couriers: { path: '/delivery/couriers' },
  recovery: { path: '/products/recovery' },
  'notification-settings': { path: '/notifications/config' },
}
const target = pathMap[page] ?? { path: '/orders' }

function css(el: Element): CSSStyleDeclaration {
  return getComputedStyle(el)
}

function rect(el: Element): { width: number; height: number; top: number } {
  const r = el.getBoundingClientRect()
  return {
    width: Math.round(r.width * 100) / 100,
    height: Math.round(r.height * 100) / 100,
    top: Math.round(r.top * 100) / 100,
  }
}

function text(el: Element | null): string {
  return (el as HTMLElement | null)?.innerText.replace(/\s+/g, ' ').trim() ?? ''
}

function collect(): void {
  const out: Record<string, unknown> = {
    page,
    state,
    viewport: { width: window.innerWidth, height: window.innerHeight },
    overflow: {
      docScrollWidth: document.documentElement.scrollWidth,
      horizontalOverflow: document.documentElement.scrollWidth > window.innerWidth,
    },
    dataTestCount: document.querySelectorAll('[data-test]').length,
  }

  const q = (sel: string) => document.querySelector(sel) as HTMLElement | null
  const qa = (sel: string) => Array.from(document.querySelectorAll(sel)) as HTMLElement[]

  /* ---- 页头：PageHeader 统一基线（20/28/600 + 说明压缩 + 操作区） ---- */
  const head = q('.page-head--light')
  const title = q('.page-head--light .page-title')
  const desc = q('.page-head--light .page-desc')
  out.pageHead = head
    ? {
        height: rect(head).height,
        minHeight: css(head).minHeight,
        titleText: text(title),
        titleSize: title ? css(title).fontSize : null,
        titleLine: title ? css(title).lineHeight : null,
        titleWeight: title ? css(title).fontWeight : null,
        descText: text(desc),
        descSize: desc ? css(desc).fontSize : null,
        descLine: desc ? css(desc).lineHeight : null,
        descWhiteSpace: desc ? css(desc).whiteSpace : null,
        descOverflow: desc ? css(desc).textOverflow : null,
        actionCount: qa('.page-head--light .page-actions > *').length,
      }
    : null

  /* ---- 页面纵向间距：24（视图根节点 rowGap） ---- */
  const main = q('.main')
  const viewRoot = main ? (main.lastElementChild as HTMLElement | null) : null
  if (viewRoot) out.sectionGap = Number.parseFloat(css(viewRoot).rowGap || '0')

  /* ---- 列表卡：12px 圆角、无阴影、body 无内边距（表格贴卡边） ---- */
  const card = q('.list-card')
  if (card) {
    const body = card.querySelector('.el-card__body') as HTMLElement | null
    out.listCard = {
      count: qa('.list-card').length,
      borderRadius: css(card).borderTopLeftRadius,
      borderColor: css(card).borderTopColor,
      boxShadow: css(card).boxShadow,
      bodyPadding: body ? css(body).padding : null,
      hasLegacyHeader: Boolean(card.querySelector('.el-card__header')),
      childOrder: body
        ? Array.from(body.children).map((child) => {
            const cls = String(child.className || '')
            if (cls.includes('card-toolbar')) return 'toolbar'
            if (cls.includes('blockhead')) return 'blockhead'
            if (cls.includes('bulk-bar')) return 'bulk'
            if (cls.includes('list-pager')) return 'pager'
            if (cls.includes('table-skeleton')) return 'skeleton'
            if (cls.includes('el-alert')) return 'alert'
            if (cls.includes('el-empty')) return 'empty'
            if (cls.includes('el-table')) return 'table'
            return cls.split(' ')[0] || child.tagName.toLowerCase()
          })
        : [],
    }
  }

  const toolbar = q('.card-toolbar')
  if (toolbar) {
    out.toolbar = {
      paddingTop: css(toolbar).paddingTop,
      paddingLeft: css(toolbar).paddingLeft,
      gap: css(toolbar).columnGap,
      flexWrap: css(toolbar).flexWrap,
      minHeight: css(toolbar).minHeight,
      height: rect(toolbar).height,
      insideListCard: Boolean(toolbar.closest('.list-card')),
    }
  }

  const blockhead = q('.blockhead')
  if (blockhead) {
    out.blockhead = {
      height: rect(blockhead).height,
      paddingLeft: css(blockhead).paddingLeft,
      titleText: text(blockhead.querySelector('.blockhead__title')),
      titleSize: blockhead.querySelector('.blockhead__title')
        ? css(blockhead.querySelector('.blockhead__title')!).fontSize
        : null,
      titleWeight: blockhead.querySelector('.blockhead__title')
        ? css(blockhead.querySelector('.blockhead__title')!).fontWeight
        : null,
      hintText: text(blockhead.querySelector('.blockhead__hint')),
      hintSize: blockhead.querySelector('.blockhead__hint')
        ? css(blockhead.querySelector('.blockhead__hint')!).fontSize
        : null,
    }
  }

  /* ---- 表格：44px 行高 / 40px 表头 #FAFBFD / 无斑马无竖线 / 数字列右对齐 ---- */
  const tables = qa('.el-table').filter(
    (item) => !item.classList.contains('preview-table') && !item.classList.contains('result-table'),
  )
  const table = tables.find((item) => rect(item).width > 0) ?? null
  if (table) {
    const th = table.querySelector('th.el-table__cell') as HTMLElement | null
    const tr = table.querySelector('tbody tr') as HTMLElement | null
    const rightCell = table.querySelector('td.el-table__cell.is-right .cell') as HTMLElement | null
    out.table = {
      count: tables.length,
      hasStripeClass: table.classList.contains('el-table--striped'),
      hasBorderClass: table.classList.contains('el-table--border'),
      thBg: th ? css(th).backgroundColor : null,
      thHeight: th ? rect(th).height : null,
      rowHeight: tr ? rect(tr).height : null,
      rightCellFontVariant: rightCell ? css(rightCell).fontVariantNumeric : null,
      firstCellPaddingLeft: (() => {
        const cell = table.querySelector('tbody td.el-table__cell .cell') as HTMLElement | null
        return cell ? css(cell).paddingLeft : null
      })(),
    }
  }

  /* ---- 分页：56px 条、左右 20、上分隔线、字号 12 ---- */
  const pager = q('.list-pager')
  if (pager) {
    const pagination = pager.querySelector('.el-pagination') as HTMLElement | null
    out.pager = {
      height: rect(pager).height,
      paddingLeft: css(pager).paddingLeft,
      paddingRight: css(pager).paddingRight,
      borderTopWidth: css(pager).borderTopWidth,
      justifyContent: css(pager).justifyContent,
      fontSize: pagination ? css(pagination).fontSize : null,
      buttonHeight: pagination
        ? (() => {
            const btn = pagination.querySelector('.btn-prev') as HTMLElement | null
            return btn ? css(btn).height : null
          })()
        : null,
    }
  }

  /* ---- 空态：72px 图标 / 320 最小高 / 主操作 ---- */
  const empty = qa('.el-empty').find((item) => !item.classList.contains('el-empty--inline') && rect(item).height > 0)
  if (empty) {
    const image = empty.querySelector('.el-empty__image') as HTMLElement | null
    const action = empty.querySelector('.el-empty__bottom .el-button--primary') as HTMLElement | null
    const lines = Array.from(empty.querySelectorAll('.el-empty__description p')) as HTMLElement[]
    out.empty = {
      minHeight: css(empty).minHeight,
      imageWidth: image ? rect(image).width : null,
      imageHeight: image ? rect(image).height : null,
      titleSize: lines[0] ? css(lines[0]).fontSize : null,
      descSize: lines[1] ? css(lines[1]).fontSize : null,
      hasPrimaryAction: Boolean(action),
      actionHeight: action ? rect(action).height : null,
      text: text(empty),
    }
  }

  /* ---- 骨架 / 遮罩：首屏骨架只在 items 为空时出现 ---- */
  const skeletons = qa('.table-skeleton')
  out.skeleton = {
    count: skeletons.length,
    rows: skeletons[0] ? skeletons[0].querySelectorAll('.table-skeleton__row').length : 0,
    headHeight: skeletons[0]?.querySelector('.table-skeleton__head')
      ? rect(skeletons[0].querySelector('.table-skeleton__head')!).height
      : null,
    rowHeight: skeletons[0]?.querySelector('.table-skeleton__row')
      ? rect(skeletons[0].querySelector('.table-skeleton__row')!).height
      : null,
  }
  out.loadingMask = {
    count: qa('.el-loading-mask').filter((item) => rect(item).width > 0).length,
  }
  out.visibleTables = tables.filter((item) => rect(item).width > 0).length

  const metrics = document.getElementById('harness-metrics')
  if (metrics) metrics.textContent = JSON.stringify(out, null, 2)
}

// 明细弹窗骨架截图用：按按钮文字点击（评审 P2「明细弹窗 12 行骨架补截图」）
;(window as unknown as { __bHarnessOpenDetail?: (label: string) => boolean }).__bHarnessOpenDetail = (
  label: string,
): boolean => {
  const buttons = Array.from(document.querySelectorAll('button')) as HTMLElement[]
  const target = buttons.find((item) => (item.innerText ?? '').trim() === label && rect(item).width > 0)
  target?.click()
  return Boolean(target)
}

syncElementRgbTokens()
const router = createAdminRouter(createMemoryHistory())
const app = createApp(App)
app.use(router)
app.use(ElementPlus, { locale: zhCn })

async function waitFor(check: () => boolean, timeoutMs = 12000): Promise<void> {
  const started = Date.now()
  while (!check()) {
    if (Date.now() - started > timeoutMs) {
      console.warn(`b-harness: ready timeout (page=${page}, state=${state})`)
      return
    }
    await new Promise((resolve) => setTimeout(resolve, 30))
  }
}

async function runWhenReady(): Promise<void> {
  await nextTick()
  if (state === 'loading') {
    await waitFor(() => Boolean(document.querySelector('.table-skeleton')))
  } else if (state === 'empty') {
    await waitFor(() => {
      const empty = document.querySelector('.el-empty')
      return Boolean(empty) && rect(empty!).height > 0
    })
  } else {
    await waitFor(() => Boolean(document.querySelector('.list-card')))
    await waitFor(() => Boolean(document.querySelector('.el-table tbody tr')) || Boolean(document.querySelector('.el-empty')))
  }
  if (state === 'refresh') {
    const next = document.querySelector('.el-pagination .btn-next') as HTMLElement | null
    if (next) {
      next.click()
    } else {
      // 无分页的轻列表页（配送员 / 回收商品）：用卡内状态筛选触发一次刷新
      const select = document.querySelector('.card-toolbar .el-select__wrapper') as HTMLElement | null
      select?.click()
      await new Promise((resolve) => setTimeout(resolve, 150))
      const option = document.querySelector('.el-select-dropdown__item') as HTMLElement | null
      option?.click()
    }
    await waitFor(() => Boolean(document.querySelector('.el-loading-mask')))
    await new Promise((resolve) => setTimeout(resolve, 120))
  }
  await nextTick()
  await new Promise((resolve) => setTimeout(resolve, 60))
  collect()
  document.documentElement.dataset.harnessReady = '1'
}

router.push({ path: target.path, query: target.query ?? {} }).then(() => {
  app.mount('#app')
  void runWhenReady()
})
