<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import { ADMIN_MODULES, resolveActiveNav } from '@/layouts/adminNav'
import type { AdminTab } from '@/layouts/adminNav'
import { hasPermission } from '@/stores/session'
import {
  DEFAULT_MORE_WIDTH_PX,
  computeVisibleTabCount,
  moreTriggerText,
} from './tabOverflow'

const route = useRoute()
const router = useRouter()

const rootRef = ref<HTMLElement | null>(null)
const measureRef = ref<HTMLElement | null>(null)
/** 当前宽度下可完整展示的页签数量；null 表示无宽度信息时全部展示（测试/首帧）。 */
const shownCount = ref<number | null>(null)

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

const renderedTabs = computed<AdminTab[]>(() => {
  if (shownCount.value === null || shownCount.value >= visibleTabs.value.length) {
    return visibleTabs.value
  }
  return visibleTabs.value.slice(0, Math.max(1, shownCount.value))
})

const overflowTabs = computed<AdminTab[]>(() => {
  if (renderedTabs.value.length >= visibleTabs.value.length) return []
  return visibleTabs.value.slice(renderedTabs.value.length)
})

const activeOverflowTab = computed<AdminTab | null>(() =>
  overflowTabs.value.find((tab) => tab.key === activeKey.value) ?? null,
)

const moreLabel = computed(() => moreTriggerText(overflowTabs.value.length))
const moreAriaLabel = computed(() =>
  activeOverflowTab.value
    ? `更多页签（当前：${activeOverflowTab.value.label}）`
    : `更多页签（${overflowTabs.value.length} 个）`,
)

function recomputeShownCount(): void {
  const root = rootRef.value
  const measure = measureRef.value
  if (!root || !measure) {
    shownCount.value = null
    return
  }
  const available = root.clientWidth
  if (!available || available <= 0) {
    shownCount.value = null
    return
  }
  const tabs = visibleTabs.value
  if (tabs.length <= 1) {
    shownCount.value = tabs.length
    return
  }
  const items = [...measure.querySelectorAll<HTMLElement>('[data-measure-tab]')]
  if (items.length !== tabs.length) {
    shownCount.value = null
    return
  }
  // 与主题 .el-tabs__item 对齐：span 已含左右 2px 内边距；间距 24px 由纯函数按末项无右间距处理
  const widths = items.map((item) => item.getBoundingClientRect().width)
  const moreMeasure = measure.querySelector<HTMLElement>('[data-measure-more]')
  const measuredMore = moreMeasure?.getBoundingClientRect().width ?? 0
  const moreWidth = measuredMore > 0 ? measuredMore : DEFAULT_MORE_WIDTH_PX
  shownCount.value = computeVisibleTabCount(widths, available, moreWidth)
}

async function fitTabs(): Promise<void> {
  recomputeShownCount()
  await nextTick()
  // 实测兜底：若原生 tabs 导航仍超出可视区，再逐级收进「更多」
  const scroll = rootRef.value?.querySelector<HTMLElement>('.el-tabs__nav-scroll')
  const nav = rootRef.value?.querySelector<HTMLElement>('.el-tabs__nav')
  if (!scroll || !nav || scroll.clientWidth <= 0) return
  let current = shownCount.value ?? visibleTabs.value.length
  let guard = 0
  while (
    nav.scrollWidth > scroll.clientWidth + 2 &&
    current > 1 &&
    guard < visibleTabs.value.length
  ) {
    current -= 1
    shownCount.value = current
    await nextTick()
    guard += 1
  }
}

function onTabChange(name: string | number): void {
  const tab = visibleTabs.value.find((item) => item.key === name)
  if (!tab) return
  void router.push(tab.query ? { path: tab.path, query: tab.query } : { path: tab.path })
}

function onResize(): void {
  void fitTabs()
}

onMounted(() => {
  void fitTabs()
  window.addEventListener('resize', onResize)
})

