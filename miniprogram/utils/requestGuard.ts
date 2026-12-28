/**
 * 请求序号守卫：快速切 Tab / 切月份时只应用最新请求结果。
 *
 * 页面在发起请求时调用 `beginRequest` 递增序号并进入 loading；响应返回后用
 * `settleSuccess` / `settleFailure` 比对最新序号——旧响应返回 `null` 被忽略，
 * 只有最新请求能退出骨架。失败时 `loaded=false`，避免错误框与空态同时出现。
 */

export interface RequestSettle {
  loading: boolean
  loaded: boolean
}

/** 发起新请求：递增序号并进入 loading。 */
export function beginRequest(currentSeq: number): { seq: number; loading: true } {
  return { seq: currentSeq + 1, loading: true }
}

/** 成功：仅最新请求可落地并退出骨架。 */
export function settleSuccess(requestSeq: number, latestSeq: number): RequestSettle | null {
  return requestSeq === latestSeq ? { loading: false, loaded: true } : null
}

/** 失败：仅最新请求可退出骨架并保留错误态（loaded=false）。 */
export function settleFailure(requestSeq: number, latestSeq: number): RequestSettle | null {
  return requestSeq === latestSeq ? { loading: false, loaded: false } : null
}
