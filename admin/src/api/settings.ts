/**
 * 设置域接口（设置与加密凭据 `0025` + 子账号与权限组 `B2/S4`）。
 *
 * - 店铺/交易：保留 `GET/PUT /admin/settings/shop?group=shop|trade`（支付特征命中旧 PUT 收口 410）
 * - 小程序与地图：仅保留只读 GET；旧直写入口已收口 410（支付/小程序/地图直写走草稿发布接口）
 * - 配置中心：`GET /admin/settings/state`、`GET /admin/settings/capabilities` 与草稿/发布/回切/重载接口
 * - 权限组：`GET /admin/permission-groups`、`GET /admin/permission-groups/{id}`、
 *   `PUT /admin/permission-groups/{id}/permissions`
 */

import { request } from './http'

// ---------------------------------------------------------------- 权限组（S4）

export interface PermissionGroupDataScope {
  warehouse_ids: number[]
  all_warehouses: boolean
  salesperson_scope: 'self' | 'assigned' | 'all'
  customer_scope: 'own' | 'all'
  months_limit: number | null
}

export interface AdminPermissionGroup {
  group_id: number
  name: string
  permissions: string[]
  data_scope: PermissionGroupDataScope
  can_view_cost: boolean
  member_count: number
  created_at: string
}

export interface PermissionGroupList {
  items: AdminPermissionGroup[]
  /** 授权项全集由后端 `PERMISSION_CODES` 下发，前端不得硬编码。 */
  permission_codes: string[]
}

export interface AdminPermissionGroupDetail extends AdminPermissionGroup {
  permission_codes: string[]
}

export interface UpdatePermissionsResult {
  group_id: number
  permissions: string[]
  affected_identities: number
}

/** 权限组列表 + 授权项全集（`admin.permission`）。 */
export function fetchPermissionGroups(): Promise<PermissionGroupList> {
  return request<PermissionGroupList>('GET', '/admin/permission-groups')
}

/** 权限组详情 + 授权项全集。 */
export function fetchPermissionGroup(groupId: number): Promise<AdminPermissionGroupDetail> {
  return request<AdminPermissionGroupDetail>('GET', `/admin/permission-groups/${groupId}`)
}

/** 变更权限组授权项（组内成员旧会话全部失效）。 */
export function updatePermissionGroupPermissions(
  groupId: number,
  permissions: string[],
  idempotencyKey: string,
): Promise<UpdatePermissionsResult> {
  return request<UpdatePermissionsResult>(
    'PUT',
    `/admin/permission-groups/${groupId}/permissions`,
    { body: { permissions }, idempotencyKey },
  )
}

// ---------------------------------------------------------------- 店铺/交易/支付（S6）

export type ShopSettingsGroup = 'shop' | 'trade' | 'payment'

export interface ShopSettingsShop {
  shop_name: string
  service_phone: string
  service_note: string
  logo_key: string
  address: string
  business_hours: string
  notice: string
}

export interface ShopSettingsTrade {
  min_order_cent: number
  pay_timeout_minutes: number
  after_sale_days: number
  auto_confirm_days: number
  cod_reminder_days: number
  cod_enabled?: boolean
}

export interface ShopSettingsPayment {
  cod_enabled: boolean
  online_pay_enabled: boolean
  wechat_mch_id: string
  notify_url: string
  wechatpay_api_v3_key_configured: boolean
  wechatpay_api_v3_key_masked: string | null
  wechatpay_api_v3_key_updated_at?: string | null
}

export type ShopSettingsValues = ShopSettingsShop | ShopSettingsTrade | ShopSettingsPayment

export interface ShopSettingsResponse<V = ShopSettingsValues> {
  group: ShopSettingsGroup
  values: V
  updated_at: string
}

export interface ShopSettingsPaymentInput {
  cod_enabled?: boolean
  online_pay_enabled?: boolean
  wechat_mch_id?: string
  notify_url?: string
  /** 只写不回显；空串非法，清除走 clear。 */
  wechatpay_api_v3_key?: string
}

