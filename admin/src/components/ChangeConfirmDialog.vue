<script setup lang="ts">
/**
 * 写动作二次确认弹窗：逐项列出「变更项 old → new」。
 *
 * 统一承载所有写动作的确认留痕；支付段当前密码等额外输入通过默认插槽放进来。
 */
import type { ChangeItem } from '@/utils/changes'

const props = withDefaults(
  defineProps<{
    modelValue: boolean
    title: string
    changes: ChangeItem[]
    confirmText?: string
    confirmType?: 'primary' | 'danger' | 'warning'
    loading?: boolean
    error?: string
    errorDetail?: string
    note?: string
    width?: string
  }>(),
  {
    confirmText: '确认提交',
    confirmType: 'primary',
    loading: false,
    error: '',
    errorDetail: '',
    note: '',
    width: '600px',
  },
)

const emit = defineEmits<{
  'update:modelValue': [value: boolean]
  confirm: []
}>()

function close(): void {
  if (props.loading) return
  emit('update:modelValue', false)
}

function confirm(): void {
  if (props.loading) return
  emit('confirm')
}
</script>

<template>
  <el-dialog
    :model-value="modelValue"
    :title="title"
    :width="width"
    :close-on-click-modal="!loading"
    @update:model-value="emit('update:modelValue', $event)"
  >
    <div class="change-confirm">
      <div class="change-list" data-test="change-list">
        <div v-for="(item, index) in changes" :key="`${item.label}-${index}`" class="change-row" data-test="change-row">
          <span class="change-label">{{ item.label }}</span>
          <span class="change-old" data-test="change-old">{{ item.oldValue || '—' }}</span>
          <span class="change-arrow" aria-hidden="true">→</span>
          <span class="change-new" data-test="change-new">{{ item.newValue || '—' }}</span>
        </div>
      </div>
      <p v-if="note" class="change-note" data-test="change-note">{{ note }}</p>
      <slot />
      <el-alert
        v-if="error"
        type="error"
        :closable="false"
        show-icon
        :title="error"
        class="change-error"
        data-test="change-error"
      />
      <p v-if="errorDetail" class="change-error-detail" data-test="change-error-detail">
        {{ errorDetail }}
      </p>
    </div>
    <template #footer>
      <el-button :disabled="loading" @click="close">取消</el-button>
      <el-button :type="confirmType" :loading="loading" data-test="change-confirm" @click="confirm">
        {{ confirmText }}
      </el-button>
    </template>
  </el-dialog>
</template>

<style scoped>
.change-confirm {
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
}

.change-list {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  max-height: 360px;
  overflow-y: auto;
}

.change-row {
  display: grid;
  grid-template-columns: minmax(96px, 140px) minmax(0, 1fr) 20px minmax(0, 1fr);
  align-items: start;
  gap: var(--space-2);
  padding: var(--space-2) var(--space-3);
  border: 1px solid var(--color-border-subtle);
  border-radius: var(--radius-tag);
  background: var(--color-bg-subtle);
  font-size: var(--font-table-size);
  line-height: var(--font-table-line-height);
}

.change-label {
  color: var(--color-text-secondary);
  font-weight: var(--font-weight-medium);
}

.change-old {
  color: var(--color-text-tertiary);
  word-break: break-all;
}

.change-arrow {
  color: var(--color-text-tertiary);
  text-align: center;
}

.change-new {
  color: var(--color-text-primary);
  font-weight: var(--font-weight-medium);
  word-break: break-all;
}

.change-note {
  margin: 0;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.change-error {
  margin-top: var(--space-1);
}

.change-error-detail {
  margin: 0;
  color: var(--color-text-tertiary);
  font-family: var(--font-family-mono);
  font-size: var(--font-mono-size);
  line-height: var(--font-mono-line-height);
  word-break: break-all;
}
</style>
