<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import { batchPrintJobs } from '@/api/documents'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { PrintJobBatchResult } from '@/api/types'
import { describeConflict } from '@/utils/errors'

/**
 * 批量打印对话框：服务端只生成打印任务（不产生物理出纸），
 * 完成后由父组件逐单调起浏览器打印窗口；已打印默认跳过，失败项单列。
 */
const props = defineProps<{ modelValue: boolean; orderNos: string[] }>()
const emit = defineEmits<{
  'update:modelValue': [value: boolean]
  done: [result: PrintJobBatchResult]
  conflict: [message: string]
}>()

const skipPrinted = ref(true)
const submitting = ref(false)
const result = ref<PrintJobBatchResult | null>(null)
const errorMessage = ref('')

const visible = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

watch(
  () => props.modelValue,
  (open) => {
    if (open) {
      result.value = null
      skipPrinted.value = true
      errorMessage.value = ''
    }
  },
)

const createdCount = computed(
  () => (result.value?.results ?? []).filter((item) => item.job_id !== null && !item.skipped).length,
)

async function submit(): Promise<void> {
  if (props.orderNos.length === 0) {
    ElMessage.warning('请先勾选需要打印的订单')
    return
  }
  submitting.value = true
  errorMessage.value = ''
  try {
    const data = await batchPrintJobs(
      props.orderNos,
      skipPrinted.value,
      newIdempotencyKey('print-batch'),
    )
    result.value = data
    emit('done', data)
    ElMessage.success(`已生成 ${createdCount.value} 个打印任务`)
  } catch (caught) {
    const conflict = describeConflict(caught)
    if (conflict) {
      errorMessage.value = conflict.message
      ElMessage.warning(`${conflict.message}，已刷新待打印队列`)
      emit('conflict', conflict.message)
      return
    }
    if (caught instanceof ApiError) {
      errorMessage.value = `${caught.message}（${caught.code}）`
      ElMessage.error(errorMessage.value)
      return
    }
    throw caught
  } finally {
    submitting.value = false
  }
}
</script>

<template>
  <el-dialog v-model="visible" title="批量打印" width="560px">
    <p class="hint">
      已勾选 <strong>{{ props.orderNos.length }}</strong> 单；服务端生成打印任务后逐单打开打印窗口。
    </p>
    <el-form label-width="110px">
      <el-form-item label="跳过已打印">
        <el-switch v-model="skipPrinted" />
        <span class="hint inline">已确认出纸的订单默认跳过</span>
      </el-form-item>
    </el-form>

    <el-alert
      v-if="errorMessage"
      type="warning"
      :closable="false"
      show-icon
      :title="errorMessage"
      class="result-table"
    />

    <el-table v-if="result" :data="result.results" border size="small" class="result-table">
      <el-table-column prop="order_no" label="订单号" width="170" />
      <el-table-column label="结果" width="120">
        <template #default="{ row }">
          <el-tag v-if="row.error" type="danger" size="small" disable-transitions>失败</el-tag>
          <el-tag v-else-if="row.skipped" type="info" size="small" disable-transitions>已跳过</el-tag>
          <el-tag v-else type="success" size="small" disable-transitions>已生成</el-tag>
        </template>
      </el-table-column>
      <el-table-column prop="job_id" label="任务 id" width="100" />
      <el-table-column prop="error" label="错误码" min-width="140" />
    </el-table>

    <template #footer>
      <el-button @click="visible = false">关闭</el-button>
      <el-button type="primary" :loading="submitting" @click="submit">生成打印任务</el-button>
    </template>
  </el-dialog>
</template>

<style scoped>
.hint {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  margin: 0 0 12px;
}

.hint.inline {
  margin-left: 8px;
}

.result-table {
  margin-top: 8px;
}
</style>
