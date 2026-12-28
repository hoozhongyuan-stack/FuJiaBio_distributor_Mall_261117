/**
 * 请求层：小程序内**唯一**的 `wx.request` 出口（AGENTS.md §4）。
 *
 * 约定：
 * 1. 基地址取 `getApp().globalData.baseUrl`，空字符串表示同源；统一拼 `${baseUrl}/api/v1${path}`；
 * 2. 有令牌就带 `Authorization: Bearer <token>`，代客时带 `X-Acting-Customer-Id`；
 * 3. 写操作由调用方传 `Idempotency-Key`（用 `newIdempotencyKey` 生成），重复点击必须复用同一把键；
 * 4. 文件上传走 `upload`（原始字节 + 声明的 `Content-Type`），页面不自己读文件后拼请求；
 * 5. 非 2xx 统一抛 `ApiError`：`status`、`code`、`message`、`request_id`，409 的
 *    `current_status` / `allowed_actions` 在**顶层**，422 的 `details[]` 按字段定位控件；
 * 6. 仅 401 或 403 `IDENTITY_DISABLED` 终止会话（清令牌并回入口页）；其他 403 业务码
 *    只保留后端文案并在页面内提示，不清令牌、不跳登录页。
 */

import { clearToken, getActingCustomerId, getIdentityKind, getToken, setActingCustomerId as persistActingCustomerId } from './session'

/** 请求方法；微信基础库的 `wx.request` 类型里没有 PATCH，发送时按字符串透传。 */
export type HttpMethod = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'

/** 422 的字段级错误（契约 `details[]`）。 */
export interface ApiErrorDetail {
  field: string
  reason: string
}

/** 后端错误体，字段名与 `contracts/openapi.yaml#/components/schemas/Error` 一致。 */
export interface ApiErrorInit {
  status: number
  code: string
  message: string
  /** 与响应头 `x-request-id` 相同，反馈问题时提供。 */
  request_id: string
  /** 409 `STATE_CONFLICT` 专用，与 `allowed_actions` 一样在响应体顶层。 */
  current_status?: string
  allowed_actions?: string[]
  /** 仅 422 使用。 */
  details?: ApiErrorDetail[]
}

/** 统一错误对象：页面按 `code` / `status` 分支，不允许自己猜状态。 */
export class ApiError extends Error {
  readonly status: number

  readonly code: string

  readonly request_id: string

  readonly current_status?: string

  readonly allowed_actions?: string[]

  readonly details?: ApiErrorDetail[]

  constructor(init: ApiErrorInit) {
    super(init.message)
    // 继承内置 Error 时保持原型链，`instanceof` 才可靠。
    Object.setPrototypeOf(this, ApiError.prototype)
    this.name = 'ApiError'
    this.status = init.status
    this.code = init.code
    this.request_id = init.request_id
    this.current_status = init.current_status
    this.allowed_actions = init.allowed_actions
    this.details = init.details
  }
}

/** 类型守卫：页面 catch 到 `unknown` 时先收敛成 `ApiError`。 */
export function isApiError(error: unknown): error is ApiError {
  return error instanceof ApiError
}

/** 页面错误态展示用的最小信息：文案 + 可复制的 `request_id`。 */
export interface ErrorView {
  message: string
  request_id: string
}

export function describeError(error: unknown): ErrorView {
  if (isApiError(error)) {
    return { message: error.message, request_id: error.request_id }
  }
  if (error instanceof Error) {
    return { message: error.message, request_id: '' }
  }
  return { message: String(error), request_id: '' }
}

/** 分页游标（契约 `PageMeta`）。 */
export interface PageInfo {
  page: number
  page_size: number
  total: number
}

/** 分页响应：`{ items, page }`；`T` 为列表条目类型。 */
export interface PageMeta<T> {
  items: T[]
  page: PageInfo
}

