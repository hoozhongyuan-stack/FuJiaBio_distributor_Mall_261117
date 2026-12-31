import type { RouteLocationNormalizedLoaded } from 'vue-router'

/** 设计稿 14 个一级模块（顺序与设计稿第 19 行菜单数据一致）。 */
export type AdminModuleKey =
  | '工作台'
  | '商品'
  | '客户'
  | '业务员'
  | '采购'
  | '仓库'
  | '订单'
  | '配送员'
  | '财务'
  | '数据'
  | '店铺'
  | '营销'
  | '素材'
  | '设置'

export interface AdminTab {
  /** 页签唯一键，同时作为路由 meta.pageKey / 自检键。 */
  key: string
  label: string
  path: string
  query?: Record<string, string>
  /** 进入该页面所需的授权项；数组表示「任一满足即可」，空数组 = 不设页面授权项。 */
  permission: string | string[]
  /** 需同时满足的授权项（在 permission 之上追加「全部满足」约束）。 */
  permissionsAll?: string[]
  /** 面包屑末段；默认取 label。共享路由页（装修）固定页面名，切子页签不跳变。 */
  pageTitle?: string
}

export interface AdminModule {
  key: AdminModuleKey
  /** 设计稿 3 段：工作台 ｜ 商品…数据 ｜ 店铺…设置。 */
  segment: 1 | 2 | 3
  tabs: AdminTab[]
}

/**
 * 现有全部功能入口 / 页签按设计稿 14 模块归组；单行页签由本配置统一驱动。
 * 客户模块只暴露客户管理 / 注册审核 / 客户等级三页；客户专属价放在客户详情页签内，不建模块入口。
 */
