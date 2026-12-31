/**
 * 配置中心后台页纯逻辑：分组表单 ↔ 草稿快照、已保存草稿差异、待保存差异、
 * 草稿/发布/回切/丢弃/回滚载荷与发布前二次确认（attestation）计算。
 *
 * 后端只回秘密状态/掩码/指纹，绝不在本模块保存或回显明文。
 */

import type {
  CredentialStateView,
  DiscardRequest,
  DraftDetailView,
  DraftEnvelope,
  DraftSecretField,
  DraftSecretState,
  GroupRevisionItem,
  PlatformKeyView,
  PublishRequest,
  RollbackCreateRequest,
  SettingsAttestation,
  SettingsEnvironment,
  SettingsGroup,
  SettingsStateView,
  SunCodeEnvVersion,
  SunCodeValues,
} from '@/api/settings'
import type { ChangeItem } from '@/utils/changes'
import { truncateText } from '@/utils/changes'

export const GROUP_ORDER: SettingsGroup[] = ['payment', 'miniprogram', 'sun_code', 'map']

export const GROUP_LABELS: Record<SettingsGroup, string> = {
  payment: '支付配置',
  miniprogram: '小程序配置',
  sun_code: '太阳码配置',
  map: '地图凭据',
}

export const GROUP_HINTS: Record<SettingsGroup, string> = {
  payment: '微信支付商户参数、APIv3 密钥、商户私钥与平台公钥',
  miniprogram: '小程序 AppID 与 AppSecret',
  sun_code: '太阳码宽度、边线颜色、透明底色与小程序版本',
  map: '高德地图 Key 与安全密钥',
}

export const SECRET_LABELS: Record<DraftSecretField, string> = {
  api_v3_key: '支付 API v3 密钥',
  mch_private_key: '支付商户私钥',
  app_secret: '小程序 AppSecret',
  amap_key: '高德地图 Key',
  amap_security_code: '高德安全密钥',
}

export const GROUP_SECRET_FIELDS: Record<SettingsGroup, DraftSecretField[]> = {
  payment: ['api_v3_key', 'mch_private_key'],
  miniprogram: ['app_secret'],
  sun_code: [],
  map: ['amap_key', 'amap_security_code'],
}

export const SECRET_CLEAR_FLAGS: Record<DraftSecretField, string> = {
  api_v3_key: 'api_v3_key_clear',
  mch_private_key: 'mch_private_key_clear',
  app_secret: 'app_secret_clear',
  amap_key: 'amap_key_clear',
  amap_security_code: 'amap_security_code_clear',
}

export const ENVIRONMENT_LABELS: Record<SettingsEnvironment, string> = {
  production: '生产环境',
  development: '开发 / 测试环境',
}

export const ATTESTATION_ORDER: SettingsAttestation[] = [
  'trial_warning_confirmed',
  'external_checklist_confirmed',
  'merchant_identity_initial_bind_confirmed',
  'appid_namespace_warning_confirmed',
  'appsecret_corotation_confirmed',
]

export const ATTESTATION_LABELS: Record<SettingsAttestation, { label: string; description: string }> = {
  trial_warning_confirmed: {
    label: '已确认非生产环境试用风险',
    description: '非生产环境发布支付/小程序/地图配置前确认风险自担。',
  },
  external_checklist_confirmed: {
    label: '已完成外部发布检查清单',
    description: '支付参数发布前已核对商户号、证书、回调地址与密钥材料。',
  },
  merchant_identity_initial_bind_confirmed: {
    label: '确认首次绑定商户身份',
    description: '商户号与 AppID 首次发布绑定后不可自行变更，需确认无历史微信支付订单。',
  },
  appid_namespace_warning_confirmed: {
    label: '已知悉 AppID 命名空间',
    description: '修改小程序 AppID 或支付 AppID 会影响登录/支付身份空间。',
  },
  appsecret_corotation_confirmed: {
    label: '已确认多密钥轮换',
    description: '同次发布同时轮换 2 个及以上敏感密钥，需确认外部系统同步更新。',
  },
}

export const CONFIG_AUDIT_ACTIONS: Array<{ value: string; label: string }> = [
  { value: '', label: '全部动作（最近记录）' },
  { value: 'settings.draft.saved', label: '草稿保存' },
  { value: 'settings.draft.published', label: '草稿发布' },
  { value: 'settings.draft.discarded', label: '草稿丢弃' },
  { value: 'settings.draft.rollback_generated', label: '生成回滚草稿' },
  { value: 'settings.config.reverted_env', label: '支付来源回切 env' },
  { value: 'settings.config.gate_blocked', label: '发布拦截' },
  { value: 'settings.confirm.denied', label: '密码确认失败' },
  { value: 'secret.updated', label: '密钥更新' },
  { value: 'secret.cleared', label: '密钥清除' },
  { value: 'payment.identity.bound_initial', label: '商户身份首次绑定' },
  { value: 'payment.identity.lock_blocked', label: '商户身份锁定拦截' },
]

export const SUN_CODE_ENVS: Array<{ value: SunCodeEnvVersion; label: string }> = [
  { value: 'release', label: '正式版 release' },
  { value: 'trial', label: '体验版 trial' },
  { value: 'develop', label: '开发版 develop' },
]

export const PAYMENT_VALUE_FIELDS = [
  'wechat_mch_id',
  'wechat_pay_app_id',
  'wechat_mch_serial_no',
  'notify_url',
  'refund_notify_url',
  'online_pay_enabled',
] as const