export interface RequestOptions {
  path: string
  method?: HttpMethod
  data?: Record<string, unknown>
  /** 原始二进制请求体（`POST /files`），与 `data` 互斥。 */
  body?: ArrayBuffer
  /** 覆盖默认的 `application/json`；上传文件时必须是后端白名单里的 MIME。 */
  contentType?: string
  /** 写操作必带，同一次业务动作（含重试、重复点击）必须复用同一把键。 */
  idempotencyKey?: string
  /**
   * 跳过 401/403 的全局登出与跳转。
   * 仅用于「按契约本来就可能 403」的读接口，例如代客身份访问 `GET /customers/me/addresses`。
   */
  skipAuthRedirect?: boolean
  /** 覆盖默认超时（上传文件等大请求体用）。 */
  timeoutMs?: number
}

/** `get/post/patch/del` 的附加参数。 */
export interface RequestExtra {
  idempotencyKey?: string
  skipAuthRedirect?: boolean
}

const API_PREFIX = '/api/v1'
const TIMEOUT_MS = 15000
/** 上传最大 5 MiB（后端上限），给足传输时间。 */
const UPLOAD_TIMEOUT_MS = 60000

interface RawResponse {
  statusCode: number
  data: unknown
  header: Record<string, unknown>
}

function readBaseUrl(): string {
  try {
    const app = getApp<IAppOption>()
    const baseUrl = app && app.globalData ? app.globalData.baseUrl : ''
    return (baseUrl || '').replace(/\/+$/, '')
  } catch {
    // 极早期（App 还没注册完）取不到实例时按同源处理。
    return ''
  }
}

function buildUrl(path: string): string {
  const normalized = path.startsWith('/') ? path : `/${path}`
  return `${readBaseUrl()}${API_PREFIX}${normalized}`
}

function buildHeader(options: RequestOptions): Record<string, string> {
  const header: Record<string, string> = {
    'Content-Type': options.contentType === undefined ? 'application/json' : options.contentType,
  }
  const token = getToken()
  if (token !== '') {
    header.Authorization = `Bearer ${token}`
  }
  const acting = getActingCustomerId()
  if (acting !== null) {
    header['X-Acting-Customer-Id'] = String(acting)
  }
  if (options.idempotencyKey !== undefined && options.idempotencyKey !== '') {
    header['Idempotency-Key'] = options.idempotencyKey
  }
  return header
}

function pickString(value: unknown): string | undefined {
  return typeof value === 'string' && value !== '' ? value : undefined
}

function toDetail(entry: unknown): ApiErrorDetail[] {
  if (entry === null || typeof entry !== 'object') return []
  const record = entry as Record<string, unknown>
  const field = pickString(record.field)
  const reason = pickString(record.reason)
  if (field === undefined || reason === undefined) return []
  return [{ field, reason }]
}

function toDetailList(value: unknown): ApiErrorDetail[] | undefined {
  if (!Array.isArray(value)) return undefined
  const details = value.flatMap(toDetail)
  return details.length === 0 ? undefined : details
}

function toStringList(value: unknown): string[] | undefined {
  if (!Array.isArray(value)) return undefined
  const list = value.filter((item): item is string => typeof item === 'string')
  return list
}

function fallbackMessage(statusCode: number): string {
  if (statusCode === 0) return '网络异常，请稍后重试'
  if (statusCode === 401) return '登录已失效，请重新登录'
  if (statusCode === 403) return '没有权限执行该操作'
  if (statusCode === 404) return '数据不存在或已变更'
  if (statusCode === 409) return '状态已变更，请刷新后重试'
  if (statusCode === 422) return '参数校验失败'
  if (statusCode === 429) return '操作过于频繁，请稍后再试'
  if (statusCode >= 500) return '服务暂时不可用，请稍后重试'
  return `请求失败（HTTP ${statusCode}）`
}

function parseError(response: RawResponse): ApiError {
  const body = response.data
  const payload: Record<string, unknown> =
    body !== null && typeof body === 'object' && !Array.isArray(body) ? (body as Record<string, unknown>) : {}
  const headerRequestId = pickString(response.header['x-request-id']) ?? pickString(response.header['X-Request-Id'])
  return new ApiError({
    status: response.statusCode,
    code: pickString(payload.code) ?? 'HTTP_ERROR',
    message: pickString(payload.message) ?? fallbackMessage(response.statusCode),
    request_id: pickString(payload.request_id) ?? headerRequestId ?? '',
    current_status: pickString(payload.current_status),
    allowed_actions: toStringList(payload.allowed_actions),
    details: toDetailList(payload.details),
  })
}

