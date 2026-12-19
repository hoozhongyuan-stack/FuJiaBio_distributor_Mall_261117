import { createRouter, createWebHistory } from 'vue-router'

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
const router = createRouter({
  history: createWebHistory(),
  routes: [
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
          component: () => import('@/views/aftersales/AftersalesPlaceholderView.vue'),
          meta: { permission: 'order.view' },
        },
        {
          path: 'coupons',
          name: 'coupons',
          component: () => import('@/views/coupons/CouponListView.vue'),
          meta: { permission: 'marketing.view' },
        },
        {
          path: 'forbidden',
          name: 'forbidden',
          component: () => import('@/views/ForbiddenView.vue'),
        },
      ],
    },
    { path: '/:pathMatch(.*)*', redirect: '/' },
  ],
})

/**
 * 守卫只做两件事：
 * 1. 没有令牌去登录页（401 由请求层兜底）；
 * 2. 有令牌但缺少页面授权项 → 403 页（真正的判定仍在后端，这里只避免无效请求）。
 */
router.beforeEach(async (to) => {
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

export default router
