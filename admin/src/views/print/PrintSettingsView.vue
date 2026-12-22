<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { fetchPrintSettings, testPrintSettings, updatePrintSettings } from '@/api/documents'
import { ApiError } from '@/api/http'
import type { PrintSettings, PrintView } from '@/api/types'
import PrintPreview from '@/components/print/PrintPreview.vue'
import {
  PRINT_SETTINGS_SAVED_TEXT,
  describeSettingsSaveError,
  emptyPrintSettings,
} from './printSettings'

const form = reactive<PrintSettings>(emptyPrintSettings())
const loading = ref(false)
const saving = ref(false)
const testing = ref(false)
const error = ref<ApiError | null>(null)
const sample = ref<PrintView | null>(null)
const fieldErrors = reactive<Record<string, string>>({})

function clearFieldErrors(): void {
  for (const key of Object.keys(fieldErrors)) delete fieldErrors[key]
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  try {
    const settings = await fetchPrintSettings()
    Object.assign(form, settings)
  } catch (caught) {
    if (caught instanceof ApiError) {
      error.value = caught
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

async function save(): Promise<void> {
  clearFieldErrors()
  saving.value = true
  try {
    const updated = await updatePrintSettings({ ...form, paper_size: 'A4' })
    Object.assign(form, updated)
    ElMessage.success(PRINT_SETTINGS_SAVED_TEXT)
  } catch (caught) {
    const outcome = describeSettingsSaveError(caught)
    if (outcome.kind === 'validation') {
      for (const [field, reason] of Object.entries(outcome.fields)) {
        fieldErrors[field] = reason
      }
      ElMessage.warning(outcome.message)
      return
    }
    ElMessage.error(outcome.message)
  } finally {
    saving.value = false
  }
}

async function runTest(): Promise<void> {
  testing.value = true
  try {
    sample.value = await testPrintSettings()
    ElMessage.success('已生成校准样张（不绑定订单，不落打印任务）')
  } catch (caught) {
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    testing.value = false
  }
}

onMounted(load)
</script>

<template>
  <div class="print-settings">
    <div class="page-head">
      <div>
        <h1 class="page-title">打印设置与版式校准</h1>
        <p class="page-desc">保存后仅影响下一次打印，不回溯修改已打印版本</p>
      </div>
    </div>

    <el-card shadow="never" class="card">
      <div v-if="loading" class="form-skeleton" role="status" aria-label="加载中">
        <div v-for="n in 5" :key="n" class="form-skeleton__row">
          <span class="skeleton form-skeleton__label" />
          <span
            class="skeleton form-skeleton__control"
            :class="{ 'form-skeleton__control--area': n === 5 }"
          />
        </div>
      </div>

      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error.message">
        <div class="error-body">
          <span>{{ error.code }}</span>
          <span v-if="error.requestId">request_id：{{ error.requestId }}</span>
        </div>
      </el-alert>

      <template v-else>
        <el-form label-width="140px" class="form">
          <el-form-item label="抬头名称" required :error="fieldErrors.shop_name">
            <el-input v-model="form.shop_name" maxlength="60" placeholder="门店/公司抬头" />
          </el-form-item>
          <el-form-item label="联系电话" required :error="fieldErrors.shop_phone">
            <el-input v-model="form.shop_phone" maxlength="30" placeholder="抬头联系电话" />
          </el-form-item>
          <el-form-item label="单页明细行数" required :error="fieldErrors.lines_per_page">
            <el-input-number v-model="form.lines_per_page" :min="1" :max="40" />
            <span class="hint inline">1–40 行，超出分页并标注「续页，不单独收款」</span>
          </el-form-item>
          <el-form-item label="页边距（mm）" required :error="fieldErrors.margin_mm">
            <el-input-number v-model="form.margin_mm" :min="0" :max="30" />
            <span class="hint inline">0–30 mm，用于版式校准，避免撕纸线切断正文</span>
          </el-form-item>
          <el-form-item label="页脚说明" :error="fieldErrors.footer_note">
            <el-input
              v-model="form.footer_note"
              type="textarea"
              :rows="2"
              maxlength="200"
              show-word-limit
              placeholder="空串表示不打印"
            />
          </el-form-item>
          <el-form-item label="纸型">
            <el-tag type="info" size="small" disable-transitions>{{ form.paper_size }}（只读）</el-tag>
          </el-form-item>
          <el-form-item>
            <el-button type="primary" :loading="saving" @click="save">保存设置</el-button>
            <el-button :loading="testing" @click="runTest">测试打印（生成样张）</el-button>
          </el-form-item>
        </el-form>

        <el-divider />

        <div class="calibration">
          <div class="calibration-head">
            <strong>版式校准样张</strong>
            <span class="hint">样张不绑定订单、不落 `print_jobs`、不推进任何订单状态</span>
          </div>
          <PrintPreview v-if="sample" :view="sample" />
          <el-empty v-else>
            <template #description>
              <p>还没有校准样张</p>
              <p class="el-empty__desc">点击「测试打印」生成一份不绑定订单的样张</p>
            </template>
            <el-button type="primary" :loading="testing" @click="runTest">测试打印</el-button>
          </el-empty>
        </div>
      </template>
    </el-card>
  </div>
</template>

<style scoped>
.print-settings {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.hint {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.hint.inline {
  margin-left: 12px;
}

.form {
  max-width: 720px;
}

.form :deep(.el-form-item) {
  margin-bottom: 16px;
}

.form-skeleton {
  display: flex;
  flex-direction: column;
  gap: 16px;
  max-width: 720px;
}

.form-skeleton__row {
  display: grid;
  grid-template-columns: 140px minmax(0, 1fr);
  gap: 12px;
  align-items: center;
  min-height: 36px;
}

.form-skeleton__label {
  display: block;
  justify-self: end;
  width: 72%;
  height: 14px;
}

.form-skeleton__control {
  display: block;
  width: 100%;
  height: 36px;
  border-radius: var(--radius-input);
}

.form-skeleton__control--area {
  height: 60px;
}

.error-body {
  display: flex;
  gap: 12px;
  font-size: var(--font-caption-size);
}

.calibration-head {
  display: flex;
  align-items: baseline;
  gap: 12px;
  margin-bottom: 12px;
}
</style>