function send(options: RequestOptions): Promise<RawResponse> {
  return new Promise<RawResponse>((resolve, reject) => {
    const method = options.method ?? 'GET'
    wx.request({
      url: buildUrl(options.path),
      // 基础库类型未声明 PATCH，这里按字符串透传（后端 `PATCH /cart/items/{item_id}`）。
      method: method as WechatMiniprogram.RequestOption['method'],
      data: (options.body === undefined ? options.data : options.body) as WechatMiniprogram.RequestOption['data'],
      header: buildHeader(options),
      timeout: options.timeoutMs === undefined ? TIMEOUT_MS : options.timeoutMs,
      dataType: 'json',
      success: (res) => {
        resolve({
          statusCode: res.statusCode,
          data: res.data,
          header: (res.header ?? {}) as Record<string, unknown>,
        })
      },
      fail: (err) => {
        reject(
          new ApiError({
            status: 0,
            code: 'NETWORK_ERROR',
            message: err.errMsg === undefined || err.errMsg === '' ? fallbackMessage(0) : `网络异常：${err.errMsg}`,
            request_id: '',
          }),
        )
      },
    })
  })
}

/**
 * 私有附件下载（`GET /files/{file_id}`）：走 `wx.downloadFile` 带会话令牌，返回本地临时路径。
 *
 * 仍是本模块唯一出口（页面不直接调 `wx.downloadFile`）；非 2xx 抛 `ApiError`（403 保留
 * 「无权下载该附件」文案，页面内提示，不登出——与请求层会话口径一致）。
 */
export function downloadStoredFile(path: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const header: Record<string, string> = {}
    const token = getToken()
    if (token !== '') header.Authorization = `Bearer ${token}`
    const acting = getActingCustomerId()
    if (acting !== null) header['X-Acting-Customer-Id'] = String(acting)
    wx.downloadFile({
      url: buildUrl(path),
      header,
      success: (response) => {
        if (
          response.statusCode >= 200 &&
          response.statusCode < 300 &&
          typeof response.tempFilePath === 'string' &&
          response.tempFilePath !== ''
        ) {
          resolve(response.tempFilePath)
          return
        }
        const status = response.statusCode
        const message =
          status === 403
            ? '无权下载该附件'
            : status === 404
              ? '附件不存在'
              : fallbackMessage(status)
        reject(
          new ApiError({
            status,
            code: status === 403 ? 'FORBIDDEN' : `HTTP_${status}`,
            message,
            request_id: '',
          }),
        )
      },
      fail: () => {
        reject(new Error('附件下载失败，请稍后重试'))
      },
    })
  })
}

/**
 * 会话终止：`401`（未登录/旧会话失效）或 `403 IDENTITY_DISABLED`（身份停用）。
 *
 * 其余 `403 FORBIDDEN` 属业务拒绝（非责任人/无权限等），必须留在页面内提示并刷新数据，
 * 不能清令牌或回登录页（M3-14 评审 B1）。
 */
export function isSessionTerminated(error: unknown): boolean {
  return (
    isApiError(error) &&
    (error.status === 401 || (error.status === 403 && error.code === 'IDENTITY_DISABLED'))
  )
}

/** 身份停用文案：按 identity_kind 分流，业务员显示业务员。 */
export function identityDisabledMessage(identityKind: string): string {
  switch (identityKind) {
    case 'salesperson':
      return '业务员身份已停用'
    case 'courier':
      return '配送身份已停用'
    case 'staff':
      return '员工身份已停用'
    case 'customer':
      return '客户身份已停用'
    default:
      // 兼容旧会话/未知身份：沿用历史配送端文案，避免文案丢失。
      return '配送身份已停用'
  }
}

/**
 * 仅 401 或 `IDENTITY_DISABLED`：清令牌并回入口页；停用身份按 identity_kind 给出明确文案
 * 并退出任务页（M3-14 §2.2.3），不留在任何任务页面。
 */