export const ADMIN_MODULES: AdminModule[] = [
  {
    key: '工作台',
    segment: 1,
    tabs: [{ key: 'dashboard', label: '经营概览', path: '/dashboard', permission: [] }],
  },
  {
    key: '商品',
    segment: 2,
    tabs: [
      {
        key: 'products-recovery',
        label: '回收商品',
        path: '/products/recovery',
        permission: 'catalog.edit',
      },
      {
        key: 'products-list',
        label: '商品管理',
        path: '/products',
        permission: 'catalog.edit',
      },
      {
        key: 'products-categories',
        label: '商品分类',
        path: '/products/categories',
        permission: 'catalog.edit',
      },
    ],
  },
  {
    key: '客户',
    segment: 2,
    tabs: [
      {
        key: 'customers-list',
        label: '客户管理',
        path: '/customers',
        query: { tab: 'list' },
        permission: 'customer.view',
      },
      {
        key: 'customers-review',
        label: '注册审核',
        path: '/customers',
        query: { tab: 'review' },
        permission: 'customer.view',
      },
      {
        key: 'customers-levels',
        label: '客户等级',
        path: '/customers',
        query: { tab: 'levels' },
        permission: 'customer.view',
      },
    ],
  },
  {
    key: '业务员',
    segment: 2,
    tabs: [
      {
        key: 'sales-visits',
        label: '拜访打卡',
        path: '/sales',
        query: { tab: 'visits' },
        permission: 'sales.edit',
      },
      {
        key: 'sales-followups',
        label: '跟进记录',
        path: '/sales',
        query: { tab: 'follow-ups' },
        permission: 'sales.edit',
      },
      {
        key: 'settlement-commission',
        label: '提成结算',
        path: '/settlement',
        query: { tab: 'commission' },
        permission: 'commission.settle',
      },
      {
        key: 'settlement-commission-items',
        label: '提成明细',
        path: '/settlement',
        query: { tab: 'commission-items' },
        permission: 'commission.settle',
      },
      {
        key: 'salesmen',
        label: '业务员档案',
        path: '/salesmen',
        permission: 'salesman.manage',
      },
    ],
  },
  {
    key: '采购',
    segment: 2,
    tabs: [
      {
        key: 'purchase-orders',
        label: '采购与供应商',
        path: '/purchase',
        query: { tab: 'orders' },
        permission: 'purchase.view',
      },
      {
        key: 'purchase-receipts',
        label: '入库单',
        path: '/purchase',
        query: { tab: 'receipts' },
        permission: 'purchase.view',
      },
      {
        key: 'purchase-returns',
        label: '退货单',
        path: '/purchase',
        query: { tab: 'returns' },
        permission: 'purchase.view',
      },
      {
        // B5 手工入库（S13/0028）：列表 purchase.view，建单/确认按钮按 stock.operate 渲染。
        key: 'purchase-manual-stock-in',
        label: '手工入库',
        path: '/purchase',
        query: { tab: 'manualStockIn' },
        permission: 'purchase.view',
      },
      {
        key: 'purchase-payments',
        label: '付款/收回退款',
        path: '/purchase',
        query: { tab: 'payments' },
        permission: 'purchase.view',
      },
      {
        key: 'purchase-settlements',
        label: '供应商对账单',
        path: '/purchase',
        query: { tab: 'settlements' },
        permission: 'purchase.view',
      },
      {
        key: 'purchase-suppliers',
        label: '供应商档案',
        path: '/purchase',
        query: { tab: 'suppliers' },
        permission: 'purchase.view',
      },
      {
        key: 'purchase-reconciliation',
        label: '往来对账',
        path: '/purchase',
        query: { tab: 'reconciliation' },
        permission: 'purchase.view',
      },
    ],
  },
  {
    key: '仓库',
    segment: 2,
    tabs: [
      {
        key: 'warehouse-stock',
        label: '库存查询',
        path: '/inventory/stock',
        permission: ['cost.view', 'price.view'],
        permissionsAll: ['cost.view', 'price.view'],
      },
      {
        key: 'stock-ops-counts',
        label: '库存作业',
        path: '/stock-ops',
        query: { tab: 'counts' },
        permission: 'stock.operate',
      },
      {
        key: 'stock-ops-tickets',
        label: '缺货工单',
        path: '/stock-ops',
        query: { tab: 'tickets' },
        permission: 'stock.operate',
      },
      {
        key: 'stock-ops-transfers',
        label: '调拨单',
        path: '/stock-ops',
        query: { tab: 'transfers' },
        permission: 'stock.operate',
      },
      {
        key: 'stock-ops-outbounds',
        label: '报损/其他出库',
        path: '/stock-ops',
        query: { tab: 'outbounds' },
        permission: 'stock.operate',
      },
      {
        key: 'stock-ops-in-transit',
        label: '在途',
        path: '/stock-ops',
        query: { tab: 'in-transit' },
        permission: 'stock.operate',
      },
      {
        key: 'stock-ops-loss',
        label: '损耗指标',
        path: '/stock-ops',
        query: { tab: 'loss' },
        permission: 'stock.operate',
      },
    ],
  },
  {
    key: '订单',
    segment: 2,
    tabs: [
      { key: 'orders-list', label: '订单管理', path: '/orders', permission: 'order.view' },
      {
        key: 'orders-print-queue',
        label: '待打印队列',
        path: '/orders',
        query: { tab: 'to_print' },
        permission: 'order.view',
      },
      {
        key: 'print-workbench',
        label: '打印工作台',
        path: '/print/workbench',
        permission: 'print.execute',
      },
      {
        key: 'delivery-tasks',
        label: '配送任务',
        path: '/delivery/tasks',
        permission: 'delivery.manage',
      },
      {
        key: 'aftersales',
        label: '售后与退款',
        path: '/aftersales',
        query: { tab: 'after-sales' },
        permission: 'after_sale.view',
      },
      {
        key: 'aftersales-refunds',
        label: '退款单',
        path: '/aftersales',
        query: { tab: 'refunds' },
        permission: 'after_sale.view',
      },
      {
        key: 'invoices',
        label: '发票管理',
        path: '/invoices',
        query: { tab: 'applications' },
        permission: 'invoice.manage',
      },
      {
        key: 'invoices-list',
        label: '发票',
        path: '/invoices',
        query: { tab: 'invoices' },
        permission: 'invoice.manage',
      },
    ],
  },
  {
    key: '配送员',
    segment: 2,
    tabs: [
      {
        key: 'delivery-couriers',
        label: '配送员档案',
        path: '/delivery/couriers',
        permission: 'delivery.manage',
      },
      {
        key: 'settlement-delivery-fee',
        label: '配送费结算',
        path: '/settlement',
        query: { tab: 'delivery-fee' },
        permission: 'delivery_fee.settle',
      },
      {
        key: 'settlement-delivery-fee-items',
        label: '配送费明细',
        path: '/settlement',
        query: { tab: 'delivery-fee-items' },
        permission: 'delivery_fee.settle',
      },
    ],
  },
  {
    key: '财务',
    segment: 2,
    tabs: [
      {
        key: 'cash-collections',
        label: '代收交款',
        path: '/finance/cash-collections',
        permission: 'collection.confirm',
      },
      {
        key: 'paper-receipts',
        label: '纸质回单',
        path: '/finance/paper-receipts',
        permission: 'receipt.confirm',
      },
      {
        key: 'settlement-customers',
        label: '客户净付款对账',
        path: '/settlement',
        query: { tab: 'customers' },
        permission: 'finance.reconcile',
      },
      {
        key: 'settlement-couriers',
        label: '配送员代收对账',
        path: '/settlement',
        query: { tab: 'couriers' },
        permission: 'finance.reconcile',
      },
      {
        // B5-1 销售收款流水（S12）。
        key: 'finance-sales-receipts',
        label: '销售收款流水',
        path: '/finance/sales-receipts',
        permission: 'finance.reconcile',
      },
      {
        // B5-2 回收记录（S12）。
        key: 'finance-recovery-records',
        label: '回收记录',
        path: '/finance/recovery-records',
        permission: 'finance.reconcile',
      },
      {
        // B5-3 差异核对登记（S11）。
        key: 'finance-variance-register',
        label: '差异核对登记',
        path: '/finance/variance-register',
        permission: 'finance.reconcile',
      },
    ],
  },
  {
    key: '数据',
    segment: 2,
    tabs: [
      {
        key: 'reports',
        label: '经营报表',
        path: '/reports',
        query: { tab: 'reports' },
        permission: ['report.view', 'report.manage', 'export.execute'],
      },
      {
        key: 'reports-snapshots',
        label: '报表快照',
        path: '/reports',
        query: { tab: 'snapshots' },
        permission: ['report.view', 'report.manage', 'export.execute'],
      },
      {
        key: 'reports-exports',
        label: '导出任务',
        path: '/reports',
        query: { tab: 'exports' },
        permission: ['report.view', 'report.manage', 'export.execute'],
      },
    ],
  },
  {
    key: '店铺',
    segment: 3,
    tabs: [
      {
        key: 'decoration-pages',
        label: '营销装修',
        path: '/marketing/decoration',
        query: { tab: 'pages' },
        permission: 'marketing.decorate',
        pageTitle: '营销装修',
      },
      {
        key: 'decoration-banners',
        label: 'Banner',
        path: '/marketing/decoration',
        query: { tab: 'banners' },
        permission: 'marketing.decorate',
        pageTitle: '营销装修',
      },
      {
        key: 'decoration-nav-items',
        label: '导航',
        path: '/marketing/decoration',
        query: { tab: 'nav-items' },
        permission: 'marketing.decorate',
        pageTitle: '营销装修',
      },
      {
        key: 'decoration-popup-ads',
        label: '弹窗广告',
        path: '/marketing/decoration',
        query: { tab: 'popup-ads' },
        permission: 'marketing.decorate',
        pageTitle: '营销装修',
      },
    ],
  },
  {
    key: '营销',
    segment: 3,
    tabs: [{ key: 'coupons', label: '优惠券配置', path: '/coupons', permission: 'marketing.view' }],
  },
  {
    key: '素材',
    segment: 3,
    tabs: [
      {
        key: 'decoration-materials',
        label: '素材库',
        path: '/marketing/decoration',
        query: { tab: 'materials' },
        permission: 'marketing.decorate',
        pageTitle: '素材库',
      },
    ],
  },
  {
    key: '设置',
    segment: 3,
    tabs: [
      {
        key: 'print-settings',
        label: '打印设置',
        path: '/print/settings',
        permission: 'print.execute',
      },
      {
        key: 'notification-settings',
        label: '通知设置',
        path: '/notifications/config',
        permission: 'notification.manage',
      },
      {
        key: 'document-numbers',
        label: '单据编号规则',
        path: '/settings/document-numbers',
        permission: [],
      },
      {
        key: 'archive',
        label: '归档中心',
        path: '/archive',
        query: { tab: 'batches' },
        permission: ['archive.manage', 'archive.view'],
      },
      {
        key: 'archive-orders',
        label: '订单冷表',
        path: '/archive',
        query: { tab: 'orders' },
        permission: ['archive.manage', 'archive.view'],
      },
      {
        key: 'archive-stock',
        label: '库存流水冷表',
        path: '/archive',
        query: { tab: 'stock' },
        permission: ['archive.manage', 'archive.view'],
      },
      {
        // B5-4 操作日志（S18）：菜单按 audit.view 渲染；无权限直访由路由守卫去 403。
        key: 'settings-audit-logs',
        label: '操作日志',
        path: '/settings/audit-logs',
        permission: 'audit.view',
      },
      {
        key: 'permission-groups',
        label: '子账号与权限组',
        path: '/permission-groups',
        permission: 'admin.permission',
      },
      {
        key: 'settings-shop',
        label: '店铺信息',
        path: '/settings/shop',
        query: { tab: 'shop' },
        permission: 'settings.manage',
      },
      {
        key: 'settings-trade',
        label: '交易设置',
        path: '/settings/shop',
        query: { tab: 'trade' },
        permission: 'settings.manage',
      },
      {
        key: 'settings-payment',
        label: '支付设置',
        path: '/settings/shop',
        query: { tab: 'payment' },
        permission: 'settings.manage',
      },
      {
        key: 'settings-miniprogram',
        label: '小程序设置',
        path: '/settings/miniprogram',
        permission: 'settings.manage',
      },
      {
        key: 'settings-map',
        label: '地图凭据',
        path: '/settings/map',
        permission: 'settings.manage',
      },
      {
        key: 'settings-config-center',
        label: '配置中心',
        path: '/settings/config-center',
        permission: ['settings.manage', 'settings.credentials.manage'],
      },
      {
        key: 'agreements',
        label: '协议管理',
        path: '/agreements',
        permission: 'agreement.manage',
      },
    ],
  },
]

