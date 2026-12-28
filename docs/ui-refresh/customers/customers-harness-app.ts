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
 * 客户模块（客户管理 / 注册审核 / 客户等级）证据 harness：
 * 真实 Vue 页面 + Element Plus + tokens.css / theme.css，仅以 mock fetch 提供接口数据。
 * 通过 ?page=list|review|levels&state=content|empty|loading&dialog=detail|review|create 选择场景，
 * 量取结果写入 #harness-metrics。
 */
const params = new URLSearchParams(location.search)
const page = params.get('page') ?? 'list'
const state = params.get('state') ?? 'content'
const dialog = params.get('dialog') ?? ''

localStorage.setItem('b2b_admin_token', 'harness-token')

// 侧栏权限 mock：保留客户段前后模块（商品 / 业务员 / 采购 / 仓库 / 订单…），
// 让客户三页在真实侧栏上下文中出图，而不是只剩「客户」孤段。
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
    'commission.settle',
    'purchase.view',
    'stock.operate',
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

const now = '2026-12-23T09:30:00Z'

function paged(items: unknown[], pageSize = 20) {
  return { items, page: { page: 1, page_size: pageSize, total: items.length } }
}

function jsonResponse(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'Content-Type': 'application/json', 'x-request-id': 'req-harness' },
  })
}

const levels = [
  {
    level_id: 1,
    name: '金牌客户',
    discount_bps: 900,
    sort_no: 1,
    active: true,
    customer_count: 12,
    level_price_count: 8,
  },
  {
    level_id: 2,
    name: '银牌客户',
    discount_bps: 950,
    sort_no: 2,
    active: true,
    customer_count: 26,
    level_price_count: 4,
  },
  {
    level_id: 3,
    name: '普通客户',
    discount_bps: 1000,
    sort_no: 3,
    active: true,
    customer_count: 41,
    level_price_count: 0,
  },
  {
    level_id: 4,
    name: '停用测试等级',
    discount_bps: 980,
    sort_no: 9,
    active: false,
    customer_count: 0,
    level_price_count: 1,
  },
]

const customerBase = {
  identity_code: 'KH00011',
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
]

const reviews = [
  {
    ...customerBase,
    customer_id: 21,
    company_name: '新注册便利店',
    identity_code: 'KH00021',
    store_short_name: '湖里店',
    group_name: '新客组',
    contact_name: '赵六',
    phone: '13800000021',
    status: 'pending',
    level_id: null,
    level_name: null,
    salesperson_id: null,
    payment_methods: [],
    first_approved_at: null,
    reviewed_by: null,
    reviewed_by_name: null,
    reviewed_at: null,
    created_at: '2026-12-23T08:10:00Z',
  },
  {
    ...customerBase,
    customer_id: 22,
    company_name: '驳回示例商行',
    identity_code: 'KH00022',
    store_short_name: '',
    group_name: '新客组',
    contact_name: '钱七',
    phone: '13800000022',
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
      detail: '软件园二期 12 号',
      area_id: null,
      is_default: true,
    },
  ],
  ownership_changes: [
    {
      from_salesperson_id: null,
      to_salesperson_id: 7,
      reason: '审核通过时分配业务员',
      created_at: '2026-11-18T02:00:00Z',
    },
  ],
}

window.fetch = (async (input: RequestInfo | URL) => {
  const url = new URL(String(input), location.origin)
  const apiPath = url.pathname.replace(/^\/api\/v1/, '')

  if (apiPath === '/auth/me') return jsonResponse(me)
  if (state === 'loading') return new Promise<Response>(() => {})

  if (apiPath === '/admin/customer-levels') {
    return jsonResponse({ items: state === 'empty' ? [] : levels })
  }
  if (apiPath === '/admin/customers') {
    if (state === 'empty') return jsonResponse(paged([]))
    const status = url.searchParams.get('status')
    const pool =
      status === 'pending' || status === 'rejected'
        ? reviews.filter((row) => row.status === status)
        : status
          ? customers.filter((row) => row.status === status)
          : [...customers, ...reviews]
    return jsonResponse(paged(pool))
  }
  if (apiPath === '/admin/customers/11') return jsonResponse(detail)
  if (apiPath === '/admin/customers/21') return jsonResponse(reviews[0])
  if (apiPath.startsWith('/admin/customers/')) return jsonResponse(customers[0])

  if (apiPath.startsWith('/admin/')) return jsonResponse(paged([]))
  return jsonResponse({ code: 'NOT_FOUND', message: 'not found', request_id: 'req-harness' }, 404)
}) as typeof window.fetch

