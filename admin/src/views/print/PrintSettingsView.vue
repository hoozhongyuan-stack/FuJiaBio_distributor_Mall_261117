<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { fetchPrintSettings, testPrintSettings, updatePrintSettings } from '@/api/documents'
import { ApiError } from '@/api/http'
import type { PrintSettings, PrintView } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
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
    <PageHeader title="打印设置与版式校准" description="保存后仅影响下一次打印，不回溯修改已打印版本" />

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">打印参数</span>
        <span class="blockhead__hint">抬头、联系电话、单页明细行数与页边距，保存后仅影响下一次打印</span>
      </div>

      <div v-if="loading" class="form-skeleton" role="status" aria-label="加载中">
        <div
          v-for="n in 6"
          :key="n"
          class="form-skeleton__item"
          :class="{ 'form-skeleton__item--wide': n === 5 }"
        >
          <span class="skeleton form-skeleton__label" />
          <span
            class="skeleton form-skeleton__control"
            :class="{
              'form-skeleton__control--area': n === 5,
              'form-skeleton__control--tag': n === 6,
            }"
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
        <el-form label-position="top" class="form">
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
          <el-form-item label="页脚说明" :error="fieldErrors.footer_note" class="form__item--wide">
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
        </el-form>

        <div class="form-actions">
          <el-button type="primary" :loading="saving" @click="save">保存设置</el-button>
          <el-button :loading="testing" @click="runTest">测试打印（生成样张）</el-button>
        </div>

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
  margin-left: 0;
  margin-top: 6px;
}

/* 配置页表单：label 13px 顶部对齐、控件 36、2 列 gap 16（长字段跨两列） */
.form {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 16px;
  padding: 4px 20px 0;
  --el-component-size: var(--control-height-lg);
}

.form :deep(.el-form-item) {
  margin-bottom: 0;
}

.form :deep(.el-form-item__label) {
  height: auto;
  margin-bottom: 6px;
  color: var(--color-text-secondary);
  font-size: 13px;
  line-height: 20px;
}

.form :deep(.el-input-number),
.form :deep(.el-select) {
  width: 100%;
}

.form__item--wide {
  grid-column: 1 / -1;
}

/* 表单底部操作区：右对齐、上分隔、padding-top 16（贴卡边时左右补 20） */
.form-actions {
  display: flex;
  justify-content: flex-end;
  gap: 12px;
  margin-top: 22px;
  padding: 16px 20px 0;
  border-top: 1px solid var(--color-border-subtle);
}

/* 加载骨架与内容同构：2 列 grid、gap 16、6 项（第 5 项跨两列），label 顶部、控件 36 */
.form-skeleton {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 16px;
  padding: 4px 20px 0;
}

.form-skeleton__item {
  display: flex;
  flex-direction: column;
}

.form-skeleton__item--wide {
  grid-column: 1 / -1;
}

.form-skeleton__label {
  display: block;
  width: 88px;
  height: 14px;
  margin-bottom: 12px;
}

.form-skeleton__control {
  display: block;
  width: 100%;
  height: 36px;
  border-radius: var(--radius-input);
}

/* 页脚说明 textarea（rows=2 + 字数统计）实测 72px，骨架同高，慢网到内容不跳 */
.form-skeleton__control--area {
  height: 72px;
}

.form-skeleton__control--tag {
  width: 72px;
  height: 24px;
}

.error-body {
  display: flex;
  gap: 12px;
  font-size: var(--font-caption-size);
}

.calibration {
  padding: 0 20px 20px;
}

.calibration-head {
  display: flex;
  align-items: baseline;
  gap: 12px;
  margin-bottom: 12px;
}
</style>