function handleAuthFailure(error: ApiError, options: RequestOptions): void {
  if (options.skipAuthRedirect === true) return
  if (!isSessionTerminated(error)) return
  const identityKind = getIdentityKind()
  clearToken()
  const message =
    error.code === 'IDENTITY_DISABLED'
      ? identityDisabledMessage(identityKind)
      : error.message
  wx.showToast({ title: message, icon: 'none', duration: 2500 })
  wx.reLaunch({ url: '/pages/index/index' })
}

/** 发起请求并按契约解析响应。 */
export async function request<T>(options: RequestOptions): Promise<T> {
  const response = await send(options)
  if (response.statusCode >= 200 && response.statusCode < 300) {
    return (response.data ?? null) as T
  }
  const error = parseError(response)
  handleAuthFailure(error, options)
  throw error
}

export function get<T>(path: string, data?: Record<string, unknown>, extra?: RequestExtra): Promise<T> {
  return request<T>({
    path,
    method: 'GET',
    data,
    idempotencyKey: extra?.idempotencyKey,
    skipAuthRedirect: extra?.skipAuthRedirect,
  })
}

export function post<T>(path: string, data?: Record<string, unknown>, extra?: RequestExtra): Promise<T> {
  return request<T>({
    path,
    method: 'POST',
    data,
    idempotencyKey: extra?.idempotencyKey,
    skipAuthRedirect: extra?.skipAuthRedirect,
  })
}

/**
 * 原始二进制上传（`POST /files`）：请求体是文件字节本身，`Content-Type` 必须是后端白名单里的
 * MIME（`application/pdf` / `image/png` / `image/jpeg`），后端按魔数复核内容。
 * 幂等键可选（同键同参重放首次结果，同键异参 409）。
 */
export function upload<T>(
  path: string,
  body: ArrayBuffer,
  contentType: string,
  extra?: RequestExtra,
): Promise<T> {
  return request<T>({
    path,
    method: 'POST',
    body,
    contentType,
    idempotencyKey: extra?.idempotencyKey,
    skipAuthRedirect: extra?.skipAuthRedirect,
    timeoutMs: UPLOAD_TIMEOUT_MS,
  })
}

export function patch<T>(path: string, data?: Record<string, unknown>, extra?: RequestExtra): Promise<T> {
  return request<T>({
    path,
    method: 'PATCH',
    data,
    idempotencyKey: extra?.idempotencyKey,
    skipAuthRedirect: extra?.skipAuthRedirect,
  })
}

export function put<T>(path: string, data?: Record<string, unknown>, extra?: RequestExtra): Promise<T> {
  return request<T>({
    path,
    method: 'PUT',
    data,
    idempotencyKey: extra?.idempotencyKey,
    skipAuthRedirect: extra?.skipAuthRedirect,
  })
}

/** 删除类请求；后端 `DELETE /cart/items/{item_id}` 返回 204（无响应体）。 */
export function del<T = void>(path: string, data?: Record<string, unknown>, extra?: RequestExtra): Promise<T> {
  return request<T>({
    path,
    method: 'DELETE',
    data,
    idempotencyKey: extra?.idempotencyKey,
    skipAuthRedirect: extra?.skipAuthRedirect,
  })
}

/** 代客客户 id 的设置入口（与 `utils/session` 同一份状态）。 */
export function setActingCustomerId(id: number | null): void {
  persistActingCustomerId(id)
}

/**
 * 生成幂等键：8–64 位 `[A-Za-z0-9._:-]`，与后端 `request_id` 的字符集同口径。
 * 前缀用来区分业务（`order` / `cancel` / `pay`），便于排查。
 */
export function newIdempotencyKey(prefix: string): string {
  const safePrefix = prefix.replace(/[^A-Za-z0-9._:-]/g, '').slice(0, 24)
  const stamp = Date.now().toString(36)
  const random = Math.random().toString(36).slice(2, 10)
  const key = `${safePrefix === '' ? 'req' : safePrefix}:${stamp}.${random}`
  return key.slice(0, 64)
}
