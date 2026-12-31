<script setup lang="ts">
/**
 * 配置中心后台页（M2）：配置总览、四组草稿编辑（读取草稿与差异）、保存草稿、
 * 发布/丢弃/回滚（历史修订列表）、sun_code 当前值、平台公钥重提/退役、
 * environment / 必选 attestation 展示、支付来源回切 env、快照重载与配置审计查看。
 *
 * 复用既有 admin 框架、权限项（settings.manage / settings.credentials.manage / audit.view）
 * 与 API client；秘密只回状态/掩码/指纹，表单不回显明文。
 */
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { fetchAuditLog, fetchAuditLogs } from '@/api/endpoints'
import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  discardSettingsDraft,
  fetchSettingsCapabilities,
  fetchSettingsDraft,
  fetchSettingsGroupRevisions,
  fetchSettingsState,
  publishSettings,
  reloadSettingsSnapshot,
  revertSettingsToEnv,
  rollbackSettingsDraft,
  saveSettingsDraft,
} from '@/api/settings'
import type {
  AuditLog,
} from '@/api/types'
import type {
  CapabilityView,
  DraftDetailView,
  DraftEnvelope,
  DraftSecretField,
  GroupRevisionItem,
  SettingsAttestation,
  SettingsGroup,
  SettingsStateView,
} from '@/api/settings'
import ChangeConfirmDialog from '@/components/ChangeConfirmDialog.vue'
import ErrorState from '@/components/ErrorState.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import { hasPermission } from '@/stores/session'
import type { ChangeItem } from '@/utils/changes'
import { errorSummary, humanizeReason, technicalDetail } from '@/utils/errors'
import { formatDateTime } from '@/views/customers/customers'
import {
  ATTESTATION_LABELS,
  ATTESTATION_ORDER,
  CONFIG_AUDIT_ACTIONS,
  ENVIRONMENT_LABELS,
  GROUP_HINTS,
  GROUP_LABELS,
  GROUP_ORDER,
  GROUP_SECRET_FIELDS,
  REVERT_REASON_LABELS,
  SECRET_CLEAR_FLAGS,
  SECRET_LABELS,
  SUN_CODE_ENVS,
  activeSecretsFromState,
  buildDiscardPayload,
  buildDraftSave,
  buildRevertEnvPayload,
  buildRollbackPayload,
  diffSnapshots,
  editorFormFromDraft,
  effectiveSnapshot,
  emptyEditorForm,
  formSnapshot,
  platformKeyStatusText,
  removableActivePlatformKeys,
  requiredAttestationsForPublish,
  revisionAttestationText,
  savedDraftChanges,
  secretStateText,
  shortRevisionTime,
  validateAndBuildPublish,
} from './configCenter'
import type {
  ConfigEditorForm,
  RevertReasonCode,
} from './configCenter'

const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)
const state = ref<SettingsStateView | null>(null)
const capabilities = ref<CapabilityView | null>(null)

const selectedGroup = ref<SettingsGroup>('payment')
const draft = ref<DraftDetailView | null>(null)
const revisions = ref<GroupRevisionItem[]>([])
const draftLoading = ref(false)
const draftForbidden = ref(false)
const draftError = ref<ApiError | null>(null)
const form = ref<ConfigEditorForm>(emptyEditorForm())
const fieldErrors = reactive<Record<string, string>>({})
const selectedRevisionNo = ref<number | null>(null)
const rollbackReason = ref('')
const rollbackMissing = ref<string[]>([])
/** 切组/刷新请求代际：仅最新一次 loadGroup 的响应可写入表单与修订列表。 */
let groupLoadSeq = 0

const canManageSettings = computed(() => hasPermission('settings.manage'))
const canManageCredentials = computed(() => hasPermission('settings.credentials.manage'))
const canEditSelected = computed(() =>
  selectedGroup.value === 'sun_code' ? canManageSettings.value : canManageCredentials.value,
)
const canRollbackSelected = computed(() => canManageCredentials.value)

const activeSecrets = computed(() =>
  state.value ? activeSecretsFromState(state.value, selectedGroup.value) : {},
)
const savedChanges = computed<ChangeItem[]>(() =>
  draft.value && state.value
    ? savedDraftChanges(selectedGroup.value, draft.value, activeSecrets.value)
    : [],
)
const formChanges = computed<ChangeItem[]>(() =>
  draft.value
    ? diffSnapshots(
        selectedGroup.value,
        effectiveSnapshot(selectedGroup.value, draft.value),
        formSnapshot(selectedGroup.value, form.value, draft.value),
      )
    : [],
)
const requiredAttestations = computed<SettingsAttestation[]>(() =>
  draft.value && state.value
    ? requiredAttestationsForPublish(selectedGroup.value, draft.value, state.value, activeSecrets.value)
    : [],
)
const canPublishCurrentDraft = computed(() => {
  if (!draft.value || !state.value) return false
  if (formChanges.value.length > 0) return false
  if (draft.value.draft_dirty) return true
  // 后端允许 payment 零差异发布把支付来源从 env 切回 db（例如回切后的恢复发布）。
  return selectedGroup.value === 'payment' && state.value.payment_source_mode !== 'db'
})
const removableKeys = computed(() =>
  draft.value && state.value && selectedGroup.value === 'payment'
    ? removableActivePlatformKeys(draft.value, state.value)
    : [],
)
const retiredPlatformKeys = computed(() =>
  selectedGroup.value === 'payment' && state.value
    ? state.value.payment.platform_keys.filter((item) => item.status === 'retired')
    : [],
)
const selectedRevision = computed(
  () => revisions.value.find((item) => item.revision_no === selectedRevisionNo.value) ?? null,
)
const environmentLabel = computed(() =>
  state.value ? ENVIRONMENT_LABELS[state.value.environment] : '',
)

function clearFieldErrors(): void {
  for (const key of Object.keys(fieldErrors)) delete fieldErrors[key]
}

function handlePageError(caught: unknown): void {
  if (caught instanceof ApiError) {
    if (caught.status === 403) forbidden.value = true
    else error.value = caught
    return
  }
  throw caught
}

async function loadOverview(): Promise<void> {
  const [stateRes, capRes] = await Promise.all([
    fetchSettingsState(),
    fetchSettingsCapabilities(),
  ])
  state.value = stateRes
  capabilities.value = capRes
}

async function loadGroup(group: SettingsGroup): Promise<void> {
  const seq = ++groupLoadSeq
  draftLoading.value = true
  draftError.value = null
  draftForbidden.value = false
  clearFieldErrors()
  rollbackMissing.value = []
  selectedRevisionNo.value = null
  rollbackReason.value = ''
  try {
    const [detail, revs] = await Promise.all([
      fetchSettingsDraft(group),
      fetchSettingsGroupRevisions(group, 50),
    ])
    // 代际守卫：快速切组或并发刷新时丢弃过期响应，避免旧组草稿/修订覆盖当前组。
    if (seq !== groupLoadSeq || selectedGroup.value !== group) return
    draft.value = detail
    revisions.value = revs.items
    form.value = editorFormFromDraft(group, detail, {
      platformKeyViews: state.value?.payment.platform_keys ?? [],
      sunCodeFallback: state.value?.sun_code,
    })
  } catch (caught) {
    if (seq !== groupLoadSeq || selectedGroup.value !== group) return
    if (caught instanceof ApiError) {
      if (caught.status === 403) draftForbidden.value = true
      else draftError.value = caught
      return
    }
    throw caught
  } finally {
    if (seq === groupLoadSeq) draftLoading.value = false
  }
}

async function reloadAll(showSpinner = true): Promise<void> {
  if (showSpinner) loading.value = true
  error.value = null
  forbidden.value = false
  try {
    await loadOverview()
    const exists = state.value?.groups.some((item) => item.group === selectedGroup.value)
    if (!exists) selectedGroup.value = 'payment'
    await loadGroup(selectedGroup.value)
  } catch (caught) {
    handlePageError(caught)
  } finally {
    if (showSpinner) loading.value = false
  }
}

