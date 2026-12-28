<script setup lang="ts">
/**
 * 附件字段：上传（`POST /files`）后回填 id，或直接填已上传的 id；带鉴权下载（`GET /files/{id}`）。
 *
 * 上传授权项 `file.upload`、类型白名单与大小上限都由后端判定，这里只做前置提示。
 */
import { ref } from 'vue'
import { ElMessage } from 'element-plus'

import { newIdempotencyKey } from '@/api/http'
import { downloadAttachment, uploadAttachment } from '@/api/m4'
import { saveBlob } from '@/utils/download'
import { describeActionError } from '@/views/m4/common'

const props = defineProps<{ modelValue: string; placeholder?: string }>()
const emit = defineEmits<{ (event: 'update:modelValue', value: string): void }>()

const ALLOWED_MIMES = ['application/pdf', 'image/png', 'image/jpeg']
const ACCEPT = ALLOWED_MIMES.join(',')

const uploading = ref(false)
const downloading = ref(false)

function onInput(value: string): void {
  emit('update:modelValue', value)
}

async function onPick(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  if (!file) return
  if (!ALLOWED_MIMES.includes(file.type)) {
    ElMessage.warning('附件只支持 PDF / PNG / JPEG')
    input.value = ''
    return
  }
  uploading.value = true
  try {
    const created = await uploadAttachment(file, file.type, newIdempotencyKey('file-upload'))
    emit('update:modelValue', String(created.id))
    ElMessage.success(`附件已上传（id ${created.id}）`)
  } catch (caught) {
    ElMessage.warning(describeActionError(caught, '无附件上传权限').message)
  } finally {
    uploading.value = false
    input.value = ''
  }
}

async function download(): Promise<void> {
  const fileId = Number(props.modelValue)
  if (!Number.isInteger(fileId) || fileId <= 0) {
    ElMessage.warning('请先填写或上传附件 id')
    return
  }
  downloading.value = true
  try {
    const file = await downloadAttachment(fileId)
    saveBlob(file.blob, file.fileName)
  } catch (caught) {
    ElMessage.warning(describeActionError(caught, '无附件查看权限').message)
  } finally {
    downloading.value = false
  }
}
</script>

<template>
  <div class="attachment-field">
    <el-input
      :model-value="modelValue"
      :placeholder="placeholder ?? '附件 id（可上传后自动回填）'"
      clearable
      data-test="attachment-id"
      @update:model-value="onInput"
    />
    <input
      class="picker"
      type="file"
      :accept="ACCEPT"
      :disabled="uploading"
      data-test="attachment-file"
      @change="onPick"
    />
    <el-button
      v-if="modelValue"
      link
      type="primary"
      :loading="downloading"
      data-test="attachment-download"
      @click="download"
    >
      下载
    </el-button>
  </div>
</template>

<style scoped>
.attachment-field {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
}

.picker {
  max-width: 190px;
  font-size: 12px;
}
</style>
