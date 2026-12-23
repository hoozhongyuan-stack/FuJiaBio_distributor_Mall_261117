/**
 * 开发期登录 Mock（仅微信开发者工具 `develop` 且未配置后端地址时生效）。
 *
 * 严格 fail-closed：`trial` / `release`、`baseUrl` 非空、基础库没有 `getAccountInfoSync`、
 * 取不到 `getApp()` 或调用抛异常时一律禁用，调用方继续发真实请求。
 * 这里只提供 `miniLogin` 与 `fetchMe` 的假令牌和固定客户身份，其余接口不进入 Mock。
 */

import type { LoginResult, MeInfo } from './api'
import {
  clearDevMockToken,
  clearRealToken,
  getDevMockToken,
  getToken,
  setDevMockToken,
} from './session'

export const DEV_MOCK_TOKEN = 'dev-mock-token'

export const DEV_MOCK_NOTICE = '开发期 Mock 登录（baseUrl 为空、未连接后端）'

const DEV_MOCK_IDENTITY_ID = 900001

/**
 * 仅当 `envVersion === 'develop'` 且 `getApp().globalData.baseUrl === ''` 时返回 true。
 * 一旦配置真实后端地址，Mock 必须让位给真实请求。
 */
export function isDevMockEnabled(): boolean {
  try {
    if (typeof wx === 'undefined' || typeof wx.getAccountInfoSync !== 'function') return false
    const info = wx.getAccountInfoSync()
    if (info === null || info === undefined || !info.miniProgram || info.miniProgram.envVersion !== 'develop') {
      return false
    }
    if (typeof getApp !== 'function') return false
    const app = getApp<IAppOption>() as IAppOption | undefined
    return app?.globalData?.baseUrl === ''
  } catch {
    return false
  }
}

/**
 * 当前会话是否允许走开发期 Mock（登录页提示与登录分支统一用这一个判定）。
 * 要求 Mock 开关启用、没有真实令牌、且独立假令牌为空或确为约定值。
 */
export function isDevMockSession(): boolean {
  if (!isDevMockEnabled()) return false
  if (getToken() !== '') return false
  const mockToken = getDevMockToken()
  return mockToken === '' || mockToken === DEV_MOCK_TOKEN
}

/**
 * `fetchMe` 专用：只有当前确实存有开发期假令牌、且没有真实令牌时才返回 Mock 身份，
 * 防止残留真实令牌或异常假令牌被当成 Mock 会话造成身份错配。
 */
export function hasDevMockToken(): boolean {
  return isDevMockSession() && getDevMockToken() === DEV_MOCK_TOKEN
}

/** `miniLogin` 的 Mock 分支：先清理残留真实令牌，再写入独立假令牌，避免两个 key 并存。 */
export function applyDevMockLogin(): void {
  clearRealToken()
  setDevMockToken(DEV_MOCK_TOKEN)
}

/**
 * 启动时清理旧版/失效残留：
 * - 旧包曾把假令牌写进 `b2b_token`：清掉，避免被当成真实令牌；
 * - `baseUrl` 非空时同时清掉 `dev_mock_token`，避免切到真实后端后仍带着开发期假令牌。
 */
export function cleanupDevMockResidue(baseUrl: string): void {
  try {
    if (getToken() === DEV_MOCK_TOKEN) {
      clearRealToken()
    }
    if (baseUrl !== '') {
      clearDevMockToken()
    }
  } catch {
    // 存储异常时不影响启动，后续 Mock 判定仍会 fail-closed。
  }
}

/** 固定假令牌与客户身份 id，供 `miniLogin` 在开发期 Mock 分支返回。 */
export function devMockLoginResult(): LoginResult {
  return {
    token: DEV_MOCK_TOKEN,
    identity_id: DEV_MOCK_IDENTITY_ID,
    expires_in_seconds: 7200,
    identity_kind: 'customer',
    group_name: '开发期 Mock 客户',
    permissions: [],
    can_view_cost: false,
  }
}

/** 固定客户身份，供 `fetchMe` 在开发期 Mock 分支返回。 */
export function devMockMeInfo(): MeInfo {
  return {
    user_id: DEV_MOCK_IDENTITY_ID,
    identity_id: DEV_MOCK_IDENTITY_ID,
    identity_code: 'KHDEV000001',
    identity_kind: 'customer',
    group_name: '开发期 Mock 客户',
    permissions: [],
    can_view_cost: false,
  }
}
