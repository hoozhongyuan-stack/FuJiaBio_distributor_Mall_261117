<script setup lang="ts">
import { computed } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import { ADMIN_MODULES, resolveActiveNav } from '@/layouts/adminNav'
import type { AdminPage } from '@/layouts/adminNav'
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

const visiblePages = computed<AdminPage[]>(() => {
  const module = ADMIN_MODULES.find((item) => item.key === activeNav.value.moduleKey)
  if (!module) return []
  const pages = module.pages.filter((page) => navVisible(page.permission))
  // 详情页 / 无权访问等非页签页面不显示模块页签行。
  return pages.some((page) => page.key === activeNav.value.pageKey) ? pages : []
})

const activeKey = computed(() => activeNav.value.pageKey)

function onTabChange(name: string | number): void {
  const page = visiblePages.value.find((item) => item.key === name)
  if (!page) return
  void router.push(page.query ? { path: page.path, query: page.query } : { path: page.path })
}
</script>

<template>
  <div v-if="visiblePages.length" class="module-tabs">
    <el-tabs :model-value="activeKey" @tab-change="onTabChange">
      <el-tab-pane
        v-for="page in visiblePages"
        :key="page.key"
        :label="page.label"
        :name="page.key"
      />
    </el-tabs>
  </div>
</template>

<style scoped>
.module-tabs :deep(.el-tabs__content) {
  display: none;
}
</style>
