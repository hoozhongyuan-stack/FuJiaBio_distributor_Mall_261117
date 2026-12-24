<script setup lang="ts">
import { computed, onMounted } from 'vue'
import { RouterView, useRoute, useRouter } from 'vue-router'
import { ElMessage } from 'element-plus'

import ModuleTabs from '@/components/layout/ModuleTabs.vue'
import NavIcon from '@/components/nav/NavIcon.vue'
import { ADMIN_MODULES, firstVisibleTab, resolveActiveNav } from '@/layouts/adminNav'
import type { AdminModule, AdminTab } from '@/layouts/adminNav'
import { hasPermission, signOut, useSession } from '@/stores/session'

const route = useRoute()
const router = useRouter()
const { state, groupName } = useSession()

/** 导航按 `GET /auth/me` 的 permissions 渲染；未授权页面直接 403，不做「隐藏但可直达」。 */
function navVisible(permission: string | string[]): boolean {
  if (Array.isArray(permission)) {
    return permission.length === 0 || permission.some((code) => hasPermission(code))
  }
  return hasPermission(permission)
}

function tabVisible(tab: AdminTab): boolean {
  if (!navVisible(tab.permission)) return false
  return (tab.permissionsAll ?? []).every((code) => hasPermission(code))
}

/**
 * 设计稿 14 模块（工作台 / 商品 / 客户 / 业务员 / 采购 / 仓库 / 订单 / 配送员 / 财务 / 数据 / 店铺 / 营销 / 素材 / 设置）。
 * 有页签的模块按权限过滤页签；整模块无可见页签时隐藏。
 */
const visibleModules = computed<AdminModule[]>(() =>
  ADMIN_MODULES.map((module) => ({
    ...module,
    tabs: module.tabs.filter((tab) => tabVisible(tab)),
  })).filter(
    (module, index) => module.tabs.length > 0 || ADMIN_MODULES[index]?.tabs.length === 0,
  ),
)

/** 段间分隔线按可见模块的 segment 变化生成，避免受限权限下分隔线漂移。 */
const visibleModulesWithSep = computed(() =>
  visibleModules.value.map((module, index) => ({
    module,
    showSeparator: index > 0 && module.segment > visibleModules.value[index - 1]!.segment,
  })),
)

const activeNav = computed(() => resolveActiveNav(route))

const avatarText = computed(() => (groupName.value || state.me?.identity_code || '青').slice(0, 1))

function onSelectModule(module: AdminModule): void {
  const tab = firstVisibleTab(module.tabs, tabVisible)
  if (!tab) return
  const target = tab.query ? { path: tab.path, query: tab.query } : { path: tab.path }
  if (route.fullPath === router.resolve(target).fullPath) return
  void router.push(target)
}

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
      <div class="brand">
        <svg class="brand-mark" width="34" height="36" viewBox="0 0 36 36" aria-hidden="true">
          <path fill="var(--color-logo-primary)" d="M2 11L18 2l16 9-16 9zM2 15l14 8v12L2 27z" />
          <path fill="var(--color-logo-secondary)" d="M20 23l14-8v12l-14 8z" />
          <path fill="var(--color-logo-tertiary)" d="M2 11l16-9 6 3-16 9z" />
        </svg>
        <span class="brand-name">青屿订货</span>
      </div>
      <nav class="nav" aria-label="主导航">
        <template v-for="entry in visibleModulesWithSep" :key="entry.module.key">
          <hr v-if="entry.showSeparator" class="nav-sep" role="separator" />
          <button
            type="button"
            class="nav-item"
            :class="{
              'is-active': activeNav.moduleKey === entry.module.key,
              'is-disabled': entry.module.tabs.length === 0,
            }"
            :disabled="entry.module.tabs.length === 0"
            :aria-current="activeNav.moduleKey === entry.module.key ? 'page' : undefined"
            :title="entry.module.tabs.length === 0 ? '该模块暂未上线' : undefined"
            @click="onSelectModule(entry.module)"
          >
            <NavIcon :name="entry.module.key" :size="19" class="nav-icon" />
            <span class="nav-label">{{ entry.module.key }}</span>
            <span v-if="entry.module.tabs.length === 0" class="nav-soon">未上线</span>
            <NavIcon
              v-else-if="entry.module.key !== '工作台'"
              name="more"
              :size="13"
              class="nav-chevron"
            />
          </button>
        </template>
      </nav>
    </el-aside>

    <el-container class="workspace">
      <el-header height="var(--layout-topbar-height)" class="header">
        <nav class="breadcrumb" aria-label="面包屑">
          <span class="crumb-root">青屿订货</span>
          <span class="crumb-sep" aria-hidden="true">/</span>
          <template v-if="activeNav.moduleKey">
            <span class="crumb-module">{{ activeNav.moduleKey }}</span>
          </template>
          <span class="crumb-current">{{ activeNav.pageTitle }}</span>
        </nav>
        <span class="spacer" />
        <div class="meta">
          <span class="avatar" aria-hidden="true">{{ avatarText }}</span>
          <span class="group">{{ groupName }}</span>
          <span class="identity">{{ state.me?.identity_code ?? '' }}</span>
        </div>
        <span class="meta-sep" aria-hidden="true" />
        <el-button link type="primary" @click="onSignOut">退出登录</el-button>
      </el-header>
      <el-main class="main">
        <ModuleTabs />
        <RouterView />
      </el-main>
    </el-container>
  </el-container>
