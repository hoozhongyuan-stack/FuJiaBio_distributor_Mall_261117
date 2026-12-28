<script setup lang="ts">
/**
 * 页面加载失败态：主文案 + 辅助说明 + 重新加载 + 技术详情折叠。
 *
 * 技术细节（错误码 / 请求号 / 服务端说明）只放进折叠区，不拼在主文案里。
 */
import { computed } from 'vue'

import type { ApiError } from '@/api/http'
import { humanizeReason } from '@/utils/errors'

const props = withDefaults(
  defineProps<{
    title: string
    error: ApiError
    helper?: string
    retryText?: string
  }>(),
  {
    helper: '请检查网络连接后重试；如仍失败，请展开技术详情并联系管理员。',
    retryText: '重新加载',
  },
)

const emit = defineEmits<{ retry: [] }>()

const serverNote = computed(() => humanizeReason(props.error.message))
</script>

<template>
  <div class="error-state" role="alert" data-test="error-state">
    <el-alert type="error" :closable="false" show-icon :title="title">
      <p class="error-helper">{{ helper }}</p>
    </el-alert>
    <div class="error-actions">
      <el-button type="primary" data-test="error-retry" @click="emit('retry')">
        {{ retryText }}
      </el-button>
    </div>
    <details class="error-details" data-test="error-details">
      <summary>技术详情</summary>
      <div class="error-detail-line">
        错误码：<span class="mono">{{ error.code }}</span>
      </div>
      <div v-if="error.requestId" class="error-detail-line">
        请求号：<span class="mono">{{ error.requestId }}</span>
      </div>
      <div v-if="serverNote" class="error-detail-line">服务端说明：{{ serverNote }}</div>
    </details>
  </div>
</template>

<style scoped>
.error-state {
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
}

.error-helper {
  margin: var(--space-1) 0 0;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.error-actions {
  display: flex;
  gap: var(--space-2);
}

.error-details {
  padding: var(--space-2) var(--space-3);
  border: 1px solid var(--color-border-subtle);
  border-radius: var(--radius-tag);
  background: var(--color-bg-subtle);
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.error-details summary {
  cursor: pointer;
  color: var(--color-text-secondary);
  font-weight: var(--font-weight-medium);
}

.error-detail-line {
  margin-top: var(--space-1);
  word-break: break-all;
}
</style>