export interface UpdateShopSettingsPayload {
  group: ShopSettingsGroup
  values: Record<string, unknown>
  confirm: true
  current_password?: string
  clear?: ('wechatpay_api_v3_key')[]
}

/** 读取店铺/交易/支付设置分组。 */
export function fetchShopSettings<G extends ShopSettingsGroup>(
  group: G,
): Promise<
  ShopSettingsResponse<
    G extends 'shop'
      ? ShopSettingsShop
      : G extends 'trade'
        ? ShopSettingsTrade
        : ShopSettingsPayment
  >
> {
  return request('GET', '/admin/settings/shop', { query: { group } })
}

/** 旧直写入口：仅 shop/trade 非密写入保留；支付组或支付特征返回 410 `SETTINGS_LEGACY_WRITE_REMOVED`。 */
export function updateShopSettings(
  body: UpdateShopSettingsPayload,
  idempotencyKey: string,
): Promise<ShopSettingsResponse> {
  return request<ShopSettingsResponse>('PUT', '/admin/settings/shop', {
    body,
    idempotencyKey,
  })
}

// ---------------------------------------------------------------- 小程序与地图凭据（S7）

export interface MiniprogramSettings {
  app_id: string
  app_secret_configured: boolean
  app_secret_masked: string | null
  app_secret_updated_at?: string | null
}

export interface UpdateMiniprogramPayload {
  app_id?: string
  app_secret?: string
  clear?: 'app_secret'[]
  confirm: true
}

export interface MapSettings {
  amap_key_configured: boolean
  amap_key_masked: string | null
  amap_key_updated_at?: string | null
  amap_security_code_configured: boolean
  amap_security_code_masked: string | null
  amap_security_code_updated_at?: string | null
}

export interface UpdateMapPayload {
  amap_key?: string
  amap_security_code?: string
  clear?: ('amap_key' | 'amap_security_code')[]
  confirm: true
}

/** 读取小程序设置与 AppSecret 掩码（永不回明文）。 */
export function fetchMiniprogramSettings(): Promise<MiniprogramSettings> {
  return request<MiniprogramSettings>('GET', '/admin/settings/miniprogram')
}

/** @deprecated 旧小程序直写已收口 410（栅栏开启优先 503）；请改用 `saveSettingsDraft` + `publishSettings`。 */
export function updateMiniprogramSettings(
  body: UpdateMiniprogramPayload,
  idempotencyKey: string,
): Promise<MiniprogramSettings> {
  return request<MiniprogramSettings>('PUT', '/admin/settings/miniprogram', {
    body,
    idempotencyKey,
  })
}

/** 读取高德地图凭据掩码（永不回明文）。 */
export function fetchMapSettings(): Promise<MapSettings> {
  return request<MapSettings>('GET', '/admin/settings/map')
}

/** @deprecated 旧地图凭据直写已收口 410（栅栏开启优先 503）；请改用 `saveSettingsDraft` + `publishSettings`。 */
export function updateMapSettings(
  body: UpdateMapPayload,
  idempotencyKey: string,
): Promise<MapSettings> {
  return request<MapSettings>('PUT', '/admin/settings/map', {
    body,
    idempotencyKey,
  })
}

// ---------------------------------------------------------------- 配置中心 v4.0（草稿/发布/回切/读模型）

export type SettingsGroup = 'payment' | 'miniprogram' | 'sun_code' | 'map'

export type SettingsAttestation =
  | 'appid_namespace_warning_confirmed'
  | 'appsecret_corotation_confirmed'
  | 'external_checklist_confirmed'
  | 'merchant_identity_initial_bind_confirmed'
  | 'trial_warning_confirmed'

export interface DraftEnvelope {
  expected_draft_revision: number
  expected_version?: number
  confirm: true
  current_password?: string | null
  values?: Record<string, unknown>
  secrets?: Record<string, string>
  clears?: string[]
  attestations?: string[]
  change_summary?: string
}

export type DraftSecretField =
  | 'api_v3_key'
  | 'mch_private_key'
  | 'app_secret'
  | 'amap_key'
  | 'amap_security_code'

export interface DraftSecretState {
  field: DraftSecretField
  configured: boolean
  masked_tail?: string | null
  fingerprint_sha256?: string | null
  key_version?: number | null
}

