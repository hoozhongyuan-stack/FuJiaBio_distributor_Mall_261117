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
 * 路由表：M2 交付「订单管理」「订单详情」「优惠券配置」三页。
 * 业务页面按模块追加，不在骨架阶段预置空壳路由。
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
          component: () => import('@/views/orders/OrderListView.vue'),
          meta: { permission: 'order.view' },
        },
        {
          path: 'orders/:orderNo',
          name: 'order-detail',
          component: () => import('@/views/orders/OrderDetailView.vue'),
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
  if (to.meta.permission && !hasPermission(to.meta.permission)) {
    return { path: '/forbidden' }
  }
  return true
})

export default router
