<script setup lang="ts">
import { computed } from 'vue'

import { taskStatusLabel, taskStatusType } from '@/utils/status'

/** 配送任务状态标签：只映射后端枚举。 */
const props = defineProps<{ status: string }>()

const label = computed(() => taskStatusLabel(props.status))
const type = computed(() => taskStatusType(props.status))
</script>

<template>
  <el-tag :type="type" size="small" disable-transitions>{{ label }}</el-tag>
</template>
