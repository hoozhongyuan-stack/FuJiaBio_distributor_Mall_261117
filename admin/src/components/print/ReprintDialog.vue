<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import { createPrintJob } from '@/api/documents'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { PrintJob } from '@/api/types'
import { describeConflict } from '@/utils/errors'

/** 按页补打：生成新任务 `is_reprint=true`，必填原因，不升版次。 */
const props = defineProps<{ modelValue: boolean; noteNo: string; pageTotal?: number }>()
const emit = defineEmits<{
  'update:modelValue': [value: boolean]
  created: [job: PrintJob]
  conflict: [message: string]
}>()

const form = reactive({ reason: '', pages: 1 })
const submitting = ref(false)

const visible = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

watch(
  () => props.modelValue,
  (open) => {
    if (open) {
      form.reason = ''
      form.pages = props.pageTotal && props.pageTotal > 0 ? props.pageTotal : 1
    }
  },
)

async function submit(): Promise<void> {
  if (!form.reason.trim()) {
    ElMessage.warning('补打必须填写原因')
    return
  }
  if (form.pages < 1) {
    ElMessage.warning('补打页数必须大于 0')
    return
  }
  submitting.value = true
  try {
    const job = await createPrintJob(
      props.noteNo,
      { pages: form.pages, is_reprint: true, reprint_reason: form.reason.trim() },
      newIdempotencyKey('print-reprint'),
    )
    ElMessage.success('补打任务已生成')
    visible.value = false
    emit('created', job)
  } catch (caught) {
    const conflict = describeConflict(caught)
    if (conflict) {
      const prefix =
        caught instanceof ApiError && caught.code === 'PRINT_JOB_INFLIGHT'
          ? '该送货单已有进行中的打印任务；'
          : ''
      visible.value = false
      emit('conflict', `${prefix}${conflict.message}`)
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    submitting.value = false
  }
}
</script>

<template>
  <el-dialog v-model="visible" title="按页补打" width="460px">
    <el-form label-width="90px">
      <el-form-item label="送货单">
        <span>{{ props.noteNo }}</span>
      </el-form-item>
      <el-form-item label="补打页数">
        <el-input-number v-model="form.pages" :min="1" :max="props.pageTotal || 99" />
      </el-form-item>
      <el-form-item label="补打原因" required>
        <el-input
          v-model="form.reason"
          type="textarea"
          :rows="3"
          maxlength="200"
          show-word-limit
          placeholder="例如：卡纸、字迹不清"
        />
      </el-form-item>
    </el-form>
    <template #footer>
      <el-button @click="visible = false">取消</el-button>
      <el-button type="primary" :loading="submitting" @click="submit">生成补打任务</el-button>
    </template>
  </el-dialog>
</template>
