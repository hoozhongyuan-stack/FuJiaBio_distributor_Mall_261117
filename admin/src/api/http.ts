/**
 * 后台 HTTP 客户端（唯一出口）。
 *
 * 约定（`docs/M2-方案与验收用例.md` §2.2.2）：
 * - 只认响应体 `code`，不解析 `message` 做分支；`message` 仅展示；
 * - 409 的 `current_status` / `allowed_actions` 在**顶层**，原样交给页面刷新界面；
 * - 422 的 `details` 是字段数组，按 `field` 定位控件；
 * - 失败一律带 `request_id`，反馈问题时直接复制。
 */

/** 令牌存储键（只存不透明令牌，不存任何凭据派生信息）。 */
export const TOKEN_KEY = 'b2b_admin_token'

/** 接口基路径：与契约 `servers`、Vite proxy、Nginx 三处一致。 */
const API_BASE = import.meta.env.VITE_API_BASE ?? '/api/v1'

/** 字段级错误（仅 422 使用）。 */
export interface FieldError {
  field: string
  reason: string
}

/** 业务错误：状态码 + 错误码 + 追踪号 + 顶层状态字段。 */
export class ApiError extends Error {
  readonly status: number
  readonly code: string
  readonly requestId: string
  readonly currentStatus?: string
  readonly allowedActions: string[]
  readonly details: FieldError[]

  constructor(init: {
    status: number
    code: string
    message: string
    requestId: string
    currentStatus?: string
    allowedActions?: string[]
    details?: FieldError[]
  }) {
    super(init.message)
    this.name = 'ApiError'
    this.status = init.status
    this.code = init.code
    this.requestId = init.requestId
    this.currentStatus = init.currentStatus
    this.allowedActions = init.allowedActions ?? []
    this.details = init.details ?? []
  }
}

export function getToken(): string {
  return localStorage.getItem(TOKEN_KEY) ?? ''
}

export function setToken(token: string): void {
  localStorage.setItem(TOKEN_KEY, token)
}

export function clearToken(): void {
  localStorage.removeItem(TOKEN_KEY)
}

/** 把错误响应体解析成 [`ApiError`]；非 JSON 响应按状态码兜底。 */
export function toApiError(status: number, body: unknown, requestId: string): ApiError {
  const payload = (body ?? {}) as Record<string, unknown>
  const code = typeof payload.code === 'string' ? payload.code : `HTTP_${status}`
  const message = typeof payload.message === 'string' ? payload.message : `请求失败（${status}）`
  const headerRequestId = typeof payload.request_id === 'string' ? payload.request_id : requestId
  const currentStatus = typeof payload.current_status === 'string' ? payload.current_status : undefined
  const allowedActions = Array.isArray(payload.allowed_actions)
    ? payload.allowed_actions.filter((item): item is string => typeof item === 'string')
    : []
  const details = Array.isArray(payload.details)
    ? payload.details.filter(
        (item): item is FieldError =>
          typeof item === 'object' &&
          item !== null &&
          typeof (item as Record<string, unknown>).field === 'string' &&
          typeof (item as Record<string, unknown>).reason === 'string',
      )
    : []
  return new ApiError({
    status,
    code,
    message,
    requestId: headerRequestId,
    currentStatus,
    allowedActions,
    details,
  })
}

interface RequestOptions {
  query?: Record<string, unknown>
  body?: unknown
  idempotencyKey?: string
  /** 额外请求头（如代客发起的 `X-Acting-Customer-Id`）；内置头由请求层统一补齐。 */
  headers?: Record<string, string>
}

/** 原始字节请求（附件上传：请求体就是文件本身，不走 JSON）。 */
interface RawRequestOptions {
  query?: Record<string, unknown>
  body: ArrayBuffer | Uint8Array | Blob
  contentType: string
  idempotencyKey?: string
}

/** 下载响应：二进制内容 + 响应头里的文件名。 */
export interface DownloadedFile {
  blob: Blob
  contentType: string
  fileName: string
}

