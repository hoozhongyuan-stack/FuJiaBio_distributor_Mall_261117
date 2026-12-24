<script setup lang="ts">
import { computed } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import { ADMIN_MODULES, resolveActiveNav } from '@/layouts/adminNav'
import type { AdminTab } from '@/layouts/adminNav'
import { hasPermission } from '@/stores/session'

const route = useRoute()
const router = useRouter()

function navVisible(permission: string | string[]): boolean {
  if (Array.isArray(permission)) {
    return permission.length === 0 || permission.some((code) => hasPermission(code))
  }
  return hasPermission(permission)
}

const activeNav = computed(() => resolveActiveNav(route))

const visibleTabs = computed<AdminTab[]>(() => {
  const module = ADMIN_MODULES.find((item) => item.key === activeNav.value.moduleKey)
  if (!module) return []
  const tabs = module.tabs.filter(
    (tab) =>
      navVisible(tab.permission) &&
      (tab.permissionsAll ?? []).every((code) => hasPermission(code)),
  )
  // 详情页 / 无权访问等非页签页面不显示模块页签行。
  return tabs.some((tab) => tab.key === activeNav.value.tabKey) ? tabs : []
})

const activeKey = computed(() => activeNav.value.tabKey)

function onTabChange(name: string | number): void {
  const tab = visibleTabs.value.find((item) => item.key === name)
  if (!tab) return
  void router.push(tab.query ? { path: tab.path, query: tab.query } : { path: tab.path })
}
</script>

<template>
  <div v-if="visibleTabs.length" class="module-tabs">
    <el-tabs :model-value="activeKey" @tab-change="onTabChange">
      <el-tab-pane
        v-for="tab in visibleTabs"
        :key="tab.key"
        :label="tab.label"
        :name="tab.key"
      >
        <span class="module-tab-placeholder" aria-hidden="true">{{ tab.label }}</span>
      </el-tab-pane>
    </el-tabs>
  </div>
</template>

<style scoped>
.module-tabs :deep(.el-tabs__content) {
  display: none;
}

.module-tab-placeholder {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip: rect(0 0 0 0);
  white-space: nowrap;
}
</style>
