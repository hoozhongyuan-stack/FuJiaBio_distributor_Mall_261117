<script setup lang="ts">
import { computed, onMounted } from 'vue'
import { RouterView, useRoute, useRouter } from 'vue-router'
import { ElMessage } from 'element-plus'

import { hasPermission, signOut, useSession } from '@/stores/session'

const route = useRoute()
const router = useRouter()
const { state, groupName } = useSession()

interface NavItem {
  path: string
  label: string
  /** 进入该页面所需的授权项；数组表示「任一满足即可」，逐页签仍由后端 403 判定。 */
  permission: string | string[]
}

/** 导航按 `GET /auth/me` 的 permissions 渲染；未授权页面直接 403，不做「隐藏但可直达」。 */
const allNav: NavItem[] = [
  // 工作台：登录员工可见，卡片/指标由后端按模块权限裁剪（空数组 = 不设页面授权项）。
  { path: '/dashboard', label: '工作台', permission: [] },
  { path: '/archive', label: '归档中心', permission: ['archive.manage', 'archive.view'] },
  { path: '/orders', label: '订单管理', permission: 'order.view' },
  { path: '/orders?tab=to_print', label: '待打印队列', permission: 'order.view' },
  { path: '/print/workbench', label: '打印工作台', permission: 'print.execute' },
  { path: '/print/settings', label: '打印设置', permission: 'print.execute' },
  { path: '/delivery/tasks', label: '配送任务', permission: 'delivery.manage' },
  { path: '/delivery/couriers', label: '配送员档案', permission: 'delivery.manage' },
  { path: '/finance/cash-collections', label: '代收交款', permission: 'collection.confirm' },
  { path: '/finance/paper-receipts', label: '纸质回单', permission: 'receipt.confirm' },
  { path: '/products/recovery', label: '回收商品', permission: 'catalog.edit' },
  { path: '/coupons', label: '优惠券配置', permission: 'marketing.view' },
  { path: '/marketing/decoration', label: '营销装修', permission: 'marketing.decorate' },
  { path: '/notifications/config', label: '通知设置', permission: 'notification.manage' },
  { path: '/reports', label: '经营报表', permission: ['report.view', 'report.manage', 'export.execute'] },
  { path: '/aftersales', label: '售后与退款', permission: 'after_sale.view' },
  { path: '/invoices', label: '发票管理', permission: 'invoice.manage' },
  { path: '/purchase', label: '采购与供应商', permission: 'purchase.view' },
  { path: '/stock-ops', label: '库存作业', permission: 'stock.operate' },
  {
    path: '/settlement',
    label: '结算与对账',
    permission: ['commission.settle', 'delivery_fee.settle', 'finance.reconcile'],
  },
]

function navVisible(item: NavItem): boolean {
  if (Array.isArray(item.permission)) {
    return item.permission.length === 0 || item.permission.some((code) => hasPermission(code))
  }
  return hasPermission(item.permission)
}

const navItems = computed(() => allNav.filter(navVisible))

const activePath = computed(() => {
  if (route.path === '/orders') {
    return route.query.tab === 'to_print' ? '/orders?tab=to_print' : '/orders'
  }
  if (route.path.startsWith('/delivery/tasks')) return '/delivery/tasks'
  return route.path
})

/** 顶栏面包屑：当前导航项名称；详情页等非导航项按路径兜底。 */
const currentNavLabel = computed(() => {
  const found = allNav.find((item) => item.path === activePath.value)
  if (found) return found.label
  if (route.path.startsWith('/orders/')) return '订单详情'
  if (route.path.startsWith('/delivery/tasks/')) return '配送任务详情'
  if (route.path === '/forbidden') return '无权访问'
  return '工作台'
})

async function onSignOut(): Promise<void> {
  try {
    await signOut()
  } catch {
    ElMessage.warning('会话撤销请求失败，本地已清理')
  }
  await router.replace('/login')
}

onMounted(() => {
  // 守卫已拉过一次；这里只兜底深链接刷新（守卫失败会跳登录）。
})
</script>