export interface DraftView {
  group: SettingsGroup
  draft_revision: number
  draft_dirty: boolean
  expected_version_hint?: number
  values: Record<string, unknown>
  secrets_state: DraftSecretState[]
  clears_pending: string[]
  updated_at: string
  unchanged?: boolean
  missing_secret_fields?: string[]
}

export interface DraftDetailView {
  group: SettingsGroup
  draft_revision: number
  active_revision: number
  draft_dirty: boolean
  expected_version_hint: number
  values: Record<string, unknown>
  active_values: Record<string, unknown>
  effective_values: Record<string, unknown>
  secrets_state: DraftSecretState[]
  clears_pending: string[]
  updated_at: string
}

export interface GroupRevisionItem {
  revision_no: number
  config_version: number
  change_summary: string
  attestations: SettingsAttestation[]
  created_by: number | null
  created_at: string
  active: boolean
}

export interface GroupRevisionListView {
  group: SettingsGroup
  active_revision: number
  items: GroupRevisionItem[]
}

export interface PublishRequest {
  group?: SettingsGroup
  groups?: SettingsGroup[]
  expected_version: number
  draft_revisions?: Record<string, number>
  confirm: true
  current_password?: string | null
  attestations?: SettingsAttestation[]
  retire_window_hours?: number
  extended_retire?: boolean
  previous_window_hours?: number
  emergency_retire_key_ids?: string[]
  change_summary?: string
}

export interface PublishResult {
  config_version: number
  source_mode: 'db' | 'env'
  unchanged: boolean
  groups: Array<{
    group: SettingsGroup
    active_revision: number
    draft_revision: number
    unchanged: boolean
  }>
  attestations_recorded: string[]
  apiv3_previous_expires_at?: string | null
}

export interface DiscardRequest {
  expected_draft_revision: number
  expected_version: number
  confirm: true
  current_password?: string | null
}

export interface DiscardResult {
  draft_revision: number
  draft_dirty: false
}

export interface RollbackCreateRequest {
  target_revision_no?: number
  target_config_version?: number
  reason: string
  expected_draft_revision: number
  expected_version?: number
  confirm: true
  current_password?: string | null
}

export interface RevertEnvRequest {
  expected_version: number
  reason_code: 'rollback_image' | 'drill' | 'emergency'
  confirm: true
  current_password: string
}

export interface RevertEnvResult {
  config_version: number
  payment_source_mode: 'env'
  online_pay_enabled: false
  active_revision: number
}

export interface ReloadResult {
  config_version: number
  reloaded: boolean
}

export interface CredentialStateView {
  field?: string
  configured: boolean
  masked_tail?: string | null
  fingerprint_sha256?: string | null
  key_version?: number | null
  decrypt_error?: boolean
}

export type SettingsEnvironment = 'production' | 'development'
export type SunCodeEnvVersion = 'release' | 'trial' | 'develop'

export interface SunCodeValues {
  sun_code_width: number
  line_color: string
  is_hyaline: boolean
  env_version: SunCodeEnvVersion
}

export interface PlatformKeyView {
  key_id: string
  status: string
  public_key_pem: string
  not_before: string
  retired_after: string | null
  fingerprint: string
}

export interface SettingsStateView {
  config_version: number
  payment_source_mode: 'db' | 'env'
  fence_mode: 'off' | 'rolling' | 'rollback'
  environment: SettingsEnvironment
  required_attestations: SettingsAttestation[]
  sun_code: SunCodeValues
  groups: Array<{
    group: SettingsGroup
    active_revision: number
    draft_revision: number
    draft_dirty: boolean
    last_published_config_version: number | null
  }>
  shop: ShopSettingsShop
  trade: ShopSettingsTrade
  miniprogram: {
    app_id: string
    app_secret_state: CredentialStateView
  }
  map: {
    amap_key_state: CredentialStateView
    amap_security_code_state: CredentialStateView
  }
  payment: {
    wechat_mch_id: string
    wechat_pay_app_id: string
    effective_appid: string
    wechat_mch_serial_no: string
    notify_url: string
    refund_notify_url: string
    online_pay_enabled: boolean
    identity_locked: boolean
    locked_mch_id: string | null
    locked_effective_appid: string | null
    key_states: CredentialStateView[]
    platform_keys: PlatformKeyView[]
    apiv3_previous_expires_at?: string | null
  }
}

