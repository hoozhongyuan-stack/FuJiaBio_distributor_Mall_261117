<script setup lang="ts">
import { computed } from 'vue'
import { useRoute } from 'vue-router'

import OrderListView from './OrderListView.vue'
import PrintQueueView from '@/views/print/PrintQueueView.vue'

/**
 * `/orders` 入口：`?tab=to_print` 渲染待打印队列，其余渲染订单管理。
 * 两个页面各自读写 URL query（U23：返回保留筛选）。
 */
const route = useRoute()
const isPrintQueue = computed(() => route.query.tab === 'to_print')
</script>

<template>
  <PrintQueueView v-if="isPrintQueue" />
  <OrderListView v-else />
</template>