</template>

<style scoped>
.layout {
  height: 100%;
  min-width: 1300px;
  background: var(--color-bg-page);
}

.aside {
  display: flex;
  flex-direction: column;
  flex-shrink: 0;
  overflow: hidden;
  padding: 0;
  background: var(--color-bg-nav);
  color: var(--color-text-primary);
  border-right: 1px solid var(--color-border-default);
}

.brand {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-shrink: 0;
  height: 72px;
  box-sizing: border-box;
  padding: 0 22px;
  color: var(--color-text-primary);
  font-size: 21px;
  font-weight: 750;
  letter-spacing: 0.5px;
  line-height: 1;
  white-space: nowrap;
}

.brand-mark {
  flex-shrink: 0;
}

.nav {
  flex: 1;
  overflow-y: auto;
  padding: 6px 13px;
  scrollbar-width: thin;
}

.nav-item {
  display: flex;
  align-items: center;
  gap: 15px;
  width: 100%;
  height: clamp(39px, 4.85vh, 48px);
  padding: 0 16px;
  margin: 0 0 3px;
  border: 0;
  border-radius: 8px;
  background: transparent;
  color: var(--color-text-nav);
  font-family: inherit;
  font-size: 15px;
  line-height: 1.2;
  text-align: left;
  cursor: pointer;
}

.nav-item:hover,
.nav-item.is-active {
  background: var(--color-bg-nav-active);
  color: var(--color-text-nav-active);
  font-weight: 600;
}

.nav-item:focus-visible {
  outline: 2px solid var(--color-border-focus);
  outline-offset: -2px;
}

.nav-item.is-disabled {
  color: var(--color-text-disabled);
  cursor: default;
}

.nav-item.is-disabled:hover {
  background: transparent;
  color: var(--color-text-disabled);
  font-weight: 400;
}

.nav-icon {
  flex-shrink: 0;
}

.nav-label {
  flex: 1;
  min-width: 0;
  white-space: nowrap;
}

.nav-chevron {
  flex-shrink: 0;
  opacity: 0.65;
}

.nav-soon {
  flex-shrink: 0;
  font-size: 11px;
  font-weight: 400;
  color: var(--color-text-disabled);
}

.nav-sep {
  margin: 12px;
  border: 0;
  border-top: 1px solid var(--color-border-default);
}

.workspace {
  min-width: 0;
}

.header {
  display: flex;
  align-items: center;
  gap: 18px;
  height: var(--layout-topbar-height);
  padding: 0 28px;
  background: var(--color-bg-container);
  border-bottom: 1px solid var(--color-border-default);
  font-size: var(--font-body-size);
  line-height: var(--font-body-line-height);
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
  font-weight: var(--font-weight-semibold);
  line-height: var(--font-body-line-height);
  white-space: nowrap;
}

.crumb-sep {
  color: var(--color-text-breadcrumb-sep);
}

.crumb-module {
  color: var(--color-text-tertiary);
  font-size: var(--font-body-size);
  line-height: var(--font-body-line-height);
  white-space: nowrap;
}

.crumb-current {
  color: var(--color-text-primary);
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
  gap: 10px;
  min-width: 0;
}

.avatar {
  display: inline-grid;
  place-items: center;
  flex-shrink: 0;
  width: 34px;
  height: 34px;
  border-radius: 50%;
  background: var(--color-bg-avatar);
  color: var(--color-text-avatar);
  font-size: var(--font-body-size);
  font-weight: var(--font-weight-semibold);
}

.group {
  font-size: var(--font-body-strong-size);
  font-weight: var(--font-body-strong-weight);
  line-height: var(--font-body-strong-line-height);
  color: var(--color-text-primary);
  white-space: nowrap;
}

.identity {
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
  color: var(--color-text-tertiary);
  white-space: nowrap;
}

.meta-sep {
  height: 22px;
  border-right: 1px solid var(--color-border-default);
}

.main {
  width: 100%;
  max-width: 1920px;
  margin: 0 auto;
  padding: 23px 26px 40px;
  background: var(--color-bg-page);
  box-sizing: border-box;
}
</style>
