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

export interface AdminPage {
  /** 页签唯一键，同时作为路由 meta.pageKey。 */
  key: string
  label: string
  path: string
  query?: Record<string, string>
  /** 进入该页面所需的授权项；数组表示「任一满足即可」，空数组 = 不设页面授权项。 */
  permission: string | string[]
}

export interface AdminModule {
  key: AdminModuleKey
  /** 设计稿在第 1 与第 10 个模块前插分隔线（索引 1、10）。 */
  separatorBefore?: boolean
  pages: AdminPage[]
}

/**
 * 现有全部功能入口按设计稿 14 模块归组；路由、权限码与入口一个不丢。
 * 设计稿有、现无的页面不建占位路由：客户模块暂无已上线页面（侧栏置灰展示）。
 */
export const ADMIN_MODULES: AdminModule[] = [
  {
    key: '工作台',
    pages: [{ key: 'dashboard', label: '经营概览', path: '/dashboard', permission: [] }],
  },
  {
    key: '商品',
    separatorBefore: true,
    pages: [
      {
        key: 'products-recovery',
        label: '回收商品',
        path: '/products/recovery',
        permission: 'catalog.edit',
      },
    ],
  },
  { key: '客户', pages: [] },
  {
    key: '业务员',
    pages: [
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
    ],
  },
  {
    key: '采购',
    pages: [{ key: 'purchase', label: '采购与供应商', path: '/purchase', permission: 'purchase.view' }],
  },
  {
    key: '仓库',
    pages: [{ key: 'stock-ops', label: '库存作业', path: '/stock-ops', permission: 'stock.operate' }],
  },
  {
    key: '订单',
    pages: [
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
      { key: 'aftersales', label: '售后与退款', path: '/aftersales', permission: 'after_sale.view' },
      { key: 'invoices', label: '发票管理', path: '/invoices', permission: 'invoice.manage' },
    ],
  },
  {
    key: '配送员',
    pages: [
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
    pages: [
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
    ],
  },
  {
    key: '数据',
    pages: [
      {
        key: 'reports',
        label: '经营报表',
        path: '/reports',
        permission: ['report.view', 'report.manage', 'export.execute'],
      },
    ],
  },
  {
    key: '店铺',
    separatorBefore: true,
    pages: [
      {
        key: 'decoration',
        label: '营销装修',
        path: '/marketing/decoration',
        permission: 'marketing.decorate',
      },
    ],
  },
  {
    key: '营销',
    pages: [{ key: 'coupons', label: '优惠券配置', path: '/coupons', permission: 'marketing.view' }],
  },
  {
    key: '素材',
    pages: [
      {
        key: 'decoration-materials',
        label: '素材库',
        path: '/marketing/decoration',
        query: { tab: 'materials' },
        permission: 'marketing.decorate',
      },
    ],
  },
  {
    key: '设置',
    pages: [
      { key: 'print-settings', label: '打印设置', path: '/print/settings', permission: 'print.execute' },
      {
        key: 'notification-settings',
        label: '通知设置',
        path: '/notifications/config',
        permission: 'notification.manage',
      },
      {
        key: 'archive',
        label: '归档中心',
        path: '/archive',
        permission: ['archive.manage', 'archive.view'],
      },
    ],
  },
]

export interface ActiveNav {
  moduleKey: AdminModuleKey | null
  pageKey: string
  pageTitle: string
}

const SETTLEMENT_TABS: Record<
  string,
  { key: string; moduleKey: AdminModuleKey; pageTitle: string }
> = {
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

/** 按当前路由解析模块 / 页面 / 面包屑末段；query 驱动的复用页面在这里统一归一。 */
export function resolveActiveNav(route: RouteLocationNormalizedLoaded): ActiveNav {
  const path = route.path
  const queryTab = typeof route.query.tab === 'string' ? route.query.tab : ''

  if (path === '/orders' && queryTab === 'to_print') {
    return { moduleKey: '订单', pageKey: 'orders-print-queue', pageTitle: '待打印队列' }
  }
  if (path === '/settlement') {
    const tab = SETTLEMENT_TABS[queryTab] ?? SETTLEMENT_TABS.commission
    return { moduleKey: tab.moduleKey, pageKey: tab.key, pageTitle: tab.pageTitle }
  }
  if (path === '/marketing/decoration' && queryTab === 'materials') {
    return { moduleKey: '素材', pageKey: 'decoration-materials', pageTitle: '素材库' }
  }
  if (path.startsWith('/orders/')) {
    return { moduleKey: '订单', pageKey: 'order-detail', pageTitle: '订单详情' }
  }
  if (path.startsWith('/delivery/tasks/')) {
    return { moduleKey: '订单', pageKey: 'delivery-task-detail', pageTitle: '配送任务详情' }
  }
  if (path === '/forbidden') {
    return { moduleKey: null, pageKey: 'forbidden', pageTitle: '无权访问' }
  }

  return {
    moduleKey: (route.meta.module as AdminModuleKey | undefined) ?? null,
    pageKey: route.meta.pageKey ?? '',
    pageTitle: route.meta.pageTitle ?? route.meta.module ?? '工作台',
  }
}

/** 模块点击目标：取该模块下第一个可见页面；没有已上线页面时返回 null。 */
export function firstVisiblePage(
  pages: AdminPage[],
  visible: (permission: string | string[]) => boolean,
): AdminPage | null {
  return pages.find((page) => visible(page.permission)) ?? null
}
