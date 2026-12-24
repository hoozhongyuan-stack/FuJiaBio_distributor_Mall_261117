<script setup lang="ts">
/**
 * 客户模块容器（设计稿 4 页中的 3 页）：客户管理 / 注册审核 / 客户等级。
 * 页内页签以 `route.query.tab` 为单一来源；客户专属价放在客户详情弹窗的「一客一价」页签内。
 */
import { useQueryTab } from '@/composables/useQueryTab'
import CustomerLevelsView from './CustomerLevelsView.vue'
import CustomerListView from './CustomerListView.vue'
import RegistrationReviewView from './RegistrationReviewView.vue'

const TABS = ['list', 'review', 'levels'] as const
const activeTab = useQueryTab<(typeof TABS)[number]>(TABS, 'list')
</script>

<template>
  <CustomerListView v-if="activeTab === 'list'" />
  <RegistrationReviewView v-else-if="activeTab === 'review'" />
  <CustomerLevelsView v-else />
</template>
