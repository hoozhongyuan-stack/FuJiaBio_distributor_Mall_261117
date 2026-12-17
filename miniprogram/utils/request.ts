/**
 * 请求层（M0 骨架：留空实现）。
 *
 * 契约来源：`contracts/openapi.yaml`。接入时需补齐：
 * 1. 基地址注入（`app.globalData.baseUrl`）；
 * 2. `miniBearer` 令牌注入；
 * 3. 代客下单时附加 `X-Acting-Customer-Id`（C01、§4.3）；
 * 4. 金额一律按 `bigint` 分处理，禁止浮点；
 * 5. 统一错误分支：401/403 跳登录；409 `STATE_CONFLICT` 读**顶层** `current_status` 与
 *    `allowed_actions` 刷新界面（`details` 只放数组，不承载状态字段），不自行猜测状态；
 *    反馈问题时报 `request_id`，与后端日志对齐。
 */

export interface RequestOptions {
  path: string
  method?: 'GET' | 'POST' | 'PUT' | 'DELETE'
  data?: Record<string, unknown>
  /** 写操作必须带幂等键（提交订单、支付、退款等）。 */
  idempotencyKey?: string
}

/** 业务错误体，字段与后端 `ApiError` 一致（契约 `contracts/openapi.yaml#/components/schemas/Error`）。 */
export interface ApiErrorBody {
  code: string
  message: string
  /** 请求追踪号：与响应头 `x-request-id` 相同，反馈问题时提供。 */
  request_id: string
  /** 409 STATE_CONFLICT 专用，与 `allowed_actions` 一样在顶层。 */
  current_status?: string
  allowed_actions?: string[]
  /** 仅 422 使用：字段级错误的**数组**。 */
  details?: Array<{ field: string; reason: string }>
}

export function request<T>(options: RequestOptions): Promise<T> {
  // 骨架阶段不发起真实请求，也不返回伪造数据，避免调用方误以为接口已通。
  return Promise.reject(
    new Error(`request layer not implemented (M0 skeleton): ${options.method ?? 'GET'} ${options.path}`),
  )
}

export function get<T>(path: string, data?: Record<string, unknown>): Promise<T> {
  return request<T>({ path, method: 'GET', data })
}

export function post<T>(
  path: string,
  data?: Record<string, unknown>,
  idempotencyKey?: string,
): Promise<T> {
  return request<T>({ path, method: 'POST', data, idempotencyKey })
}
