<script setup lang="ts">
import { computed } from 'vue'

import { formatCent } from '@/utils/money'

/**
 * 金额单元格：分 → 元只在这里发生，模板里不做除法。
 * `null` 表示后端未返回（无价格可见性），显示「—」而不是 0。
 */
const props = defineProps<{ cent: number | null | undefined; suffix?: string }>()

const text = computed(() => (props.cent === null || props.cent === undefined ? '—' : formatCent(props.cent)))
</script>

<template>
  <span class="amount">{{ text }}<span v-if="cent !== null && cent !== undefined && suffix" class="suffix">{{ suffix }}</span></span>
</template>

<style scoped>
.amount {
  font-variant-numeric: tabular-nums;
}

.suffix {
  margin-left: 2px;
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
}
</style>
