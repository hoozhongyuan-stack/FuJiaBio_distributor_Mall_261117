<script setup lang="ts">
/**
 * 地图凭据（B4/S7）：高德 Key / 安全密钥的掩码、重新录入与 clear。
 *
 * 后端不会回明文凭据；写操作带 `Idempotency-Key` + `confirm=true` 并二次确认 old → new。
 */
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import { fetchMapSettings, updateMapSettings } from '@/api/settings'
import type { MapSettings, UpdateMapPayload } from '@/api/settings'
import ChangeConfirmDialog from '@/components/ChangeConfirmDialog.vue'
import ErrorState from '@/components/ErrorState.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import type { ChangeItem } from '@/utils/changes'
import { errorSummary, humanizeReason, technicalDetail } from '@/utils/errors'
import { formatDateTime } from '@/views/customers/customers'
import { buildMapUpdate, mapFormFrom } from './secrets'
import { secretStatusText } from './settings'

const settings = ref<MapSettings | null>(null)
const form = reactive({
  amapKey: '',
  amapSecurityCode: '',
  clearAmapKey: false,
  clearSecurityCode: false,
})
const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)
const fieldErrors = reactive<Record<string, string>>({})

const keyStatus = computed(() =>
  settings.value
    ? secretStatusText(settings.value.amap_key_configured, settings.value.amap_key_masked)
    : '未配置',
)
const codeStatus = computed(() =>
  settings.value
    ? secretStatusText(
        settings.value.amap_security_code_configured,
        settings.value.amap_security_code_masked,
      )
    : '未配置',
)
const keyUpdatedAt = computed(() => settings.value?.amap_key_updated_at ?? '')
const codeUpdatedAt = computed(() => settings.value?.amap_security_code_updated_at ?? '')

function clearFieldErrors(): void {
  for (const key of Object.keys(fieldErrors)) delete fieldErrors[key]
}

function errorText(caught: ApiError): string {
  if (caught.status === 403) return '当前账号无权修改地图凭据，请联系管理员开通权限'
  return errorSummary(caught)
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  clearFieldErrors()
  try {
    const res = await fetchMapSettings()
    settings.value = res
    Object.assign(form, mapFormFrom())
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
const pendingPayload = ref<UpdateMapPayload | null>(null)

function submit(): void {
  clearFieldErrors()
  if (!settings.value) return
  const built = buildMapUpdate(settings.value, { ...form })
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
    const res = await updateMapSettings(payload, newIdempotencyKey('settings-map'))
    settings.value = res
    Object.assign(form, mapFormFrom())
    confirmVisible.value = false
    ElMessage.success('地图凭据已保存（凭据只回掩码）')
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
  <div class="map-settings-view">
    <PageHeader title="地图凭据" description="高德地图 Key 与安全密钥（服务端加密，只回掩码）" />

    <el-alert
      type="info"
      :closable="false"
      show-icon
      title="本页仅保存地图凭据与掩码，不探测外部渠道连通性。"
    />

    <el-alert
      v-if="forbidden"
      type="error"
      :closable="false"
      show-icon
      title="当前账号无权访问或修改地图凭据"
    >
      请联系管理员确认是否已开通设置维护权限。
    </el-alert>
    <ErrorState
      v-else-if="error"
      title="地图凭据加载失败"
      :error="error"
      @retry="load"
    />

    <el-card v-else shadow="never" class="list-card" v-loading="loading">
      <el-form label-width="160px" class="settings-form">
        <el-form-item label="高德地图 Key">
          <div class="secret-box">
            <div class="secret-status" data-test="map-key-status">
              当前状态：{{ keyStatus }}
              <span v-if="keyUpdatedAt">（最近更新：{{ formatDateTime(keyUpdatedAt) }}）</span>
            </div>
            <el-input
              v-model="form.amapKey"
              type="password"
              placeholder="重新录入（只写不回显；留空表示不修改）"
              data-test="map-key-input"
            />
            <el-checkbox v-model="form.clearAmapKey" data-test="map-clear-key">
              清除已配置的 Key
            </el-checkbox>
          </div>
        </el-form-item>
        <el-form-item label="高德安全密钥">
          <div class="secret-box">
            <div class="secret-status" data-test="map-code-status">
              当前状态：{{ codeStatus }}
              <span v-if="codeUpdatedAt">（最近更新：{{ formatDateTime(codeUpdatedAt) }}）</span>
            </div>
            <el-input
              v-model="form.amapSecurityCode"
              type="password"
              placeholder="重新录入（只写不回显；留空表示不修改）"
              data-test="map-code-input"
            />
            <el-checkbox v-model="form.clearSecurityCode" data-test="map-clear-code">
              清除已配置的安全密钥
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
          <el-button type="primary" data-test="map-save" @click="submit">保存地图凭据</el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <ChangeConfirmDialog
      v-model="confirmVisible"
      title="确认保存地图凭据"
      :changes="confirmChanges"
      :loading="confirmSaving"
      :error="confirmError"
      :error-detail="confirmDetail"
      note="服务端加密存储；同一凭据不能同时写入与清除，响应只回掩码或已配置状态。"
      confirm-text="确认保存"
      @confirm="confirmSave"
    />
  </div>
</template>

<style scoped>
.map-settings-view {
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
