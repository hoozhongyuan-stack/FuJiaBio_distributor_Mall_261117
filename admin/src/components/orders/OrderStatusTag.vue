<script setup lang="ts">
import { computed } from 'vue'

import { customerStatusLabel, orderStatusLabel, orderStatusType } from '@/utils/status'

/**
 * 状态标签：主状态与客户侧派生状态分开显示，文案由后端枚举映射而来，
 * 前端不推断、不拼装（客户侧 5 态只认 `customer_status`）。
 */
const props = defineProps<{
  status: string
  kind?: 'main' | 'customer'
  codOverdue?: boolean
}>()

const label = computed(() =>
  props.kind === 'customer' ? customerStatusLabel(props.status) : orderStatusLabel(props.status),
)

const type = computed(() => (props.kind === 'customer' ? 'info' : orderStatusType(props.status)))
</script>

<template>
  <span class="status">
    <el-tag :type="type" size="small" disable-transitions>{{ label }}</el-tag>
    <el-tag v-if="codOverdue" type="danger" size="small" effect="plain" disable-transitions>
      COD 超期
    </el-tag>
  </span>
</template>

<style scoped>
.status {
  display: inline-flex;
  gap: 4px;
  align-items: center;
}
</style>