export const SUN_CODE_VALUE_FIELDS = [
  'sun_code_width',
  'line_color',
  'is_hyaline',
  'env_version',
] as const

export const VALUE_LABELS: Record<string, string> = {
  wechat_mch_id: '微信商户号',
  wechat_pay_app_id: '微信支付 AppID',
  wechat_mch_serial_no: '商户证书序列号',
  notify_url: '支付回调地址',
  refund_notify_url: '退款回调地址',
  online_pay_enabled: '在线支付开关',
  miniprogram_app_id: '小程序 AppID',
  sun_code_width: '太阳码宽度',
  line_color: '边线颜色',
  is_hyaline: '透明底色',
  env_version: '小程序版本',
}

export interface PlatformKeyFormRow {
  key_id: string
  public_key_pem: string
  not_before: string
  /** 来自 E1 的状态元信息（只读展示）。 */
  status?: string
  fingerprint?: string
  retired_after?: string | null
  /** 发布前已生效（用于展示「已生效」与退役提示）。 */
  active?: boolean
}

export interface PaymentForm {
  wechat_mch_id: string
  wechat_pay_app_id: string
  wechat_mch_serial_no: string
  notify_url: string
  refund_notify_url: string
  online_pay_enabled: boolean
  platform_keys: PlatformKeyFormRow[]
}

export interface MiniprogramForm {
  miniprogram_app_id: string
}

export interface SunCodeForm {
  sun_code_width: string
  line_color: string
  is_hyaline: boolean
  env_version: SunCodeEnvVersion
}

export interface ConfigEditorForm {
  payment: PaymentForm
  miniprogram: MiniprogramForm
  sun_code: SunCodeForm
  map: Record<string, never>
  secrets: Record<DraftSecretField, string>
  clears: Record<string, boolean>
  pendingClears: string[]
}

export function emptyEditorForm(): ConfigEditorForm {
  return {
    payment: {
      wechat_mch_id: '',
      wechat_pay_app_id: '',
      wechat_mch_serial_no: '',
      notify_url: '',
      refund_notify_url: '',
      online_pay_enabled: false,
      platform_keys: [],
    },
    miniprogram: { miniprogram_app_id: '' },
    sun_code: {
      sun_code_width: '430',
      line_color: '#000000',
      is_hyaline: false,
      env_version: 'release',
    },
    map: {},
    secrets: {
      api_v3_key: '',
      mch_private_key: '',
      app_secret: '',
      amap_key: '',
      amap_security_code: '',
    },
    clears: {},
    pendingClears: [],
  }
}

// ---------------------------------------------------------------- 快照

export interface SecretSnapshot {
  configured: boolean
  masked?: string | null
  fingerprint?: string | null
  decryptError?: boolean
  marking?: 'write' | 'clear'
}

export interface PlatformKeySnapshot {
  key_id: string
  public_key_pem?: string
  not_before?: string
  status?: string
  fingerprint?: string
}

export interface GroupSnapshot {
  values: Record<string, unknown>
  secrets: Partial<Record<DraftSecretField, SecretSnapshot>>
  clears: string[]
  platformKeys: PlatformKeySnapshot[]
}

function str(value: unknown): string {
  return typeof value === 'string' ? value : value === null || value === undefined ? '' : String(value)
}

function bool(value: unknown, fallback = false): boolean {
  return typeof value === 'boolean' ? value : fallback
}