export interface ActiveNav {
  moduleKey: AdminModuleKey | null
  tabKey: string
  pageTitle: string
}

const SETTLEMENT_TABS: Record<string, { key: string; moduleKey: AdminModuleKey; pageTitle: string }> =
  {
    commission: { key: 'settlement-commission', moduleKey: '业务员', pageTitle: '提成结算' },
    'commission-items': {
      key: 'settlement-commission-items',
      moduleKey: '业务员',
      pageTitle: '提成明细',
    },
    'delivery-fee': {
      key: 'settlement-delivery-fee',
      moduleKey: '配送员',
      pageTitle: '配送费结算',
    },
    'delivery-fee-items': {
      key: 'settlement-delivery-fee-items',
      moduleKey: '配送员',
      pageTitle: '配送费明细',
    },
    customers: { key: 'settlement-customers', moduleKey: '财务', pageTitle: '客户净付款对账' },
    couriers: { key: 'settlement-couriers', moduleKey: '财务', pageTitle: '配送员代收对账' },
  }

const PURCHASE_TABS: Record<string, { key: string; label: string }> = {
  orders: { key: 'purchase-orders', label: '采购与供应商' },
  receipts: { key: 'purchase-receipts', label: '入库单' },
  returns: { key: 'purchase-returns', label: '退货单' },
  manualStockIn: { key: 'purchase-manual-stock-in', label: '手工入库' },
  payments: { key: 'purchase-payments', label: '付款/收回退款' },
  settlements: { key: 'purchase-settlements', label: '供应商对账单' },
  suppliers: { key: 'purchase-suppliers', label: '供应商档案' },
  reconciliation: { key: 'purchase-reconciliation', label: '往来对账' },
}

