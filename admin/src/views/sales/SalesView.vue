<script setup lang="ts">
/** 业务员只读页容器：拜访打卡 / 跟进记录（query.tab 驱动）。 */
import { useQueryTab } from '@/composables/useQueryTab'
import SalesFollowUpsView from './SalesFollowUpsView.vue'
import SalesVisitsView from './SalesVisitsView.vue'

const TABS = ['visits', 'follow-ups'] as const
const activeTab = useQueryTab<(typeof TABS)[number]>(TABS, 'visits')
</script>

<template>
  <SalesVisitsView v-if="activeTab === 'visits'" />
  <SalesFollowUpsView v-else />
</template>