function buildQuery(query: Record<string, unknown> | undefined): string {
  if (!query) return ''
  const params = new URLSearchParams()
  for (const [key, value] of Object.entries(query)) {
    if (value === undefined || value === null || value === '') continue
    params.set(key, String(value))
  }
  const text = params.toString()
  return text ? `?${text}` : ''
}

function buildHeaders(
  contentType: string | null,
  idempotencyKey: string | undefined,
  extra?: Record<string, string>,
): Record<string, string> {
  const headers: Record<string, string> = { ...(extra ?? {}) }
  if (contentType) headers['Content-Type'] = contentType
  const token = getToken()
  if (token) headers.Authorization = `Bearer ${token}`
  if (idempotencyKey) headers['Idempotency-Key'] = idempotencyKey
  return headers
}

/** 401 只表示未登录或旧会话失效：清令牌回登录页，由布局重新拉会话。 */
function handleUnauthorized(response: Response): void {
  if (response.status !== 401) return
  clearToken()
  if (window.location.pathname !== '/login') {
    window.location.assign('/login')
  }
}

function parseJson(text: string): unknown {
  if (!text) return null
  try {
    return JSON.parse(text) as unknown
  } catch {
    return null
  }
}

function fileNameOf(response: Response, fallback: string): string {
  const disposition = response.headers.get('content-disposition') ?? ''
  const match = /filename="?([^";]+)"?/i.exec(disposition)
  return match?.[1] ?? fallback
}

/** 发请求；2xx 返回响应体，其余抛 [`ApiError`]。 */
export async function request<T>(
  method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE',
  path: string,
  options: RequestOptions = {},
): Promise<T> {
  const response = await fetch(`${API_BASE}${path}${buildQuery(options.query)}`, {
    method,
    headers: buildHeaders('application/json', options.idempotencyKey, options.headers),
    body: options.body === undefined ? undefined : JSON.stringify(options.body),
  })

  const requestId = response.headers.get('x-request-id') ?? ''
  const body = parseJson(await response.text())

  if (response.ok) {
    return body as T
  }

  handleUnauthorized(response)
  throw toApiError(response.status, body, requestId)
}

/** 发原始字节请求（附件上传）；2xx 返回 JSON 响应体，其余抛 [`ApiError`]。 */
export async function requestRaw<T>(
  method: 'POST' | 'PUT',
  path: string,
  options: RawRequestOptions,
): Promise<T> {
  const response = await fetch(`${API_BASE}${path}${buildQuery(options.query)}`, {
    method,
    headers: buildHeaders(options.contentType, options.idempotencyKey),
    body: options.body as BodyInit,
  })

  const requestId = response.headers.get('x-request-id') ?? ''
  const body = parseJson(await response.text())

  if (response.ok) {
    return body as T
  }

  handleUnauthorized(response)
  throw toApiError(response.status, body, requestId)
}

/** 下载二进制响应（CSV 导出 / 私有附件）；非 2xx 抛 [`ApiError`]。 */
export async function requestDownload(
  path: string,
  options: { query?: Record<string, unknown> } = {},
): Promise<DownloadedFile> {
  const response = await fetch(`${API_BASE}${path}${buildQuery(options.query)}`, {
    method: 'GET',
    headers: buildHeaders(null, undefined),
  })

  const requestId = response.headers.get('x-request-id') ?? ''
  if (!response.ok) {
    const body = parseJson(await response.text())
    handleUnauthorized(response)
    throw toApiError(response.status, body, requestId)
  }

  const blob = await response.blob()
  return {
    blob,
    contentType: response.headers.get('content-type') ?? 'application/octet-stream',
    fileName: fileNameOf(response, 'download'),
  }
}

/** 生成幂等键：同一业务动作的重试必须复用同一个值。 */
export function newIdempotencyKey(prefix: string): string {
  const random = Math.random().toString(36).slice(2, 10)
  return `${prefix}-${Date.now()}-${random}`
}
