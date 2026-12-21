import { createRouter, createWebHistory } from 'vue-router'
import type { RouterHistory } from 'vue-router'

import { getToken } from '@/api/http'
import { hasPermission, loadSession } from '@/stores/session'

declare module 'vue-router' {
  interface RouteMeta {
    /** 公开路由（登录页）。 */
    public?: boolean
    /** 进入该页面所需的授权项；未授权直接去 403 页，不隐藏后直达。 */
    permission?: string
  }
}

/**
 * 路由表：M2 交付「订单管理」「订单详情」「优惠券配置」；
 * M3-13 增补待打印队列（`/orders?tab=to_print`）、打印工作台/设置、配送任务/详情、
 * 配送员档案、代收交款、纸质回单、回收商品与售后占位（M4 未上线）。
 */
const routes = [
    {
      path: '/login',
      name: 'login',
      component: () => import('@/views/LoginView.vue'),
      meta: { public: true },
    },
    {
      path: '/',
      component: () => import('@/layouts/AdminLayout.vue'),
      children: [
        { path: '', redirect: '/orders' },
        {
          // M5-05：工作台（登录员工；按模块权限裁剪，无单一页面授权项）。
          path: 'dashboard',
          name: 'dashboard',
          component: () => import('@/views/dashboard/DashboardView.vue'),
        },
        {
          // M5-05：归档中心（archive.manage 批次 / archive.view 冷表查询，逐页签由后端 403 判定）。
          path: 'archive',
          name: 'archive',
          component: () => import('@/views/archive/ArchiveView.vue'),
        },
        {
          path: 'orders',
          name: 'orders',
          component: () => import('@/views/orders/OrdersEntryView.vue'),
          meta: { permission: 'order.view' },
        },
        {
          path: 'orders/:orderNo',
          name: 'order-detail',
          component: () => import('@/views/orders/OrderDetailView.vue'),
          meta: { permission: 'order.view' },
        },
        {
          path: 'print/workbench',
          name: 'print-workbench',
          component: () => import('@/views/print/PrintWorkbenchView.vue'),
          meta: { permission: 'print.execute' },
        },
        {
          path: 'print/settings',
          name: 'print-settings',
          component: () => import('@/views/print/PrintSettingsView.vue'),
          meta: { permission: 'print.execute' },
        },
        {
          path: 'delivery/tasks',
          name: 'delivery-tasks',
          component: () => import('@/views/delivery/DeliveryTaskListView.vue'),
          meta: { permission: 'delivery.manage' },
        },
        {
          path: 'delivery/tasks/:taskNo',
          name: 'delivery-task-detail',
          component: () => import('@/views/delivery/DeliveryTaskDetailView.vue'),
          meta: { permission: 'delivery.manage' },
        },
        {
          path: 'delivery/couriers',
          name: 'delivery-couriers',
          component: () => import('@/views/delivery/CourierListView.vue'),
          meta: { permission: 'delivery.manage' },
        },
        {
          path: 'finance/cash-collections',
          name: 'cash-collections',
          component: () => import('@/views/finance/CashCollectionListView.vue'),
          meta: { permission: 'collection.confirm' },
        },
        {
          path: 'finance/paper-receipts',
          name: 'paper-receipts',
          component: () => import('@/views/finance/PaperReceiptListView.vue'),
          meta: { permission: 'receipt.confirm' },
        },
        {
          path: 'products/recovery',
          name: 'recovery-products',
          component: () => import('@/views/products/RecoveryView.vue'),
          meta: { permission: 'catalog.edit' },
        },
        {
          path: 'aftersales',
          name: 'aftersales',
          component: () => import('@/views/aftersales/AfterSaleListView.vue'),
          meta: { permission: 'after_sale.view' },
        },
        {
          path: 'invoices',
          name: 'invoices',
          component: () => import('@/views/invoice/InvoiceView.vue'),
          meta: { permission: 'invoice.manage' },
        },
        {
          path: 'purchase',
          name: 'purchase',
          component: () => import('@/views/purchase/PurchaseView.vue'),
          meta: { permission: 'purchase.view' },
        },
        {
          path: 'stock-ops',
          name: 'stock-ops',
          component: () => import('@/views/stockops/StockOpsView.vue'),
          meta: { permission: 'stock.operate' },
        },
        {
          // 结算与对账含三项独立授权（提成 / 配送费 / 对账），逐页签由后端 403 判定，
          // 路由不设单一授权项，避免「只授其一」被整体挡在门外。
          path: 'settlement',
          name: 'settlement',
          component: () => import('@/views/settlement/SettlementView.vue'),
        },
        {
          path: 'coupons',
          name: 'coupons',
          component: () => import('@/views/coupons/CouponListView.vue'),
          meta: { permission: 'marketing.view' },
        },
        {
          path: 'marketing/decoration',
          name: 'marketing-decoration',
          component: () => import('@/views/marketing/DecorationView.vue'),
          meta: { permission: 'marketing.decorate' },
        },
        {
          path: 'notifications/config',
          name: 'notification-settings',
          component: () => import('@/views/notifications/NotificationSettingsView.vue'),
          meta: { permission: 'notification.manage' },
        },
        {
          // M5-04：报表查询（report.view）、重算/快照（report.manage）与导出任务（export.execute）
          // 三项授权相互独立，逐页签由后端 403 判定，路由不设单一授权项。
          path: 'reports',
          name: 'reports',
          component: () => import('@/views/reports/ReportsView.vue'),
        },
        {
          path: 'forbidden',
          name: 'forbidden',
          component: () => import('@/views/ForbiddenView.vue'),
        },
      ],
    },
    { path: '/:pathMatch(.*)*', redirect: '/' },
]

/**
 * 构造后台路由；`history` 仅测试用（`createMemoryHistory`），生产走 `createWebHistory`。
 *
 * 守卫只做两件事：
 * 1. 没有令牌去登录页（401 由请求层兜底）；
 * 2. 有令牌但缺少页面授权项 → 403 页（真正的判定仍在后端，这里只避免无效请求）。
 */
export function createAdminRouter(history: RouterHistory = createWebHistory()) {
  const instance = createRouter({ history, routes })
  instance.beforeEach(async (to) => {
    if (to.meta.public) return true
    if (!getToken()) {
      return { path: '/login', query: { redirect: to.fullPath } }
    }
    try {
      await loadSession()
    } catch {
      return { path: '/login', query: { redirect: to.fullPath } }
    }
    // 待打印队列与订单管理同属 `/orders`：页面/列表按 `order.view` 守卫；
    // 打印动作（批量打印/建任务/确认出纸/打印设置）另由 `print.execute` 控制。
    if (to.meta.permission && !hasPermission(to.meta.permission)) {
      return { path: '/forbidden' }
    }
    return true
  })
  return instance
}

const router = createAdminRouter()

export default router