<template>
  <el-container class="layout">
    <el-aside width="var(--layout-sidebar-width)" class="aside">
      <div class="brand">订货后台</div>
      <el-menu :default-active="activePath" router class="menu">
        <el-menu-item v-for="item in navItems" :key="item.path" :index="item.path">
          {{ item.label }}
        </el-menu-item>
      </el-menu>
    </el-aside>

    <el-container class="workspace">
      <el-header height="var(--layout-topbar-height)" class="header">
        <nav class="breadcrumb" aria-label="面包屑">
          <span class="crumb-root">订货后台</span>
          <span class="crumb-sep" aria-hidden="true">/</span>
          <span class="crumb-current">{{ currentNavLabel }}</span>
        </nav>
        <span class="spacer" />
        <div class="meta">
          <span class="identity">{{ state.me?.identity_code ?? '' }}</span>
          <span class="group">{{ groupName }}</span>
        </div>
        <el-button link type="primary" @click="onSignOut">退出登录</el-button>
      </el-header>
      <el-main class="main">
        <RouterView />
      </el-main>
    </el-container>
  </el-container>
</template>

<style scoped>
.layout {
  height: 100%;
  background: var(--color-bg-page);
}

.aside {
  display: flex;
  flex-direction: column;
  overflow: hidden;
  padding: 0;
  background: var(--color-bg-nav);
  color: var(--color-text-primary);
  border-right: 1px solid var(--color-border-subtle);
}

.brand {
  display: flex;
  align-items: center;
  flex-shrink: 0;
  height: 72px;
  box-sizing: border-box;
  padding: 0 20px;
  border-bottom: 1px solid var(--color-border-subtle);
  font-size: var(--font-display-size);
  font-weight: var(--font-display-weight);
  line-height: var(--font-display-line-height);
  color: var(--color-text-primary);
}

.menu {
  flex: 1;
  overflow-y: auto;
  padding: 8px;
  border-right: none;
  --el-menu-bg-color: var(--color-bg-nav);
  --el-menu-text-color: var(--color-text-secondary);
  --el-menu-active-color: var(--color-text-link);
  --el-menu-hover-bg-color: var(--color-bg-nav-hover);
  --el-menu-hover-text-color: var(--color-text-link);
  --el-menu-border-color: transparent;
  --el-menu-item-height: 40px;
  --el-menu-item-font-size: var(--font-body-size);
  --el-menu-base-level-padding: 12px;
}

.menu :deep(.el-menu-item) {
  height: 40px;
  line-height: 40px;
  margin-bottom: 2px;
  border-radius: var(--radius-button);
  color: var(--color-text-secondary);
}

.menu :deep(.el-menu-item:hover) {
  background: var(--color-bg-nav-hover);
  color: var(--color-text-link);
}

.menu :deep(.el-menu-item.is-active) {
  background: var(--color-bg-nav-active);
  color: var(--color-text-link);
  font-weight: var(--font-weight-medium);
}

.workspace {
  min-width: 0;
}

.header {
  display: flex;
  align-items: center;
  gap: 12px;
  height: var(--layout-topbar-height);
  padding: 0 var(--layout-page-gutter);
  background: var(--color-bg-container);
  border-bottom: 1px solid var(--color-border-subtle);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
  color: var(--color-text-secondary);
}

.breadcrumb {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.crumb-root {
  color: var(--color-text-primary);
  font-size: var(--font-body-size);
  font-weight: var(--font-weight-medium);
  line-height: var(--font-body-line-height);
  white-space: nowrap;
}

.crumb-sep {
  color: var(--color-text-disabled);
}

.crumb-current {
  color: var(--color-text-secondary);
  font-size: var(--font-body-size);
  line-height: var(--font-body-line-height);
  white-space: nowrap;
}

.spacer {
  flex: 1;
}

.meta {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}

.identity {
  font-size: var(--font-body-strong-size);
  font-weight: var(--font-body-strong-weight);
  line-height: var(--font-body-strong-line-height);
  color: var(--color-text-primary);
  white-space: nowrap;
}

.group {
  color: var(--color-text-tertiary);
  white-space: nowrap;
}

.main {
  padding: var(--layout-page-gutter);
  background: var(--color-bg-page);
  box-sizing: border-box;
}
</style>
