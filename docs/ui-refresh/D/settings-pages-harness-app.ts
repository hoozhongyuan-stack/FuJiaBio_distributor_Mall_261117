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
 * D 片（配置 / 报表 / 装修 5 页）证据 harness：
 * 真实 Vue 页面 + Element Plus + tokens.css / theme.css，仅以 mock fetch 提供接口数据。
 * 通过 ?page=&state=&tab=&scroll= 选择场景，量取结果写入 #harness-metrics。
 */
const params = new URLSearchParams(location.search)
const page = params.get('page') ?? 'reports'
const state = params.get('state') ?? 'content'
const tab = params.get('tab') ?? ''
const scrollY = Number(params.get('scroll') ?? '0')
const reportType = params.get('reportType') ?? ''
const fillRange = params.get('fill') === '1'

localStorage.setItem('b2b_admin_token', 'harness-token')

const me = {
  user_id: 1,
  identity_id: 1,
  identity_code: 'STAFF-0007',
  identity_kind: 'staff',
  group_name: '超级管理员',
  permissions: [
    'order.view',
    'report.view',
    'report.manage',
    'export.execute',
    'cost.view',
    'archive.manage',
    'archive.view',
    'marketing.view',
    'marketing.edit',
    'marketing.decorate',
    'print.execute',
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

function paged(items: unknown[], pageSize = 20) {
  return { items, page: { page: 1, page_size: pageSize, total: items.length } }
}

function jsonResponse(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'Content-Type': 'application/json', 'x-request-id': 'req-harness' },
  })
}

const dailyOrder = {
  business_date: '2026-12-20',
  warehouse_id: 3,
  warehouse_code: 'WH-003',
  warehouse_name: '青屿中心仓',
  order_count: 18,
  gross_amount_cent: 1_286_400,
  discount_cent: 24_000,
  net_received_cent: 1_262_400,
  refund_cent: 12_000,
  sale_cost: '820.50000000',
  gross_profit: '441.90000000',
  rebuilt_at: now,
}

const dailyStock = {
  business_date: '2026-12-20',
  warehouse_id: 3,
  warehouse_code: 'WH-003',
  warehouse_name: '青屿中心仓',
  in_qty: 120,
  out_qty: 96,
  net_qty: 24,
  closing_qty: 860,
  closing_cost_value: '18520.00000000',
  rebuilt_at: now,
}

const snapshot = {
  snapshot_id: 501,
  report_type: 'daily_orders',
  period_start: '2026-12-01',
  period_end: '2026-12-15',
  warehouse_id: null,
  row_count: 15,
  total_net_received_cent: 8_640_000,
  total_sale_cost: '5200.00000000',
  total_gross_profit: '3440.00000000',
  payload: [],
  confirmed_by: 1,
  created_at: now,
}

const exportJob = {
  job_no: 'EX202612210002',
  export_type: 'daily_stock',
  filters: { date_from: '2026-12-01', date_to: '2026-12-21' },
  status: 'failed',
  file_id: null,
  row_count: 0,
  error: 'worker timeout',
  attempts: 2,
  created_at: now,
  started_at: now,
  finished_at: now,
  updated_at: now,
}

const archiveBatch = {
  batch_no: 'AR202612210001',
  archive_type: 'orders',
  retention_months: 24,
  cutoff_at: '2024-12-21T00:00:00Z',
  status: 'completed',
  row_count: 1280,
  amount_cent: 86_400_000,
  qty_total: 0,
  cost_total: '520000.00000000',
  cost_visible: true,
  error: null,
  created_by: 1,
  started_at: now,
  processing_at: now,
  finished_at: now,
  created_at: now,
  updated_at: now,
}

const archivedOrder = {
  order_id: 9021,
  order_no: 'SO202401150001',
  customer_id: 31,
  customer_name: '青屿便利店',
  salesperson_id: 7,
  warehouse_id: 3,
  warehouse_code: 'WH-003',
  warehouse_name: '青屿中心仓',
  status: 'completed',
  payment_method: 'transfer',
  goods_amount_cent: 96_000,
  discount_cent: 0,
  payable_cent: 96_000,
  paid_cent: 96_000,
  collected_cent: 0,
  refunded_cent: 0,
  placed_at: '2024-01-15T03:00:00Z',
  closed_reason: null,
  batch_id: 1,
  archived_at: now,
}