async function selectGroup(group: SettingsGroup): Promise<void> {
  selectedGroup.value = group
  await loadGroup(group)
}

function secretStateFor(field: DraftSecretField) {
  return (
    draft.value?.secrets_state.find((item) => item.field === field) ?? {
      field,
      configured: false,
    }
  )
}

function isPendingClear(field: DraftSecretField): boolean {
  return form.value.pendingClears.includes(SECRET_CLEAR_FLAGS[field])
}

function formatSecretStatus(field: DraftSecretField): string {
  const secret = secretStateFor(field)
  return secretStateText(secret, isPendingClear(field))
}

function addPlatformKey(): void {
  form.value.payment.platform_keys.push({
    key_id: '',
    public_key_pem: '',
    not_before: '',
    active: false,
  })
}

function removePlatformKey(index: number): void {
  form.value.payment.platform_keys.splice(index, 1)
}

function errorText(caught: ApiError, action: string): string {
  if (caught.status === 403) return `当前账号无权${action}，请确认已开通对应设置权限`
  if (caught.status === 409) return '草稿或配置版本已变化，请关闭弹窗刷新后重试'
  if (caught.status === 429) return '密码确认过于频繁，请稍后再试'
  return errorSummary(caught)
}

function applyServerFieldErrors(caught: ApiError): void {
  if (caught.status !== 422) return
  for (const item of caught.details) {
    fieldErrors[item.field] = humanizeReason(item.reason)
  }
}

// ---------------------------------------------------------------- 保存草稿

const saveVisible = ref(false)
const saveLoading = ref(false)
const saveError = ref('')
const saveDetail = ref('')
const saveChanges = ref<ChangeItem[]>([])
const savePassword = ref('')
const pendingDraftPayload = ref<Omit<DraftEnvelope, 'current_password'> | null>(null)

function openSaveConfirm(): void {
  if (!draft.value) return
  clearFieldErrors()
  const built = buildDraftSave(selectedGroup.value, form.value, draft.value)
  if (Object.keys(built.errors).length > 0 || !built.payload) {
    Object.assign(fieldErrors, built.errors)
    ElMessage.warning(built.errors.values ?? '请检查草稿表单填写')
    return
  }
  pendingDraftPayload.value = built.payload
  saveChanges.value = built.changes
  savePassword.value = ''
  saveError.value = ''
  saveDetail.value = ''
  saveVisible.value = true
}

