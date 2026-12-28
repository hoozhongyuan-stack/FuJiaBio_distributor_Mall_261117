<script setup lang="ts">
/**
 * 小程序设置（B4/S7）：AppID 明文 + AppSecret 掩码 / 重新录入 / clear。
 *
 * 后端不会回明文凭据；写操作带 `Idempotency-Key` + `confirm=true` 并二次确认 old → new。
 */
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  fetchMiniprogramSettings,
  updateMiniprogramSettings,
} from '@/api/settings'
import type { MiniprogramSettings, UpdateMiniprogramPayload } from '@/api/settings'
import ChangeConfirmDialog from '@/components/ChangeConfirmDialog.vue'
import ErrorState from '@/components/ErrorState.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import type { ChangeItem } from '@/utils/changes'
import { errorSummary, humanizeReason, technicalDetail } from '@/utils/errors'
import { formatDateTime } from '@/views/customers/customers'
import {
  buildMiniprogramUpdate,
  miniprogramFormFrom,
} from './secrets'
import { secretStatusText } from './settings'

const settings = ref<MiniprogramSettings | null>(null)
const form = reactive({ appId: '', newSecret: '', clearSecret: false })
const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)
const fieldErrors = reactive<Record<string, string>>({})

const secretStatus = computed(() =>
  settings.value
    ? secretStatusText(settings.value.app_secret_configured, settings.value.app_secret_masked)
    : '未配置',
)
const secretUpdatedAt = computed(() => settings.value?.app_secret_updated_at ?? '')

function clearFieldErrors(): void {
  for (const key of Object.keys(fieldErrors)) delete fieldErrors[key]
}

function errorText(caught: ApiError): string {
  if (caught.status === 403) return '当前账号无权修改小程序设置，请联系管理员开通权限'
  return errorSummary(caught)
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  clearFieldErrors()
  try {
    const res = await fetchMiniprogramSettings()
    settings.value = res
    Object.assign(form, miniprogramFormFrom(res))
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) forbidden.value = true
      else error.value = caught
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

const confirmVisible = ref(false)
const confirmChanges = ref<ChangeItem[]>([])
const confirmError = ref('')
const confirmDetail = ref('')
const confirmSaving = ref(false)
const pendingPayload = ref<UpdateMiniprogramPayload | null>(null)

function submit(): void {
  clearFieldErrors()
  if (!settings.value) return
  const built = buildMiniprogramUpdate(settings.value, { ...form })
  if (Object.keys(built.errors).length > 0 || !built.payload) {
    Object.assign(fieldErrors, built.errors)
    if (built.errors.values) ElMessage.warning(built.errors.values)
    return
  }
  pendingPayload.value = built.payload
  confirmChanges.value = built.changes
  confirmError.value = ''
  confirmDetail.value = ''
  confirmVisible.value = true
}

async function confirmSave(): Promise<void> {
  const payload = pendingPayload.value
  if (!payload) return
  confirmSaving.value = true
  confirmError.value = ''
  confirmDetail.value = ''
  try {
    const res = await updateMiniprogramSettings(
      payload,
      newIdempotencyKey('settings-miniprogram'),
    )
    settings.value = res
    Object.assign(form, miniprogramFormFrom(res))
    confirmVisible.value = false
    ElMessage.success('小程序设置已保存（凭据只回掩码）')
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 422) {
        for (const item of caught.details) fieldErrors[item.field] = humanizeReason(item.reason)
      }
      confirmError.value = errorText(caught)
      confirmDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    confirmSaving.value = false
  }
}

onMounted(() => {
  void load()
})
</script>

<template>
  <div class="miniprogram-settings-view">
    <PageHeader title="小程序设置" description="小程序 AppID 与 AppSecret（服务端加密，只回掩码）" />

    <el-alert
      type="info"
      :closable="false"
      show-icon
      title="本页仅保存小程序配置与凭据掩码，不探测外部渠道连通性，也不涉及支付联调。"
    />

    <el-alert
      v-if="forbidden"
      type="error"
      :closable="false"
      show-icon
      title="当前账号无权访问或修改小程序设置"
    >
      请联系管理员确认是否已开通设置维护权限。
    </el-alert>
    <ErrorState
      v-else-if="error"
      title="小程序设置加载失败"
      :error="error"
      @retry="load"
    />

    <el-card v-else shadow="never" class="list-card" v-loading="loading">
      <el-form label-width="160px" class="settings-form">
        <el-form-item label="小程序 AppID" :error="fieldErrors.app_id">
          <el-input
            v-model="form.appId"
            maxlength="64"
            placeholder="明文非密钥项"
            data-test="miniprogram-app-id"
          />
        </el-form-item>
        <el-form-item label="AppSecret">
          <div class="secret-box">
            <div class="secret-status" data-test="miniprogram-secret-status">
              当前状态：{{ secretStatus }}
              <span v-if="secretUpdatedAt">（最近更新：{{ formatDateTime(secretUpdatedAt) }}）</span>
            </div>
            <el-input
              v-model="form.newSecret"
              type="password"
              placeholder="重新录入（只写不回显；留空表示不修改）"
              data-test="miniprogram-new-secret"
            />
            <el-checkbox v-model="form.clearSecret" data-test="miniprogram-clear-secret">
              清除已配置的 AppSecret（与重新录入不能同时勾选）
            </el-checkbox>
          </div>
        </el-form-item>
        <el-alert
          v-if="fieldErrors.clear || fieldErrors.values"
          type="warning"
          :closable="false"
          show-icon
          :title="fieldErrors.clear || fieldErrors.values"
          class="form-alert"
        />
        <el-form-item>
          <el-button type="primary" data-test="miniprogram-save" @click="submit">
            保存小程序设置
          </el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <ChangeConfirmDialog
      v-model="confirmVisible"
      title="确认保存小程序设置"
      :changes="confirmChanges"
      :loading="confirmSaving"
      :error="confirmError"
      :error-detail="confirmDetail"
      note="服务端加密存储；响应只回掩码或已配置状态，不回明文。"
      confirm-text="确认保存"
      @confirm="confirmSave"
    />
  </div>
</template>

<style scoped>
.miniprogram-settings-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.settings-form {
  padding: var(--space-3) var(--space-2);
  max-width: 720px;
}

.secret-box {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  width: 100%;
}

.secret-status {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.form-alert {
  margin: 0 0 var(--space-3) 160px;
}
</style>
