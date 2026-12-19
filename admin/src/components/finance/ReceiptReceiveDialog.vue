<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import { receivePaperReceipt } from '@/api/finance'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { PaperReceiptPage } from '@/api/types'
import { copyKindLabel } from '@/utils/status'

/** 登记某一联某页回单交回：仅 `pending → received`，重复登记不覆盖已收时间。 */
const props = defineProps<{ modelValue: boolean; page: PaperReceiptPage | null }>()
const emit = defineEmits<{
  'update:modelValue': [value: boolean]
  updated: []
  conflict: [message: string]
}>()

const archivedLocation = ref('')
const remark = ref('')
const submitting = ref(false)

const visible = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

watch(
  () => props.modelValue,
  (open) => {
    if (open) {
      archivedLocation.value = ''
      remark.value = ''
    }
  },
)

async function submit(): Promise<void> {
  if (!props.page) return
  submitting.value = true
  try {
    await receivePaperReceipt(
      props.page.receipt_id,
      {
        archived_location: archivedLocation.value.trim() || null,
        remark: remark.value.trim() || null,
      },
      newIdempotencyKey('receipt-receive'),
    )
    ElMessage.success('回单已登记交回')
    visible.value = false
    emit('updated')
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 409) {
        visible.value = false
        emit('conflict', `状态已变为「${caught.currentStatus ?? '未知'}」，已刷新`)
        return
      }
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
  <el-dialog v-model="visible" title="登记回单交回" width="440px">
    <template v-if="props.page">
      <el-form label-width="100px">
        <el-form-item label="联次页码">
          <span>{{ copyKindLabel(props.page.copy_kind) }} 第 {{ props.page.page_no }} 页</span>
        </el-form-item>
        <el-form-item label="当前状态">
          <span>{{ props.page.status === 'pending' ? '待交回' : props.page.status === 'received' ? '已交回' : '缺联' }}</span>
        </el-form-item>
        <el-form-item label="归档位置">
          <el-input v-model="archivedLocation" placeholder="例如：档案柜 A-3" />
        </el-form-item>
        <el-form-item label="备注">
          <el-input v-model="remark" type="textarea" :rows="2" maxlength="200" />
        </el-form-item>
      </el-form>
    </template>
    <template #footer>
      <el-button @click="visible = false">取消</el-button>
      <el-button type="primary" :loading="submitting" @click="submit">确认交回</el-button>
    </template>
  </el-dialog>
</template>