const stableIcon = document.createElement('style')
stableIcon.textContent = [
  '.el-icon.is-loading{animation:none!important}',
  // 弹窗截图等过渡结束：禁用 fade/zoom 过渡，避免拍到半透明中间帧
  '.el-overlay,.el-overlay-dialog,.el-dialog,.el-message-box{transition:none!important;animation:none!important}',
  '.dialog-fade-enter-active,.dialog-fade-leave-active{transition:none!important}',
  '.el-overlay-dialog .el-dialog{opacity:1!important;transform:none!important}',
].join('')
document.head.appendChild(stableIcon)

const pathMap: Record<string, { path: string; query?: Record<string, string> }> = {
  list: { path: '/customers', query: { tab: 'list' } },
  review: { path: '/customers', query: { tab: 'review' } },
  levels: { path: '/customers', query: { tab: 'levels' } },
}
const target = pathMap[page] ?? pathMap.list!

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
    dialog: dialog || null,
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
        legacyHeadPresent: Boolean(document.querySelector('.page-head:not(.page-head--light)')),
      }
    : null

  const card = document.querySelector('.el-card.list-card') as HTMLElement | null
  const cardBody = card?.querySelector('.el-card__body') as HTMLElement | null
  out.card = card
    ? {
        count: document.querySelectorAll('.el-card').length,
        borderRadius: css(card).borderTopLeftRadius,
        boxShadow: css(card).boxShadow,
        bodyPadding: css(card.querySelector('.el-card__body')!).padding,
        cardWidth: rect(card).width,
        bodyWidth: cardBody ? rect(cardBody).width : null,
        filterCardPresent: Boolean(document.querySelector('.el-card.filter-card')),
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

  const pager = document.querySelector('.list-pager') as HTMLElement | null
  if (pager) {
    const pagination = pager.querySelector('.el-pagination') as HTMLElement | null
    const note = pager.querySelector('.pager-note') as HTMLElement | null
    out.pager = {
      present: true,
      height: rect(pager).height,
      padding: css(pager).padding,
      borderTopWidth: css(pager).borderTopWidth,
      fontSize: pagination ? css(pagination).fontSize : css(pager).fontSize,
      paginationMinHeight: pagination ? css(pagination).minHeight : null,
      insideCard: Boolean(pager.closest('.el-card.list-card')),
      note: pagination ? null : (pager.innerText.trim() || null),
      noteFontSize: note ? css(note).fontSize : null,
    }
  } else {
    // 空态/加载态不渲染卡底：显式记 present=false，便于证据直接判定
    out.pager = { present: false }
  }

  const cardPad = document.querySelector('.card-pad') as HTMLElement | null
  if (cardPad) {
    const alertEls = (Array.from(cardPad.querySelectorAll('.el-alert')) as HTMLElement[]).filter(visible)
    out.cardPad = {
      padding: css(cardPad).padding,
      gap: css(cardPad).gap,
      alertCount: alertEls.length,
      alertTitles: alertEls.map(
        (item) => (item.querySelector('.el-alert__title') as HTMLElement | null)?.innerText.trim() ?? '',
      ),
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
    const inner = table.querySelector('.el-table__body') as HTMLElement | null
    const scrollHost =
      (table.querySelector('.el-scrollbar__wrap') as HTMLElement | null) ??
      (table.querySelector('.el-table__body-wrapper') as HTMLElement | null)
    const ths = Array.from(table.querySelectorAll('thead th.el-table__cell')) as HTMLElement[]
    const thRects = ths.map((item) => rect(item))
    const columnsTotal = Math.round(thRects.reduce((sum, item) => sum + item.width, 0) * 100) / 100
    const bodyRect = cardBody ? rect(cardBody) : null
    const pageHorizontalOverflow = Boolean(
      (out.overflow as { horizontalOverflow: boolean }).horizontalOverflow,
    )
    const scrollable =
      inner && scrollHost ? inner.scrollWidth > scrollHost.clientWidth + 1 : null
    out.table = {
      count: tables.length,
      businessTableCount: businessTables.length,
      columnCount: ths.length,
      thHeight: th ? rect(th).height : null,
      thBackground: th ? css(th).backgroundColor : null,
      thFontSize: th ? css(th).fontSize : null,
      rowHeight: tr ? rect(tr).height : null,
      stripedClass: table.classList.contains('el-table--striped'),
      borderClass: table.classList.contains('el-table--border'),
      horizontal: {
        scrollWidth: inner ? inner.scrollWidth : null,
        hostClientWidth: scrollHost ? scrollHost.clientWidth : null,
        scrollable,
        scrollInsideTable: scrollable === true && !pageHorizontalOverflow,
        pageHorizontalOverflow,
      },
      layout: {
        tableWidth: rect(table).width,
        cardBodyWidth: bodyRect ? bodyRect.width : null,
        columnsTotal,
        // D 口径：列合计 vs 卡主体宽，二者相减判定铺满/溢出；不再用 fixed 列右缘 rightGap
        columnDelta: bodyRect ? Math.round((columnsTotal - bodyRect.width) * 100) / 100 : null,
        fillsCard: bodyRect ? Math.abs(columnsTotal - bodyRect.width) <= 1 : null,
        overflowsCard: bodyRect ? columnsTotal > bodyRect.width + 1 : null,
      },
    }
  }

  const skeleton = document.querySelector('.table-skeleton') as HTMLElement | null
  if (skeleton) {
    out.skeleton = {
      blockCount: document.querySelectorAll('.table-skeleton').length,
      rows: skeleton.querySelectorAll('.table-skeleton__row').length,
      headCellCount: skeleton.querySelectorAll('.table-skeleton__head .table-skeleton__cell').length,
      width: rect(skeleton).width,
      insideCard: Boolean(skeleton.closest('.el-card.list-card')),
    }
  }

  const empties = (Array.from(document.querySelectorAll('.el-empty')) as HTMLElement[]).filter(visible)
  const emptyEl = empties[0]
  if (emptyEl) {
    const paragraphs = emptyEl.querySelectorAll('.el-empty__description p')
    out.empty = {
      minHeight: css(emptyEl).minHeight,
      title: paragraphs[0]?.innerText.trim() ?? null,
      desc: paragraphs[1]?.innerText.trim() ?? null,
      primaryAction:
        (emptyEl.querySelector('button') as HTMLElement | null)?.innerText.trim() ?? null,
      insideCard: Boolean(emptyEl.closest('.el-card.list-card')),
    }
  }

  const dialogs = (Array.from(document.querySelectorAll('.el-dialog')) as HTMLElement[]).filter(visible)
  if (dialogs.length > 0) {
    const dialogEl = dialogs[0]!
    out.dialogInfo = {
      title: (dialogEl.querySelector('.el-dialog__title') as HTMLElement | null)?.innerText.trim(),
      width: rect(dialogEl).width,
      opacity: css(dialogEl).opacity,
      hasTable: Boolean(dialogEl.querySelector('.el-table')),
      tableRowCount: dialogEl.querySelectorAll('.el-table tbody tr').length,
    }
  }

  out.moduleTabs = Array.from(document.querySelectorAll('.module-tabs .el-tabs__item')).map((item) =>
    (item as HTMLElement).innerText.trim(),
  )
  out.activeModuleTab =
    (document.querySelector('.module-tabs .el-tabs__item.is-active') as HTMLElement | null)?.innerText.trim() ??
    null
  out.sidebarCustomerDisabled = Boolean(
    Array.from(document.querySelectorAll('.nav-item.is-disabled .nav-label')).find(
      (node) => (node as HTMLElement).innerText.trim() === '客户',
    ),
  )
  out.sidebarSoonBadges = document.querySelectorAll('.nav-soon').length
  out.sidebarModules = Array.from(document.querySelectorAll('.nav-item .nav-label')).map((node) =>
    (node as HTMLElement).innerText.trim(),
  )

  const metrics = document.getElementById('harness-metrics')
  if (metrics) metrics.textContent = JSON.stringify(out, null, 2)
}

function findButton(text: string): HTMLElement | undefined {
  return (Array.from(document.querySelectorAll('.el-table button')) as HTMLElement[]).find(
    (node) => node.innerText.trim() === text,
  )
}

function findTopButton(text: string): HTMLElement | undefined {
  return (Array.from(document.querySelectorAll('.page-actions button')) as HTMLElement[]).find(
    (node) => node.innerText.trim() === text,
  )
}

async function waitFor(check: () => boolean, timeoutMs = 12000): Promise<void> {
  const started = Date.now()
  while (!check()) {
    if (Date.now() - started > timeoutMs) return
    await new Promise((resolve) => setTimeout(resolve, 40))
  }
}

/** 弹窗等过渡结束：opacity 到 1 再量取/截图，不拍半透明中间帧。 */
async function waitDialogSettled(): Promise<void> {
  await waitFor(() => {
    const dialog = (Array.from(document.querySelectorAll('.el-dialog')) as HTMLElement[]).find(visible)
    return Boolean(dialog) && css(dialog!).opacity === '1'
  })
}

async function runWhenReady(): Promise<void> {
  await nextTick()
  if (state === 'loading') {
    await waitFor(() => Boolean(document.querySelector('.table-skeleton')))
  } else if (state === 'empty') {
    await waitFor(() => Array.from(document.querySelectorAll('.el-empty')).some(visible))
  } else {
    await waitFor(() => Boolean(document.querySelector('.el-table tbody tr')))
  }

  if (dialog === 'detail') {
    findButton('详情')?.click()
    await waitDialogSettled()
  } else if (dialog === 'review') {
    findButton('审核')?.click()
    await waitDialogSettled()
  } else if (dialog === 'create') {
    findTopButton('新增等级')?.click()
    await waitDialogSettled()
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
