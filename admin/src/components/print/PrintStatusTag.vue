<script setup lang="ts">
import { computed } from 'vue'

import { printStatusLabel, printStatusType } from '@/utils/status'

/** 打印轴状态标签：只映射后端枚举，前端不推断状态。 */
const props = defineProps<{ status: string | null | undefined }>()

const label = computed(() => (props.status ? printStatusLabel(props.status) : '未生成'))
const type = computed(() => (props.status ? printStatusType(props.status) : 'info'))
</script>

<template>
  <el-tag :type="type" size="small" disable-transitions>{{ label }}</el-tag>
</template>