function num(value: unknown, fallback: number): number {
  if (typeof value === 'number' && Number.isFinite(value)) return value
  if (typeof value === 'string' && value.trim() !== '') {
    const parsed = Number(value)
    if (Number.isFinite(parsed)) return parsed
  }
  return fallback
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function secretSnapshotFromState(state: CredentialStateView | undefined): SecretSnapshot {
  if (!state) return { configured: false }
  return {
    configured: state.configured,
    masked: state.masked_tail ?? null,
    fingerprint: state.fingerprint_sha256 ?? null,
    decryptError: state.decrypt_error,
  }
}

/** 从 E1 聚合状态提取该组 active 秘密状态（只回掩码/指纹）。 */
export function activeSecretsFromState(
  state: SettingsStateView,
  group: SettingsGroup,
): Partial<Record<DraftSecretField, SecretSnapshot>> {
  const out: Partial<Record<DraftSecretField, SecretSnapshot>> = {}
  if (group === 'payment') {
    for (const field of GROUP_SECRET_FIELDS.payment) {
      const found =
        state.payment.key_states.find((item) => item.field === field) ??
        (field === 'api_v3_key'
          ? state.payment.key_states[0]
          : field === 'mch_private_key'
            ? state.payment.key_states[1]
            : undefined)
      out[field] = secretSnapshotFromState(found)
    }
  } else if (group === 'miniprogram') {
    out.app_secret = secretSnapshotFromState(state.miniprogram.app_secret_state)
  } else if (group === 'map') {
    out.amap_key = secretSnapshotFromState(state.map.amap_key_state)
    out.amap_security_code = secretSnapshotFromState(state.map.amap_security_code_state)
  }
  return out
}

function secretsFromDraftStates(
  states: DraftSecretState[],
  clears: string[] = [],
): Partial<Record<DraftSecretField, SecretSnapshot>> {
  const out: Partial<Record<DraftSecretField, SecretSnapshot>> = {}
  for (const state of states) {
    const pendingClear = clears.includes(SECRET_CLEAR_FLAGS[state.field])
    out[state.field] = {
      configured: state.configured,
      masked: state.masked_tail ?? null,
      fingerprint: state.fingerprint_sha256 ?? null,
      ...(pendingClear && !state.configured ? { marking: 'clear' as const } : {}),
    }
  }
  return out
}

function platformKeysFromValues(values: Record<string, unknown>): PlatformKeySnapshot[] {
  const raw = values.platform_keys
  if (!Array.isArray(raw)) return []
  return raw
    .filter(isRecord)
    .map((item) => ({
      key_id: str(item.key_id),
      public_key_pem: str(item.public_key_pem),
      not_before: str(item.not_before) || undefined,
    }))
    .filter((item) => item.key_id !== '')
}

export function activeSnapshot(
  group: SettingsGroup,
  detail: DraftDetailView,
  activeSecrets: Partial<Record<DraftSecretField, SecretSnapshot>>,
): GroupSnapshot {
  return {
    values: { ...detail.active_values },
    secrets: activeSecrets,
    clears: [],
    platformKeys: group === 'payment' ? platformKeysFromValues(detail.active_values) : [],
  }
}

export function effectiveSnapshot(group: SettingsGroup, detail: DraftDetailView): GroupSnapshot {
  return {
    values: { ...detail.effective_values },
    secrets: secretsFromDraftStates(detail.secrets_state, detail.clears_pending),
    clears: [...detail.clears_pending],
    platformKeys: group === 'payment' ? platformKeysFromValues(detail.effective_values) : [],
  }
}

function platformRowsFromDetail(
  detail: DraftDetailView,
  platformKeyViews: PlatformKeyView[],
): PlatformKeyFormRow[] {
  const meta = new Map(platformKeyViews.map((item) => [item.key_id, item]))
  const activeIds = new Set(platformKeysFromValues(detail.active_values).map((k) => k.key_id))
  let rows = platformKeysFromValues(detail.effective_values)
  if (rows.length === 0 && !Array.isArray(detail.effective_values.platform_keys)) {
    rows = platformKeysFromValues(detail.active_values)
  }
  if (
    rows.length === 0 &&
    !Array.isArray(detail.effective_values.platform_keys) &&
    !Array.isArray(detail.active_values.platform_keys) &&
    platformKeyViews.length > 0
  ) {
    rows = platformKeyViews
      .filter((item) => item.status === 'active')
      .map((item) => ({
        key_id: item.key_id,
        public_key_pem: item.public_key_pem,
        not_before: '',
      }))
  }
  return rows.map((row) => {
    const info = meta.get(row.key_id)
    return {
      key_id: row.key_id,
      public_key_pem: row.public_key_pem ?? info?.public_key_pem ?? '',
      not_before: row.not_before ?? '',
      status: info?.status,
      fingerprint: info?.fingerprint,
      retired_after: info?.retired_after ?? null,
      active: activeIds.has(row.key_id) || info?.status === 'active',
    }
  })
}

/** 从按组草稿读模型恢复编辑表单（刷新恢复草稿与有效值）。 */
export function editorFormFromDraft(
  group: SettingsGroup,
  detail: DraftDetailView,
  options: {
    platformKeyViews?: PlatformKeyView[]
    sunCodeFallback?: SunCodeValues
  } = {},
): ConfigEditorForm {
  const form = emptyEditorForm()
  const effective = detail.effective_values
  if (group === 'payment') {
    form.payment = {
      wechat_mch_id: str(effective.wechat_mch_id),
      wechat_pay_app_id: str(effective.wechat_pay_app_id),
      wechat_mch_serial_no: str(effective.wechat_mch_serial_no),
      notify_url: str(effective.notify_url),
      refund_notify_url: str(effective.refund_notify_url),
      online_pay_enabled: bool(effective.online_pay_enabled),
      platform_keys: platformRowsFromDetail(detail, options.platformKeyViews ?? []),
    }
  } else if (group === 'miniprogram') {
    form.miniprogram = { miniprogram_app_id: str(effective.miniprogram_app_id) }
  } else if (group === 'sun_code') {
    const fallback = options.sunCodeFallback
    form.sun_code = {
      sun_code_width: str(effective.sun_code_width ?? fallback?.sun_code_width ?? 430),
      line_color: str(effective.line_color ?? fallback?.line_color ?? '#000000'),
      is_hyaline: bool(effective.is_hyaline ?? fallback?.is_hyaline ?? false),
      env_version: (str(effective.env_version ?? fallback?.env_version ?? 'release') ||
        'release') as SunCodeEnvVersion,
    }
  }
  form.pendingClears = [...detail.clears_pending]
  const clears: Record<string, boolean> = {}
  for (const field of GROUP_SECRET_FIELDS[group]) {
    clears[SECRET_CLEAR_FLAGS[field]] = detail.clears_pending.includes(SECRET_CLEAR_FLAGS[field])
  }
  form.clears = clears
  return form
}

function normalizedPlatformKeys(
  rows: Array<{ key_id: string; public_key_pem?: string; not_before?: string }>,
): PlatformKeySnapshot[] {
  return rows
    .map((row) => ({
      key_id: row.key_id.trim(),
      public_key_pem: (row.public_key_pem ?? '').trim(),
      not_before: (row.not_before ?? '').trim() || undefined,
    }))
    .filter((row) => row.key_id !== '' || (row.public_key_pem ?? '') !== '')
    .sort((a, b) => a.key_id.localeCompare(b.key_id))
}

function selectedNewClearFlags(group: SettingsGroup, form: ConfigEditorForm): string[] {
  const pending = new Set(form.pendingClears)
  return GROUP_SECRET_FIELDS[group]
    .map((field) => SECRET_CLEAR_FLAGS[field])
    .filter((flag) => form.clears[flag] === true && !pending.has(flag))
    .sort()
}

/** 当前表单快照（与 active/effective 同口径，用于差异与载荷构建）。 */
export function formSnapshot(
  group: SettingsGroup,
  form: ConfigEditorForm,
  detail: DraftDetailView,
): GroupSnapshot {
  const values: Record<string, unknown> = {}
  let platformKeys: PlatformKeySnapshot[] = []
  if (group === 'payment') {
    values.wechat_mch_id = form.payment.wechat_mch_id.trim()
    values.wechat_pay_app_id = form.payment.wechat_pay_app_id.trim()
    values.wechat_mch_serial_no = form.payment.wechat_mch_serial_no.trim()
    values.notify_url = form.payment.notify_url.trim()
    values.refund_notify_url = form.payment.refund_notify_url.trim()
    values.online_pay_enabled = form.payment.online_pay_enabled
    platformKeys = normalizedPlatformKeys(form.payment.platform_keys)
  } else if (group === 'miniprogram') {
    values.miniprogram_app_id = form.miniprogram.miniprogram_app_id.trim()
  } else if (group === 'sun_code') {
    const widthText = form.sun_code.sun_code_width.trim()
    values.sun_code_width = /^\d+$/.test(widthText) ? Number(widthText) : widthText
    values.line_color = form.sun_code.line_color.trim().toLowerCase()
    values.is_hyaline = form.sun_code.is_hyaline
    values.env_version = form.sun_code.env_version
  }

  const baseSecrets = secretsFromDraftStates(detail.secrets_state)
  const secrets: Partial<Record<DraftSecretField, SecretSnapshot>> = {}
  const newClears = new Set(selectedNewClearFlags(group, form))
  for (const field of GROUP_SECRET_FIELDS[group]) {
    const writeValue = form.secrets[field].trim()
    if (writeValue) {
      secrets[field] = {
        configured: true,
        masked: '重新录入（只写不回显）',
        fingerprint: null,
        marking: 'write',
      }
    } else if (newClears.has(SECRET_CLEAR_FLAGS[field])) {
      secrets[field] = { configured: false, masked: null, fingerprint: null, marking: 'clear' }
    } else {
      secrets[field] = baseSecrets[field] ?? { configured: false }
    }
  }
  return {
    values,
    secrets,
    clears: [...form.pendingClears, ...newClears].sort(),
    platformKeys,
  }
}

// ---------------------------------------------------------------- 差异

function displayValue(key: string, value: unknown): string {
  if (value === null || value === undefined || value === '') return '—'
  if (typeof value === 'boolean') return value ? '开启' : '关闭'
  if (key === 'env_version') {
    return SUN_CODE_ENVS.find((item) => item.value === value)?.label ?? String(value)
  }
  if (key === 'line_color') return String(value)
  return truncateText(String(value))
}

function displaySecret(secret: SecretSnapshot | undefined): string {
  const snap = secret ?? { configured: false }
  if (!snap.configured) return snap.marking === 'clear' ? '已标记清除' : '未配置'
  if (snap.marking === 'write' || snap.masked === '重新录入（只写不回显）') {
    return '重新录入（只写不回显）'
  }
  if (snap.masked) return `已配置 ${snap.masked}`
  if (snap.decryptError) return '已配置（当前密钥环无法解密）'
  return '已配置（无掩码）'
}

function sameValue(a: unknown, b: unknown): boolean {
  if (a === b) return true
  if (typeof a === 'object' || typeof b === 'object') {
    return JSON.stringify(a) === JSON.stringify(b)
  }
  return false
}

function sameSecret(before: SecretSnapshot, after: SecretSnapshot): boolean {
  if (before.configured !== after.configured) return false
  if (!before.configured) return before.marking === after.marking
  if (before.marking === 'write' || after.marking === 'write') return false
  if (before.fingerprint && after.fingerprint) return before.fingerprint === after.fingerprint
  return (before.masked ?? '') === (after.masked ?? '')
}

/** 计算两份组快照的业务差异（old → new）：非密值、平台公钥、秘密状态与待清除项。 */
export function diffSnapshots(
  group: SettingsGroup,
  before: GroupSnapshot,
  after: GroupSnapshot,
): ChangeItem[] {
  const out: ChangeItem[] = []
  const valueKeys: readonly string[] =
    group === 'payment'
      ? PAYMENT_VALUE_FIELDS
      : group === 'miniprogram'
        ? ['miniprogram_app_id']
        : group === 'sun_code'
          ? SUN_CODE_VALUE_FIELDS
          : []
  for (const key of valueKeys) {
    const oldValue = before.values[key]
    const newValue = after.values[key]
    if (sameValue(oldValue, newValue)) continue
    out.push({
      label: VALUE_LABELS[key] ?? key,
      oldValue: displayValue(key, oldValue),
      newValue: displayValue(key, newValue),
    })
  }

  if (group === 'payment') {
    const beforeMap = new Map(before.platformKeys.map((item) => [item.key_id, item]))
    const afterMap = new Map(after.platformKeys.map((item) => [item.key_id, item]))
    for (const key of after.platformKeys) {
      const old = beforeMap.get(key.key_id)
      if (!old) {
        out.push({
          label: `平台公钥 ${key.key_id}`,
          oldValue: '未配置',
          newValue: '新增 / 重提（PEM 已提交）',
        })
        continue
      }
      if ((old.public_key_pem ?? '') !== (key.public_key_pem ?? '')) {
        out.push({
          label: `平台公钥 ${key.key_id}`,
          oldValue: '已生效公钥',
          newValue: '公钥 PEM 已修改（后端校验指纹不可变）',
        })
      }
      if ((old.not_before ?? '') !== (key.not_before ?? '')) {
        out.push({
          label: `平台公钥 ${key.key_id} 生效时间`,
          oldValue: old.not_before || '—',
          newValue: key.not_before || '发布时刻',
        })
      }
    }
    for (const key of before.platformKeys) {
      if (afterMap.has(key.key_id)) continue
      out.push({
        label: `平台公钥 ${key.key_id}`,
        oldValue: key.status === 'retired' ? '已退役公钥' : '已生效公钥',
        newValue: '省略（发布后按退役窗口退役，或勾选紧急退役）',
      })
    }
  }

  const changedSecretFields = new Set<DraftSecretField>()
  for (const field of GROUP_SECRET_FIELDS[group]) {
    const oldSecret = before.secrets[field] ?? { configured: false }
    const newSecret = after.secrets[field] ?? { configured: false }
    if (sameSecret(oldSecret, newSecret)) continue
    changedSecretFields.add(field)
    out.push({
      label: SECRET_LABELS[field],
      oldValue: displaySecret(oldSecret),
      newValue: displaySecret(newSecret),
    })
  }

  const beforeClears = new Set(before.clears)
  for (const flag of after.clears) {
    if (beforeClears.has(flag)) continue
    const field = (Object.keys(SECRET_CLEAR_FLAGS) as DraftSecretField[]).find(
      (item) => SECRET_CLEAR_FLAGS[item] === flag,
    )
    if (field && changedSecretFields.has(field)) continue
    const label = field ? SECRET_LABELS[field] : flag
    out.push({ label: `待清除：${label}`, oldValue: '未标记', newValue: '已标记清除' })
  }
  return out
}

/** 已保存草稿相对当前生效配置的差异（active → effective）。 */
export function savedDraftChanges(
  group: SettingsGroup,
  detail: DraftDetailView,
  activeSecrets: Partial<Record<DraftSecretField, SecretSnapshot>>,
): ChangeItem[] {
  return diffSnapshots(
    group,
    activeSnapshot(group, detail, activeSecrets),
    effectiveSnapshot(group, detail),
  )
}

// ---------------------------------------------------------------- 校验与载荷

const APPID_RE = /^wx[0-9a-f]{16,32}$/
const MCH_ID_RE = /^\d{8,32}$/
const SERIAL_RE = /^[A-Za-z0-9]{10,128}$/
const COLOR_RE = /^#[0-9a-fA-F]{6}$/
const PUBLIC_PEM_RE = /-----BEGIN (RSA )?PUBLIC KEY-----[\s\S]+-----END (RSA )?PUBLIC KEY-----/

function isPrintableAscii(text: string): boolean {
  for (const char of text) {
    const code = char.charCodeAt(0)
    if (code < 0x21 || code > 0x7e) return false
  }
  return true
}

function validateSecret(field: DraftSecretField, raw: string): string | null {
  const value = raw.trim()
  if (field === 'api_v3_key' || field === 'app_secret') {
    if (value.length !== 32 || !isPrintableAscii(value)) {
      return `${SECRET_LABELS[field]}必须为 32 位可见 ASCII 字符`
    }
  } else if (field === 'mch_private_key') {
    if (
      !value.includes('-----BEGIN') ||
      !value.includes('PRIVATE KEY-----') ||
      !value.includes('-----END') ||
      value.includes('ENCRYPTED PRIVATE KEY') ||
      value.includes('EC PRIVATE KEY')
    ) {
      return '支付商户私钥必须为未加密 RSA PRIVATE KEY PEM'
    }
  } else if (value.length > 128 || !value) {
    return `${SECRET_LABELS[field]}长度必须在 1~128 之间`
  }
  return null
}

function validateValues(
  group: SettingsGroup,
  form: ConfigEditorForm,
  detail: DraftDetailView,
): {
  errors: Record<string, string>
  patchValues: Record<string, unknown>
} {
  const errors: Record<string, string> = {}
  const effective = detail.effective_values
  const patchValues: Record<string, unknown> = {}

  if (group === 'payment') {
    const mch = form.payment.wechat_mch_id.trim()
    if (mch !== '' && !MCH_ID_RE.test(mch)) {
      errors.wechat_mch_id = '微信商户号必须为 8~32 位数字'
    }
    if (mch !== str(effective.wechat_mch_id)) patchValues.wechat_mch_id = mch

    const payAppId = form.payment.wechat_pay_app_id.trim()
    const effectivePayAppId = str(effective.wechat_pay_app_id)
    if (payAppId !== '' && !APPID_RE.test(payAppId)) {
      errors.wechat_pay_app_id = '微信支付 AppID 格式应为 wx + 16~32 位小写十六进制'
    } else if (payAppId === '' && effectivePayAppId !== '') {
      errors.wechat_pay_app_id = '微信支付 AppID 不能为空'
    }
    if (payAppId !== effectivePayAppId) patchValues.wechat_pay_app_id = payAppId

    const serial = form.payment.wechat_mch_serial_no.trim()
    if (serial !== '' && !SERIAL_RE.test(serial)) {
      errors.wechat_mch_serial_no = '商户证书序列号必须为 10~128 位 ASCII 字母或数字'
    }
    if (serial !== str(effective.wechat_mch_serial_no)) {
      patchValues.wechat_mch_serial_no = serial
    }

    for (const key of ['notify_url', 'refund_notify_url'] as const) {
      const value = form.payment[key].trim()
      if (value.length > 500) errors[key] = `${VALUE_LABELS[key]}最多 500 字符`
      else if (value && (!/^https:\/\//i.test(value) || /\s/.test(value))) {
        errors[key] = `${VALUE_LABELS[key]}只允许不含空白的 https:// 地址`
      }
      if (value !== str(effective[key])) patchValues[key] = value
    }

    if (form.payment.online_pay_enabled !== bool(effective.online_pay_enabled)) {
      patchValues.online_pay_enabled = form.payment.online_pay_enabled
    }

    const rows = form.payment.platform_keys.filter(
      (row) => row.key_id.trim() !== '' || row.public_key_pem.trim() !== '' || row.not_before.trim() !== '',
    )
    const seenIds = new Set<string>()
    rows.forEach((row, index) => {
      const keyId = row.key_id.trim()
      const pem = row.public_key_pem.trim()
      const notBefore = row.not_before.trim()
      if (!keyId || keyId.length > 128 || !isPrintableAscii(keyId)) {
        errors[`platform_key_${index}_key_id`] = '平台公钥 key_id 必填且不超过 128 位可见 ASCII'
      } else if (seenIds.has(keyId)) {
        errors[`platform_key_${index}_key_id`] = `平台公钥 key_id 重复：${keyId}`
      }
      seenIds.add(keyId)
      if (!PUBLIC_PEM_RE.test(pem)) {
        errors[`platform_key_${index}_pem`] = '平台公钥必须为 PUBLIC KEY PEM'
      }
      if (notBefore && Number.isNaN(Date.parse(notBefore))) {
        errors[`platform_key_${index}_not_before`] = '生效时间需为可解析的日期时间'
      }
    })
    const rewritesPlatformKeys = errorsPlatformKeyFields(errors)
    if (rewritesPlatformKeys) {
      errors.platform_keys = '请检查平台公钥的 key_id / PEM / 生效时间'
    } else {
      const normalized = normalizedPlatformKeys(form.payment.platform_keys)
      const baseline = platformKeysFromValues(effective)
      if (JSON.stringify(normalized) !== JSON.stringify(normalizedPlatformKeys(baseline))) {
        patchValues.platform_keys = normalized.map((item) => ({
          key_id: item.key_id,
          public_key_pem: item.public_key_pem,
          ...(item.not_before ? { not_before: item.not_before } : {}),
        }))
      }
    }
  } else if (group === 'miniprogram') {
    const appId = form.miniprogram.miniprogram_app_id.trim()
    const effectiveAppId = str(effective.miniprogram_app_id)
    if (appId !== '' && !APPID_RE.test(appId)) {
      errors.miniprogram_app_id = '小程序 AppID 格式应为 wx + 16~32 位小写十六进制'
    } else if (appId === '' && effectiveAppId !== '') {
      errors.miniprogram_app_id = '小程序 AppID 不能为空'
    }
    if (appId !== effectiveAppId) patchValues.miniprogram_app_id = appId
  } else if (group === 'sun_code') {
    const widthText = form.sun_code.sun_code_width.trim()
    if (!/^\d+$/.test(widthText)) {
      errors.sun_code_width = '太阳码宽度必须为整数'
    } else {
      const width = Number(widthText)
      if (width < 280 || width > 1280) errors.sun_code_width = '太阳码宽度必须在 280~1280 之间'
      if (width !== num(effective.sun_code_width, NaN)) patchValues.sun_code_width = width
    }
    const color = form.sun_code.line_color.trim().toLowerCase()
    if (!COLOR_RE.test(color)) errors.line_color = '边线颜色必须为 #RRGGBB'
    if (color !== str(effective.line_color).toLowerCase()) patchValues.line_color = color
    if (form.sun_code.is_hyaline !== bool(effective.is_hyaline)) {
      patchValues.is_hyaline = form.sun_code.is_hyaline
    }
    if (form.sun_code.env_version !== str(effective.env_version)) {
      patchValues.env_version = form.sun_code.env_version
    }
  }
  return { errors, patchValues }
}

function errorsPlatformKeyFields(errors: Record<string, string>): boolean {
  return Object.keys(errors).some((key) => key.startsWith('platform_key_'))
}

export interface DraftBuildResult {
  errors: Record<string, string>
  changes: ChangeItem[]
  payload?: Omit<DraftEnvelope, 'current_password'>
}

/** 构建 E2-D 保存草稿载荷（仅发送相对 effective 有变化的补丁）。 */
export function buildDraftSave(
  group: SettingsGroup,
  form: ConfigEditorForm,
  detail: DraftDetailView,
): DraftBuildResult {
  const { errors, patchValues } = validateValues(group, form, detail)
  const newClears = selectedNewClearFlags(group, form)
  const secrets: Record<string, string> = {}

  for (const field of GROUP_SECRET_FIELDS[group]) {
    const raw = form.secrets[field].trim()
    if (!raw) continue
    const err = validateSecret(field, raw)
    if (err) {
      errors[field] = err
      continue
    }
    if (newClears.includes(SECRET_CLEAR_FLAGS[field])) {
      errors.clears = `${SECRET_LABELS[field]}不能同时重新录入与标记清除`
      continue
    }
    secrets[field] = raw
  }

  const snapshot = formSnapshot(group, form, detail)
  const changes = diffSnapshots(group, effectiveSnapshot(group, detail), snapshot)
  if (Object.keys(errors).length > 0) return { errors, changes }
  if (changes.length === 0) {
    errors.values = '没有需要保存的草稿变更'
    return { errors, changes }
  }

  const values: Record<string, unknown> = { ...patchValues }
  const payload: Omit<DraftEnvelope, 'current_password'> = {
    expected_draft_revision: detail.draft_revision,
    expected_version: detail.expected_version_hint,
    confirm: true,
  }
  if (Object.keys(values).length > 0) payload.values = values
  if (Object.keys(secrets).length > 0) payload.secrets = secrets
  if (newClears.length > 0) payload.clears = newClears
  return { errors, changes, payload }
}

// ---------------------------------------------------------------- 发布

export interface PublishOptions {
  group: SettingsGroup
  detail: DraftDetailView
  state: SettingsStateView
  activeSecrets: Partial<Record<DraftSecretField, SecretSnapshot>>
  selectedAttestations: SettingsAttestation[]
  currentPassword: string
  retireWindowHours: string
  extendedRetire: boolean
  emergencyRetireKeyIds: string[]
}

export interface PublishValidation {
  errors: Record<string, string>
  payload?: PublishRequest
}

export function requiredAttestationsForPublish(
  group: SettingsGroup,
  detail: DraftDetailView,
  state: SettingsStateView,
  activeSecrets: Partial<Record<DraftSecretField, SecretSnapshot>>,
): SettingsAttestation[] {
  const required = new Set<SettingsAttestation>(state.required_attestations ?? [])
  const changes = savedDraftChanges(group, detail, activeSecrets)
  const effective = effectiveSnapshot(group, detail)
  const active = activeSnapshot(group, detail, activeSecrets)
  const changed = changes.length > 0

  if (group === 'payment' && (changed || state.payment_source_mode !== 'db')) {
    required.add('external_checklist_confirmed')
  }
  if (
    group === 'payment' &&
    changed &&
    !state.payment.identity_locked &&
    str(effective.values.wechat_mch_id) !== ''
  ) {
    required.add('merchant_identity_initial_bind_confirmed')
    required.add('external_checklist_confirmed')
  }
  if (
    group === 'miniprogram' &&
    str(effective.values.miniprogram_app_id) !== '' &&
    str(effective.values.miniprogram_app_id) !== state.miniprogram.app_id
  ) {
    required.add('appid_namespace_warning_confirmed')
  }
  if (
    group === 'payment' &&
    str(effective.values.wechat_pay_app_id) !== state.payment.wechat_pay_app_id
  ) {
    required.add('appid_namespace_warning_confirmed')
  }

  const sensitiveActiveNames: Partial<Record<DraftSecretField, string>> = {
    api_v3_key: 'wechatpay_api_v3_key',
    mch_private_key: 'wechatpay_mch_private_key',
    app_secret: 'miniprogram_app_secret',
  }
  let rotated = 0
  for (const field of GROUP_SECRET_FIELDS[group]) {
    if (!sensitiveActiveNames[field]) continue
    const oldSecret = active.secrets[field] ?? { configured: false }
    const newSecret = effective.secrets[field] ?? { configured: false }
    if (!newSecret.configured) continue
    if (!oldSecret.configured) rotated += 1
    else if (oldSecret.fingerprint && newSecret.fingerprint) {
      if (oldSecret.fingerprint !== newSecret.fingerprint) rotated += 1
    } else if (oldSecret.masked !== newSecret.masked) {
      rotated += 1
    }
  }
  if (rotated >= 2) required.add('appsecret_corotation_confirmed')
  return ATTESTATION_ORDER.filter((item) => required.has(item))
}

/** 已从生效公钥中省略、可通过 emergency_retire_key_ids 紧急退役的 key。 */
export function removableActivePlatformKeys(
  detail: DraftDetailView,
  state: SettingsStateView,
): PlatformKeyView[] {
  if (!Array.isArray(detail.effective_values.platform_keys)) {
    return state.payment.platform_keys.filter((item) => item.status === 'active')
  }
  const kept = new Set(platformKeysFromValues(detail.effective_values).map((item) => item.key_id))
  return state.payment.platform_keys.filter(
    (item) => item.status === 'active' && !kept.has(item.key_id),
  )
}

export function validateAndBuildPublish(options: PublishOptions): PublishValidation {
  const errors: Record<string, string> = {}
  const { group, detail, state, activeSecrets } = options
  const required = requiredAttestationsForPublish(group, detail, state, activeSecrets)
  const selected = new Set(options.selectedAttestations)
  const missing = required.filter((item) => !selected.has(item))
  if (missing.length > 0) {
    errors.attestations = `请勾选全部必选确认项：${missing
      .map((item) => ATTESTATION_LABELS[item].label)
      .join('、')}`
  }
  if (group !== 'sun_code' && !options.currentPassword.trim()) {
    errors.current_password = '请输入当前登录密码后再确认发布'
  }

  let retireWindow = 24
  if (group === 'payment') {
    if (!/^\d+$/.test(options.retireWindowHours.trim())) {
      errors.retire_window_hours = '退役窗口必须为整数小时'
    } else {
      retireWindow = Number(options.retireWindowHours.trim())
      if (retireWindow < 1 || retireWindow > 72) {
        errors.retire_window_hours = '退役窗口必须在 1~72 小时之间'
      } else if (retireWindow > 24 && !options.extendedRetire) {
        errors.extended_retire = '退役窗口超过 24 小时需勾选延长确认'
      }
    }
  }
  if (Object.keys(errors).length > 0) return { errors }

  const payload: PublishRequest = {
    group,
    expected_version: state.config_version,
    draft_revisions: { [group]: detail.draft_revision },
    confirm: true,
    attestations: ATTESTATION_ORDER.filter((item) => selected.has(item)),
  }
  if (group !== 'sun_code') payload.current_password = options.currentPassword
  if (group === 'payment') {
    payload.retire_window_hours = retireWindow
    payload.extended_retire = options.extendedRetire
    if (options.emergencyRetireKeyIds.length > 0) {
      payload.emergency_retire_key_ids = [...options.emergencyRetireKeyIds].sort()
    }
  }
  return { errors, payload }
}

// ---------------------------------------------------------------- 丢弃 / 回滚 / 回切

export function buildDiscardPayload(
  group: SettingsGroup,
  detail: DraftDetailView,
  state: SettingsStateView,
  currentPassword: string,
): { errors: Record<string, string>; payload?: DiscardRequest } {
  const errors: Record<string, string> = {}
  if (group !== 'sun_code' && !currentPassword.trim()) {
    errors.current_password = '请输入当前登录密码后再丢弃草稿'
  }
  if (Object.keys(errors).length > 0) return { errors }
  const payload: DiscardRequest = {
    expected_draft_revision: detail.draft_revision,
    expected_version: state.config_version,
    confirm: true,
  }
  if (group !== 'sun_code') payload.current_password = currentPassword
  return { errors, payload }
}

export interface RollbackInput {
  targetRevision: GroupRevisionItem | null
  reason: string
  currentPassword: string
}

export function buildRollbackPayload(
  detail: DraftDetailView,
  state: SettingsStateView,
  input: RollbackInput,
): { errors: Record<string, string>; payload?: RollbackCreateRequest } {
  const errors: Record<string, string> = {}
  if (!input.targetRevision) errors.target_revision_no = '请选择要回滚到的历史修订'
  const reason = input.reason.trim()
  if (!reason) errors.reason = '请填写回滚原因'
  else if (reason.length > 500) errors.reason = '回滚原因最多 500 字'
  if (!input.currentPassword.trim()) errors.current_password = '生成回滚草稿需输入当前登录密码'
  if (Object.keys(errors).length > 0 || !input.targetRevision) return { errors }
  const payload: RollbackCreateRequest = {
    target_revision_no: input.targetRevision.revision_no,
    reason,
    expected_draft_revision: detail.draft_revision,
    expected_version: state.config_version,
    confirm: true,
    current_password: input.currentPassword,
  }
  return { errors, payload }
}

export type RevertReasonCode = 'rollback_image' | 'drill' | 'emergency'

export const REVERT_REASON_LABELS: Record<RevertReasonCode, string> = {
  rollback_image: '镜像回滚',
  drill: '演练',
  emergency: '紧急止损',
}

export function buildRevertEnvPayload(
  state: SettingsStateView,
  reasonCode: RevertReasonCode | '',
  currentPassword: string,
): {
  errors: Record<string, string>
  payload?: {
    expected_version: number
    reason_code: RevertReasonCode
    confirm: true
    current_password: string
  }
} {
  const errors: Record<string, string> = {}
  if (!reasonCode) errors.reason_code = '请选择回切原因'
  if (!currentPassword.trim()) errors.current_password = '回切支付来源需输入当前登录密码'
  if (Object.keys(errors).length > 0 || !reasonCode) return { errors }
  return {
    errors,
    payload: {
      expected_version: state.config_version,
      reason_code: reasonCode,
      confirm: true,
      current_password: currentPassword,
    },
  }
}

// ---------------------------------------------------------------- 展示辅助

export function secretStateText(
  state: DraftSecretState | SecretSnapshot | undefined,
  pendingClear = false,
): string {
  if (!state || !state.configured) return pendingClear ? '未配置（待清除）' : '未配置'
  const snap = state as DraftSecretState
  const masked = snap.masked_tail ?? (state as SecretSnapshot).masked
  return masked ? `已配置 ${masked}` : '已配置'
}

export function platformKeyStatusText(status: string | undefined): string {
  if (status === 'active') return '生效中'
  if (status === 'retired') return '已退役'
  return '待发布'
}

export function revisionAttestationText(attestations: SettingsAttestation[]): string {
  if (!attestations || attestations.length === 0) return '—'
  return attestations.map((item) => ATTESTATION_LABELS[item]?.label ?? item).join('、')
}

export function shortRevisionTime(iso: string): string {
  return iso ? iso.replace('T', ' ').slice(0, 19) : '—'
}

export type { SettingsAttestation }
export type DraftDetail = DraftDetailView
