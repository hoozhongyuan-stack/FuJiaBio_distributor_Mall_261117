/**
 * 会话与代客范围。
 *
 * 令牌与代客客户号都写在本地缓存里：小程序冷启动后要能直接带着令牌发请求，
 * 只放内存会丢失；同时保留一份内存值，避免每次发请求都同步读存储。
 *
 * 口径（AGENTS.md R11）：401 只表示「未登录/旧会话失效」，停用身份是 403 `IDENTITY_DISABLED`。
 * 这里只负责存取与清空，判定交给请求层。
 */

const TOKEN_KEY = 'b2b_token'
/** 最近一次 `/auth/me` 的 identity_kind，用于停用身份提示按身份分流文案。 */
const IDENTITY_KIND_KEY = 'b2b_identity_kind'
/** 开发期假令牌独立存放，不写入 `b2b_token`、不覆盖真实会话。 */
const DEV_MOCK_TOKEN_KEY = 'dev_mock_token'
const ACTING_KEY = 'b2b_acting_customer_id'
const ACTING_PROFILE_KEY = 'b2b_acting_customer_profile'
/** 拜访/跟进客户选择结果（只存 customer_id 等非 PII 元数据）；换号/退出/身份切换时清掉。 */
const CUSTOMER_PICKER_SELECTION_KEY = 'b2b_customer_picker_selection'

function clearCustomerPickerSelectionStorage(): void {
  try {
    wx.removeStorageSync(CUSTOMER_PICKER_SELECTION_KEY)
  } catch {
    // 清缓存失败不阻断登录/退出
  }
}

/** 按客户维度缓存的键统一前缀：切客户时整片清掉，避免把上一个客户的报价/地址/券带进来。 */
const SCOPED_CACHE_PREFIX = 'b2b_cache:'

/** 代客下单时顶部常驻展示的客户信息（列表接口给什么就存什么，不加工）。 */
export interface ActingCustomerProfile {
  customer_id: number
  company_name: string
  contact_name: string
  phone: string
}

let memoryToken: string | null = null
let memoryIdentityKind: string | null = null
let memoryDevMockToken: string | null = null
let memoryActing: number | null = null
let tokenLoaded = false
let identityKindLoaded = false
let devMockTokenLoaded = false
let actingLoaded = false

/** 读取令牌；没有登录态时返回空字符串。 */
export function getToken(): string {
  if (!tokenLoaded) {
    const stored = wx.getStorageSync(TOKEN_KEY)
    memoryToken = typeof stored === 'string' && stored !== '' ? stored : null
    tokenLoaded = true
  }
  return memoryToken ?? ''
}

/** 登录成功后写入令牌；切换账号时清掉上一个账号的暂存邀请 token 与客户选择键。 */
export function setToken(token: string): void {
  const previous = getToken()
  memoryToken = token
  tokenLoaded = true
  wx.setStorageSync(TOKEN_KEY, token)
  if (previous !== token) {
    clearCustomerPickerSelectionStorage()
  }
  if (previous !== '' && previous !== token) {
    try {
      wx.removeStorageSync('b2b_pending_invite')
    } catch {
      // 清缓存失败不阻断登录
    }
  }
}

/** 读取最近一次已知的 identity_kind；未知返回空字符串。 */
export function getIdentityKind(): string {
  if (!identityKindLoaded) {
    const stored = wx.getStorageSync(IDENTITY_KIND_KEY)
    memoryIdentityKind = typeof stored === 'string' && stored !== '' ? stored : null
    identityKindLoaded = true
  }
  return memoryIdentityKind ?? ''
}

/** 写入 identity_kind（登录/`/auth/me` 成功后调用，供停用身份文案分流）。 */
export function setIdentityKind(kind: string): void {
  const previous = getIdentityKind()
  identityKindLoaded = true
  if (kind === '') {
    memoryIdentityKind = null
    wx.removeStorageSync(IDENTITY_KIND_KEY)
    if (previous !== '') clearCustomerPickerSelectionStorage()
    return
  }
  memoryIdentityKind = kind
  wx.setStorageSync(IDENTITY_KIND_KEY, kind)
  if (previous !== kind) clearCustomerPickerSelectionStorage()
}

/** 清理 identity_kind 缓存。 */
export function clearIdentityKind(): void {
  memoryIdentityKind = null
  identityKindLoaded = true
  wx.removeStorageSync(IDENTITY_KIND_KEY)
  clearCustomerPickerSelectionStorage()
}

/** 读取开发期 Mock 假令牌；没有时返回空字符串。 */
export function getDevMockToken(): string {
  if (!devMockTokenLoaded) {
    const stored = wx.getStorageSync(DEV_MOCK_TOKEN_KEY)
    memoryDevMockToken = typeof stored === 'string' && stored !== '' ? stored : null
    devMockTokenLoaded = true
  }
  return memoryDevMockToken ?? ''
}

