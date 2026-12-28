<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import { confirmCollection } from '@/api/finance'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { CashCollectionSummary } from '@/api/types'
import { formatCent, yuanToFen } from '@/utils/money'

/** 登记代收交款：金额累加且不得超过待上交；全额置 cleared。 */
const props = defineProps<{ modelValue: boolean; collection: CashCollectionSummary | null }>()
const emit = defineEmits<{
  'update:modelValue': [value: boolean]
  updated: []
}>()

const amountYuan = ref('')
const voucherFileId = ref('')
const submitting = ref(false)
const inlineError = ref('')

const visible = computed({
  get: () => props.modelValue,
  set: (value: boolean) => emit('update:modelValue', value),
})

watch(
  () => props.modelValue,
  (open) => {
    if (open) {
      amountYuan.value = props.collection ? formatCent(props.collection.outstanding_cent) : ''
      voucherFileId.value = ''
      inlineError.value = ''
    }
  },
)

async function submit(): Promise<void> {
  if (!props.collection) return
  inlineError.value = ''
  let amountCent = 0
  try {
    amountCent = yuanToFen(amountYuan.value)
  } catch {
    inlineError.value = '金额格式不正确，最多两位小数'
    return
  }
  if (amountCent <= 0) {
    inlineError.value = '交款金额必须大于 0'
    return
  }
  if (amountCent > props.collection.outstanding_cent) {
    inlineError.value = `超过应收，最多 ${formatCent(props.collection.outstanding_cent)} 元`
    return
  }
  let voucherId: number | null = null
  if (voucherFileId.value.trim()) {
    voucherId = Number(voucherFileId.value.trim())
    if (!Number.isInteger(voucherId) || voucherId <= 0) {
      inlineError.value = '凭证文件 id 必须为正整数'
      return
    }
  }
  submitting.value = true
  try {
    await confirmCollection(
      props.collection.task_no,
      amountCent,
      voucherId,
      newIdempotencyKey('collection-confirm'),
    )
    ElMessage.success('交款已登记')
    visible.value = false
    emit('updated')
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 422 && caught.code === 'COLLECTION_EXCEEDS_RECEIVABLE') {
        inlineError.value = `超过应收，最多 ${formatCent(props.collection.outstanding_cent)} 元`
        return
      }
      if (caught.status === 409) {
        ElMessage.warning(`状态已变为「${caught.currentStatus ?? '未知'}」，已刷新`)
        visible.value = false
        emit('updated')
        return
      }
      inlineError.value = `${caught.message}（${caught.code}）`
      return
    }
    throw caught
  } finally {
    submitting.value = false
  }
}
</script>

<template>
  <el-dialog v-model="visible" title="登记交款" width="480px">
    <template v-if="props.collection">
      <el-descriptions :column="2" border size="small" class="summary">
        <el-descriptions-item label="任务号">{{ props.collection.task_no }}</el-descriptions-item>
        <el-descriptions-item label="订单号">{{ props.collection.order_no }}</el-descriptions-item>
        <el-descriptions-item label="原应收">
          {{ formatCent(props.collection.receivable_cent) }} 元
        </el-descriptions-item>
        <el-descriptions-item label="已确认上交">
          {{ formatCent(props.collection.confirmed_cent) }} 元
        </el-descriptions-item>
        <el-descriptions-item label="待上交" :span="2">
          <strong>{{ formatCent(props.collection.outstanding_cent) }} 元</strong>
        </el-descriptions-item>
      </el-descriptions>

      <el-form label-width="100px">
        <el-form-item label="本次交款（元）" required>
          <el-input v-model="amountYuan" placeholder="不超过待上交金额" />
        </el-form-item>
        <el-form-item label="凭证文件 id">
          <el-input v-model="voucherFileId" placeholder="可选" />
        </el-form-item>
      </el-form>
      <el-alert v-if="inlineError" type="error" :closable="false" show-icon :title="inlineError" />
    </template>
    <template #footer>
      <el-button @click="visible = false">取消</el-button>
      <el-button type="primary" :loading="submitting" @click="submit">确认交款</el-button>
    </template>
  </el-dialog>
</template>

<style scoped>
.summary {
  margin-bottom: 12px;
}
</style>