async function confirmSave(): Promise<void> {
  const payload = pendingDraftPayload.value
  if (!payload || !draft.value) return
  saveError.value = ''
  if (selectedGroup.value !== 'sun_code' && !savePassword.value.trim()) {
    saveError.value = '请输入当前登录密码后再确认保存草稿'
    return
  }
  saveLoading.value = true
  saveDetail.value = ''
  try {
    const body: DraftEnvelope = {
      ...payload,
      ...(selectedGroup.value !== 'sun_code'
        ? { current_password: savePassword.value }
        : {}),
    }
    await saveSettingsDraft(
      selectedGroup.value,
      body,
      newIdempotencyKey(`settings-draft-${selectedGroup.value}`),
    )
    saveVisible.value = false
    savePassword.value = ''
    ElMessage.success('草稿已保存（未发布不生效）')
    await reloadAll(false)
  } catch (caught) {
    if (caught instanceof ApiError) {
      applyServerFieldErrors(caught)
      saveError.value = errorText(caught, '保存该组草稿')
      saveDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    saveLoading.value = false
  }
}

// ---------------------------------------------------------------- 发布

const publishVisible = ref(false)
const publishLoading = ref(false)
const publishError = ref('')
const publishDetail = ref('')
const publishChanges = ref<ChangeItem[]>([])
const publishPassword = ref('')
const publishAttestations = reactive<Record<SettingsAttestation, boolean>>(
  Object.fromEntries(ATTESTATION_ORDER.map((item) => [item, false])) as Record<
    SettingsAttestation,
    boolean
  >,
)
const retireWindowHours = ref('24')
const extendedRetire = ref(false)
const emergencyRetireKeyIds = ref<string[]>([])

function resetPublishForm(): void {
  publishPassword.value = ''
  publishError.value = ''
  publishDetail.value = ''
  retireWindowHours.value = '24'
  extendedRetire.value = false
  emergencyRetireKeyIds.value = []
  for (const item of ATTESTATION_ORDER) publishAttestations[item] = false
}

function openPublishConfirm(): void {
  if (!draft.value || !state.value) return
  resetPublishForm()
  if (savedChanges.value.length > 0) {
    publishChanges.value = savedChanges.value
  } else if (
    !draft.value.draft_dirty &&
    selectedGroup.value === 'payment' &&
    state.value.payment_source_mode !== 'db'
  ) {
    publishChanges.value = [
      {
        label: '支付来源',
        oldValue: `${state.value.payment_source_mode}（在线支付关闭）`,
        newValue: 'db（零差异发布，使用当前生效值）',
      },
    ]
  } else {
    publishChanges.value = [
      {
        label: '草稿发布',
        oldValue: '待发布草稿',
        newValue: `草稿 revision ${draft.value.draft_revision}`,
      },
    ]
  }
  publishVisible.value = true
}

function selectedAttestations(): SettingsAttestation[] {
  return ATTESTATION_ORDER.filter((item) => publishAttestations[item])
}

async function confirmPublish(): Promise<void> {
  if (!draft.value || !state.value) return
  publishError.value = ''
  const built = validateAndBuildPublish({
    group: selectedGroup.value,
    detail: draft.value,
    state: state.value,
    activeSecrets: activeSecrets.value,
    selectedAttestations: selectedAttestations(),
    currentPassword: publishPassword.value,
    retireWindowHours: retireWindowHours.value,
    extendedRetire: extendedRetire.value,
    emergencyRetireKeyIds: emergencyRetireKeyIds.value,
  })
  if (Object.keys(built.errors).length > 0 || !built.payload) {
    publishError.value = Object.values(built.errors).join('；')
    return
  }
  publishLoading.value = true
  publishDetail.value = ''
  try {
    const res = await publishSettings(
      built.payload,
      newIdempotencyKey(`settings-publish-${selectedGroup.value}`),
    )
    publishVisible.value = false
    ElMessage.success(
      res.unchanged
        ? '草稿内容与当前生效配置一致，未产生新版本'
        : `已发布配置版本 v${res.config_version}`,
    )
    await reloadAll(false)
  } catch (caught) {
    if (caught instanceof ApiError) {
      publishError.value = errorText(caught, '发布该组草稿')
      publishDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    publishLoading.value = false
  }
}

// ---------------------------------------------------------------- 丢弃

const discardVisible = ref(false)
const discardLoading = ref(false)
const discardError = ref('')
const discardDetail = ref('')
const discardChanges = ref<ChangeItem[]>([])
const discardPassword = ref('')

function openDiscardConfirm(): void {
  if (!draft.value) return
  discardChanges.value = savedChanges.value
  discardPassword.value = ''
  discardError.value = ''
  discardDetail.value = ''
  discardVisible.value = true
}

async function confirmDiscard(): Promise<void> {
  if (!draft.value || !state.value) return
  discardError.value = ''
  const built = buildDiscardPayload(
    selectedGroup.value,
    draft.value,
    state.value,
    discardPassword.value,
  )
  if (Object.keys(built.errors).length > 0 || !built.payload) {
    discardError.value = Object.values(built.errors).join('；')
    return
  }
  discardLoading.value = true
  discardDetail.value = ''
  try {
    await discardSettingsDraft(
      selectedGroup.value,
      built.payload,
      newIdempotencyKey(`settings-discard-${selectedGroup.value}`),
    )
    discardVisible.value = false
    ElMessage.success('已丢弃该组草稿')
    await reloadAll(false)
  } catch (caught) {
    if (caught instanceof ApiError) {
      discardError.value = errorText(caught, '丢弃该组草稿')
      discardDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    discardLoading.value = false
  }
}

// ---------------------------------------------------------------- 回滚（E2-R）

const rollbackVisible = ref(false)
const rollbackLoading = ref(false)
const rollbackError = ref('')
const rollbackDetail = ref('')
const rollbackChanges = ref<ChangeItem[]>([])
const rollbackPassword = ref('')

function openRollbackConfirm(): void {
  if (!draft.value || !state.value) return
  clearFieldErrors()
  const built = buildRollbackPayload(draft.value, state.value, {
    targetRevision: selectedRevision.value,
    reason: rollbackReason.value,
    currentPassword: 'placeholder',
  })
  if (built.errors.target_revision_no || built.errors.reason) {
    fieldErrors.target_revision_no = built.errors.target_revision_no ?? ''
    fieldErrors.reason = built.errors.reason ?? ''
    ElMessage.warning(built.errors.target_revision_no ?? built.errors.reason ?? '请检查回滚信息')
    return
  }
  const target = selectedRevision.value
  if (!target) return
  rollbackChanges.value = [
    {
      label: '当前草稿 revision',
      oldValue: `revision ${draft.value.draft_revision}`,
      newValue: `由历史 revision ${target.revision_no} 生成新草稿`,
    },
    { label: '目标配置版本', oldValue: '—', newValue: `config_version ${target.config_version}` },
    { label: '回滚原因', oldValue: '—', newValue: rollbackReason.value.trim() },
  ]
  rollbackPassword.value = ''
  rollbackError.value = ''
  rollbackDetail.value = ''
  rollbackVisible.value = true
}

async function confirmRollback(): Promise<void> {
  if (!draft.value || !state.value) return
  rollbackError.value = ''
  const built = buildRollbackPayload(draft.value, state.value, {
    targetRevision: selectedRevision.value,
    reason: rollbackReason.value,
    currentPassword: rollbackPassword.value,
  })
  if (Object.keys(built.errors).length > 0 || !built.payload) {
    rollbackError.value = Object.values(built.errors).join('；')
    return
  }
  rollbackLoading.value = true
  rollbackDetail.value = ''
  try {
    const res = await rollbackSettingsDraft(
      selectedGroup.value,
      built.payload,
      newIdempotencyKey(`settings-rollback-${selectedGroup.value}`),
    )
    rollbackVisible.value = false
    const missing = res.missing_secret_fields ?? []
    await reloadAll(false)
    rollbackMissing.value = missing
    if (missing.length > 0) {
      ElMessage.warning(`回滚草稿已生成；缺失密钥字段：${missing.map((f) => SECRET_LABELS[f as DraftSecretField] ?? f).join('、')}`)
    } else {
      ElMessage.success('已生成回滚草稿（未生效，需另行发布）')
    }
  } catch (caught) {
    if (caught instanceof ApiError) {
      rollbackError.value = errorText(caught, '生成回滚草稿')
      rollbackDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    rollbackLoading.value = false
  }
}

// ---------------------------------------------------------------- 支付来源回切 env（E2-V）

const revertVisible = ref(false)
const revertLoading = ref(false)
const revertError = ref('')
const revertDetail = ref('')
const revertReasonCode = ref<RevertReasonCode | ''>('')
const revertPassword = ref('')
const revertChanges = ref<ChangeItem[]>([])

function openRevertConfirm(): void {
  revertReasonCode.value = ''
  revertPassword.value = ''
  revertError.value = ''
  revertDetail.value = ''
  revertChanges.value = [
    {
      label: '支付来源',
      oldValue: state.value?.payment_source_mode ?? 'db',
      newValue: 'env（在线支付关闭，支付来源切回环境变量）',
    },
  ]
  revertVisible.value = true
}

async function confirmRevert(): Promise<void> {
  if (!state.value) return
  revertError.value = ''
  const built = buildRevertEnvPayload(state.value, revertReasonCode.value, revertPassword.value)
  if (Object.keys(built.errors).length > 0 || !built.payload) {
    revertError.value = Object.values(built.errors).join('；')
    return
  }
  revertLoading.value = true
  revertDetail.value = ''
  try {
    const res = await revertSettingsToEnv(
      built.payload,
      newIdempotencyKey('settings-revert-env'),
    )
    revertVisible.value = false
    ElMessage.success(`已回切支付来源到 env（config_version v${res.config_version}）`)
    await reloadAll(false)
  } catch (caught) {
    if (caught instanceof ApiError) {
      revertError.value = errorText(caught, '回切支付来源')
      revertDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    revertLoading.value = false
  }
}

// ---------------------------------------------------------------- 快照重载（E6）

const reloadVisible = ref(false)
const reloadLoading = ref(false)
const reloadError = ref('')
const reloadDetail = ref('')

function openReloadConfirm(): void {
  reloadError.value = ''
  reloadDetail.value = ''
  reloadVisible.value = true
}

async function confirmReload(): Promise<void> {
  reloadLoading.value = true
  reloadError.value = ''
  reloadDetail.value = ''
  try {
    const res = await reloadSettingsSnapshot(newIdempotencyKey('settings-reload'), {
      confirm: true,
    })
    reloadVisible.value = false
    ElMessage.success(`本实例配置快照已重载（config_version v${res.config_version}）`)
    await reloadAll(false)
  } catch (caught) {
    if (caught instanceof ApiError) {
      reloadError.value = errorText(caught, '重载配置快照')
      reloadDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    reloadLoading.value = false
  }
}

// ---------------------------------------------------------------- 审计查看

const auditVisible = ref(false)
const auditLoading = ref(false)
const auditError = ref('')
const auditForbidden = ref('')
const auditRows = ref<AuditLog[]>([])
const auditAction = ref('')
const auditDetailVisible = ref(false)
const auditDetailLoading = ref(false)
const auditDetail = ref<AuditLog | null>(null)

async function loadAudit(): Promise<void> {
  auditLoading.value = true
  auditError.value = ''
  auditForbidden.value = ''
  try {
    const data = await fetchAuditLogs({
      page: 1,
      page_size: 20,
      action: auditAction.value || undefined,
    })
    auditRows.value = data.items
  } catch (caught) {
    auditRows.value = []
    if (caught instanceof ApiError) {
      if (caught.status === 403) auditForbidden.value = '无操作日志查看权限（需要 audit.view）'
      else auditError.value = `${errorSummary(caught)}（request_id：${caught.requestId}）`
      return
    }
    throw caught
  } finally {
    auditLoading.value = false
  }
}

async function openAudit(): Promise<void> {
  auditVisible.value = true
  auditAction.value = ''
  await loadAudit()
}

async function openAuditDetail(row: AuditLog): Promise<void> {
  auditDetailVisible.value = true
  auditDetailLoading.value = true
  auditDetail.value = null
  try {
    auditDetail.value = await fetchAuditLog(row.id)
  } catch (caught) {
    ElMessage.warning(caught instanceof ApiError ? errorSummary(caught) : '日志详情加载失败')
    auditDetailVisible.value = false
  } finally {
    auditDetailLoading.value = false
  }
}

function payloadText(value: unknown): string {
  if (value === null || value === undefined) return '—'
  try {
    return JSON.stringify(value, null, 2)
  } catch {
    return String(value)
  }
}

onMounted(() => {
  void reloadAll()
})
</script>

<template>
  <div class="config-center-view">
    <PageHeader
      title="配置中心"
      description="支付 / 小程序 / 太阳码 / 地图四组配置的草稿、差异、发布、回滚与审计"
    >
      <template #actions>
        <el-button data-test="open-audit" @click="openAudit">查看配置审计</el-button>
        <el-button
          :disabled="!canManageCredentials || !state"
          data-test="reload-snapshot"
          @click="openReloadConfirm"
        >
          重载本实例快照
        </el-button>
      </template>
    </PageHeader>

    <el-alert
      v-if="forbidden"
      type="error"
      :closable="false"
      show-icon
      title="当前账号无权访问配置中心"
    >
      需要 settings.manage 或 settings.credentials.manage 任一权限，请联系管理员开通。
    </el-alert>
    <ErrorState
      v-else-if="error"
      title="配置中心加载失败"
      :error="error"
      @retry="reloadAll()"
    />

    <template v-else>
      <div v-loading="loading" class="config-center-view__body">
        <template v-if="state">
          <!-- 总览 -->
          <el-card shadow="never" class="list-card overview-card">
            <div class="card-head">
              <div>
                <div class="blockhead__title">配置总览</div>
                <div class="blockhead__hint">当前生效配置版本、环境、能力位与四组状态</div>
              </div>
              <el-tag
                :type="state.environment === 'production' ? 'success' : 'warning'"
                data-test="environment-badge"
              >
                {{ environmentLabel }}
              </el-tag>
            </div>

            <el-descriptions :column="3" border size="small" class="overview-desc">
              <el-descriptions-item label="配置版本">
                <span data-test="config-version">v{{ state.config_version }}</span>
              </el-descriptions-item>
              <el-descriptions-item label="支付来源">
                <span data-test="payment-source-mode">{{ state.payment_source_mode }}</span>
              </el-descriptions-item>
              <el-descriptions-item label="写栅栏">
                <span data-test="fence-mode">{{ state.fence_mode }}</span>
              </el-descriptions-item>
              <el-descriptions-item label="环境基础必选确认项">
                <template v-if="state.required_attestations.length > 0">
                  <el-tag
                    v-for="item in state.required_attestations"
                    :key="item"
                    size="small"
                    type="warning"
                    class="inline-tag"
                    data-test="required-attestation-tag"
                  >
                    {{ ATTESTATION_LABELS[item].label }}
                  </el-tag>
                </template>
                <span v-else data-test="required-attestation-empty">无（生产环境）</span>
              </el-descriptions-item>
              <el-descriptions-item label="能力位">
                <template v-if="capabilities">
                  <el-tag
                    size="small"
                    :type="capabilities.capabilities.wechat_login_v4a_ready ? 'success' : 'info'"
                    class="inline-tag"
                  >
                    微信登录 {{ capabilities.capabilities.wechat_login_v4a_ready ? '就绪' : '未就绪' }}
                  </el-tag>
                  <el-tag
                    size="small"
                    :type="capabilities.capabilities.sun_code_ready ? 'success' : 'info'"
                    class="inline-tag"
                  >
                    太阳码 {{ capabilities.capabilities.sun_code_ready ? '就绪' : '未就绪' }}
                  </el-tag>
                  <el-tag
                    size="small"
                    :type="capabilities.capabilities.payment_ready ? 'success' : 'info'"
                    class="inline-tag"
                  >
                    支付 {{ capabilities.capabilities.payment_ready ? '就绪' : '未就绪' }}
                  </el-tag>
                </template>
              </el-descriptions-item>
              <el-descriptions-item label="太阳码缓存 TTL">
                {{ capabilities ? `${capabilities.sun_code_ttl_seconds} 秒` : '—' }}
              </el-descriptions-item>
              <el-descriptions-item label="支付回调地址（只读）">
                <span class="mono-passive">{{ capabilities?.callback_urls.order ?? '—' }}</span>
              </el-descriptions-item>
              <el-descriptions-item label="退款回调地址（只读）">
                <span class="mono-passive">{{ capabilities?.callback_urls.refund ?? '—' }}</span>
              </el-descriptions-item>
            </el-descriptions>

            <div class="group-grid">
              <div
                v-for="group in GROUP_ORDER"
                :key="group"
                class="group-card"
                :class="{ 'is-active': group === selectedGroup }"
                :data-test="`group-card-${group}`"
              >
                <div class="group-card__head">
                  <span class="group-card__title">{{ GROUP_LABELS[group] }}</span>
                  <el-tag
                    v-if="state.groups.find((item) => item.group === group)?.draft_dirty"
                    size="small"
                    type="warning"
                  >
                    草稿未发布
                  </el-tag>
                </div>
                <div class="group-card__meta">
                  <span>
                    生效 revision：
                    {{ state.groups.find((item) => item.group === group)?.active_revision ?? 0 }}
                  </span>
                  <span>
                    草稿 revision：
                    {{ state.groups.find((item) => item.group === group)?.draft_revision ?? 0 }}
                  </span>
                  <span>
                    最近发布版本：
                    {{
                      state.groups.find((item) => item.group === group)
                        ?.last_published_config_version ?? '—'
                    }}
                  </span>
                </div>
                <div v-if="group === 'payment'" class="group-card__summary">
                  <div>商户号：{{ state.payment.wechat_mch_id || '—' }}</div>
                  <div>在线支付：{{ state.payment.online_pay_enabled ? '开启' : '关闭' }}</div>
                  <div>
                    商户身份：{{ state.payment.identity_locked ? '已锁定' : '未锁定' }}
                  </div>
                  <div>平台公钥：{{ state.payment.platform_keys.length }} 把</div>
                </div>
                <div v-else-if="group === 'miniprogram'" class="group-card__summary">
                  <div>AppID：{{ state.miniprogram.app_id || '—' }}</div>
                  <div>AppSecret：{{ secretStateText(state.miniprogram.app_secret_state) }}</div>
                </div>
                <div v-else-if="group === 'sun_code'" class="group-card__summary">
                  <div>当前宽度：{{ state.sun_code.sun_code_width }}</div>
                  <div>边线颜色：{{ state.sun_code.line_color }}</div>
                  <div>透明底色：{{ state.sun_code.is_hyaline ? '是' : '否' }}</div>
                  <div>小程序版本：{{ state.sun_code.env_version }}</div>
                </div>
                <div v-else class="group-card__summary">
                  <div>
                    高德 Key：{{ secretStateText(state.map.amap_key_state) }}
                  </div>
                  <div>
                    安全密钥：{{ secretStateText(state.map.amap_security_code_state) }}
                  </div>
                </div>
                <el-button
                  size="small"
                  :type="group === selectedGroup ? 'primary' : 'default'"
                  :data-test="`edit-group-${group}`"
                  @click="selectGroup(group)"
                >
                  编辑{{ GROUP_LABELS[group] }}
                </el-button>
              </div>
            </div>

            <div class="overview-actions">
              <el-button
                type="danger"
                plain
                :disabled="!canManageCredentials || state.payment_source_mode === 'env'"
                data-test="revert-env"
                @click="openRevertConfirm"
              >
                支付来源紧急回切到 env
              </el-button>
              <span class="overview-actions__hint">
                回切只影响支付来源，会关闭在线支付并生成新配置版本（需当前密码）。
              </span>
            </div>
          </el-card>

          <!-- 分组编辑 -->
          <el-card shadow="never" class="list-card editor-card">
            <div class="card-head">
              <div>
                <div class="blockhead__title" data-test="config-editor-title">
                  {{ GROUP_LABELS[selectedGroup] }} · 草稿编辑
                </div>
                <div class="blockhead__hint">{{ GROUP_HINTS[selectedGroup] }}</div>
              </div>
              <div class="editor-meta" v-if="draft">
                <el-tag size="small" data-test="draft-status">
                  {{ draft.draft_dirty ? '草稿未发布' : '草稿与生效一致' }}
                </el-tag>
                <span data-test="draft-revision">草稿 revision {{ draft.draft_revision }}</span>
                <span>生效 revision {{ draft.active_revision }}</span>
                <span>最近草稿更新：{{ formatDateTime(draft.updated_at) }}</span>
              </div>
            </div>

            <el-alert
              v-if="draftForbidden"
              type="error"
              :closable="false"
              show-icon
              title="当前账号无权读取该组草稿"
              class="section-alert"
            />
            <ErrorState
              v-else-if="draftError"
              title="草稿加载失败"
              :error="draftError"
              @retry="loadGroup(selectedGroup)"
            />
            <div v-else v-loading="draftLoading">
              <el-alert
                v-if="!canEditSelected"
                type="warning"
                :closable="false"
                show-icon
                :title="`当前账号缺少 ${selectedGroup === 'sun_code' ? 'settings.manage' : 'settings.credentials.manage'}，本组只读`"
                class="section-alert"
              />
              <el-alert
                v-if="selectedGroup === 'payment' && state.payment.identity_locked"
                type="info"
                :closable="false"
                show-icon
                :title="`商户身份已锁定：商户号 ${state.payment.locked_mch_id ?? '—'} / AppID ${state.payment.locked_effective_appid ?? '—'}`"
                class="section-alert"
              />
              <el-alert
                v-if="rollbackMissing.length > 0"
                type="warning"
                :closable="false"
                show-icon
                :title="`回滚草稿缺失密钥字段：${rollbackMissing.join('、')}`"
                class="section-alert"
                data-test="rollback-missing"
              />

              <!-- 已保存草稿差异 -->
              <div class="diff-block" data-test="saved-draft-diff">
                <div class="diff-block__title">已保存草稿与当前生效配置差异</div>
                <div v-if="savedChanges.length > 0" class="diff-list">
                  <div
                    v-for="(item, index) in savedChanges"
                    :key="`saved-${item.label}-${index}`"
                    class="diff-row"
                    data-test="saved-diff-row"
                  >
                    <span class="diff-label">{{ item.label }}</span>
                    <span class="diff-old">{{ item.oldValue }}</span>
                    <span class="diff-arrow">→</span>
                    <span class="diff-new">{{ item.newValue }}</span>
                  </div>
                </div>
                <div v-else class="diff-empty" data-test="saved-diff-empty">
                  {{
                    draft?.draft_dirty
                      ? '草稿已修改（差异仅涉及密钥版本或与生效值一致）'
                      : '当前无草稿差异'
                  }}
                </div>
              </div>

              <!-- 表单编辑 -->
              <el-form label-width="170px" class="settings-form">
                <template v-if="selectedGroup === 'payment'">
                  <el-form-item label="微信商户号" :error="fieldErrors.wechat_mch_id">
                    <el-input
                      v-model="form.payment.wechat_mch_id"
                      maxlength="32"
                      placeholder="8~32 位数字；留空表示清空"
                      data-test="payment-mch-id"
                    />
                  </el-form-item>
                  <el-form-item label="微信支付 AppID" :error="fieldErrors.wechat_pay_app_id">
                    <el-input
                      v-model="form.payment.wechat_pay_app_id"
                      maxlength="34"
                      placeholder="wx + 16~32 位小写十六进制"
                      data-test="payment-pay-app-id"
                    />
                  </el-form-item>
                  <el-form-item label="商户证书序列号" :error="fieldErrors.wechat_mch_serial_no">
                    <el-input
                      v-model="form.payment.wechat_mch_serial_no"
                      maxlength="128"
                      data-test="payment-mch-serial"
                    />
                  </el-form-item>
                  <el-form-item label="支付回调地址" :error="fieldErrors.notify_url">
                    <el-input
                      v-model="form.payment.notify_url"
                      maxlength="500"
                      :placeholder="capabilities?.callback_urls.order ?? 'https://...'"
                      data-test="payment-notify-url"
                    />
                  </el-form-item>
                  <el-form-item label="退款回调地址" :error="fieldErrors.refund_notify_url">
                    <el-input
                      v-model="form.payment.refund_notify_url"
                      maxlength="500"
                      :placeholder="capabilities?.callback_urls.refund ?? 'https://...'"
                      data-test="payment-refund-notify-url"
                    />
                  </el-form-item>
                  <el-form-item label="在线支付开关">
                    <el-checkbox
                      v-model="form.payment.online_pay_enabled"
                      data-test="payment-online-enabled"
                    >
                      开启在线支付
                    </el-checkbox>
                  </el-form-item>
                </template>

                <template v-else-if="selectedGroup === 'miniprogram'">
                  <el-form-item label="小程序 AppID" :error="fieldErrors.miniprogram_app_id">
                    <el-input
                      v-model="form.miniprogram.miniprogram_app_id"
                      maxlength="34"
                      placeholder="wx + 16~32 位小写十六进制"
                      data-test="miniprogram-app-id"
                    />
                  </el-form-item>
                </template>

                <template v-else-if="selectedGroup === 'sun_code'">
                  <el-form-item label="太阳码宽度" :error="fieldErrors.sun_code_width">
                    <el-input
                      v-model="form.sun_code.sun_code_width"
                      style="width: 200px"
                      data-test="sun-code-width"
                    />
                    <span class="field-hint">范围 280~1280</span>
                  </el-form-item>
                  <el-form-item label="边线颜色" :error="fieldErrors.line_color">
                    <el-input
                      v-model="form.sun_code.line_color"
                      maxlength="7"
                      placeholder="#000000"
                      style="width: 200px"
                      data-test="sun-code-line-color"
                    />
                  </el-form-item>
                  <el-form-item label="透明底色">
                    <el-checkbox v-model="form.sun_code.is_hyaline" data-test="sun-code-hyaline">
                      透明底色
                    </el-checkbox>
                  </el-form-item>
                  <el-form-item label="小程序版本">
                    <el-select v-model="form.sun_code.env_version" style="width: 220px" data-test="sun-code-env-version">
                      <el-option
                        v-for="item in SUN_CODE_ENVS"
                        :key="item.value"
                        :label="item.label"
                        :value="item.value"
                      />
                    </el-select>
                  </el-form-item>
                </template>

                <!-- 秘密字段 -->
                <template v-if="GROUP_SECRET_FIELDS[selectedGroup].length > 0">
                  <div class="blockhead">
                    <span class="blockhead__title">密钥与凭据</span>
                    <span class="blockhead__hint">只写不回显；状态为掩码 / 指纹口径</span>
                  </div>
                  <el-form-item
                    v-for="field in GROUP_SECRET_FIELDS[selectedGroup]"
                    :key="`${selectedGroup}-${field}`"
                    :label="SECRET_LABELS[field]"
                    :error="fieldErrors[field]"
                  >
                    <div class="secret-box">
                      <div class="secret-status" :data-test="`secret-status-${field}`">
                        当前状态：{{ formatSecretStatus(field) }}
                        <el-tag
                          v-if="isPendingClear(field)"
                          size="small"
                          type="warning"
                          class="inline-tag"
                          data-test="pending-clear-tag"
                        >
                          待清除
                        </el-tag>
                      </div>
                      <el-input
                        v-model="form.secrets[field]"
                        type="password"
                        show-password
                        :placeholder="`重新录入${SECRET_LABELS[field]}（留空表示不修改）`"
                        :data-test="`secret-input-${field}`"
                      />
                      <el-checkbox
                        v-model="form.clears[SECRET_CLEAR_FLAGS[field]]"
                        :disabled="isPendingClear(field)"
                        :data-test="`clear-${field}`"
                      >
                        标记清除{{ isPendingClear(field) ? '（已存在待清除，丢弃草稿或发布生效）' : '' }}
                      </el-checkbox>
                    </div>
                  </el-form-item>
                </template>

                <!-- 平台公钥 -->
                <template v-if="selectedGroup === 'payment'">
                  <div class="blockhead">
                    <span class="blockhead__title">微信支付平台公钥</span>
                    <span class="blockhead__hint">
                      已有公钥回显 PEM 可原样重提；从列表移除并发布后将进入退役窗口
                    </span>
                  </div>
                  <el-form-item label="平台公钥列表" :error="fieldErrors.platform_keys">
                    <div class="platform-keys">
                      <div
                        v-for="(row, index) in form.payment.platform_keys"
                        :key="`${row.key_id}-${index}`"
                        class="platform-key"
                        :data-test="`platform-key-row-${index}`"
                      >
                        <div class="platform-key__head">
                          <span class="platform-key__title">
                            公钥 #{{ index + 1 }}
                            <el-tag
                              v-if="row.status"
                              size="small"
                              :type="row.status === 'active' ? 'success' : 'info'"
                              class="inline-tag"
                            >
                              {{ platformKeyStatusText(row.status) }}
                            </el-tag>
                            <el-tag v-else size="small" type="warning" class="inline-tag">
                              新提交
                            </el-tag>
                          </span>
                          <el-button
                            link
                            type="danger"
                            size="small"
                            :data-test="`remove-platform-key-${index}`"
                            @click="removePlatformKey(index)"
                          >
                            移除（退役）
                          </el-button>
                        </div>
                        <div v-if="row.fingerprint" class="secret-status">
                          指纹：{{ row.fingerprint }}
                        </div>
                        <el-form-item
                          label="key_id"
                          label-width="90px"
                          :error="fieldErrors[`platform_key_${index}_key_id`]"
                        >
                          <el-input
                            v-model="row.key_id"
                            maxlength="128"
                            :disabled="row.active"
                            placeholder="公钥 key_id"
                            :data-test="`platform-key-id-${index}`"
                          />
                        </el-form-item>
                        <el-form-item
                          label="生效时间"
                          label-width="90px"
                          :error="fieldErrors[`platform_key_${index}_not_before`]"
                        >
                          <el-input
                            v-model="row.not_before"
                            placeholder="ISO 时间，如 2026-12-31T00:00:00Z；留空发布时生效"
                            :data-test="`platform-key-not-before-${index}`"
                          />
                        </el-form-item>
                        <el-form-item
                          label="公钥 PEM"
                          label-width="90px"
                          :error="fieldErrors[`platform_key_${index}_pem`]"
                        >
                          <el-input
                            v-model="row.public_key_pem"
                            type="textarea"
                            :rows="3"
                            :data-test="`platform-key-pem-${index}`"
                          />
                        </el-form-item>
                      </div>
                      <el-button
                        size="small"
                        data-test="add-platform-key"
                        @click="addPlatformKey"
                      >
                        添加平台公钥
                      </el-button>
                      <div v-if="retiredPlatformKeys.length > 0" class="retired-keys">
                        <div class="blockhead__hint">历史已退役公钥（只读）</div>
                        <div
                          v-for="key in retiredPlatformKeys"
                          :key="key.key_id"
                          class="secret-status"
                        >
                          {{ key.key_id }} · 退役时间
                          {{ key.retired_after ? formatDateTime(key.retired_after) : '—' }}
                        </div>
                      </div>
                    </div>
                  </el-form-item>
                </template>
              </el-form>

              <!-- 未保存差异 -->
              <div class="diff-block" data-test="pending-form-diff">
                <div class="diff-block__title">当前表单待保存变更（尚未写入草稿）</div>
                <div v-if="formChanges.length > 0" class="diff-list">
                  <div
                    v-for="(item, index) in formChanges"
                    :key="`pending-${item.label}-${index}`"
                    class="diff-row"
                    data-test="pending-diff-row"
                  >
                    <span class="diff-label">{{ item.label }}</span>
                    <span class="diff-old">{{ item.oldValue }}</span>
                    <span class="diff-arrow">→</span>
                    <span class="diff-new">{{ item.newValue }}</span>
                  </div>
                </div>
                <div v-else class="diff-empty">表单与已保存草稿一致</div>
              </div>

              <div class="editor-actions">
                <el-button
                  type="primary"
                  :loading="saveLoading"
                  :disabled="!canEditSelected || formChanges.length === 0"
                  data-test="save-draft"
                  @click="openSaveConfirm"
                >
                  保存草稿
                </el-button>
                <el-button
                  type="success"
                  :disabled="!canEditSelected || !canPublishCurrentDraft"
                  data-test="publish-draft"
                  @click="openPublishConfirm"
                >
                  发布当前组草稿
                </el-button>
                <el-button
                  type="danger"
                  plain
                  :disabled="!canEditSelected || !draft?.draft_dirty"
                  data-test="discard-draft"
                  @click="openDiscardConfirm"
                >
                  丢弃草稿
                </el-button>
                <span v-if="formChanges.length > 0 && draft?.draft_dirty" class="action-hint" data-test="publish-needs-save">
                  有未保存到草稿的表单修改，发布前请先保存草稿
                </span>
              </div>

              <!-- 历史修订与回滚草稿 -->
              <div class="revisions-block">
                <div class="blockhead">
                  <span class="blockhead__title">历史修订（供生成回滚草稿）</span>
                  <span class="blockhead__hint">
                    回滚只生成新草稿，不直接生效；生成后需补齐缺失密钥并另行发布
                  </span>
                </div>
                <el-table :data="revisions" size="small" data-test="revisions-table">
                  <el-table-column label="选择" width="80">
                    <template #default="{ row }">
                      <el-button
                        size="small"
                        :type="selectedRevisionNo === row.revision_no ? 'primary' : 'default'"
                        :data-test="`select-revision-${row.revision_no}`"
                        @click="selectedRevisionNo = row.revision_no"
                      >
                        {{ selectedRevisionNo === row.revision_no ? '已选' : '选择' }}
                      </el-button>
                    </template>
                  </el-table-column>
                  <el-table-column prop="revision_no" label="修订号" width="90" />
                  <el-table-column prop="config_version" label="配置版本" width="100" />
                  <el-table-column label="状态" width="100">
                    <template #default="{ row }">
                      <el-tag v-if="row.active" size="small" type="success">当前生效</el-tag>
                      <span v-else>历史</span>
                    </template>
                  </el-table-column>
                  <el-table-column prop="change_summary" label="变更说明" min-width="180" show-overflow-tooltip>
                    <template #default="{ row }">{{ row.change_summary || '—' }}</template>
                  </el-table-column>
                  <el-table-column label="确认项" min-width="160" show-overflow-tooltip>
                    <template #default="{ row }">{{ revisionAttestationText(row.attestations) }}</template>
                  </el-table-column>
                  <el-table-column label="创建时间" width="180">
                    <template #default="{ row }">{{ shortRevisionTime(row.created_at) }}</template>
                  </el-table-column>
                </el-table>
                <el-empty v-if="revisions.length === 0" description="暂无历史修订" :image-size="60" />
                <div class="rollback-bar">
                  <el-input
                    v-model="rollbackReason"
                    maxlength="500"
                    placeholder="回滚原因（必填，1~500 字）"
                    style="max-width: 360px"
                    data-test="rollback-reason"
                  />
                  <el-button
                    type="warning"
                    :disabled="!canRollbackSelected || !selectedRevision || draftLoading"
                    data-test="rollback-generate"
                    @click="openRollbackConfirm"
                  >
                    从所选版本生成回滚草稿
                  </el-button>
                  <span v-if="!canRollbackSelected" class="action-hint">
                    生成回滚草稿需要 settings.credentials.manage
                  </span>
                </div>
              </div>
            </div>
          </el-card>
        </template>
      </div>
    </template>

    <!-- 保存草稿确认 -->
    <ChangeConfirmDialog
      v-model="saveVisible"
      :title="`确认保存${GROUP_LABELS[selectedGroup]}草稿`"
      :changes="saveChanges"
      :loading="saveLoading"
      :error="saveError"
      :error-detail="saveDetail"
      note="仅保存草稿，不立即生效；发布前需再次确认。当前差异为相对已保存草稿的待提交变更。"
      confirm-text="确认保存草稿"
      @confirm="confirmSave"
    >
      <el-form
        v-if="selectedGroup !== 'sun_code'"
        label-width="120px"
        @submit.prevent
      >
        <el-form-item label="当前登录密码" required>
          <el-input
            v-model="savePassword"
            type="password"
            show-password
            placeholder="敏感组保存草稿需校验当前登录密码"
            data-test="save-current-password"
          />
        </el-form-item>
      </el-form>
      <div v-else class="dialog-hint">太阳码配置组保存草稿无需密码。</div>
    </ChangeConfirmDialog>

    <!-- 发布确认 -->
    <ChangeConfirmDialog
      v-model="publishVisible"
      :title="`确认发布${GROUP_LABELS[selectedGroup]}草稿`"
      :changes="publishChanges"
      :loading="publishLoading"
      :error="publishError"
      :error-detail="publishDetail"
      note="发布只包含已保存草稿，将生成新配置版本并立即生效。"
      confirm-text="确认发布"
      width="680px"
      @confirm="confirmPublish"
    >
      <div class="publish-options">
        <div class="publish-env">
          环境：{{ environmentLabel }}
          <el-tag
            v-if="requiredAttestations.length > 0"
            size="small"
            type="warning"
            class="inline-tag"
          >
            本次发布需先勾选 {{ requiredAttestations.length }} 项确认
          </el-tag>
        </div>
        <el-checkbox
          v-for="item in ATTESTATION_ORDER"
          :key="item"
          v-model="publishAttestations[item]"
          :data-test="`attestation-${item}`"
          class="attestation-item"
        >
          {{ ATTESTATION_LABELS[item].label }}
          <el-tag
            v-if="requiredAttestations.includes(item)"
            size="small"
            type="danger"
            class="inline-tag"
          >
            必选
          </el-tag>
          <span class="attestation-desc">{{ ATTESTATION_LABELS[item].description }}</span>
        </el-checkbox>

        <el-form
          v-if="selectedGroup !== 'sun_code'"
          label-width="120px"
          @submit.prevent
        >
          <el-form-item label="当前登录密码" required>
            <el-input
              v-model="publishPassword"
              type="password"
              show-password
              placeholder="敏感组发布需校验当前登录密码"
              data-test="publish-current-password"
            />
          </el-form-item>
        </el-form>
        <div v-else class="dialog-hint">太阳码单组发布无需密码。</div>

        <template v-if="selectedGroup === 'payment'">
          <el-form label-width="150px" @submit.prevent>
            <el-form-item label="平台公钥退役窗口">
              <el-input
                v-model="retireWindowHours"
                style="width: 140px"
                data-test="retire-window-hours"
              />
              <span class="field-hint">小时，1~72；默认 24</span>
            </el-form-item>
            <el-form-item label="延长窗口确认">
              <el-checkbox v-model="extendedRetire" data-test="extended-retire">
                退役窗口超过 24 小时（需勾选）
              </el-checkbox>
            </el-form-item>
            <el-form-item v-if="removableKeys.length > 0" label="紧急退役公钥">
              <el-checkbox-group v-model="emergencyRetireKeyIds">
                <el-checkbox
                  v-for="key in removableKeys"
                  :key="key.key_id"
                  :value="key.key_id"
                  :data-test="`emergency-retire-${key.key_id}`"
                >
                  {{ key.key_id }}（立即退役）
                </el-checkbox>
              </el-checkbox-group>
            </el-form-item>
          </el-form>
        </template>
      </div>
    </ChangeConfirmDialog>

    <!-- 丢弃确认 -->
    <ChangeConfirmDialog
      v-model="discardVisible"
      :title="`确认丢弃${GROUP_LABELS[selectedGroup]}草稿`"
      :changes="discardChanges"
      :loading="discardLoading"
      :error="discardError"
      :error-detail="discardDetail"
      note="丢弃后该组草稿改动、待清除项与未保存的表单修改都将清空，且不可恢复。"
      confirm-text="确认丢弃"
      confirm-type="danger"
      @confirm="confirmDiscard"
    >
      <el-form
        v-if="selectedGroup !== 'sun_code'"
        label-width="120px"
        @submit.prevent
      >
        <el-form-item label="当前登录密码" required>
          <el-input
            v-model="discardPassword"
            type="password"
            show-password
            placeholder="丢弃敏感组草稿需校验当前登录密码"
            data-test="discard-current-password"
          />
        </el-form-item>
      </el-form>
      <div v-else class="dialog-hint">太阳码配置组丢弃草稿无需密码。</div>
    </ChangeConfirmDialog>

    <!-- 回滚确认 -->
    <ChangeConfirmDialog
      v-model="rollbackVisible"
      :title="`从历史修订生成${GROUP_LABELS[selectedGroup]}回滚草稿`"
      :changes="rollbackChanges"
      :loading="rollbackLoading"
      :error="rollbackError"
      :error-detail="rollbackDetail"
      note="仅生成新草稿，不直接改变生效配置；生成后需补齐缺失密钥并另行发布。"
      confirm-text="确认生成回滚草稿"
      @confirm="confirmRollback"
    >
      <el-form label-width="120px" @submit.prevent>
        <el-form-item label="当前登录密码" required>
          <el-input
            v-model="rollbackPassword"
            type="password"
            show-password
            placeholder="生成回滚草稿需校验当前登录密码"
            data-test="rollback-current-password"
          />
        </el-form-item>
      </el-form>
    </ChangeConfirmDialog>

    <!-- 回切 env 确认 -->
    <ChangeConfirmDialog
      v-model="revertVisible"
      :title="'确认将支付来源回切到 env'"
      :changes="revertChanges"
      :loading="revertLoading"
      :error="revertError"
      :error-detail="revertDetail"
      note="回切后支付来源由环境变量接管、在线支付关闭，并立即生成新配置版本。"
      confirm-text="确认回切 env"
      confirm-type="danger"
      @confirm="confirmRevert"
    >
      <el-form label-width="120px" @submit.prevent>
        <el-form-item label="回切原因" required>
          <el-select v-model="revertReasonCode" placeholder="请选择" data-test="revert-reason-code">
            <el-option
              v-for="(label, code) in REVERT_REASON_LABELS"
              :key="code"
              :label="label"
              :value="code"
            />
          </el-select>
        </el-form-item>
        <el-form-item label="当前登录密码" required>
          <el-input
            v-model="revertPassword"
            type="password"
            show-password
            placeholder="回切支付来源需校验当前登录密码"
            data-test="revert-current-password"
          />
        </el-form-item>
      </el-form>
    </ChangeConfirmDialog>

    <!-- 快照重载确认 -->
    <ChangeConfirmDialog
      v-model="reloadVisible"
      :title="'确认重载本实例配置快照'"
      :changes="[{ label: '快照', oldValue: '当前实例内存快照', newValue: '从数据库重新加载' }]"
      :loading="reloadLoading"
      :error="reloadError"
      :error-detail="reloadDetail"
      note="仅重载当前实例的内存快照，不修改数据库配置，也不影响其他实例。"
      confirm-text="确认重载"
      @confirm="confirmReload"
    />

    <!-- 审计查看 -->
    <el-dialog v-model="auditVisible" title="配置中心操作审计" width="900px">
      <div class="audit-toolbar">
        <el-select
          v-model="auditAction"
          style="width: 240px"
          data-test="audit-action-filter"
          @change="loadAudit"
        >
          <el-option
            v-for="item in CONFIG_AUDIT_ACTIONS"
            :key="item.value"
            :label="item.label"
            :value="item.value"
          />
        </el-select>
        <el-button :loading="auditLoading" data-test="audit-refresh" @click="loadAudit">
          刷新
        </el-button>
      </div>
      <el-alert
        v-if="auditForbidden"
        type="error"
        :closable="false"
        show-icon
        :title="auditForbidden"
        data-test="audit-forbidden"
      />
      <el-alert
        v-else-if="auditError"
        type="error"
        :closable="false"
        show-icon
        :title="auditError"
      />
      <template v-else>
        <el-table
          v-loading="auditLoading"
          :data="auditRows"
          size="small"
          data-test="config-audit-table"
        >
          <el-table-column label="时间" width="170">
            <template #default="{ row }">{{ shortRevisionTime(row.created_at) }}</template>
          </el-table-column>
          <el-table-column prop="action" label="动作" min-width="200" />
          <el-table-column prop="actor_identity" label="操作人" width="130">
            <template #default="{ row }">{{ row.actor_identity || `#${row.actor_user_id ?? '—'}` }}</template>
          </el-table-column>
          <el-table-column label="对象" width="160">
            <template #default="{ row }">{{ row.object_type }} {{ row.object_id ?? '' }}</template>
          </el-table-column>
          <el-table-column label="结果" width="80">
            <template #default="{ row }">
              <el-tag size="small" :type="row.result === 'ok' ? 'success' : 'danger'">
                {{ row.result === 'ok' ? '成功' : '失败' }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="90">
            <template #default="{ row }">
              <el-button
                link
                type="primary"
                size="small"
                data-test="open-config-audit-detail"
                @click="openAuditDetail(row)"
              >
                详情
              </el-button>
            </template>
          </el-table-column>
        </el-table>
        <el-empty v-if="!auditLoading && auditRows.length === 0" description="暂无审计记录" :image-size="60" />
      </template>
      <template #footer>
        <el-button @click="auditVisible = false">关闭</el-button>
      </template>
    </el-dialog>

    <el-drawer v-model="auditDetailVisible" title="审计日志详情" size="620px">
      <div v-if="auditDetailLoading" class="diff-empty">加载中…</div>
      <template v-else-if="auditDetail">
        <el-descriptions :column="1" border size="small" data-test="config-audit-detail">
          <el-descriptions-item label="日志 id">{{ auditDetail.id }}</el-descriptions-item>
          <el-descriptions-item label="时间">{{ auditDetail.created_at || '—' }}</el-descriptions-item>
          <el-descriptions-item label="动作">{{ auditDetail.action }}</el-descriptions-item>
          <el-descriptions-item label="对象">
            {{ auditDetail.object_type }} {{ auditDetail.object_id ?? '' }}
          </el-descriptions-item>
          <el-descriptions-item label="结果">
            {{ auditDetail.result === 'ok' ? '成功' : '失败' }}
          </el-descriptions-item>
          <el-descriptions-item label="request_id">
            {{ auditDetail.request_id || '—' }}
          </el-descriptions-item>
        </el-descriptions>
        <div class="payload-grid">
          <div>
            <div class="payload-title">变更前（before_data，已脱敏）</div>
            <pre class="payload-pre">{{ payloadText(auditDetail.before_data) }}</pre>
          </div>
          <div>
            <div class="payload-title">变更后（after_data，已脱敏）</div>
            <pre class="payload-pre">{{ payloadText(auditDetail.after_data) }}</pre>
          </div>
        </div>
      </template>
    </el-drawer>
  </div>
</template>

<style scoped>
.config-center-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.config-center-view__body {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.card-head {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: var(--space-3);
  margin-bottom: var(--space-3);
}

.blockhead {
  display: flex;
  align-items: baseline;
  gap: var(--space-2);
  margin: var(--space-4) 0 var(--space-2);
}

.blockhead__title {
  font-size: var(--font-section-title-size);
  font-weight: var(--font-weight-medium);
  color: var(--color-text-primary);
}

.blockhead__hint {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.inline-tag {
  margin-right: var(--space-1);
}

.overview-desc {
  margin-bottom: var(--space-3);
}

.mono-passive {
  font-family: var(--font-family-mono);
  font-size: var(--font-mono-size);
  color: var(--color-text-secondary);
  word-break: break-all;
}

.group-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: var(--space-3);
}

@media (max-width: 1100px) {
  .group-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

.group-card {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  padding: var(--space-3);
  border: 1px solid var(--color-border-subtle);
  border-radius: var(--radius-card);
  background: var(--color-bg-subtle);
}

.group-card.is-active {
  border-color: var(--color-primary);
}

.group-card__head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: var(--space-2);
}

.group-card__title {
  font-weight: var(--font-weight-medium);
  color: var(--color-text-primary);
}

.group-card__meta,
.group-card__summary {
  display: flex;
  flex-direction: column;
  gap: 2px;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
  word-break: break-all;
}

.overview-actions {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  margin-top: var(--space-3);
}

.overview-actions__hint,
.action-hint,
.field-hint {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.editor-meta {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-2);
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
}

.section-alert {
  margin-bottom: var(--space-3);
}

.settings-form {
  max-width: 860px;
  padding: var(--space-2) 0;
}

.secret-box {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
  width: 100%;
}

.secret-status {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
  word-break: break-all;
}

.diff-block {
  margin: var(--space-3) 0;
  padding: var(--space-3);
  border: 1px solid var(--color-border-subtle);
  border-radius: var(--radius-card);
  background: var(--color-bg-subtle);
}

.diff-block__title {
  font-weight: var(--font-weight-medium);
  margin-bottom: var(--space-2);
}

.diff-list {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
  max-height: 260px;
  overflow-y: auto;
}

.diff-row {
  display: grid;
  grid-template-columns: minmax(110px, 160px) minmax(0, 1fr) 20px minmax(0, 1fr);
  gap: var(--space-2);
  align-items: start;
  font-size: var(--font-table-size);
  line-height: var(--font-table-line-height);
}

.diff-label {
  color: var(--color-text-secondary);
  font-weight: var(--font-weight-medium);
}

.diff-old {
  color: var(--color-text-tertiary);
  word-break: break-all;
}

.diff-arrow {
  text-align: center;
  color: var(--color-text-tertiary);
}

.diff-new {
  color: var(--color-text-primary);
  font-weight: var(--font-weight-medium);
  word-break: break-all;
}

.diff-empty {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
}

.platform-keys {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  width: 100%;
}

.platform-key {
  padding: var(--space-2);
  border: 1px solid var(--color-border-subtle);
  border-radius: var(--radius-tag);
  background: var(--color-bg-subtle);
}

.platform-key__head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: var(--space-2);
  margin-bottom: var(--space-1);
}

.platform-key__title {
  font-weight: var(--font-weight-medium);
}

.retired-keys {
  margin-top: var(--space-2);
}

.editor-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-2);
  margin: var(--space-3) 0;
}

.revisions-block {
  margin-top: var(--space-4);
}

.rollback-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-2);
  margin-top: var(--space-3);
}

.dialog-hint {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
}

.publish-options {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
}

.publish-env {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
}

.attestation-item {
  display: flex;
  align-items: flex-start;
  margin-right: 0;
  height: auto;
  white-space: normal;
}

.attestation-desc {
  display: block;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.audit-toolbar {
  display: flex;
  gap: var(--space-2);
  margin-bottom: var(--space-3);
}

.payload-grid {
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
  margin-top: var(--space-3);
}

.payload-title {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  margin-bottom: var(--space-1);
}

.payload-pre {
  margin: 0;
  padding: var(--space-3);
  background: var(--color-bg-subtle);
  border: 1px solid var(--color-border-subtle);
  border-radius: var(--radius-tag);
  font-size: var(--font-mono-size);
  line-height: var(--font-mono-line-height);
  white-space: pre-wrap;
  word-break: break-all;
  max-height: 320px;
  overflow: auto;
}
</style>