/** 开发期 Mock 登录成功后写入独立假令牌，不触碰真实令牌。 */
export function setDevMockToken(token: string): void {
  const previous = getDevMockToken()
  memoryDevMockToken = token
  devMockTokenLoaded = true
  wx.setStorageSync(DEV_MOCK_TOKEN_KEY, token)
  if (previous !== token) clearCustomerPickerSelectionStorage()
}

/** 清理开发期 Mock 假令牌。 */
export function clearDevMockToken(): void {
  memoryDevMockToken = null
  devMockTokenLoaded = true
  wx.removeStorageSync(DEV_MOCK_TOKEN_KEY)
  clearCustomerPickerSelectionStorage()
}

/** 仅清理真实令牌（开发期 Mock 登录接管前、或旧版残留清理时使用）。 */
export function clearRealToken(): void {
  memoryToken = null
  tokenLoaded = true
  wx.removeStorageSync(TOKEN_KEY)
}

/** 退出登录或会话失效时清掉真实令牌、开发期假令牌、身份缓存与暂存邀请 token。 */
export function clearToken(): void {
  clearRealToken()
  clearDevMockToken()
  clearIdentityKind()
  clearCustomerPickerSelectionStorage()
  try {
    wx.removeStorageSync('b2b_pending_invite')
  } catch {
    // 清缓存失败不阻断退出
  }
}

/** 是否有登录态（真实令牌或开发期假令牌；是否有效由请求层/后端判定）。 */
export function hasToken(): boolean {
  return getToken() !== '' || getDevMockToken() !== ''
}

/** 当前代客的客户 id；本人下单时为 null。 */
export function getActingCustomerId(): number | null {
  if (!actingLoaded) {
    const stored = wx.getStorageSync(ACTING_KEY)
    memoryActing = typeof stored === 'number' && stored > 0 ? stored : null
    actingLoaded = true
  }
  return memoryActing
}

/** 设置/清空代客客户 id（同时写内存与本地缓存）。 */
export function setActingCustomerId(id: number | null): void {
  actingLoaded = true
  if (id === null || id <= 0) {
    memoryActing = null
    wx.removeStorageSync(ACTING_KEY)
    return
  }
  memoryActing = id
  wx.setStorageSync(ACTING_KEY, id)
}

/** 代客时展示用的客户信息。 */
export function getActingCustomerProfile(): ActingCustomerProfile | null {
  const stored = wx.getStorageSync(ACTING_PROFILE_KEY)
  if (stored === null || typeof stored !== 'object') return null
  const record = stored as Record<string, unknown>
  const customerId = record.customer_id
  if (typeof customerId !== 'number' || customerId <= 0) return null
  return {
    customer_id: customerId,
    company_name: typeof record.company_name === 'string' ? record.company_name : '',
    contact_name: typeof record.contact_name === 'string' ? record.contact_name : '',
    phone: typeof record.phone === 'string' ? record.phone : '',
  }
}

/** 记录代客客户信息，供「代客购物车」顶部常驻展示。 */
export function setActingCustomerProfile(profile: ActingCustomerProfile | null): void {
  if (profile === null) {
    wx.removeStorageSync(ACTING_PROFILE_KEY)
    return
  }
  wx.setStorageSync(ACTING_PROFILE_KEY, profile)
}

/** 按当前客户作用域拼缓存键；代客与本人各自独立，互不复用。 */
export function scopedCacheKey(name: string): string {
  const acting = getActingCustomerId()
  return `${SCOPED_CACHE_PREFIX}${name}:${acting === null ? 'self' : String(acting)}`
}

export function readScopedCache<T>(name: string): T | null {
  const stored = wx.getStorageSync(scopedCacheKey(name))
  if (stored === null || stored === undefined || stored === '') return null
  return stored as T
}

export function writeScopedCache(name: string, value: unknown): void {
  wx.setStorageSync(scopedCacheKey(name), value)
}

/**
 * 切客户/退出时清空代客范围：代客 id、客户信息，以及所有按客户作用域缓存的
 * 价格、报价、地址、券（键前缀 `b2b_cache:`）。
 */
export function clearActingScope(): void {
  setActingCustomerId(null)
  setActingCustomerProfile(null)
  try {
    const info = wx.getStorageInfoSync()
    info.keys
      .filter((key) => key.startsWith(SCOPED_CACHE_PREFIX))
      .forEach((key) => wx.removeStorageSync(key))
  } catch {
    // 清缓存失败不影响切换客户：作用域键已经变了，旧缓存读不到。
  }
}