const archivedStock = {
  movement_id: 7001,
  warehouse_id: 3,
  warehouse_code: 'WH-003',
  warehouse_name: '青屿中心仓',
  sku_id: 5,
  sku_code: 'SKU-0005',
  product_name: '有机菜籽油 5L',
  kind: 'outbound',
  qty_delta: -2,
  reserved_delta: 0,
  unit_cost: '53.60000000',
  amount_delta: '-107.20000000',
  ref_type: 'order',
  ref_id: 9021,
  ref_no: 'SO202401150001',
  reason: null,
  created_at: '2024-01-15T04:00:00Z',
  batch_id: 1,
  archived_at: now,
}

const coupon = {
  coupon_id: 12,
  name: '双十二满 200 减 30',
  kind: 'threshold',
  face_cent: 3_000,
  threshold_cent: 20_000,
  total_qty: 500,
  issued_qty: 320,
  remaining_qty: 180,
  per_user_limit: 1,
  claim_start_at: '2026-12-01T00:00:00Z',
  claim_end_at: '2026-12-12T00:00:00Z',
  valid_from: '2026-12-01T00:00:00Z',
  valid_to: '2026-12-31T23:59:59Z',
  status: 'active',
  level_ids: [1, 2],
  category_ids: [],
  sku_ids: [],
}

