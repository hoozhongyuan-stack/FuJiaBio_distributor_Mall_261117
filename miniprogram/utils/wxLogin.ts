/**
 * 小程序 `wx.login` 一次性凭证获取（B-14）。
 *
 * 只把 `code` 通过 Promise 返回给调用方，由后端走 `/auth/mini/login` POST body 换 openid；
 * 本模块不打印、不缓存、不持久化 `code`，也不在失败时泄露微信内部 errmsg。
 */
export function wxLoginCode(): Promise<string> {
  return new Promise<string>((resolve, reject) => {
    wx.login({
      timeout: 10000,
      success: (res) => {
        const code = typeof res.code === 'string' ? res.code.trim() : ''
        if (code.length > 0 && code.length <= 128) {
          resolve(code)
        } else {
          reject(new Error('微信登录凭证为空或过长，请重试'))
        }
      },
      fail: () => {
        reject(new Error('微信登录调用失败，请稍后重试'))
      },
    })
  })
}
