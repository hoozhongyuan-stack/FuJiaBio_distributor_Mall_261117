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
 * C 片（采购 / 库存 / 结算宽表重页）证据 harness：
 * 真实 Vue 页面 + Element Plus + tokens.css / theme.css，仅以 mock fetch 提供接口数据。
 * 通过 ?page=&state=&tab=&drawer=1 选择场景，量取结果写入 #harness-metrics。
 */
const params = new URLSearchParams(location.search)
const page = params.get('page') ?? 'purchase'
const state = params.get('state') ?? 'content'
const tab = params.get('tab') ?? ''
const openDrawer = params.get('drawer') === '1'
const withLedger = params.get('ledger') === '1'

localStorage.setItem('b2b_admin_token', 'harness-token')

const me = {
  user_id: 1,
  identity_id: 1,
  identity_code: 'STAFF-0007',
  identity_kind: 'staff',
  group_name: '超级管理员',
  permissions: [
    'order.view',
    'outbound.confirm',
    'purchase.view',
    'purchase.manage',
    'purchase.pay',
    'stock.operate',
    'commission.settle',
    'delivery_fee.settle',
    'finance.reconcile',
    'report.view',
    'export.execute',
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

const purchaseOrder = {
  po_no: 'CG202612210001',
  supplier_id: 7,
  warehouse_id: 3,
  business_date: '2026-12-20',
  total_amount_cent: 1_286_400,
  received_base: 10,
  open_base: 20,
  status: 'submitted',
  close_reason: null,
  remark: null,
  allowed_actions: ['receive_purchase', 'close_purchase', 'cancel_purchase'],
}

const purchaseReturn = {
  return_no: 'TH202612210001',
  receipt_no: 'RK202612210001',
  supplier_id: 7,
  warehouse_id: 3,
  business_date: '2026-12-21',
  status: 'draft',
  total_qty_base: 2,
  total_amount_cent: 24_000,
  total_cost_value: '200.00000000',
  price_diff_cent: -4_000,
  reason: '破损',
  evidence_file_id: null,
  confirmed_at: null,
  allowed_actions: ['return_purchase'],
}

const reconciliation = {
  supplier_id: 7,
  code: 'GYS-0007',
  name: '青屿食品供应链有限公司',
  balance_cent: 186_400,
  receipt_cent: 1_286_400,
  return_cent: 24_000,
  payment_cent: 900_000,
  supplier_refund_cent: 0,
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

const lossRow = {
  warehouse_id: 3,
  month: '2026-12',
  doc_count: 2,
  loss_qty_base: 5,
  loss_value: '12.50000000',
}

const settlement = {
  settlement_no: 'JS202612210001',
  subject_id: 7,
  salesperson_id: 7,
  period_start: '2026-12-01',
  period_end: '2026-12-15',
  status: 'draft',
  accrual_cent: 120_000,
  reversal_cent: 0,
  adjustment_cent: 0,
  paid_cent: 0,
  closing_unpaid_cent: 120_000,
  items: [],
  allowed_actions: ['confirm_settlement', 'pay_settlement', 'void_settlement'],
}

const courierReconciliation = {
  courier_id: 3,
  name: '李四',
  collected_cent: 286_400,
  remitted_cent: 200_000,
  refund_offset_cent: 0,
  settlement_paid_cent: 60_000,
  outstanding_cent: 26_400,
}

const ledger = {
  covered_from: '2026-01-01',
  backfilled_at: null,
  backfilled: false,
  period_covered: false,
  note: '2026-01-01 之前的代收按日汇总入账，逐事件明细不可回溯',
}

window.fetch = (async (input: RequestInfo | URL) => {
  const url = new URL(String(input), location.origin)
  const apiPath = url.pathname.replace(/^\/api\/v1/, '')

  if (apiPath === '/auth/me') return jsonResponse(me)
  if (state === 'loading') return new Promise<Response>(() => {})
  if (state === 'empty' && apiPath.startsWith('/admin/')) return jsonResponse(paged([]))

  if (apiPath === '/admin/purchase-orders') return jsonResponse(paged([purchaseOrder]))
  if (apiPath === '/admin/purchase-orders/CG202612210001') {
    return jsonResponse({
      ...purchaseOrder,
      items: [
        {
          id: 11,
          sku_id: 5,
          qty_ordered: 24,
          unit_price_cent: 53_600,
          open_base: 20,
        },
      ],
    })
  }
  if (apiPath === '/admin/purchase-receipts') return jsonResponse(paged([]))
  if (apiPath === '/admin/purchase-returns') return jsonResponse(paged([purchaseReturn]))
  if (apiPath === '/admin/supplier-payments') return jsonResponse(paged([]))
  if (apiPath === '/admin/supplier-settlements') return jsonResponse(paged([]))
  if (apiPath === '/admin/suppliers') return jsonResponse(paged([]))
  if (apiPath === '/admin/reconciliations/suppliers') return jsonResponse(paged([reconciliation]))

  if (apiPath === '/admin/stock-counts') return jsonResponse(paged([stockCount]))
  if (apiPath === '/admin/stock-shortage-tickets') return jsonResponse(paged([]))
  if (apiPath === '/admin/transfers') return jsonResponse(paged([]))
  if (apiPath === '/admin/stock-outbounds') return jsonResponse(paged([]))
  if (apiPath === '/admin/transfers/in-transit') return jsonResponse(paged([]))
  if (apiPath === '/admin/loss-summary') return jsonResponse(paged([lossRow]))

  if (apiPath === '/admin/commission/settlements') return jsonResponse(paged([settlement]))
  if (apiPath === '/admin/commission/settlements/JS202612210001') {
    return jsonResponse({
      ...settlement,
      items: [
        {
          kind: 'accrual',
          amount_cent: 120_000,
          source_type: 'order_item',
          source_id: 11,
          note: '',
        },
      ],
      payments: [
        {
          payment_no: 'JF202612210001',
          amount_cent: 40_000,
          method: 'bank',
          account: '6222 **** 1234',
          voucher_file_id: 42,
          paid_at: now,
        },
      ],
    })
  }
  if (apiPath === '/admin/delivery-fee/settlements') return jsonResponse(paged([]))
  if (apiPath === '/admin/commission/items') return jsonResponse(paged([]))
  if (apiPath === '/admin/delivery-fee/items') return jsonResponse(paged([]))
  if (apiPath === '/admin/reconciliations/customers') return jsonResponse(paged([]))
  if (apiPath === '/admin/reconciliations/couriers') {
    return jsonResponse({ ...paged([courierReconciliation]), ...(withLedger ? { ledger } : {}) })
  }

  if (apiPath.startsWith('/admin/')) return jsonResponse(paged([]))
  return jsonResponse({ code: 'NOT_FOUND', message: 'not found', request_id: 'req-harness' }, 404)
}) as typeof window.fetch

const stableIcon = document.createElement('style')
stableIcon.textContent = '.el-icon.is-loading{animation:none!important}'
document.head.appendChild(stableIcon)

const pathMap: Record<string, { path: string; query?: Record<string, string> }> = {
  purchase: { path: '/purchase', query: { tab: 'orders' } },
  'purchase-returns': { path: '/purchase', query: { tab: 'returns' } },
  'purchase-reconciliation': { path: '/purchase', query: { tab: 'reconciliation' } },
  'stock-ops': { path: '/stock-ops', query: { tab: 'counts' } },
  'stock-ops-loss': { path: '/stock-ops', query: { tab: 'loss' } },
  settlement: { path: '/settlement', query: { tab: 'commission' } },
  'settlement-couriers': { path: '/settlement', query: { tab: 'couriers' } },
}
const target = pathMap[page] ?? pathMap.purchase!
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
    drawer: openDrawer,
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
        itemGaps: (() => {
          const rects = (Array.from(toolbar.querySelectorAll('.el-form-item')) as HTMLElement[]).map(rect)
          const gaps: number[] = []
          for (let index = 1; index < rects.length; index += 1) {
            const prev = rects[index - 1]!
            const current = rects[index]!
            if (Math.abs(current.top - prev.top) < 1) {
              gaps.push(Math.round((current.left - prev.right) * 100) / 100)
            }
          }
          return gaps
        })(),
      }
    : null

  const pager = (document.querySelector('.list-pager') ?? document.querySelector('.pager')) as HTMLElement | null
  if (pager) {
    const pagination = pager.querySelector('.el-pagination') as HTMLElement | null
    out.pager = {
      height: rect(pager).height,
      padding: css(pager).padding,
      borderTopWidth: css(pager).borderTopWidth,
      fontSize: pagination ? css(pagination).fontSize : null,
      paginationMinHeight: pagination ? css(pagination).minHeight : null,
      buttonHeight: pagination
        ? rect(pagination.querySelector('.el-pagination button') ?? pagination).height
        : null,
      insideCard: Boolean(pager.closest('.el-card.list-card')),
    }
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
      alertHeights: alertEls.map((item) => rect(item).height),
      alertGaps: alertEls.slice(1).map((item, index) => {
        const prev = rect(alertEls[index]!)
        return Math.round((rect(item).top - prev.bottom) * 100) / 100
      }),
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
    const rightThs = ths.filter((item) => item.classList.contains('is-right'))
    const rightTds = (Array.from(table.querySelectorAll('tbody td.el-table__cell.is-right')) as HTMLElement[]).filter(
      visible,
    )
    const missingNum = rightTds.filter((td) => !td.querySelector('.num'))
    const fixedCells = Array.from(
      table.querySelectorAll('td.el-table-fixed-column--right'),
    ) as HTMLElement[]
    const dataCells = (Array.from(table.querySelectorAll('tbody tr:first-child td.el-table__cell')) as HTMLElement[])
      .filter(visible)
      .filter((td) => !td.classList.contains('el-table-fixed-column--right'))
    const lastDataCell = dataCells[dataCells.length - 1]
    const bodyRect = cardBody ? rect(cardBody) : null
    const thRects = ths.map((item) => rect(item))
    const columnsTotal = Math.round(thRects.reduce((sum, item) => sum + item.width, 0) * 100) / 100
    const lastTh = thRects[thRects.length - 1]

    out.table = {
      count: tables.length,
      businessTableCount: businessTables.length,
      exceptionTableCount: tables.length - businessTables.length,
      columnCount: ths.length,
      rightColumnCount: rightThs.length,
      rightCellCount: rightTds.length,
      rightCellMissingNum: missingNum.map((td) => td.innerText.trim()),
      thHeight: th ? rect(th).height : null,
      thBackground: th ? css(th).backgroundColor : null,
      thFontSize: th ? css(th).fontSize : null,
      rowHeight: tr ? rect(tr).height : null,
      stripedClass: table.classList.contains('el-table--striped'),
      borderClass: table.classList.contains('el-table--border'),
      verticalBorderWidth: th ? css(th).borderRightWidth : null,
      cellBoxShadow: th ? css(th).boxShadow : null,
      fixedRightCellCount: fixedCells.length,
      fixedRightLeft: fixedCells[0] ? rect(fixedCells[0]).left : null,
      lastDataCellRight: lastDataCell ? rect(lastDataCell).right : null,
      horizontal: {
        scrollWidth: inner ? inner.scrollWidth : null,
        hostClientWidth: scrollHost ? scrollHost.clientWidth : null,
        scrollable: inner && scrollHost ? inner.scrollWidth > scrollHost.clientWidth + 1 : null,
        scrollInsideTable: Boolean(scrollHost),
      },
      layout: {
        tableWidth: rect(table).width,
        cardBodyWidth: bodyRect ? bodyRect.width : null,
        columnsTotal,
        /** 卡片主体右缘 − 最后一列右缘：非 0 即为右侧漏白 */
        rightGap: bodyRect && lastTh ? Math.round((bodyRect.right - lastTh.right) * 100) / 100 : null,
        gutter: bodyRect ? Math.round((bodyRect.width - columnsTotal) * 100) / 100 : null,
      },
    }
  }

  const drawers = (Array.from(document.querySelectorAll('.el-drawer')) as HTMLElement[]).filter(visible)
  if (drawers.length > 0) {
    const drawer = drawers[0]!
    const drawerTables = Array.from(drawer.querySelectorAll('.el-table')) as HTMLElement[]
    const rightTds = (Array.from(
      drawer.querySelectorAll('tbody td.el-table__cell.is-right'),
    ) as HTMLElement[]).filter(visible)
    const missingNum = rightTds.filter((td) => !td.querySelector('.num'))
    out.drawer = {
      width: rect(drawer).width,
      tableCount: drawerTables.length,
      rightCellCount: rightTds.length,
      rightCellMissingNum: missingNum.map((td) => td.innerText.trim()),
      rowHeight: drawerTables[0]
        ? rect(drawerTables[0].querySelector('tbody tr') ?? drawerTables[0]).height
        : null,
      thHeight: drawerTables[0]?.querySelector('thead th')
        ? rect(drawerTables[0]!.querySelector('thead th')!).height
        : null,
    }
  }

  const skeleton = document.querySelector('.table-skeleton') as HTMLElement | null
  if (skeleton) {
    const head = skeleton.querySelector('.table-skeleton__head') as HTMLElement | null
    const bodyRect = cardBody ? rect(cardBody) : null
    out.skeleton = {
      blockCount: document.querySelectorAll('.table-skeleton').length,
      rows: skeleton.querySelectorAll('.table-skeleton__row').length,
      headerHeight: head ? rect(head).height : null,
      rowHeight: rect(skeleton.querySelector('.table-skeleton__row')!).height,
      width: rect(skeleton).width,
      /** 骨架右缘与卡主体右缘之差：非 0 即加载完成后表会「缩回/弹出」 */
      rightGap: bodyRect ? Math.round((bodyRect.right - rect(skeleton).right) * 100) / 100 : null,
      insideCard: Boolean(skeleton.closest('.el-card.list-card')),
      onlyFirstScreen: !document.querySelector('.el-table tbody tr'),
    }
  }

  const empties = (Array.from(document.querySelectorAll('.el-empty')) as HTMLElement[]).filter(visible)
  const emptyEl = empties[0]
  if (emptyEl) {
    const image = emptyEl.querySelector('.el-empty__image') as HTMLElement | null
    const primary = emptyEl.querySelector('.el-empty__bottom .el-button--primary') as HTMLElement | null
    const paragraphs = emptyEl.querySelectorAll('.el-empty__description p')
    out.empty = {
      minHeight: css(emptyEl).minHeight,
      iconWidth: image ? rect(image).width : null,
      iconHeight: image ? rect(image).height : null,
      titleSize: paragraphs[0] ? css(paragraphs[0]).fontSize : null,
      descSize: paragraphs[1] ? css(paragraphs[1]).fontSize : null,
      actionText: primary ? primary.innerText.trim() : null,
      actionHeight: primary ? rect(primary).height : null,
      hasPrimaryAction: Boolean(primary),
      insideCard: Boolean(emptyEl.closest('.el-card.list-card')),
    }
  }

  out.moduleTabs = Array.from(document.querySelectorAll('.module-tabs .el-tabs__item')).map((item) =>
    (item as HTMLElement).innerText.trim(),
  )
  out.activeModuleTab =
    (document.querySelector('.module-tabs .el-tabs__item.is-active') as HTMLElement | null)?.innerText.trim() ??
    null

  const metrics = document.getElementById('harness-metrics')
  if (metrics) metrics.textContent = JSON.stringify(out, null, 2)
}

function findButton(text: string): HTMLElement | undefined {
  return (Array.from(document.querySelectorAll('.el-table button')) as HTMLElement[]).find(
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

async function runWhenReady(): Promise<void> {
  await nextTick()
  if (state === 'loading') {
    await waitFor(() => Boolean(document.querySelector('.table-skeleton')))
  } else if (state === 'empty') {
    await waitFor(() => Array.from(document.querySelectorAll('.el-empty')).some(visible))
  } else {
    await waitFor(() => Boolean(document.querySelector('.el-table tbody tr')))
  }

  if (openDrawer) {
    const detail = findButton('详情')
    detail?.click()
    await waitFor(() => Boolean(document.querySelector('.el-drawer tbody tr')))
  }

  // 宽表：横向滚动到最右，用于验证固定操作列不遮挡最后一个数据列
  const scrollHost = document.querySelector('.el-table .el-scrollbar__wrap') as HTMLElement | null
  if (scrollHost && scrollHost.scrollWidth > scrollHost.clientWidth + 1) {
    scrollHost.scrollLeft = scrollHost.scrollWidth
    await new Promise((resolve) => setTimeout(resolve, 150))
  }

  await nextTick()
  await new Promise((resolve) => setTimeout(resolve, 80))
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