const STOCK_TABS: Record<string, { key: string; label: string }> = {
  counts: { key: 'stock-ops-counts', label: '库存作业' },
  tickets: { key: 'stock-ops-tickets', label: '缺货工单' },
  transfers: { key: 'stock-ops-transfers', label: '调拨单' },
  outbounds: { key: 'stock-ops-outbounds', label: '报损/其他出库' },
  'in-transit': { key: 'stock-ops-in-transit', label: '在途' },
  loss: { key: 'stock-ops-loss', label: '损耗指标' },
}

const SALES_TABS: Record<string, { key: string; label: string }> = {
  visits: { key: 'sales-visits', label: '拜访打卡' },
  'follow-ups': { key: 'sales-followups', label: '跟进记录' },
}

const REPORT_TABS: Record<string, { key: string; label: string }> = {
  reports: { key: 'reports', label: '经营报表' },
  snapshots: { key: 'reports-snapshots', label: '报表快照' },
  exports: { key: 'reports-exports', label: '导出任务' },
}

const ARCHIVE_TABS: Record<string, { key: string; label: string }> = {
  batches: { key: 'archive', label: '归档中心' },
  orders: { key: 'archive-orders', label: '订单冷表' },
  stock: { key: 'archive-stock', label: '库存流水冷表' },
}

