/**
 * 设置域接口（设置与加密凭据 `0025` + 子账号与权限组 `B2/S4`）。
 *
 * - 店铺/交易/支付：单端点 `GET/PUT /admin/settings/shop?group=shop|trade|payment`
 * - 小程序：`GET/PUT /admin/settings/miniprogram`
 * - 地图凭据：`GET/PUT /admin/settings/map`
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

/** 更新店铺/交易/支付设置分组（幂等键必填 + confirm=true；支付段另需当前密码）。 */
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

/** 写入/替换/清除小程序设置与凭据（幂等键必填 + confirm=true）。 */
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

/** 写入/替换/清除高德地图凭据（幂等键必填 + confirm=true）。 */
export function updateMapSettings(
  body: UpdateMapPayload,
  idempotencyKey: string,
): Promise<MapSettings> {
  return request<MapSettings>('PUT', '/admin/settings/map', {
    body,
    idempotencyKey,
  })
}
