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
    /** 需同时满足的授权项；与 permission 同时生效（全部满足）。 */
    permissionsAll?: string[]
    /** 需满足任一授权项（如配置中心读：settings.manage 或 settings.credentials.manage）。 */
    permissionsAny?: string[]
    /** 所属一级模块（设计稿 14 模块）。 */
    module?: string
    /** 模块内页签键（与 layouts/adminNav.ts 的 AdminPage.key 对应）。 */
    pageKey?: string
    /** 面包屑末段 / 页签名称。 */
    pageTitle?: string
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
          meta: { module: '工作台', pageKey: 'dashboard', pageTitle: '经营概览' },
        },
        {
          // 客户模块：客户管理 / 注册审核 / 客户等级（query.tab 驱动；一客一价在客户详情页签内）。
          path: 'customers',
          name: 'customers',
          component: () => import('@/views/customers/CustomersView.vue'),
          meta: {
            permission: 'customer.view',
            module: '客户',
            pageKey: 'customers-list',
            pageTitle: '客户管理',
          },
        },
        {
          // M5-05：归档中心（archive.manage 批次 / archive.view 冷表查询，逐页签由后端 403 判定）。
          path: 'archive',
          name: 'archive',
          component: () => import('@/views/archive/ArchiveView.vue'),
          meta: { module: '设置', pageKey: 'archive', pageTitle: '归档中心' },
        },
        {
          path: 'orders',
          name: 'orders',
          component: () => import('@/views/orders/OrdersEntryView.vue'),
          meta: {
            permission: 'order.view',
            module: '订单',
            pageKey: 'orders-list',
            pageTitle: '订单管理',
          },
        },
        {
          path: 'orders/:orderNo',
          name: 'order-detail',
          component: () => import('@/views/orders/OrderDetailView.vue'),
          meta: {
            permission: 'order.view',
            module: '订单',
            pageKey: 'order-detail',
            pageTitle: '订单详情',
          },
        },
        {
          path: 'print/workbench',
          name: 'print-workbench',
          component: () => import('@/views/print/PrintWorkbenchView.vue'),
          meta: {
            permission: 'print.execute',
            module: '订单',
            pageKey: 'print-workbench',
            pageTitle: '打印工作台',
          },
        },
        {
          path: 'print/settings',
          name: 'print-settings',
          component: () => import('@/views/print/PrintSettingsView.vue'),
          meta: {
            permission: 'print.execute',
            module: '设置',
            pageKey: 'print-settings',
            pageTitle: '打印设置',
          },
        },
        {
          path: 'delivery/tasks',
          name: 'delivery-tasks',
          component: () => import('@/views/delivery/DeliveryTaskListView.vue'),
          meta: {
            permission: 'delivery.manage',
            module: '订单',
            pageKey: 'delivery-tasks',
            pageTitle: '配送任务',
          },
        },
        {
          path: 'delivery/tasks/:taskNo',
          name: 'delivery-task-detail',
          component: () => import('@/views/delivery/DeliveryTaskDetailView.vue'),
          meta: {
            permission: 'delivery.manage',
            module: '订单',
            pageKey: 'delivery-task-detail',
            pageTitle: '配送任务详情',
          },
        },
        {
          path: 'delivery/couriers',
          name: 'delivery-couriers',
          component: () => import('@/views/delivery/CourierListView.vue'),
          meta: {
            permission: 'delivery.manage',
            module: '配送员',
            pageKey: 'delivery-couriers',
            pageTitle: '配送员档案',
          },
        },
        {
          path: 'finance/cash-collections',
          name: 'cash-collections',
          component: () => import('@/views/finance/CashCollectionListView.vue'),
          meta: {
            permission: 'collection.confirm',
            module: '财务',
            pageKey: 'cash-collections',
            pageTitle: '代收交款',
          },
        },
        {
          path: 'finance/paper-receipts',
          name: 'paper-receipts',
          component: () => import('@/views/finance/PaperReceiptListView.vue'),
          meta: {
            permission: 'receipt.confirm',
            module: '财务',
            pageKey: 'paper-receipts',
            pageTitle: '纸质回单',
          },
        },
        {
          // B5-1 销售收款流水（S12，finance.reconcile，只读）。
          path: 'finance/sales-receipts',
          name: 'sales-receipts',
          component: () => import('@/views/finance/SalesReceiptsView.vue'),
          meta: {
            permission: 'finance.reconcile',
            module: '财务',
            pageKey: 'finance-sales-receipts',
            pageTitle: '销售收款流水',
          },
        },
        {
          // B5-2 回收记录（S12，finance.reconcile，只读）。
          path: 'finance/recovery-records',
          name: 'recovery-records',
          component: () => import('@/views/finance/RecoveryRecordsView.vue'),
          meta: {
            permission: 'finance.reconcile',
            module: '财务',
            pageKey: 'finance-recovery-records',
            pageTitle: '回收记录',
          },
        },
        {
          // B5-3 差异核对登记（S11，finance.reconcile，只读）。
          path: 'finance/variance-register',
          name: 'variance-register',
          component: () => import('@/views/finance/VarianceRegisterView.vue'),
          meta: {
            permission: 'finance.reconcile',
            module: '财务',
            pageKey: 'finance-variance-register',
            pageTitle: '差异核对登记',
          },
        },
        {
          // B5-4 操作日志（S18，audit.view；列表不带 before/after 载荷，详情才取）。
          path: 'settings/audit-logs',
          name: 'audit-logs',
          component: () => import('@/views/settings/AuditLogsView.vue'),
          meta: {
            permission: 'audit.view',
            module: '设置',
            pageKey: 'settings-audit-logs',
            pageTitle: '操作日志',
          },
        },
        {
          path: 'products/recovery',
          name: 'recovery-products',
          component: () => import('@/views/products/RecoveryView.vue'),
          meta: {
            permission: 'catalog.edit',
            module: '商品',
            pageKey: 'products-recovery',
            pageTitle: '回收商品',
          },
        },
        {
          // 第一批接线：业务员拜访打卡 / 跟进记录（query.tab 驱动；GET /sales/visits|follow-ups）。
          path: 'sales',
          name: 'sales',
          component: () => import('@/views/sales/SalesView.vue'),
          meta: {
            permission: 'sales.edit',
            module: '业务员',
            pageKey: 'sales-visits',
            pageTitle: '拜访打卡',
          },
        },
        {
          // 第一批接线：库存查询（GET /admin/inventory/stock；后端要求 cost.view + price.view）。
          path: 'inventory/stock',
          name: 'inventory-stock',
          component: () => import('@/views/inventory/StockQueryView.vue'),
          meta: {
            permission: 'cost.view',
            permissionsAll: ['cost.view', 'price.view'],
            module: '仓库',
            pageKey: 'warehouse-stock',
            pageTitle: '库存查询',
          },
        },
        {
          path: 'aftersales',
          name: 'aftersales',
          component: () => import('@/views/aftersales/AfterSaleListView.vue'),
          meta: {
            permission: 'after_sale.view',
            module: '订单',
            pageKey: 'aftersales',
            pageTitle: '售后与退款',
          },
        },
        {
          path: 'invoices',
          name: 'invoices',
          component: () => import('@/views/invoice/InvoiceView.vue'),
          meta: {
            permission: 'invoice.manage',
            module: '订单',
            pageKey: 'invoices',
            pageTitle: '发票管理',
          },
        },
        {
          path: 'purchase',
          name: 'purchase',
          component: () => import('@/views/purchase/PurchaseView.vue'),
          meta: {
            permission: 'purchase.view',
            module: '采购',
            pageKey: 'purchase-orders',
            pageTitle: '采购与供应商',
          },
        },
        {
          path: 'stock-ops',
          name: 'stock-ops',
          component: () => import('@/views/stockops/StockOpsView.vue'),
          meta: {
            permission: 'stock.operate',
            module: '仓库',
            pageKey: 'stock-ops-counts',
            pageTitle: '库存作业',
          },
        },
        {
          // 结算与对账含三项独立授权（提成 / 配送费 / 对账），逐页签由后端 403 判定，
          // 路由不设单一授权项，避免「只授其一」被整体挡在门外。
          path: 'settlement',
          name: 'settlement',
          component: () => import('@/views/settlement/SettlementView.vue'),
          meta: {
            module: '业务员',
            pageKey: 'settlement-commission',
            pageTitle: '提成结算',
          },
        },
        {
          path: 'coupons',
          name: 'coupons',
          component: () => import('@/views/coupons/CouponListView.vue'),
          meta: {
            permission: 'marketing.view',
            module: '营销',
            pageKey: 'coupons',
            pageTitle: '优惠券配置',
          },
        },
        {
          path: 'marketing/decoration',
          name: 'marketing-decoration',
          component: () => import('@/views/marketing/DecorationView.vue'),
          meta: {
            permission: 'marketing.decorate',
            module: '店铺',
            pageKey: 'decoration-pages',
            pageTitle: '营销装修',
          },
        },
        {
          path: 'notifications/config',
          name: 'notification-settings',
          component: () => import('@/views/notifications/NotificationSettingsView.vue'),
          meta: {
            permission: 'notification.manage',
            module: '设置',
            pageKey: 'notification-settings',
            pageTitle: '通知设置',
          },
        },
        {
          // S5 单据编号规则：静态只读页（前端常量表，无新增端点、无保存按钮）。
          path: 'settings/document-numbers',
          name: 'document-numbers',
          component: () => import('@/views/settings/DocumentNumbersView.vue'),
          meta: {
            module: '设置',
            pageKey: 'document-numbers',
            pageTitle: '单据编号规则',
          },
        },
        {
          // M5-04：报表查询（report.view）、重算/快照（report.manage）与导出任务（export.execute）
          // 三项授权相互独立，逐页签由后端 403 判定，路由不设单一授权项。
          path: 'reports',
          name: 'reports',
          component: () => import('@/views/reports/ReportsView.vue'),
          meta: {
            module: '数据',
            pageKey: 'reports',
            pageTitle: '经营报表',
          },
        },
        {
          // B4：商品管理（列表/详情/编辑/批量上下架；catalog.edit）。
          path: 'products',
          name: 'products',
          component: () => import('@/views/products/ProductListView.vue'),
          meta: {
            permission: 'catalog.edit',
            module: '商品',
            pageKey: 'products-list',
            pageTitle: '商品管理',
          },
        },
        {
          // B4：商品分类（两级树 CRUD；catalog.edit）。
          path: 'products/categories',
          name: 'product-categories',
          component: () => import('@/views/products/CategoryListView.vue'),
          meta: {
            permission: 'catalog.edit',
            module: '商品',
            pageKey: 'products-categories',
            pageTitle: '商品分类',
          },
        },
        {
          // B4：业务员档案（复用员工身份体系；salesman.manage）。
          path: 'salesmen',
          name: 'salesmen',
          component: () => import('@/views/salesmen/SalesmenView.vue'),
          meta: {
            permission: 'salesman.manage',
            module: '业务员',
            pageKey: 'salesmen',
            pageTitle: '业务员档案',
          },
        },
        {
          // B4：子账号与权限组（只读组列表 + 授权项配置；admin.permission）。
          path: 'permission-groups',
          name: 'permission-groups',
          component: () => import('@/views/permissionGroups/PermissionGroupsView.vue'),
          meta: {
            permission: 'admin.permission',
            module: '设置',
            pageKey: 'permission-groups',
            pageTitle: '子账号与权限组',
          },
        },
        {
          // B4：店铺/交易/支付设置（后端单端点按 group 区分；一页三页签只占一个路由）。
          path: 'settings/shop',
          name: 'settings-shop',
          component: () => import('@/views/settings/ShopSettingsView.vue'),
          meta: {
            permission: 'settings.manage',
            module: '设置',
            pageKey: 'settings-shop',
            pageTitle: '店铺信息',
          },
        },
        {
          // B4：小程序设置与地图凭据（掩码 + 重新录入 + clear；settings.manage）。
          path: 'settings/miniprogram',
          name: 'settings-miniprogram',
          component: () => import('@/views/settings/MiniprogramSettingsView.vue'),
          meta: {
            permission: 'settings.manage',
            module: '设置',
            pageKey: 'settings-miniprogram',
            pageTitle: '小程序设置',
          },
        },
        {
          path: 'settings/map',
          name: 'settings-map',
          component: () => import('@/views/settings/MapSettingsView.vue'),
          meta: {
            permission: 'settings.manage',
            module: '设置',
            pageKey: 'settings-map',
            pageTitle: '地图凭据',
          },
        },
        {
          // M2 配置中心后台页：总览 / 分组草稿编辑与差异 / 发布 / 回滚 / 审计。
          path: 'settings/config-center',
          name: 'settings-config-center',
          component: () => import('@/views/settings/ConfigCenterView.vue'),
          meta: {
            permissionsAny: ['settings.manage', 'settings.credentials.manage'],
            module: '设置',
            pageKey: 'settings-config-center',
            pageTitle: '配置中心',
          },
        },
        {
          // B4：协议管理（版本列表/新建草稿/发布/下线；agreement.manage）。
          path: 'agreements',
          name: 'agreements',
          component: () => import('@/views/agreements/AgreementsView.vue'),
          meta: {
            permission: 'agreement.manage',
            module: '设置',
            pageKey: 'agreements',
            pageTitle: '协议管理',
          },
        },
        {
          path: 'forbidden',
          name: 'forbidden',
          component: () => import('@/views/ForbiddenView.vue'),
          meta: { pageKey: 'forbidden', pageTitle: '无权访问' },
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
    if ((to.meta.permissionsAll ?? []).some((code) => !hasPermission(code))) {
      return { path: '/forbidden' }
    }
    const any = to.meta.permissionsAny
    if (any && any.length > 0 && !any.some((code) => hasPermission(code))) {
      return { path: '/forbidden' }
    }
    return true
  })
  return instance
}

const router = createAdminRouter()

export default router