export interface CapabilityView {
  config_version: number
  source_mode: 'db' | 'env'
  environment: SettingsEnvironment
  required_attestations: SettingsAttestation[]
  capabilities: {
    wechat_login_v4a_ready: boolean
    sun_code_ready: boolean
    payment_ready: boolean
  }
  callback_urls: {
    order: string
    refund: string
  }
  sun_code_ttl_seconds: number
}

/** E1 聚合读取配置中心状态（`settings.manage` 或 `settings.credentials.manage` 任一）。 */
export function fetchSettingsState(): Promise<SettingsStateView> {
  return request<SettingsStateView>('GET', '/admin/settings/state')
}

/** 按组读取当前草稿（刷新恢复与差异计算；秘密只回状态/掩码/指纹）。 */
export function fetchSettingsDraft(group: SettingsGroup): Promise<DraftDetailView> {
  return request<DraftDetailView>('GET', `/admin/settings/drafts/${encodeURIComponent(group)}`)
}

/** 按组历史修订摘要列表（供 E2-R 选择 target_revision_no / target_config_version）。 */
export function fetchSettingsGroupRevisions(
  group: SettingsGroup,
  limit = 50,
): Promise<GroupRevisionListView> {
  return request<GroupRevisionListView>(
    'GET',
    `/admin/settings/drafts/${encodeURIComponent(group)}/revisions`,
    { query: { limit } },
  )
}

/** E2-D 保存指定组草稿（PUT 也必须携带 `Idempotency-Key`）。 */
export function saveSettingsDraft(
  group: SettingsGroup,
  body: DraftEnvelope,
  idempotencyKey: string,
): Promise<DraftView> {
  return request<DraftView>('PUT', `/admin/settings/drafts/${encodeURIComponent(group)}`, {
    body,
    idempotencyKey,
  })
}

/** E2-P 单组或跨组原子发布草稿。 */
export function publishSettings(
  body: PublishRequest,
  idempotencyKey: string,
): Promise<PublishResult> {
  return request<PublishResult>('POST', '/admin/settings/publish', {
    body,
    idempotencyKey,
  })
}

/** E2-X 丢弃指定组未发布草稿改动。 */
export function discardSettingsDraft(
  group: SettingsGroup,
  body: DiscardRequest,
  idempotencyKey: string,
): Promise<DiscardResult> {
  return request<DiscardResult>(
    'POST',
    `/admin/settings/drafts/${encodeURIComponent(group)}/discard`,
    { body, idempotencyKey },
  )
}

/** E2-R 从历史 revision 生成回滚草稿（响应额外包含 `missing_secret_fields`）。 */
export function rollbackSettingsDraft(
  group: SettingsGroup,
  body: RollbackCreateRequest,
  idempotencyKey: string,
): Promise<DraftView> {
  return request<DraftView>(
    'POST',
    `/admin/settings/drafts/${encodeURIComponent(group)}/rollback`,
    { body, idempotencyKey },
  )
}

/** E2-V 支付来源紧急回切到 env（F2 唯一放行写）。 */
export function revertSettingsToEnv(
  body: RevertEnvRequest,
  idempotencyKey: string,
): Promise<RevertEnvResult> {
  return request<RevertEnvResult>('POST', '/admin/settings/shop/revert-env', {
    body,
    idempotencyKey,
  })
}

/** E6 重载本实例配置快照。 */
export function reloadSettingsSnapshot(
  idempotencyKey: string,
  body?: { confirm?: boolean },
): Promise<ReloadResult> {
  return request<ReloadResult>('POST', '/admin/settings/reload', { body, idempotencyKey })
}

/** E7 只读获取能力位、回调地址与版本。 */
export function fetchSettingsCapabilities(): Promise<CapabilityView> {
  return request<CapabilityView>('GET', '/admin/settings/capabilities')
}