const SETTINGS_SHOP_TABS: Record<string, { key: string; label: string }> = {
  shop: { key: 'settings-shop', label: '店铺信息' },
  trade: { key: 'settings-trade', label: '交易设置' },
  payment: { key: 'settings-payment', label: '支付设置' },
}

const CUSTOMER_TABS: Record<string, { key: string; label: string }> = {
  list: { key: 'customers-list', label: '客户管理' },
  review: { key: 'customers-review', label: '注册审核' },
  levels: { key: 'customers-levels', label: '客户等级' },
}

const AFTERSALE_TABS: Record<string, { key: string; label: string }> = {
  'after-sales': { key: 'aftersales', label: '售后与退款' },
  refunds: { key: 'aftersales-refunds', label: '退款单' },
}

const INVOICE_TABS: Record<string, { key: string; label: string }> = {
  applications: { key: 'invoices', label: '发票管理' },
  invoices: { key: 'invoices-list', label: '发票' },
}

const DECORATION_SHOP_TABS: Record<string, { key: string; label: string }> = {
  pages: { key: 'decoration-pages', label: '营销装修' },
  banners: { key: 'decoration-banners', label: 'Banner' },
  'nav-items': { key: 'decoration-nav-items', label: '导航' },
  'popup-ads': { key: 'decoration-popup-ads', label: '弹窗广告' },
}

function queryTab(route: RouteLocationNormalizedLoaded, fallback: string): string {
  return typeof route.query.tab === 'string' && route.query.tab ? route.query.tab : fallback
}

