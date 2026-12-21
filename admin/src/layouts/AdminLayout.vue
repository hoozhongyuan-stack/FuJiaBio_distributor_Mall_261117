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
    <el-aside width="200px" class="aside">
      <div class="brand">订货后台</div>
      <el-menu
        :default-active="activePath"
        router
        background-color="#1f2937"
        text-color="#cbd5e1"
        active-text-color="#ffffff"
        class="menu"
      >
        <el-menu-item v-for="item in navItems" :key="item.path" :index="item.path">
          {{ item.label }}
        </el-menu-item>
      </el-menu>
    </el-aside>

    <el-container>
      <el-header class="header">
        <span class="identity">{{ state.me?.identity_code ?? '' }}</span>
        <span class="group">{{ groupName }}</span>
        <span class="spacer" />
        <el-button link type="primary" @click="onSignOut">退出登录</el-button>
      </el-header>
      <el-main>
        <RouterView />
      </el-main>
    </el-container>
  </el-container>
</template>

<style scoped>
.layout {
  height: 100%;
}

.aside {
  background: #1f2937;
  color: #fff;
  padding: 16px 0;
}

.brand {
  font-size: 16px;
  font-weight: 600;
  margin: 0 16px 20px;
}

.menu {
  border-right: none;
}

.header {
  display: flex;
  align-items: center;
  gap: 12px;
  background: #fff;
  border-bottom: 1px solid #e5e7eb;
  font-size: 13px;
  color: #4b5563;
}

.identity {
  font-weight: 600;
}

.group {
  color: #8a919f;
}

.spacer {
  flex: 1;
}
</style>