const couponBatch = {
  batch_no: 'PF202612210001',
  coupon_id: 12,
  target_type: 'level',
  target_ref: '1',
  target_count: 120,
  deducted_qty: 120,
  success_count: 118,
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

const decorationPage = {
  page_id: 9,
  slug: 'member-day',
  title: '会员日',
  status: 'draft',
  latest_version_no: 1,
  published_version_id: null,
  created_at: now,
  updated_at: now,
  versions: [
    {
      version_id: 21,
      page_id: 9,
      version_no: 1,
      status: 'draft',
      title: '会员日',
      remark: '',
      published_at: null,
      created_at: now,
      components: [],
    },
  ],
}

const decorationSlot = {
  id: 3,
  title: '首页 Banner',
  image_file_id: 77,
  link_type: 'page',
  link_ref: 'member-day',
  sort_no: 1,
  status: 'enabled',
  start_at: null,
  end_at: null,
  created_at: now,
  updated_at: now,
}

const material = {
  material_id: 3,
  file_id: 77,
  name: '首页 Banner',
  kind: 'image',
  visibility: 'public',
  mime: 'image/png',
  size_bytes: 2048,
  sha256: 'a'.repeat(64),
  created_by: 1,
  created_at: now,
}

const printSettings = {
  shop_name: '青屿食品商贸有限公司',
  shop_phone: '021-6000 0000',
  lines_per_page: 12,
  margin_mm: 12,
  footer_note: '本送货单为客户签收凭证，请妥善保管',
  paper_size: 'A4',
}

window.fetch = (async (input: RequestInfo | URL) => {
  const url = new URL(String(input), location.origin)
  const apiPath = url.pathname.replace(/^\/api\/v1/, '')

  if (apiPath === '/auth/me') return jsonResponse(me)
  if (state === 'loading') return new Promise<Response>(() => {})
  if (state === 'empty' && apiPath.startsWith('/admin/')) {
    if (apiPath === '/admin/customer-levels') return jsonResponse({ items: [] })
    if (apiPath === '/admin/reports/daily-orders' || apiPath === '/admin/reports/daily-stock') {
      return jsonResponse({ ...paged([]), cost_visible: true })
    }
    if (apiPath === '/admin/print-settings') return jsonResponse(printSettings)
    return jsonResponse(paged([]))
  }

  if (apiPath === '/admin/reports/daily-orders') {
    return jsonResponse({ ...paged([dailyOrder]), cost_visible: true })
  }
  if (apiPath === '/admin/reports/daily-stock') {
    return jsonResponse({ ...paged([dailyStock]), cost_visible: true })
  }
  if (apiPath === '/admin/reports/snapshots') return jsonResponse(paged([snapshot]))
  if (apiPath === '/admin/export-jobs') return jsonResponse(paged([exportJob]))

  if (apiPath === '/admin/archive-batches') return jsonResponse(paged([archiveBatch]))
  if (apiPath === '/admin/archive-orders') return jsonResponse(paged([archivedOrder]))
  if (apiPath === '/admin/archive-stock') return jsonResponse(paged([archivedStock]))

  if (apiPath === '/admin/coupons') return jsonResponse(paged([coupon]))
  if (apiPath === '/admin/coupon-batches') return jsonResponse(paged([couponBatch]))
  if (apiPath === '/admin/customer-levels') {
    return jsonResponse({ items: [{ level_id: 1, name: '金牌客户', discount_bps: 9500, sort_no: 1, active: true }] })
  }

  if (apiPath === '/admin/pages') return jsonResponse(paged([decorationPage]))
  if (apiPath === '/admin/materials') return jsonResponse(paged([material]))
  if (apiPath === '/admin/banners' || apiPath === '/admin/nav-items' || apiPath === '/admin/popup-ads') {
    return jsonResponse(paged([decorationSlot]))
  }
  if (apiPath.startsWith('/files/')) return new Response(new Blob([''], { type: 'image/png' }), { status: 200 })

  if (apiPath === '/admin/print-settings') return jsonResponse(printSettings)

  if (apiPath.startsWith('/admin/')) return jsonResponse(paged([]))
  return jsonResponse({ code: 'NOT_FOUND', message: 'not found', request_id: 'req-harness' }, 404)
}) as typeof window.fetch

const stableIcon = document.createElement('style')
stableIcon.textContent = '.el-icon.is-loading{animation:none!important}'
document.head.appendChild(stableIcon)

const pathMap: Record<string, { path: string; query?: Record<string, string> }> = {
  reports: { path: '/reports', query: { tab: 'reports' } },
  'reports-snapshots': { path: '/reports', query: { tab: 'snapshots' } },
  'reports-exports': { path: '/reports', query: { tab: 'exports' } },
  archive: { path: '/archive', query: { tab: 'batches' } },
  'archive-orders': { path: '/archive', query: { tab: 'orders' } },
  'archive-stock': { path: '/archive', query: { tab: 'stock' } },
  coupons: { path: '/coupons' },
  decoration: { path: '/marketing/decoration', query: { tab: 'pages' } },
  'decoration-materials': { path: '/marketing/decoration', query: { tab: 'materials' } },
  'print-settings': { path: '/print/settings' },
}
const target = pathMap[page] ?? pathMap.reports!
if (tab) target.query = { tab }

function css(el: Element): CSSStyleDeclaration {
  return getComputedStyle(el)
}

function rect(el: Element): {
  width: number
  height: number
  left: number
  right: number
  top: number
  bottom: number
} {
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
        titleSize: css(lightHead.querySelector('.page-title')!).fontSize,
        titleWeight: css(lightHead.querySelector('.page-title')!).fontWeight,
        descSize: css(lightHead.querySelector('.page-desc')!).fontSize,
        legacyHeadPresent: Boolean(document.querySelector('.page-head:not(.page-head--light)')),
      }
    : null

  const cards = Array.from(document.querySelectorAll('.el-card')) as HTMLElement[]
  out.cards = cards.map((card) => ({
    listCard: card.classList.contains('list-card'),
    width: rect(card).width,
    borderRadius: css(card).borderTopLeftRadius,
    bodyPadding: (card.querySelector('.el-card__body') as HTMLElement | null)
      ? css(card.querySelector('.el-card__body')!).padding
      : null,
    cardHeaderPresent: Boolean(card.querySelector('.el-card__header')),
    filterCardPresent: card.classList.contains('filter-card'),
  }))

  const blockheads = Array.from(document.querySelectorAll('.blockhead')) as HTMLElement[]
  out.blockheads = blockheads.map((node) => ({
    height: rect(node).height,
    paddingLeft: css(node).paddingLeft,
    paddingRight: css(node).paddingRight,
    title: (node.querySelector('.blockhead__title') as HTMLElement | null)?.innerText.trim() ?? '',
    hint: (node.querySelector('.blockhead__hint') as HTMLElement | null)?.innerText.trim() ?? '',
    titleFontSize: node.querySelector('.blockhead__title')
      ? css(node.querySelector('.blockhead__title')!).fontSize
      : null,
    countInTitle: /\d/.test((node.querySelector('.blockhead__title') as HTMLElement | null)?.innerText ?? ''),
    borderBottomWidth: css(node).borderBottomWidth,
  }))

  const toolbars = Array.from(document.querySelectorAll('.card-toolbar')) as HTMLElement[]
  out.toolbars = toolbars.map((node) => {
    const children = Array.from(node.children)
    // 1×1 视觉隐藏控件（素材库原生 file input）不计入可见控件高度口径
    const visibleChildren = children.filter((child) => {
      const r = child.getBoundingClientRect()
      return r.width > 2 && r.height > 2
    })
    return {
      padding: css(node).padding,
      gap: css(node).gap,
      insideListCard: Boolean(node.closest('.el-card.list-card')),
      controls: visibleChildren.map((child) => ({
        tag: child.tagName.toLowerCase(),
        width: rect(child).width,
        height: rect(child).height,
      })),
      // 视觉隐藏控件（如素材库原生 file input）不计入可见控件高度口径
      hiddenControlCount: children.length - visibleChildren.length,
    }
  })

  const pagers = Array.from(document.querySelectorAll('.list-pager')) as HTMLElement[]
  out.pagers = pagers.map((node) => {
    const pagination = node.querySelector('.el-pagination') as HTMLElement | null
    return {
      height: rect(node).height,
      padding: css(node).padding,
      borderTopWidth: css(node).borderTopWidth,
      insideListCard: Boolean(node.closest('.el-card.list-card')),
      paginationMinHeight: pagination ? css(pagination).minHeight : null,
      fontSize: pagination ? css(pagination).fontSize : null,
      note: (node.querySelector('.pager-note') as HTMLElement | null)?.innerText.trim() ?? null,
    }
  })

  const cardPad = Array.from(document.querySelectorAll('.card-pad')) as HTMLElement[]
  out.cardPads = cardPad.map((node) => ({
    padding: css(node).padding,
    gap: css(node).gap,
    rendered: visible(node),
    alertCount: node.querySelectorAll('.el-alert').length,
    emptyCount: node.querySelectorAll('.el-empty').length,
  }))

  const tables = (Array.from(document.querySelectorAll('.el-table')) as HTMLElement[]).filter(visible)
  out.tables = tables.map((table) => {
    const ths = Array.from(table.querySelectorAll('thead th.el-table__cell')) as HTMLElement[]
    const tr = table.querySelector('tbody tr') as HTMLElement | null
    const inner = table.querySelector('.el-table__body') as HTMLElement | null
    const thRects = ths.map(rect)
    const columnsTotal = Math.round(thRects.reduce((sum, item) => sum + item.width, 0) * 100) / 100
    const body = table.closest('.el-card')?.querySelector('.el-card__body') as HTMLElement | null
    const bodyRect = body ? rect(body) : null
    const scrollHost =
      (table.querySelector('.el-scrollbar__wrap') as HTMLElement | null) ??
      (table.querySelector('.el-table__body-wrapper') as HTMLElement | null)
    const scrollable = inner && scrollHost ? inner.scrollWidth > scrollHost.clientWidth + 1 : null
    return {
      columnCount: ths.length,
      thHeight: ths[0] ? rect(ths[0]).height : null,
      rowHeight: tr ? rect(tr).height : null,
      widthValues: ths.map((th) => th.style.width || null).slice(0, 4),
      layout: {
        tableWidth: rect(table).width,
        cardBodyWidth: bodyRect ? bodyRect.width : null,
        columnsTotal,
        columnDelta: bodyRect
          ? Math.round((columnsTotal - bodyRect.width) * 100) / 100
          : null,
        fillsCard: bodyRect ? Math.abs(columnsTotal - bodyRect.width) <= 1 : null,
        overflowsCard: bodyRect ? columnsTotal > bodyRect.width + 1 : null,
      },
      horizontal: {
        scrollable,
        scrollInsideTable: scrollable === true,
        pageHorizontalOverflow: document.documentElement.scrollWidth > window.innerWidth + 1,
      },
    }
  })

  const form = document.querySelector('.form') as HTMLElement | null
  if (form) {
    const items = Array.from(form.querySelectorAll('.el-form-item')) as HTMLElement[]
    const firstRowTop = items[0] ? rect(items[0]).top : null
    const row1Count = items.filter((item) => Math.abs(rect(item).top - (firstRowTop ?? 0)) < 1).length
    const control = items[0]?.querySelector('.el-input__wrapper, .el-textarea__inner') as HTMLElement | null
    const label = items[0]?.querySelector('.el-form-item__label') as HTMLElement | null
    out.form = {
      display: css(form).display,
      templateColumns: css(form).gridTemplateColumns,
      gap: css(form).gap,
      padding: css(form).padding,
      width: rect(form).width,
      height: rect(form).height,
      itemCount: items.length,
      columnsInFirstRow: row1Count,
      labelPosition: form.classList.contains('el-form--label-top') ? 'top' : 'left',
      labelFontSize: label ? css(label).fontSize : null,
      controlHeight: control ? rect(control).height : null,
    }

    const actions = document.querySelector('.form-actions') as HTMLElement | null
    out.formActions = actions
      ? {
          borderTopWidth: css(actions).borderTopWidth,
          paddingTop: css(actions).paddingTop,
          paddingRight: css(actions).paddingRight,
          marginTop: css(actions).marginTop,
          justifyContent: css(actions).justifyContent,
          buttonHeights: Array.from(actions.querySelectorAll('button')).map((item) => rect(item).height),
        }
      : null
  }

  const empties = (Array.from(document.querySelectorAll('.el-empty')) as HTMLElement[]).filter(visible)
  out.empty = empties.length
    ? {
        minHeight: css(empties[0]!).minHeight,
        insideListCard: Boolean(empties[0]!.closest('.el-card.list-card')),
        actionText:
          (empties[0]!.querySelector('.el-empty__bottom .el-button--primary') as HTMLElement | null)
            ?.innerText.trim() ?? null,
      }
    : null

  const skeleton = document.querySelector('.table-skeleton') as HTMLElement | null
  out.skeleton = skeleton
    ? {
        rows: skeleton.querySelectorAll('.table-skeleton__row').length,
        width: rect(skeleton).width,
        height: rect(skeleton).height,
        insideListCard: Boolean(skeleton.closest('.el-card.list-card')),
        gapToCardBody: (() => {
          const body = skeleton.closest('.el-card')?.querySelector('.el-card__body')
          return body ? Math.round((rect(body).right - rect(skeleton).right) * 100) / 100 : null
        })(),
      }
    : null

  // 表单骨架（打印设置）：与内容同构的两列 + 6 项；height 用来对比内容态，验证「加载→内容」不跳
  const formSkeleton = document.querySelector('.form-skeleton') as HTMLElement | null
  out.formSkeleton = formSkeleton
    ? (() => {
        const items = Array.from(formSkeleton.querySelectorAll('.form-skeleton__item')) as HTMLElement[]
        const firstTop = items[0] ? rect(items[0]).top : null
        return {
          display: css(formSkeleton).display,
          templateColumns: css(formSkeleton).gridTemplateColumns,
          gap: css(formSkeleton).gap,
          width: rect(formSkeleton).width,
          height: rect(formSkeleton).height,
          itemCount: items.length,
          columnsInFirstRow: items.filter((item) => Math.abs(rect(item).top - (firstTop ?? 0)) < 1).length,
          insideListCard: Boolean(formSkeleton.closest('.el-card.list-card')),
        }
      })()
    : null

  out.moduleTabs = Array.from(document.querySelectorAll('.module-tabs .el-tabs__item')).map((item) =>
    (item as HTMLElement).innerText.trim(),
  )
  out.activeModuleTab =
    (document.querySelector('.module-tabs .el-tabs__item.is-active') as HTMLElement | null)?.innerText.trim() ??
    null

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

async function runWhenReady(): Promise<void> {
  await nextTick()
  if (state === 'loading') {
    await waitFor(() => Boolean(document.querySelector('.table-skeleton') || document.querySelector('.form-skeleton')))
  } else if (state === 'empty') {
    await waitFor(() => Array.from(document.querySelectorAll('.el-empty')).some(visible))
  } else {
    await waitFor(() => Boolean(document.querySelector('.el-table tbody tr, .form .el-form-item')))
  }

  if (reportType) {
    const select = document.querySelector('[data-test="report-type"]') as HTMLSelectElement | null
    if (select) {
      select.value = reportType
      select.dispatchEvent(new Event('change'))
      await waitFor(() => Boolean(document.querySelector('[data-test="daily-stock-table"] tbody tr')))
    }
  }

  // 归档冷表必填 from/to：用真实 input 事件填表后再点查询（不构造数据）
  if (fillRange) {
    const pairs: Array<[string, string]> = [
      ['[data-test$="-from"]', '2024-01-01'],
      ['[data-test$="-to"]', '2024-12-31'],
    ]
    for (const [selector, value] of pairs) {
      for (const input of Array.from(document.querySelectorAll(selector)) as HTMLInputElement[]) {
        input.value = value
        input.dispatchEvent(new Event('input', { bubbles: true }))
      }
    }
    const search = document.querySelector(
      '[data-test="search-orders"], [data-test="search-stock"]',
    ) as HTMLElement | null
    search?.click()
    await waitFor(() => Boolean(document.querySelector('.el-table tbody tr')))
  }

  if (scrollY > 0) {
    window.scrollTo(0, scrollY)
    await new Promise((resolve) => setTimeout(resolve, 200))
  }

  await nextTick()
  await new Promise((resolve) => setTimeout(resolve, 120))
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