/** 按当前路由（path + query）解析模块 / 页签 / 面包屑末段。 */
export function resolveActiveNav(route: RouteLocationNormalizedLoaded): ActiveNav {
  const path = route.path

  if (path === '/orders' && route.query.tab === 'to_print') {
    return { moduleKey: '订单', tabKey: 'orders-print-queue', pageTitle: '待打印队列' }
  }
  if (path === '/orders') {
    return { moduleKey: '订单', tabKey: 'orders-list', pageTitle: '订单管理' }
  }
  if (path === '/purchase') {
    const tab = PURCHASE_TABS[queryTab(route, 'orders')] ?? PURCHASE_TABS.orders!
    return { moduleKey: '采购', tabKey: tab.key, pageTitle: tab.label }
  }
  if (path === '/stock-ops') {
    const tab = STOCK_TABS[queryTab(route, 'counts')] ?? STOCK_TABS.counts!
    return { moduleKey: '仓库', tabKey: tab.key, pageTitle: tab.label }
  }
  if (path === '/sales') {
    const tab = SALES_TABS[queryTab(route, 'visits')] ?? SALES_TABS.visits!
    return { moduleKey: '业务员', tabKey: tab.key, pageTitle: tab.label }
  }
  if (path === '/settlement') {
    const tab = SETTLEMENT_TABS[queryTab(route, 'commission')] ?? SETTLEMENT_TABS.commission!
    return { moduleKey: tab.moduleKey, tabKey: tab.key, pageTitle: tab.pageTitle }
  }
  if (path === '/reports') {
    const tab = REPORT_TABS[queryTab(route, 'reports')] ?? REPORT_TABS.reports!
    return { moduleKey: '数据', tabKey: tab.key, pageTitle: tab.label }
  }
  if (path === '/archive') {
    const tab = ARCHIVE_TABS[queryTab(route, 'batches')] ?? ARCHIVE_TABS.batches!
    return { moduleKey: '设置', tabKey: tab.key, pageTitle: tab.label }
  }
  if (path === '/customers') {
    const tab = CUSTOMER_TABS[queryTab(route, 'list')] ?? CUSTOMER_TABS.list!
    return { moduleKey: '客户', tabKey: tab.key, pageTitle: tab.label }
  }
  if (path === '/aftersales') {
    const tab = AFTERSALE_TABS[queryTab(route, 'after-sales')] ?? AFTERSALE_TABS['after-sales']!
    return { moduleKey: '订单', tabKey: tab.key, pageTitle: tab.label }
  }
  if (path === '/invoices') {
    const tab = INVOICE_TABS[queryTab(route, 'applications')] ?? INVOICE_TABS.applications!
    return { moduleKey: '订单', tabKey: tab.key, pageTitle: tab.label }
  }
  if (path === '/settings/shop') {
    const tab = SETTINGS_SHOP_TABS[queryTab(route, 'shop')] ?? SETTINGS_SHOP_TABS.shop!
    return { moduleKey: '设置', tabKey: tab.key, pageTitle: tab.label }
  }
  if (path === '/marketing/decoration') {
    if (route.query.tab === 'materials') {
      return { moduleKey: '素材', tabKey: 'decoration-materials', pageTitle: '素材库' }
    }
    const tab = DECORATION_SHOP_TABS[queryTab(route, 'pages')] ?? DECORATION_SHOP_TABS.pages!
    return { moduleKey: '店铺', tabKey: tab.key, pageTitle: '营销装修' }
  }
  if (path.startsWith('/orders/')) {
    return { moduleKey: '订单', tabKey: '', pageTitle: '订单详情' }
  }
  if (path.startsWith('/delivery/tasks/')) {
    return { moduleKey: '订单', tabKey: '', pageTitle: '配送任务详情' }
  }
  if (path === '/forbidden') {
    return { moduleKey: null, tabKey: '', pageTitle: '无权访问' }
  }

  // B5 静态页：财务三只读页 + 操作日志按 path 精确归属（无 meta 也能正确高亮）。
  if (path === '/finance/sales-receipts') {
    return { moduleKey: '财务', tabKey: 'finance-sales-receipts', pageTitle: '销售收款流水' }
  }
  if (path === '/finance/recovery-records') {
    return { moduleKey: '财务', tabKey: 'finance-recovery-records', pageTitle: '回收记录' }
  }
  if (path === '/finance/variance-register') {
    return { moduleKey: '财务', tabKey: 'finance-variance-register', pageTitle: '差异核对登记' }
  }
  if (path === '/settings/audit-logs') {
    return { moduleKey: '设置', tabKey: 'settings-audit-logs', pageTitle: '操作日志' }
  }
  if (path === '/settings/config-center') {
    return { moduleKey: '设置', tabKey: 'settings-config-center', pageTitle: '配置中心' }
  }

  return {
    moduleKey: (route.meta.module as AdminModuleKey | undefined) ?? null,
    tabKey: route.meta.pageKey ?? '',
    pageTitle: route.meta.pageTitle ?? route.meta.module ?? '工作台',
  }
}

/** 模块点击目标：取该模块下第一个可见页签；没有已上线页面时返回 null。 */
export function firstVisibleTab(
  tabs: AdminTab[],
  visible: (tab: AdminTab) => boolean,
): AdminTab | null {
  return tabs.find((tab) => visible(tab)) ?? null
}
