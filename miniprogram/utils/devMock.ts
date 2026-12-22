/**
 * 开发期登录 Mock（仅微信开发者工具 `develop` 且未配置后端地址时生效）。
 *
 * 严格 fail-closed：`trial` / `release`、`baseUrl` 非空、基础库没有 `getAccountInfoSync`、
 * 取不到 `getApp()` 或调用抛异常时一律禁用，调用方继续发真实请求。
 * 这里只提供 `miniLogin` 与 `fetchMe` 的假令牌和固定客户身份，其余接口不进入 Mock。
 */

import type { LoginResult, MeInfo } from './api'
import { getDevMockToken, getToken } from './session'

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
 * 当前是否为开发期 Mock 会话：必须仍处于 Mock 启用环境、没有真实令牌，
 * 且单独的 `dev_mock_token` 键里确实是假令牌，避免残留真实令牌时身份错配。
 */
export function isDevMockSession(): boolean {
  if (!isDevMockEnabled()) return false
  return getToken() === '' && getDevMockToken() === DEV_MOCK_TOKEN
}

/** 固定假令牌与客户身份 id，供 `miniLogin` 在开发期 Mock 分支返回。 */
export function devMockLoginResult(): LoginResult {
  return {
    token: DEV_MOCK_TOKEN,
    identity_id: DEV_MOCK_IDENTITY_ID,
    expires_in_seconds: 7200,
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