onBeforeUnmount(() => {
  window.removeEventListener('resize', onResize)
})

watch(
  () => [visibleTabs.value.map((tab) => tab.key).join(','), activeKey.value, route.fullPath],
  () => {
    void fitTabs()
  },
)
</script>

<template>
  <div v-if="visibleTabs.length" ref="rootRef" class="module-tabs">
    <div ref="measureRef" class="module-tabs__measure" aria-hidden="true">
      <span
        v-for="tab in visibleTabs"
        :key="`measure-${tab.key}`"
        class="module-tabs__measure-item"
        data-measure-tab
      >
        {{ tab.label }}
      </span>
      <el-button size="small" class="module-tabs__more-measure" data-measure-more>
        {{ moreTriggerText(visibleTabs.length) }}
      </el-button>
    </div>
    <el-tabs :model-value="activeKey" class="module-tabs__tabs" @tab-change="onTabChange">
      <el-tab-pane
        v-for="tab in renderedTabs"
        :key="tab.key"
        :label="tab.label"
        :name="tab.key"
      >
        <span class="module-tab-placeholder" aria-hidden="true">{{ tab.label }}</span>
      </el-tab-pane>
    </el-tabs>
    <el-dropdown
      v-if="overflowTabs.length > 0"
      trigger="click"
      popper-class="module-tabs__more-popper"
      class="module-tabs__more"
      @command="onTabChange"
    >
      <el-button
        size="small"
        class="module-tabs__more-button"
        :aria-label="moreAriaLabel"
        data-test="module-tabs-more"
      >
        <span>{{ moreLabel }}</span>
        <span
          v-if="activeOverflowTab"
          class="module-tabs__more-current"
          data-test="module-tabs-more-current"
        >
          · {{ activeOverflowTab.label }}
        </span>
      </el-button>
      <template #dropdown>
        <el-dropdown-menu>
          <el-dropdown-item
            v-for="tab in overflowTabs"
            :key="tab.key"
            :command="tab.key"
            class="module-tabs__more-item"
            :class="{ 'is-current': tab.key === activeKey }"
            :aria-current="tab.key === activeKey ? 'page' : undefined"
            :data-test="`module-tabs-more-item-${tab.key}`"
          >
            <span class="module-tabs__more-check" aria-hidden="true">
              {{ tab.key === activeKey ? '✓' : '' }}
            </span>
            <span>{{ tab.label }}</span>
          </el-dropdown-item>
        </el-dropdown-menu>
      </template>
    </el-dropdown>
  </div>
</template>

<style scoped>
.module-tabs {
  position: relative;
  display: flex;
  align-items: flex-end;
  gap: var(--space-2);
}

.module-tabs__tabs {
  /* 按内容宽度收缩，让「更多」按钮紧跟末签，而不是被 flex:1 推到最右 */
  flex: 0 1 auto;
  min-width: 0;
}

.module-tabs__more {
  flex-shrink: 0;
  margin-bottom: var(--space-2);
}

.module-tabs__more-current {
  margin-left: var(--space-1);
  color: var(--color-text-secondary);
  font-weight: var(--font-weight-regular);
}

.module-tabs__more-check {
  display: inline-block;
  width: 14px;
  color: var(--color-action-primary-bg);
  font-weight: var(--font-weight-semibold);
}

.module-tabs__measure {
  position: absolute;
  top: 0;
  left: 0;
  display: flex;
  align-items: center;
  gap: var(--space-2);
  visibility: hidden;
  pointer-events: none;
  white-space: nowrap;
}

.module-tabs__measure-item {
  padding: 0 2px;
  font-size: var(--font-body-size);
  font-weight: var(--font-body-strong-weight);
  line-height: var(--font-body-line-height);
  white-space: nowrap;
}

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

:global(.module-tabs__more-popper .el-dropdown-menu__item.is-current) {
  color: var(--color-action-primary-bg);
  font-weight: var(--font-weight-semibold);
}
</style>
